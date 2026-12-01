//! Petition (guild/arena charter) opcode handlers, extracted from [`MapState`](super::MapState).
//!
//! The off-tick petition flow — buy a charter from a tabard vendor, query/show it, sign it,
//! rename, decline, and turn it in to found the guild — as module free fns over `&mut MapState`.
//! These fire on the player's petition opcodes, never on the 20 Hz tick (Phase-A-risk). Relocated
//! verbatim from world.rs (`self` -> `world` rename + rustfmt reflow only).

use std::sync::Arc;

use super::MapState;
use super::{
    Entity, GuildCommand, GuildCommandResult, HighGuid, ObjectGuid, SolicitSource, entities,
    is_alliance_race, loot_state, npcflag, petition,
};
use crate::inventory;
use crate::petition::PetitionResult;

/// Whether `npc` is a petitioner (guild-charter seller) the player may deal with right now: the
/// whole `GetNPCIfCanInteractWith` gate under the `UNIT_NPC_FLAG_PETITIONER` mask.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `HandlePetitionBuyOpcode` (:76) /
/// `SendPetitionShowList` (:649) → `Player::GetNPCIfCanInteractWith`
pub(crate) fn valid_petitioner(world: &MapState, player: ObjectGuid, npc: ObjectGuid) -> bool {
    world.npc_if_can_interact(player, npc, npcflag::PETITIONER)
}

/// `CMSG_PETITION_SHOWLIST`: advertises the guild charter for sale. upstream:
/// `HandlePetitionShowListOpcode`.
pub(crate) fn petition_showlist(world: &MapState, player: ObjectGuid, npc: ObjectGuid) {
    if valid_petitioner(world, player, npc) {
        // The 1.12 body carries a trailing required-signs u32 the typed crate omits, so it rides
        // the raw lane (see `petition::showlist_body`).
        world.send_raw(
            player,
            petition::SMSG_PETITION_SHOWLIST,
            petition::showlist_body(npc),
        );
    }
}

/// `CMSG_PETITION_BUY`: sells a guild charter (a real inventory item whose guid keys the
/// petition). The guild registry is asked whether the name is taken — a guild named that refuses
/// the sale at once — and the rest runs in [`petition_buy_checked`].
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionBuyOpcode`
pub(crate) async fn petition_buy(
    world: &mut MapState,
    player_guid: ObjectGuid,
    npc: ObjectGuid,
    name: &str,
) {
    // The refusals that need no registry come first, so a stranger's or a guild member's request
    // costs no round trip.
    if !valid_petitioner(world, player_guid, npc)
        || matches!(world.sim.map.get(player_guid), Some(Entity::Player(p)) if p.guild_id != 0)
    {
        return;
    }
    let name_taken = world
        .sim
        .script_services
        .world
        .guild_name_taken(name.to_owned())
        .await;
    petition_buy_checked(world, player_guid, npc, name, name_taken);
}

/// The charter sale once the registry has said whether `name` is taken. Every refusal past the
/// petitioner gate answers the client, in upstream's order: a taken name is
/// `ERR_GUILD_NAME_EXISTS_S`, an invalid one `ERR_GUILD_NAME_INVALID`, a short purse
/// `BUY_ERR_NOT_ENOUGHT_MONEY`, and no room the equip error `CanStoreNewItem` returned.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionBuyOpcode`
/// (:76-137)
pub(crate) fn petition_buy_checked(
    world: &mut MapState,
    player_guid: ObjectGuid,
    npc: ObjectGuid,
    name: &str,
    name_taken: bool,
) {
    // The gate again: the player may have walked off or joined a guild while the registry
    // answered. upstream: `GetNPCIfCanInteractWith`, then `if (_player->GetGuildId()) return;`.
    if !valid_petitioner(world, player_guid, npc) {
        return;
    }
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    if player.guild_id != 0 {
        return;
    }
    let money = player.money;
    let name_refusal = |result: GuildCommandResult| {
        wire::server::guild::command_result(
            u32::from(GuildCommand::CREATE_S.get()),
            name,
            u32::from(result.get()),
        )
    };
    // upstream: `if (sGuildMgr.GetGuildByName(name)) SendGuildCommandResult(GUILD_CREATE_S, name,
    // ERR_GUILD_NAME_EXISTS_S)`.
    if name_taken {
        let (opcode, body) = name_refusal(GuildCommandResult::GUILD_NAME_EXISTS_S);
        return world.send_raw(player_guid, opcode, body);
    }
    // upstream: `if (sAnticheatLib->ValidateGuildName(name))` → `ERR_GUILD_NAME_INVALID` (the
    // antispam blacklist), then `if (IsReservedName(name) || !IsValidCharterName(name))` →
    // `ERR_GUILD_NAME_INVALID`; `IsValidCharterName` is the length and script rule.
    if crate::names::is_spam_guild_name(name)
        || crate::names::is_reserved_name(name)
        || !petition::is_valid_charter_name(name, &world.sim.config.server)
    {
        let (opcode, body) = name_refusal(GuildCommandResult::GUILD_NAME_INVALID);
        return world.send_raw(player_guid, opcode, body);
    }
    // upstream: `SendBuyError(BUY_ERR_NOT_ENOUGHT_MONEY, pCreature, charterid, 0)`.
    if money < petition::CHARTER_COST {
        let (opcode, body) = wire::server::vendor::buy_failed(
            npc.raw(),
            petition::GUILD_CHARTER,
            wire::server::vendor::buy_result::NOT_ENOUGH_MONEY,
            0,
        );
        return world.send_raw(player_guid, opcode, body);
    }
    let free_slot = world.first_free_slot(player_guid);
    let (bag, slot) = free_slot.unwrap_or((inventory::BUILTIN_BAG, 0));
    let item_guid = db::item_ids::allocate();
    let Some(charter) = entities::make_new_item(
        item_guid,
        petition::GUILD_CHARTER,
        1,
        bag,
        slot,
        &world.sim.loot_state.store,
    ) else {
        // upstream: `SendBuyError(BUY_ERR_CANT_FIND_ITEM, nullptr, charterid, 0)`.
        tracing::error!("no item template for guild charter");
        let (opcode, body) = wire::server::vendor::buy_failed(
            0,
            petition::GUILD_CHARTER,
            wire::server::vendor::buy_result::CANT_FIND_ITEM,
            0,
        );
        return world.send_raw(player_guid, opcode, body);
    };
    // `CanStoreNewItem`: the Guild Charter is `MaxCount` 1, so a player already holding one is
    // refused (`EQUIP_ERR_CANT_CARRY_MORE_OF_THIS`) before the bags are searched (full bags are
    // `EQUIP_ERR_INVENTORY_FULL`) — and both are refused *before* the gold is taken, the order
    // upstream keeps (`CanStoreNewItem` sits above `ModifyMoney`). Without the cap check a second
    // charter is sold and stored, and the petition registry then has two charters keyed to one
    // buyer.
    //
    // upstream: classic/src/game/Entities/PetitionsHandler.cpp
    // `WorldSession::HandlePetitionBuyOpcode` (:129-137) —
    // `msg = _player->CanStoreNewItem(...); if (msg != EQUIP_ERR_OK) { SendEquipError(...); return; }`
    // ahead of `ModifyMoney` / `StoreNewItem`
    if matches!(world.sim.map.get(player_guid), Some(Entity::Player(p))
        if inventory::carry_limits(p, &charter, false).is_err())
    {
        world.inventory_fail(player_guid, inventory::fail::TOO_MANY);
        return;
    }
    if free_slot.is_none() {
        world.inventory_fail(player_guid, inventory::fail::INVENTORY_FULL);
        return;
    }
    world.charge_money(player_guid, petition::CHARTER_COST);
    let owner = player_guid.counter();
    let name = name.to_owned();
    let pool = world.sim.pool.clone();
    // `OwnedItem` is `Copy`: place one copy, write the other fire-and-forget.
    loot_state::finish_loot_store(world, player_guid, charter);
    // Write the charter item row, then the petition — sequenced on the owner's shard so the
    // placement INSERT orders within the player's inventory write-stream and the petition never
    // races ahead of its charter (fire-and-forget per the project's crash-loss stance).
    crate::persist::submit(u64::from(owner), async move {
        if let Err(err) = entities::insert_new_item(&pool, owner, &charter).await {
            return tracing::error!(?err, "could not store guild charter");
        }
        if let Err(err) = petition::insert(&pool, item_guid, owner, &name).await {
            tracing::error!(?err, "could not store petition");
        }
    });
}

/// `CMSG_PETITION_QUERY`: a charter's details. upstream: `SendPetitionQueryOpcode`.
pub(crate) async fn petition_query(world: &mut MapState, player_guid: ObjectGuid, petition: u32) {
    match petition::load(&world.sim.pool, petition).await {
        Ok(Some((owner, name))) => {
            let minimum = petition::min_signatures(&world.sim.config);
            let (opcode, body) = petition::query_response(petition, owner, &name, minimum);
            world.send_raw(player_guid, opcode, body);
        }
        Ok(None) => {}
        Err(err) => tracing::error!(?err, "could not load petition"),
    }
}

/// `CMSG_PETITION_SHOW_SIGNATURES`: the charter's current signers. upstream:
/// `HandlePetitionShowSignOpcode`.
pub(crate) async fn petition_show_signatures(
    world: &mut MapState,
    player_guid: ObjectGuid,
    petition: u32,
) {
    // A guilded player cannot view a charter's signatures. upstream: the `_player->GetGuildId()`
    // early return of `HandlePetitionShowSignOpcode`.
    if matches!(world.sim.map.get(player_guid), Some(Entity::Player(p)) if p.guild_id != 0) {
        return;
    }
    let Some((opcode, body)) = petition_signatures_packet(world, petition).await else {
        return;
    };
    world.send_raw(player_guid, opcode, body);
}

/// Builds the `SMSG_PETITION_SHOW_SIGNATURES` for a petition (shared by show-signatures and
/// offer). `None` if the petition is gone.
pub(crate) async fn petition_signatures_packet(
    world: &mut MapState,
    petition: u32,
) -> Option<(wire::ServerOpcode, Vec<u8>)> {
    let (owner, _name) = petition::load(&world.sim.pool, petition)
        .await
        .ok()
        .flatten()?;
    let signers = petition::signatures(&world.sim.pool, petition)
        .await
        .unwrap_or_default();
    Some(petition::show_signatures(petition, owner, &signers))
}

/// Whether a charter rename to `name` is refused, answering the refusal: a guild's name is
/// `ERR_GUILD_NAME_EXISTS_S`, a reserved or invalid one `ERR_GUILD_NAME_INVALID`. Unlike the buy,
/// upstream does not run the antispam blacklist here.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp
/// `WorldSession::HandlePetitionRenameOpcode` (:296-306)
pub(crate) fn petition_rename_refused(
    world: &MapState,
    player_guid: ObjectGuid,
    name: &str,
    name_taken: bool,
) -> bool {
    let refusal = if name_taken {
        GuildCommandResult::GUILD_NAME_EXISTS_S
    } else if crate::names::is_reserved_name(name)
        || !petition::is_valid_charter_name(name, &world.sim.config.server)
    {
        GuildCommandResult::GUILD_NAME_INVALID
    } else {
        return false;
    };
    let (opcode, body) = wire::server::guild::command_result(
        u32::from(GuildCommand::CREATE_S.get()),
        name,
        u32::from(refusal.get()),
    );
    world.send_raw(player_guid, opcode, body);
    true
}

/// `MSG_PETITION_RENAME`: renames a charter still in the owner's bags. upstream:
/// `HandlePetitionRenameOpcode`.
pub(crate) async fn petition_rename(
    world: &mut MapState,
    player_guid: ObjectGuid,
    petition: u32,
    name: &str,
) {
    // upstream: `if (!item) return;` — a charter not in the bags is dropped silently.
    let owns = matches!(world.sim.map.get(player_guid), Some(Entity::Player(p))
            if p.items.iter().any(|item| item.guid.counter() == petition));
    if !owns {
        return;
    }
    let name_taken = world
        .sim
        .script_services
        .world
        .guild_name_taken(name.to_owned())
        .await;
    if petition_rename_refused(world, player_guid, name, name_taken) {
        return;
    }
    if let Err(err) = petition::rename(&world.sim.pool, petition, name).await {
        return tracing::error!(?err, "could not rename petition");
    }
    let petition_guid = ObjectGuid::from_high_counter(HighGuid::Item, petition).raw();
    let (opcode, body) = wire::server::petition::petition_rename(petition_guid, name);
    world.send_raw(player_guid, opcode, body);
}

/// `CMSG_OFFER_PETITION`: presents a charter to another player to sign (routed cross-map).
/// upstream: `HandleOfferPetitionOpcode`.
pub(crate) async fn petition_offer(
    world: &mut MapState,
    player_guid: ObjectGuid,
    petition: u32,
    target: ObjectGuid,
) {
    // The target must be online; resolve their team / guild / invite status from the registry.
    // upstream: `ObjectAccessor::FindPlayer(playerGuid)` then the three pre-checks.
    let Some(target_info) = world
        .sim
        .script_services
        .world
        .petition_player_info(target)
        .await
    else {
        return;
    };
    let (offerer_name, offerer_alliance) = match world.sim.map.get(player_guid) {
        Some(Entity::Player(p)) => (p.name.clone(), is_alliance_race(p.race)),
        _ => return,
    };
    // Reject opposite-faction (unless `AllowTwoSide.Interaction.Guild` is set), already-guilded,
    // and already-invited targets. The result string is the offerer's own name (as in C++).
    // upstream: `HandleOfferPetitionOpcode` lines 468-484.
    if !world.sim.config.allow_two_side.interaction_guild
        && target_info.alliance != offerer_alliance
    {
        return {
            let (opcode, body) = wire::server::guild::command_result(
                u32::from(GuildCommand::CREATE_S.get()),
                "",
                u32::from(GuildCommandResult::GUILD_NOT_ALLIED.get()),
            );
            world.send_raw(player_guid, opcode, body);
        };
    }
    if target_info.in_guild {
        return {
            let (opcode, body) = wire::server::guild::command_result(
                u32::from(GuildCommand::INVITE_S.get()),
                &offerer_name,
                u32::from(GuildCommandResult::ALREADY_IN_GUILD_S.get()),
            );
            world.send_raw(player_guid, opcode, body);
        };
    }
    if target_info.invited {
        return {
            let (opcode, body) = wire::server::guild::command_result(
                u32::from(GuildCommand::INVITE_S.get()),
                &offerer_name,
                u32::from(GuildCommandResult::ALREADY_INVITED_TO_GUILD_S.get()),
            );
            world.send_raw(player_guid, opcode, body);
        };
    }
    let Some((opcode, body)) = petition_signatures_packet(world, petition).await else {
        return;
    };
    // Same-map target: deliver directly; otherwise route through the world registry.
    if matches!(world.sim.map.get(target), Some(Entity::Player(_))) {
        world.send_raw(target, opcode, body);
    } else {
        world
            .sim
            .script_services
            .world
            .route_to_player_raw(target, opcode, body);
    }
}

/// Whether the charter owner's team blocks this signature. `owner_team` is `None` for upstream's
/// `TEAM_NONE` (no character row for the owner), which equals neither `ALLIANCE` nor `HORDE` and so
/// refuses.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionSignOpcode`
fn cross_faction_sign_refused(
    two_side_interaction_guild: bool,
    signer_alliance: bool,
    owner_team: Option<bool>,
) -> bool {
    !two_side_interaction_guild && owner_team != Some(signer_alliance)
}

/// The team (`true` = Alliance) of a charter's owner: from the world registry when they are online
/// (upstream's "prevent DB access for online player" fast path), else from their stored race, else
/// `None` for `TEAM_NONE`.
///
/// Takes `&mut MapState`, not `&MapState`: the map state is deliberately `Send + !Sync` (it owns
/// a `RefCell` sight cache and the nav tile receiver on its one map thread), so only a *unique*
/// borrow of it may be held across an `.await` in the spawned map task — see ADR 0001. The pool
/// read itself follows the shape already used above by `petition::load`.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GetPlayerTeamByGUID`
async fn petition_owner_team(world: &mut MapState, owner_guid: ObjectGuid) -> Option<bool> {
    match world
        .sim
        .script_services
        .world
        .petition_player_info(owner_guid)
        .await
    {
        Some(owner_info) => Some(owner_info.alliance),
        None => super::guild_state::stored_race(&world.sim.pool, owner_guid)
            .await
            .map(is_alliance_race),
    }
}

/// `CMSG_PETITION_SIGN`: records a signature and notifies the owner. upstream:
/// `HandlePetitionSignOpcode`.
pub(crate) async fn petition_sign(world: &mut MapState, player_guid: ObjectGuid, petition: u32) {
    let Some((owner, _name)) = petition::load(&world.sim.pool, petition)
        .await
        .ok()
        .flatten()
    else {
        return;
    };
    let owner_guid = ObjectGuid::from_high_counter(HighGuid::Player, owner);
    // Signing your own charter is a bare return — no packet. upstream: `if (ownerGuid ==
    // _player->GetObjectGuid()) return;`.
    if owner_guid == player_guid {
        return;
    }
    let (account, name, alliance) = match world.sim.map.get(player_guid) {
        Some(Entity::Player(p)) => (p.account_id, p.name.clone(), is_alliance_race(p.race)),
        _ => return,
    };
    // Enemies cannot sign a guild charter unless `AllowTwoSide.Interaction.Guild` is set. The gate
    // holds for an offline / cross-map owner too, because the owner's team falls back to their
    // stored race. upstream: `!ALLOW_TWO_SIDE_INTERACTION_GUILD && GetPlayer()->GetTeam() !=
    // sObjectMgr.GetPlayerTeamByGUID(ownerGuid)`.
    let owner_team = petition_owner_team(world, owner_guid).await;
    if cross_faction_sign_refused(
        world.sim.config.allow_two_side.interaction_guild,
        alliance,
        owner_team,
    ) {
        return {
            let (opcode, body) = wire::server::guild::command_result(
                u32::from(GuildCommand::CREATE_S.get()),
                "",
                u32::from(GuildCommandResult::GUILD_NOT_ALLIED.get()),
            );
            world.send_raw(player_guid, opcode, body);
        };
    }
    // The signer's own guild / pending-invite status: an already-guilded or already-invited
    // signer is refused through the guild-command-result lane (NOT the sign-results packet).
    // upstream: the `GetGuildId` / `GetGuildIdInvited` branches of `HandlePetitionSignOpcode`.
    let (in_guild, invited) = match world
        .sim
        .script_services
        .world
        .petition_player_info(player_guid)
        .await
    {
        Some(info) => (info.in_guild, info.invited),
        // The acting player is always online, but if the registry has shut down fall back to
        // the locally-known guild membership.
        None => (
            matches!(world.sim.map.get(player_guid), Some(Entity::Player(p)) if p.guild_id != 0),
            false,
        ),
    };
    if in_guild {
        return {
            let (opcode, body) = wire::server::guild::command_result(
                u32::from(GuildCommand::INVITE_S.get()),
                &name,
                u32::from(GuildCommandResult::ALREADY_IN_GUILD_S.get()),
            );
            world.send_raw(player_guid, opcode, body);
        };
    }
    if invited {
        return {
            let (opcode, body) = wire::server::guild::command_result(
                u32::from(GuildCommand::INVITE_S.get()),
                &name,
                u32::from(GuildCommandResult::ALREADY_INVITED_TO_GUILD_S.get()),
            );
            world.send_raw(player_guid, opcode, body);
        };
    }
    let signs = petition::signatures(&world.sim.pool, petition)
        .await
        .unwrap_or_default();
    if signs.len() >= petition::min_signatures(&world.sim.config) {
        return;
    }
    match petition::account_has_signed(&world.sim.pool, petition, account).await {
        Ok(true) => {
            return petition_sign_result(
                world,
                player_guid,
                petition,
                owner,
                PetitionResult::AlreadySigned,
            );
        }
        Ok(false) => {}
        Err(err) => return tracing::error!(?err, "could not check petition signature"),
    }
    if let Err(err) =
        petition::add_signature(&world.sim.pool, petition, player_guid.counter(), account).await
    {
        return tracing::error!(?err, "could not sign petition");
    }
    petition_sign_result(world, player_guid, petition, owner, PetitionResult::Ok);
}

/// Sends an `SMSG_PETITION_SIGN_RESULTS` to the signer and (if online elsewhere) the owner.
pub(crate) fn petition_sign_result(
    world: &MapState,
    signer: ObjectGuid,
    petition: u32,
    owner: u32,
    result: PetitionResult,
) {
    let petition_guid = ObjectGuid::from_high_counter(HighGuid::Item, petition).raw();
    let (opcode, body) =
        wire::server::petition::sign_results(petition_guid, signer.raw(), result.as_u32());
    world.send_raw(signer, opcode, body.clone());
    let owner_guid = ObjectGuid::from_high_counter(HighGuid::Player, owner);
    if owner_guid != signer {
        if matches!(world.sim.map.get(owner_guid), Some(Entity::Player(_))) {
            world.send_raw(owner_guid, opcode, body);
        } else {
            world
                .sim
                .script_services
                .world
                .route_to_player_raw(owner_guid, opcode, body);
        }
    }
}

/// `MSG_PETITION_DECLINE`: tells the charter owner someone declined to sign. upstream:
/// `HandlePetitionDeclineOpcode`.
pub(crate) async fn petition_decline(world: &mut MapState, player_guid: ObjectGuid, petition: u32) {
    // Record the refusal FIRST. The memory needs only the decliner and the charter, and doing it
    // ahead of the load means a charter row that has since been deleted still silences the offer —
    // so a bot cannot re-open the signature window on the next 10s tick. upstream: no counterpart
    // (`HandlePetitionDeclineOpcode` only notifies the owner); see docs/porting/UPSTREAM_BUGS.md (U42).
    let now = world.sim.now_ms();
    let config = Arc::clone(&world.sim.config);
    world.sim.bot_mirror.solicits.note_declined(
        player_guid,
        SolicitSource::Petition(petition),
        now,
        &config.bot_social,
    );
    let Some((owner, _name)) = petition::load(&world.sim.pool, petition)
        .await
        .ok()
        .flatten()
    else {
        return;
    };
    let owner_guid = ObjectGuid::from_high_counter(HighGuid::Player, owner);
    // The decline packet carries the decliner's guid, not the petition's — see the module doc on
    // `wire::server::petition`.
    let (opcode, body) = wire::server::petition::petition_decline(player_guid.raw());
    if matches!(world.sim.map.get(owner_guid), Some(Entity::Player(_))) {
        world.send_raw(owner_guid, opcode, body);
    } else {
        world
            .sim
            .script_services
            .world
            .route_to_player_raw(owner_guid, opcode, body);
    }
}

/// The last two turn-in refusals once the signatures are counted, in upstream's order: a name a
/// guild already carries answers `ERR_GUILD_NAME_EXISTS_S` (charter in the bags or not), then a
/// charter no longer in the owner's bags is dropped silently. Returns whether the turn-in stops.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp
/// `WorldSession::HandleTurnInPetitionOpcode` (:567-578)
pub(crate) fn petition_turn_in_refused(
    world: &MapState,
    player_guid: ObjectGuid,
    petition: u32,
    name: &str,
    name_taken: bool,
) -> bool {
    // upstream: `if (sGuildMgr.GetGuildByName(name)) SendGuildCommandResult(GUILD_CREATE_S, name,
    // ERR_GUILD_NAME_EXISTS_S)`.
    if name_taken {
        let (opcode, body) = wire::server::guild::command_result(
            u32::from(GuildCommand::CREATE_S.get()),
            name,
            u32::from(GuildCommandResult::GUILD_NAME_EXISTS_S.get()),
        );
        world.send_raw(player_guid, opcode, body);
        return true;
    }
    // upstream: "and at last charter item check" — `if (!item) return;`.
    let charter = matches!(world.sim.map.get(player_guid), Some(Entity::Player(p))
            if p.items.iter().any(|item| item.guid.counter() == petition));
    !charter
}

/// `CMSG_TURN_IN_PETITION`: founds the guild from a charter with enough signatures. Returns
/// whether the guild was created (the bot guild-creation seam reads it, since the founder's in-map
/// `guild_id` isn't updated until the queued `SetGuild` drains). upstream:
/// `HandleTurnInPetitionOpcode`.
pub(crate) async fn petition_turn_in(
    world: &mut MapState,
    player_guid: ObjectGuid,
    petition: u32,
) -> bool {
    // SMSG_TURN_IN_PETITION_RESULTS carries the `PetitionTurns` enum (Guild.h), whose wire values
    // are NOT contiguous: OK = 0, ALREADY_IN_GUILD = 2, NEED_MORE_SIGNATURES = 4. The shared
    // `PetitionResult` enum happens to spell those values as `Ok`/`AlreadyInGuild`/`NeedMore`
    // (it is the union of the sign and turn-in code spaces); pick by numeric value, not name.
    let Some((owner, name)) = petition::load(&world.sim.pool, petition)
        .await
        .ok()
        .flatten()
    else {
        return false;
    };
    // C++ tests guild membership before ownership: a guilded player (even a non-owner) gets the
    // ALREADY_IN_GUILD toast, a non-guilded non-owner is dropped silently.
    if matches!(world.sim.map.get(player_guid), Some(Entity::Player(p)) if p.guild_id != 0) {
        // PETITION_TURN_ALREADY_IN_GUILD = 2.
        let (opcode, body) =
            wire::server::petition::turn_in_results(PetitionResult::AlreadyInGuild.as_u32());
        world.send_raw(player_guid, opcode, body);
        return false;
    }
    if ObjectGuid::from_high_counter(HighGuid::Player, owner) != player_guid {
        return false;
    }
    let signers = petition::signatures(&world.sim.pool, petition)
        .await
        .unwrap_or_default();
    if signers.len() < petition::min_signatures(&world.sim.config) {
        // PETITION_TURN_NEED_MORE_SIGNATURES = 4.
        let (opcode, body) =
            wire::server::petition::turn_in_results(PetitionResult::NeedMore.as_u32());
        world.send_raw(player_guid, opcode, body);
        return false;
    }
    let name_taken = world
        .sim
        .script_services
        .world
        .guild_name_taken(name.clone())
        .await;
    if petition_turn_in_refused(world, player_guid, petition, &name, name_taken) {
        return false;
    }
    let signer_guids: Vec<ObjectGuid> = signers
        .iter()
        .map(|&guid| ObjectGuid::from_high_counter(HighGuid::Player, guid))
        .collect();
    // Hand off to the guild registry (it owns name validation + cross-map member updates). The
    // guild is founded BEFORE the charter is destroyed, and a refused founding keeps the charter
    // and tells the player why — upstream destroys the charter first and returns in silence when
    // `Guild::Create` refuses a spam name: UPSTREAM_BUGS.md (A guild charter is destroyed when its
    // guild cannot be founded).
    if !world
        .sim
        .script_services
        .world
        .turn_in_petition(player_guid, name, signer_guids)
        .await
    {
        // The registry already told the player why (e.g. the name is taken).
        return false;
    }
    // Guild created: destroy the charter and drop the petition rows.
    if let Some(Entity::Player(p)) = world.sim.map.get(player_guid)
        && let Some(item) = p.items.iter().find(|item| item.guid.counter() == petition)
    {
        let (bag, slot) = (item.bag, item.slot);
        world.destroy_item(player_guid, bag, slot, 1);
    }
    if let Err(err) = petition::delete(&world.sim.pool, petition).await {
        tracing::error!(?err, "could not delete turned-in petition");
    }
    let (opcode, body) = wire::server::petition::turn_in_results(PetitionResult::Ok.as_u32());
    world.send_raw(player_guid, opcode, body);
    true
}

#[cfg(test)]
mod tests {
    use super::cross_faction_sign_refused;

    #[test]
    fn a_same_team_signer_is_admitted() {
        assert!(!cross_faction_sign_refused(false, true, Some(true)));
        assert!(!cross_faction_sign_refused(false, false, Some(false)));
    }

    #[test]
    fn an_enemy_signer_is_refused() {
        assert!(cross_faction_sign_refused(false, true, Some(false)));
        assert!(cross_faction_sign_refused(false, false, Some(true)));
    }

    #[test]
    fn an_unresolvable_owner_team_is_refused() {
        // `GetPlayerTeamByGUID` answers `TEAM_NONE` when the owner has no character row, and
        // `TEAM_NONE` equals neither team — so the `!=` gate refuses rather than falling open.
        assert!(
            cross_faction_sign_refused(false, true, None),
            "an owner whose team cannot be resolved must not fall through the gate"
        );
        assert!(cross_faction_sign_refused(false, false, None));
    }

    #[test]
    fn two_side_interaction_admits_everyone() {
        assert!(!cross_faction_sign_refused(true, true, Some(false)));
        assert!(!cross_faction_sign_refused(true, true, None));
    }

    /// The charter under test.
    const PETITION: u32 = 4242;

    #[tokio::test]
    async fn declining_a_charter_records_the_refusal_before_the_database_read() {
        use crate::world::bot_solicit::SolicitSource;
        use crate::world::harness::TestMap;

        let mut fixture = TestMap::new();
        let player = fixture.spawn_player(|player| {
            player.name = "Recruit".to_owned();
        });
        // `TestMap`'s pool never connects, so `petition::load` below cannot succeed — which is
        // exactly the case that matters: a charter row that has since been deleted (or a database
        // that is momentarily unreachable) must still silence the offer, or the next 10s
        // `PetitionOfferNearby` tick re-opens the signature window.
        super::petition_decline(fixture.map(), player, PETITION).await;
        let now = fixture.map().sim.now_ms();
        assert!(
            !fixture.map().sim.bot_mirror.solicits.may_solicit(
                player,
                SolicitSource::Petition(PETITION),
                now
            ),
            "the refusal must be recorded ahead of the load, not after it"
        );
    }
}

/// Buying a guild charter is a `CanStoreNewItem` grant like any other, and the Guild Charter is a
/// `MaxCount` 1 item.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionBuyOpcode`
#[cfg(test)]
mod charter_purchase_tests {
    use std::sync::Arc;

    use super::petition_buy_checked;
    use crate::entities::{Entity, ItemTemplate, Player};
    use crate::loot::{ItemInfo, LootStore};
    use crate::petition;
    use crate::world::harness::TestMap;
    use crate::world::loot_state::LootState;
    use crate::world::npcflag;

    /// The player's own faction template id in the test dbc.
    const PLAYER_FACTION: u32 = 1;

    /// How many Guild Charters `who` is carrying on `map`.
    fn charters_held(map: &mut TestMap, who: shared::ObjectGuid) -> usize {
        match map.map().sim.map.get(who) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .filter(|item| item.entry == petition::GUILD_CHARTER)
                .count(),
            _ => 0,
        }
    }

    /// `who`'s purse on `map`.
    fn money(map: &mut TestMap, who: shared::ObjectGuid) -> u32 {
        match map.map().sim.map.get(who) {
            Some(Entity::Player(player)) => player.money,
            _ => 0,
        }
    }

    /// A map whose loot store knows the Guild Charter template, with its real `MaxCount` of 1.
    fn map_with_charter_template() -> TestMap {
        let mut store = LootStore::default();
        store.push_item(
            petition::GUILD_CHARTER,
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
            },
            ItemTemplate {
                max_count: 1,
                max_stack: 1,
                ..ItemTemplate::test_zeroed()
            },
        );
        let mut map = TestMap::new().with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, PLAYER_FACTION);
            dbc.push_faction_template(PLAYER_FACTION, 10, 0b01, 0b01, 0);
        });
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        map
    }

    /// A player may hold exactly one Guild Charter: the second purchase is refused, and refused
    /// before the gold leaves the purse. The port charged and stored unconditionally once a bag
    /// slot was free, so a `MaxCount` 1 item could be bought twice — and the petition registry then
    /// keys two charters to one buyer.
    ///
    /// The first purchase is asserted too, so a fixture that silently fails `valid_petitioner`
    /// cannot make this pass vacuously.
    ///
    /// Mutation-checked: removing the `carry_limits` gate from `petition_buy` fails this test
    /// alone.
    ///
    /// upstream: classic/src/game/Entities/PetitionsHandler.cpp
    /// `WorldSession::HandlePetitionBuyOpcode` (:129) — `CanStoreNewItem` above `ModifyMoney`
    #[tokio::test]
    async fn a_second_guild_charter_cannot_be_bought_while_the_first_is_carried() {
        // Arrange: a solvent, guildless player standing at a petitioner.
        let mut map = map_with_charter_template();
        let purse = petition::CHARTER_COST * 4;
        let who = map.spawn_player(|player: &mut Player| {
            player.race = 1;
            player.money = purse;
            player.guild_id = 0;
        });
        let vendor = map.spawn_creature(|creature| {
            creature.faction = PLAYER_FACTION;
            creature.npc_flags = npcflag::PETITIONER;
        });

        // Act: buy one, then try to buy another (neither name is a guild's).
        petition_buy_checked(map.map(), who, vendor, "First Guild", false);
        let after_first = (charters_held(&mut map, who), money(&mut map, who));
        petition_buy_checked(map.map(), who, vendor, "Second Guild", false);

        // Assert
        assert_eq!(
            after_first,
            (1, purse - petition::CHARTER_COST),
            "the first charter is sold normally (the fixture reaches the handler)"
        );
        assert_eq!(
            charters_held(&mut map, who),
            1,
            "a second charter must not be stored"
        );
        assert_eq!(
            money(&mut map, who),
            purse - petition::CHARTER_COST,
            "and the refused purchase must not charge for it"
        );
    }

    /// Every refusal past the petitioner gate is answered: a taken name with
    /// `ERR_GUILD_NAME_EXISTS_S` (at buy time, not at turn-in), a mixed-script name with
    /// `ERR_GUILD_NAME_INVALID`, a short purse with `BUY_ERR_NOT_ENOUGHT_MONEY`, and full bags with
    /// `EQUIP_ERR_INVENTORY_FULL` — none of them charging or storing anything.
    ///
    /// upstream: classic/src/game/Entities/PetitionsHandler.cpp
    /// `WorldSession::HandlePetitionBuyOpcode` (:94-137)
    #[tokio::test]
    async fn a_refused_charter_sale_says_why() {
        use crate::world::{GuildCommand, GuildCommandResult, Outgoing};
        let mut map = map_with_charter_template();
        let buyer = |map: &mut TestMap, money: u32| {
            map.spawn_player(|player: &mut Player| {
                player.race = 1;
                player.money = money;
                player.guild_id = 0;
            })
        };
        let rich = petition::CHARTER_COST * 4;
        let vendor = map.spawn_creature(|creature| {
            creature.faction = PLAYER_FACTION;
            creature.npc_flags = npcflag::PETITIONER;
        });
        let replies = |map: &mut TestMap, who| -> Vec<(wire::ServerOpcode, Vec<u8>)> {
            map.drain_packets(who)
                .into_iter()
                .filter_map(|packet| match packet {
                    Outgoing::Packet { opcode, body } => Some((opcode, body)),
                    _ => None,
                })
                .collect()
        };
        let name_result = |name: &str, result: GuildCommandResult| {
            wire::server::guild::command_result(
                u32::from(GuildCommand::CREATE_S.get()),
                name,
                u32::from(result.get()),
            )
        };

        let taken = buyer(&mut map, rich);
        let _ = map.drain_packets(taken);
        petition_buy_checked(map.map(), taken, vendor, "Knights", true);
        assert_eq!(
            replies(&mut map, taken),
            vec![name_result(
                "Knights",
                GuildCommandResult::GUILD_NAME_EXISTS_S
            )]
        );

        let mixed = buyer(&mut map, rich);
        let _ = map.drain_packets(mixed);
        petition_buy_checked(map.map(), mixed, vendor, "Knights Мишка", false);
        assert_eq!(
            replies(&mut map, mixed),
            vec![name_result(
                "Knights Мишка",
                GuildCommandResult::GUILD_NAME_INVALID
            )]
        );

        let poor = buyer(&mut map, petition::CHARTER_COST - 1);
        let _ = map.drain_packets(poor);
        petition_buy_checked(map.map(), poor, vendor, "Knights", false);
        assert_eq!(
            replies(&mut map, poor),
            vec![wire::server::vendor::buy_failed(
                vendor.raw(),
                petition::GUILD_CHARTER,
                wire::server::vendor::buy_result::NOT_ENOUGH_MONEY,
                0,
            )]
        );

        // Sixteen backpack slots of something that is not a charter.
        let packed = buyer(&mut map, rich);
        let filler: Vec<_> = (crate::inventory::BACKPACK_START..crate::inventory::BACKPACK_END)
            .filter_map(|slot| {
                crate::entities::make_new_item(
                    db::item_ids::allocate(),
                    petition::GUILD_CHARTER,
                    1,
                    crate::inventory::BUILTIN_BAG,
                    slot,
                    &map.map().sim.loot_state.store,
                )
            })
            .map(|mut item| {
                item.entry = petition::GUILD_CHARTER + 1;
                item
            })
            .collect();
        if let Some(Entity::Player(player)) = map.map().sim.map.get_mut(packed) {
            player.items.extend(filler);
        }
        let _ = map.drain_packets(packed);
        petition_buy_checked(map.map(), packed, vendor, "Knights", false);
        let sent = replies(&mut map, packed);
        assert!(
            sent.iter().any(|(opcode, body)| *opcode
                == wire::opcodes::SMSG_INVENTORY_CHANGE_FAILURE
                && body.first() == Some(&crate::inventory::fail::INVENTORY_FULL)),
            "full bags: {sent:?}"
        );
        assert_eq!(
            (charters_held(&mut map, packed), money(&mut map, packed)),
            (0, rich)
        );
    }

    /// A charter name that contains a seeded antispam string, or that is a reserved name, is
    /// refused with `ERR_GUILD_NAME_INVALID` and sells nothing.
    ///
    /// upstream: classic/src/game/Entities/PetitionsHandler.cpp
    /// `WorldSession::HandlePetitionBuyOpcode` (:100-111) — `ValidateGuildName`, then
    /// `IsReservedName || !IsValidCharterName`
    #[tokio::test]
    async fn a_spam_or_reserved_charter_name_is_refused() {
        use crate::world::{GuildCommand, GuildCommandResult, Outgoing};
        crate::names::install(crate::names::NameBlocklists::new(
            ["Royal Guard".to_owned()],
            ["GOLDPOWER".to_owned()],
        ));
        let mut map = map_with_charter_template();
        let rich = petition::CHARTER_COST * 4;
        let vendor = map.spawn_creature(|creature| {
            creature.faction = PLAYER_FACTION;
            creature.npc_flags = npcflag::PETITIONER;
        });
        for name in ["GOLDPOWER", "BUYGOLDPOWERNOW", "royal guard"] {
            let who = map.spawn_player(|player: &mut Player| {
                player.race = 1;
                player.money = rich;
                player.guild_id = 0;
            });
            let _ = map.drain_packets(who);
            petition_buy_checked(map.map(), who, vendor, name, false);
            let sent: Vec<_> = map
                .drain_packets(who)
                .into_iter()
                .filter_map(|packet| match packet {
                    Outgoing::Packet { opcode, body } => Some((opcode, body)),
                    _ => None,
                })
                .collect();
            assert_eq!(
                sent,
                vec![wire::server::guild::command_result(
                    u32::from(GuildCommand::CREATE_S.get()),
                    name,
                    u32::from(GuildCommandResult::GUILD_NAME_INVALID.get()),
                )],
                "{name}"
            );
            assert_eq!(
                (charters_held(&mut map, who), money(&mut map, who)),
                (0, rich),
                "{name}"
            );
        }
    }

    /// A turn-in for a name a guild already carries answers `ERR_GUILD_NAME_EXISTS_S` before the
    /// charter is looked for: the owner hears it even with no charter left in the bags, and a
    /// free name with no charter is dropped in silence.
    ///
    /// upstream: classic/src/game/Entities/PetitionsHandler.cpp
    /// `WorldSession::HandleTurnInPetitionOpcode` (:567-578)
    #[tokio::test]
    async fn a_taken_guild_name_is_refused_before_the_charter_check() {
        use super::petition_turn_in_refused;
        use crate::world::{GuildCommand, GuildCommandResult, Outgoing};
        /// A charter the player no longer holds.
        const PETITION: u32 = 4242;
        let mut map = map_with_charter_template();
        let who = map.spawn_player(|player: &mut Player| player.race = 1);
        let sent = |map: &mut TestMap| -> Vec<(wire::ServerOpcode, Vec<u8>)> {
            map.drain_packets(who)
                .into_iter()
                .filter_map(|packet| match packet {
                    Outgoing::Packet { opcode, body } => Some((opcode, body)),
                    _ => None,
                })
                .collect()
        };
        let _ = sent(&mut map);

        assert!(petition_turn_in_refused(
            map.map(),
            who,
            PETITION,
            "Knights",
            true
        ));
        assert_eq!(
            sent(&mut map),
            vec![wire::server::guild::command_result(
                u32::from(GuildCommand::CREATE_S.get()),
                "Knights",
                u32::from(GuildCommandResult::GUILD_NAME_EXISTS_S.get()),
            )]
        );
        assert!(petition_turn_in_refused(
            map.map(),
            who,
            PETITION,
            "Knights",
            false
        ));
        assert_eq!(sent(&mut map), vec![], "no charter, free name: silent");
    }

    /// A charter rename to a guild's name answers `ERR_GUILD_NAME_EXISTS_S`, and to a reserved or
    /// invalid name `ERR_GUILD_NAME_INVALID`; a good name is not refused.
    ///
    /// upstream: classic/src/game/Entities/PetitionsHandler.cpp
    /// `WorldSession::HandlePetitionRenameOpcode` (:296-306)
    #[tokio::test]
    async fn a_refused_charter_rename_says_why() {
        use super::petition_rename_refused;
        use crate::world::{GuildCommand, GuildCommandResult, Outgoing};
        crate::names::install(crate::names::NameBlocklists::new(
            ["Royal Guard".to_owned()],
            [],
        ));
        let mut map = map_with_charter_template();
        let who = map.spawn_player(|player: &mut Player| player.race = 1);
        let result = |name: &str, result: GuildCommandResult| {
            wire::server::guild::command_result(
                u32::from(GuildCommand::CREATE_S.get()),
                name,
                u32::from(result.get()),
            )
        };
        let sent = |map: &mut TestMap| -> Vec<(wire::ServerOpcode, Vec<u8>)> {
            map.drain_packets(who)
                .into_iter()
                .filter_map(|packet| match packet {
                    Outgoing::Packet { opcode, body } => Some((opcode, body)),
                    _ => None,
                })
                .collect()
        };
        let _ = sent(&mut map);

        assert!(petition_rename_refused(map.map(), who, "Knights", true));
        assert_eq!(
            sent(&mut map),
            vec![result("Knights", GuildCommandResult::GUILD_NAME_EXISTS_S)]
        );
        assert!(petition_rename_refused(
            map.map(),
            who,
            "Royal Guard",
            false
        ));
        assert_eq!(
            sent(&mut map),
            vec![result(
                "Royal Guard",
                GuildCommandResult::GUILD_NAME_INVALID
            )]
        );
        assert!(petition_rename_refused(
            map.map(),
            who,
            "Knights Мишка",
            false
        ));
        assert_eq!(
            sent(&mut map),
            vec![result(
                "Knights Мишка",
                GuildCommandResult::GUILD_NAME_INVALID
            )]
        );
        assert!(!petition_rename_refused(map.map(), who, "Knights", false));
        assert_eq!(sent(&mut map), vec![]);
    }
}
