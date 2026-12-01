//! Pet-stable opcode handlers, relocated verbatim from [`MapState`](super::MapState).
//!
//! The `CMSG_*_STABLE_*` / `MSG_LIST_STABLED_PETS` handlers a hunter runs at a stable master —
//! listing, stabling and unstabling pets, buying a stable slot, and the DB slot-shuffle helpers they
//! share. All fire on the opcode path (DB-backed `async`), never on the 20 Hz tick. Grouped here as
//! module free functions over `&mut MapState` (the proven free-fn relocation pattern); the shared pet
//! helpers they call (`has_live_hunter_pet`, `snapshot_pet`, `dismiss_pet`, `restore_saved_pet`, …)
//! stay on `MapState`.
//!
//! Each handler splits the way upstream's does on `Player::GetPet()`: a summoned pet is checked
//! (dead → `PETTAME_DEAD`, not a beast → a tame-failure reason) and moved with `Pet::Unsummon`;
//! with none summoned, the stored pet `Pet::TryLoadFromDB` finds — dismissed at
//! `PET_SAVE_NOT_IN_SLOT`, or put away for the mount at `PET_SAVE_AS_CURRENT` — is moved by a
//! direct slot `UPDATE`.

use shared::ObjectGuid;

use super::{MapState, npcflag};
use crate::entities::Entity;
use crate::pets;

/// Whether `player` may transact with stable master `npc`.
///
/// Two cases, as upstream splits them. The GM `.stable` window names the player's own guid, and is
/// admitted only for a caller who holds the `.stable` command. Anything else must be a stable master
/// that passes the full interaction gate with the `UNIT_NPC_FLAG_STABLEMASTER` mask — reach, both
/// sides alive and uncharmed, the NPC not fighting, the reaction — and the caller must be a hunter.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::CheckStableMaster` (:594-617)
/// → classic/src/game/Entities/Player.cpp `Player::GetNPCIfCanInteractWith`
pub(crate) fn is_stable_master(world: &MapState, player: ObjectGuid, npc: ObjectGuid) -> bool {
    if npc == player {
        return matches!(world.sim.map.get(player), Some(Entity::Player(p))
            if p.gm_level >= crate::commands::GmCommand::Stable.required_level());
    }
    world.npc_if_can_interact(player, npc, npcflag::STABLEMASTER)
}

/// Sends an `SMSG_STABLE_RESULT`. `result` is one of [`wire::server::pet_stable::stable_result`]'s
/// raw codes.
pub(crate) fn send_stable_result(world: &MapState, player: ObjectGuid, result: u8) {
    let (opcode, body) = wire::server::pet_stable::stable_result(result);
    world.send_raw(player, opcode, body);
}

/// `PETTAME_INVALIDCREATURE`. upstream: classic/src/game/Globals/SharedDefines.h:1892.
const PETTAME_INVALIDCREATURE: u8 = 1;
/// `PETTAME_ANOTHERSUMMONACTIVE`. upstream: classic/src/game/Globals/SharedDefines.h:1896.
const PETTAME_ANOTHERSUMMONACTIVE: u8 = 5;
/// `PETTAME_DEAD`. upstream: classic/src/game/Globals/SharedDefines.h:1901.
const PETTAME_DEAD: u8 = 10;

/// What `Player::GetPet()` answers, as the stable handlers split on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SummonedPet {
    /// No pet is summoned (a charm is not a pet: `GetPet()` never answers one).
    None,
    /// A summoned pet that is dead (`!pet->IsAlive()`).
    Dead,
    /// A summoned pet that is not a tamed beast (`getPetType() != HUNTER_PET`).
    NotHunter,
    /// A living hunter beast.
    LiveHunter,
}

/// `Player::GetPet()` for the stable handlers.
fn summoned_pet(world: &MapState, player: ObjectGuid) -> SummonedPet {
    let Some(record) = world.sim.controlled.pet_of(player) else {
        return SummonedPet::None;
    };
    if !record.aspect.is_pet() {
        return SummonedPet::None;
    }
    let Some(pet) = world.sim.controlled.active_pet_of(player) else {
        return SummonedPet::None;
    };
    if world.sim.map.get(pet).is_none_or(|unit| unit.health() == 0) {
        return SummonedPet::Dead;
    }
    if matches!(record.aspect, pets::Aspect::HunterPet(_)) {
        SummonedPet::LiveHunter
    } else {
        SummonedPet::NotHunter
    }
}

/// Sends `SMSG_PET_TAME_FAILURE` with `reason`. upstream: `Player::SendPetTameFailure`.
fn send_tame_failure(world: &MapState, player: ObjectGuid, reason: u8) {
    let (opcode, body) = wire::server::pet::pet_tame_failure(reason);
    world.send_raw(player, opcode, body);
}

/// Whether `player`'s pet is put away for the mount (`GetTemporaryUnsummonedPetNumber() != 0`); its
/// row then still sits at `PET_SAVE_AS_CURRENT`.
fn temporarily_unsummoned(world: &MapState, player: ObjectGuid) -> bool {
    world.sim.temporary_unsummoned_pet.contains_key(&player)
}

/// `Pet::TryLoadFromDB(_player, 0, 0, GetTemporaryUnsummonedPetNumber() != 0, HUNTER_PET)` — the
/// stored pet the handlers fall back on when none is summoned.
fn stored_hunter_pet(world: &MapState, player: ObjectGuid) -> pets::SavedPetLookup {
    world.try_load_pet_from_db(
        player,
        0,
        0,
        temporarily_unsummoned(world, player),
        Some(pets::PetType::Hunter),
    )
}

/// The "change pet slot directly in database" step for a pet that is not summoned: every row in the
/// slot that pet occupies — `PET_SAVE_AS_CURRENT` while it is temporarily unsummoned, else
/// `PET_SAVE_NOT_IN_SLOT` — moves to `to_slot`. Returns whether the write landed.
async fn move_unsummoned_pet(world: &mut MapState, player: ObjectGuid, to_slot: i16) -> bool {
    let from_slot = if temporarily_unsummoned(world, player) {
        pets::slot::CURRENT
    } else {
        pets::slot::NOT_IN_SLOT
    };
    let owner_low = player.counter();
    if let Err(err) = pets::move_slot_rows(&world.sim.pool, owner_low, from_slot, to_slot).await {
        tracing::error!(?err, "could not move the unsummoned pet");
        return false;
    }
    world
        .sim
        .saved_pets
        .apply_move_slot_rows(owner_low, from_slot, to_slot);
    true
}

/// Whether `pet_number`'s `creature_template` exists and is tameable
/// (`creatureInfo && creatureInfo->isTameable()`), read off the [`pets::SavedPets`] mirror. A row
/// the mirror does not hold refuses nothing — the database would have to be consulted to refuse.
fn stored_pet_tameable(world: &MapState, player: ObjectGuid, pet_number: u32) -> bool {
    world
        .sim
        .saved_pets
        .find(player.counter(), 0, pet_number, false)
        .is_none_or(|row| row.template_exists && row.tameable)
}

/// `MSG_LIST_STABLED_PETS`: the hunter's current pet and stabled pets.
///
/// A living summoned hunter beast shows at client slot 1. Without one, a pet put away for the mount
/// shows from its `PET_SAVE_AS_CURRENT` row (also client slot 1); otherwise every dismissed pet
/// (`PET_SAVE_NOT_IN_SLOT`) shows at client slot 3. Then the stable slots, at `slot + 1`.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::SendStablePet` (:505-585)
pub(crate) async fn list_stabled_pets(world: &mut MapState, player: ObjectGuid, npc: ObjectGuid) {
    use wire::server::pet_stable::StabledPetEntry;
    // A GM `.stable` opens the caller's own stable (npc == player), which `is_stable_master`
    // admits only for a holder of the command. upstream: HandleStableCommand → SendStablePet, and
    // HandleListStabledPetsOpcode's `GetNPCIfCanInteractWith(npcGUID, UNIT_NPC_FLAG_STABLEMASTER)`.
    if !is_stable_master(world, player, npc) {
        return;
    }
    let owner_low = player.counter();
    let slots = pets::stable_slot_count(&world.sim.pool, owner_low)
        .await
        .unwrap_or(0);
    let stored = pets::load_stabled(&world.sim.pool, owner_low)
        .await
        .unwrap_or_default();
    let mut listing = Vec::new();
    if world.has_live_hunter_pet(player)
        && let Some(row) = world.snapshot_pet(player)
    {
        // "not let move dead pet in slot": a living hunter beast is client slot 1.
        listing.push(StabledPetEntry {
            pet_number: row.pet_number,
            entry: row.entry,
            level: row.level,
            name: row.name,
            loyalty: u32::from(row.loyalty_level),
            slot: 1,
        });
    } else if temporarily_unsummoned(world, player) {
        // `firstSlot = PET_SAVE_AS_CURRENT`: the mounted hunter's pet row, at `slot + 1` = 1.
        if let Ok(Some(row)) = pets::load_current_pet(&world.sim.pool, owner_low).await {
            listing.push(StabledPetEntry {
                pet_number: row.pet_number,
                entry: row.entry,
                level: row.level,
                name: row.name,
                loyalty: u32::from(row.loyalty_level),
                slot: 1,
            });
        }
    } else {
        // The dismissed pets, at client slot 0x03.
        for pet in stored
            .iter()
            .filter(|pet| pet.slot == pets::slot::NOT_IN_SLOT)
        {
            listing.push(StabledPetEntry {
                pet_number: pet.pet_number,
                entry: pet.entry,
                level: u32::from(pet.level),
                name: pet.name.clone(),
                loyalty: u32::from(pet.loyalty),
                slot: 3,
            });
        }
    }
    for pet in stored
        .into_iter()
        .filter(|pet| (pets::slot::FIRST_STABLE..=pets::slot::LAST_STABLE).contains(&pet.slot))
    {
        listing.push(StabledPetEntry {
            pet_number: pet.pet_number,
            entry: pet.entry,
            level: u32::from(pet.level),
            name: pet.name,
            loyalty: u32::from(pet.loyalty),
            slot: u8::try_from(pet.slot + 1).unwrap_or(3),
        });
    }
    let (opcode, body) = wire::server::pet_stable::list_stabled_pets(npc.raw(), slots, &listing);
    world.send_raw(player, opcode, body);
}

/// `CMSG_STABLE_PET`: moves the hunter's pet into the first free stable slot — the summoned one, or,
/// with none summoned, the stored one (dismissed, or put away for the mount).
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleStablePet` (:619-718)
pub(crate) async fn stable_pet(world: &mut MapState, player: ObjectGuid, npc: ObjectGuid) {
    use wire::server::pet_stable::stable_result;
    if !matches!(world.sim.map.get(player), Some(Entity::Player(p)) if !p.is_dead())
        || !is_stable_master(world, player, npc)
    {
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    }
    let summoned = summoned_pet(world, player);
    let refusal = match summoned {
        SummonedPet::Dead => Some(Some(PETTAME_DEAD)),
        SummonedPet::NotHunter => Some(Some(PETTAME_INVALIDCREATURE)),
        SummonedPet::LiveHunter => None,
        SummonedPet::None => match stored_hunter_pet(world, player) {
            pets::SavedPetLookup::Ok(_) => None,
            pets::SavedPetLookup::TargetsDead => Some(Some(PETTAME_DEAD)),
            pets::SavedPetLookup::BadTargets => Some(Some(PETTAME_INVALIDCREATURE)),
            pets::SavedPetLookup::NoPet | pets::SavedPetLookup::Unknown => Some(None),
        },
    };
    if let Some(tame_failure) = refusal {
        if let Some(reason) = tame_failure {
            send_tame_failure(world, player, reason);
        }
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    }
    let owner_low = player.counter();
    let slots = pets::stable_slot_count(&world.sim.pool, owner_low)
        .await
        .unwrap_or(0);
    let Ok(Some(slot)) = pets::first_free_stable_slot(&world.sim.pool, owner_low, slots).await
    else {
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    };
    let moved = if summoned == SummonedPet::LiveHunter {
        let persisted = persist_pet_to_slot(world, player, slot).await;
        if persisted {
            world.dismiss_pet(player);
        }
        persisted
    } else {
        move_unsummoned_pet(world, player, slot).await
    };
    if !moved {
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    }
    send_stable_result(world, player, stable_result::SUCCESS_STABLE);
    world.sim.temporary_unsummoned_pet.remove(&player);
}

/// `CMSG_UNSTABLE_PET`: brings stabled pet `pet_number` back as the current pet, putting the
/// hunter's present pet — summoned, dismissed or put away for the mount — into the freed slot.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleUnstablePet` (:720-841)
pub(crate) async fn unstable_pet(
    world: &mut MapState,
    player: ObjectGuid,
    npc: ObjectGuid,
    pet_number: u32,
) {
    use wire::server::pet_stable::stable_result;
    if !is_stable_master(world, player, npc) {
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    }
    let owner_low = player.counter();
    // `SELECT entry, slot … WHERE id = petnumber AND slot BETWEEN the stable slots`.
    let Ok(Some((slot, entry))) =
        pets::stabled_pet_slot(&world.sim.pool, owner_low, pet_number).await
    else {
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    };
    if entry == 0 || !stored_pet_tameable(world, player, pet_number) {
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    }
    match summoned_pet(world, player) {
        SummonedPet::Dead => {
            send_tame_failure(world, player, PETTAME_DEAD);
            send_stable_result(world, player, stable_result::ERR_STABLE);
            return;
        }
        SummonedPet::NotHunter => {
            send_tame_failure(world, player, PETTAME_ANOTHERSUMMONACTIVE);
            send_stable_result(world, player, stable_result::ERR_STABLE);
            return;
        }
        SummonedPet::LiveHunter => {
            if !persist_pet_to_slot(world, player, slot).await {
                send_stable_result(world, player, stable_result::ERR_STABLE);
                return;
            }
            world.dismiss_pet(player);
        }
        SummonedPet::None => match stored_hunter_pet(world, player) {
            // "trying to unstable a dead pet. Should not be possible!" — no stable result at all.
            pets::SavedPetLookup::TargetsDead => {
                send_tame_failure(world, player, PETTAME_DEAD);
                return;
            }
            pets::SavedPetLookup::BadTargets => {
                send_tame_failure(world, player, PETTAME_ANOTHERSUMMONACTIVE);
                send_stable_result(world, player, stable_result::ERR_STABLE);
                return;
            }
            pets::SavedPetLookup::Ok(_) => {
                if !move_unsummoned_pet(world, player, slot).await {
                    send_stable_result(world, player, stable_result::ERR_STABLE);
                    return;
                }
                world.sim.temporary_unsummoned_pet.remove(&player);
            }
            // No stored pet to move: the stabled one simply comes out.
            pets::SavedPetLookup::NoPet | pets::SavedPetLookup::Unknown => {}
        },
    }
    let result = if summon_as_current(world, player, pet_number).await
        || temporarily_unsummoned(world, player)
    {
        stable_result::SUCCESS_UNSTABLE
    } else {
        stable_result::ERR_STABLE
    };
    send_stable_result(world, player, result);
}

/// `CMSG_STABLE_SWAP_PET`: swaps the hunter's present pet with pet `pet_number`. The client sends
/// the pet's *number* (the `MSG_LIST_STABLED_PETS` row it clicked), and the row is found by number
/// in whatever slot it sits.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleStableSwapPet`
/// (:877-985)
pub(crate) async fn stable_swap_pet(
    world: &mut MapState,
    player: ObjectGuid,
    npc: ObjectGuid,
    pet_number: u32,
) {
    use wire::server::pet_stable::stable_result;
    if !is_stable_master(world, player, npc) {
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    }
    let summoned = summoned_pet(world, player);
    let refusal = match summoned {
        SummonedPet::Dead => Some(Some(PETTAME_DEAD)),
        SummonedPet::NotHunter => Some(Some(PETTAME_INVALIDCREATURE)),
        SummonedPet::LiveHunter => None,
        SummonedPet::None => match stored_hunter_pet(world, player) {
            pets::SavedPetLookup::Ok(_) => None,
            pets::SavedPetLookup::TargetsDead => Some(Some(PETTAME_DEAD)),
            pets::SavedPetLookup::BadTargets => Some(Some(PETTAME_INVALIDCREATURE)),
            pets::SavedPetLookup::NoPet | pets::SavedPetLookup::Unknown => Some(None),
        },
    };
    if let Some(tame_failure) = refusal {
        if let Some(reason) = tame_failure {
            send_tame_failure(world, player, reason);
        }
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    }
    let owner_low = player.counter();
    // "find swapped pet slot in stable": `SELECT slot,entry … WHERE owner AND id = pet_number`.
    let Ok(Some((slot, entry))) =
        pets::pet_slot_by_number(&world.sim.pool, owner_low, pet_number).await
    else {
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    };
    if entry == 0 || !stored_pet_tameable(world, player, pet_number) {
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    }
    // "move alive pet to slot or delete dead pet" / "change pet slot directly".
    let moved = if summoned == SummonedPet::LiveHunter {
        let persisted = persist_pet_to_slot(world, player, slot).await;
        if persisted {
            world.dismiss_pet(player);
        }
        persisted
    } else {
        move_unsummoned_pet(world, player, slot).await
    };
    if !moved {
        send_stable_result(world, player, stable_result::ERR_STABLE);
        return;
    }
    let result = if summon_as_current(world, player, pet_number).await
        || temporarily_unsummoned(world, player)
    {
        stable_result::SUCCESS_UNSTABLE
    } else {
        stable_result::ERR_STABLE
    };
    send_stable_result(world, player, result);
}

/// `CMSG_BUY_STABLE_SLOT`: buys the next stable slot, charging `StableSlotPrices`.
/// upstream: `WorldSession::HandleBuyStableSlot`.
pub(crate) async fn buy_stable_slot(world: &mut MapState, player: ObjectGuid, npc: ObjectGuid) {
    if !is_stable_master(world, player, npc) {
        send_stable_result(
            world,
            player,
            wire::server::pet_stable::stable_result::ERR_STABLE,
        );
        return;
    }
    let owner_low = player.counter();
    let slots = pets::stable_slot_count(&world.sim.pool, owner_low)
        .await
        .unwrap_or(0);
    if i16::from(slots) >= pets::MAX_STABLE_SLOTS {
        send_stable_result(
            world,
            player,
            wire::server::pet_stable::stable_result::ERR_STABLE,
        );
        return;
    }
    // `slots < MAX_STABLE_SLOTS` (checked above), so the index is in range; the unaffordable
    // fallback is unreachable.
    let price = pets::STABLE_SLOT_PRICES
        .get(usize::from(slots))
        .copied()
        .unwrap_or(u32::MAX);
    let money = match world.sim.map.get(player) {
        Some(Entity::Player(player)) => player.money,
        _ => return,
    };
    if money < price {
        send_stable_result(
            world,
            player,
            wire::server::pet_stable::stable_result::ERR_MONEY,
        );
        return;
    }
    world.charge_money(player, price);
    if pets::set_stable_slot_count(&world.sim.pool, owner_low, slots + 1)
        .await
        .is_err()
    {
        send_stable_result(
            world,
            player,
            wire::server::pet_stable::stable_result::ERR_STABLE,
        );
        return;
    }
    send_stable_result(
        world,
        player,
        wire::server::pet_stable::stable_result::SUCCESS_BUY_SLOT,
    );
}

/// Saves the player's current pet into `slot`, returning whether it persisted. The pet is not
/// removed from the world here. Shared by the stable handlers.
///
/// The row already carries the pet's number — it is minted once, when the pet is created — so this
/// path never allocates. Unlike the fire-and-forget saves it awaits the write inline, because the
/// stable handlers branch on whether it landed; `pets::save_pet`'s own per-owner lock is what keeps
/// that concurrent-with-the-queue write from deadlocking against a queued save of the same owner.
pub(crate) async fn persist_pet_to_slot(
    world: &mut MapState,
    player: ObjectGuid,
    slot: i16,
) -> bool {
    let Some(mut row) = world.snapshot_pet(player) else {
        return false;
    };
    row.slot = slot;
    // The mirror takes the same slot bookkeeping the statement does — the pet is still on the map
    // here, so its creature template facts are readable. upstream: `Pet::SavePetToDB`.
    world.mirror_pet_save(player, &row);
    if let Err(err) = pets::save_pet(&world.sim.pool, &row).await {
        tracing::error!(?err, "could not stable pet");
        return false;
    }
    true
}

/// Makes stored pet `pet_number` the owner's current pet and summons it, returning whether it came
/// back. The present pet has already been moved out of the way by the caller.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `HandleUnstablePet` (:825-838) /
/// `HandleStableSwapPet` (:969-980) — `newpet->LoadPetFromDB(_player, pos, creature_id, petnumber)`
pub(crate) async fn summon_as_current(
    world: &mut MapState,
    player: ObjectGuid,
    pet_number: u32,
) -> bool {
    let owner_low = player.counter();
    if pets::move_pet_to_slot(&world.sim.pool, owner_low, pet_number, pets::slot::CURRENT)
        .await
        .is_err()
    {
        return false;
    }
    world
        .sim
        .saved_pets
        .apply_move_to_slot(owner_low, pet_number, pets::slot::CURRENT);
    match pets::load_current_pet(&world.sim.pool, owner_low).await {
        Ok(Some(row)) => {
            world.restore_saved_pet(player, row);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};

    use super::npcflag;
    use crate::pets::{self, PetRow, PetType, SavedPet};
    use crate::world::Outgoing;
    use crate::world::harness::TestMap;

    /// `PETTAME_DEAD`. upstream: classic/src/game/Globals/SharedDefines.h:1901.
    const PETTAME_DEAD: u8 = 10;
    /// `CLASS_HUNTER`.
    const CLASS_HUNTER: u8 = 3;
    /// The local dev database the `#[ignore]`d live tests run against (`just check-db`).
    const DATABASE_URL: &str = "postgres://mangos:mangos@127.0.0.1:5432/mangos";

    /// A hunter (character guid `owner_low`) standing beside a friendly stable master.
    fn stable_fixture(owner_low: u32) -> (TestMap, ObjectGuid, ObjectGuid) {
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, 1);
            dbc.push_faction_template(1, 10, 0b01, 0b01, 0);
        });
        let hunter = fixture.spawn_player(|p| {
            p.guid = ObjectGuid::from_high_counter(HighGuid::Player, owner_low);
            p.race = 1;
            p.class = CLASS_HUNTER;
        });
        let master = fixture.spawn_creature(|c| {
            c.faction = 1;
            c.npc_flags = npcflag::STABLEMASTER;
            c.position.x = 2.0;
        });
        (fixture, hunter, master)
    }

    /// The `(opcode, body)` of every packet sent to `who`.
    fn sent(fixture: &mut TestMap, who: ObjectGuid) -> Vec<(wire::ServerOpcode, Vec<u8>)> {
        fixture
            .drain_packets(who)
            .into_iter()
            .filter_map(|out| match out {
                Outgoing::Packet { opcode, body } => Some((opcode, body)),
                _ => None,
            })
            .collect()
    }

    /// A hunter whose dismissed pet died cannot stable it: upstream's no-pet arm runs
    /// `Pet::TryLoadFromDB`, which answers `SPELL_FAILED_TARGETS_DEAD`, and the handler sends
    /// `PETTAME_DEAD` before the `STABLE_ERR_STABLE`.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp `HandleStablePet` (:662-676)
    #[tokio::test]
    async fn stabling_a_dead_dismissed_pet_answers_pettame_dead() {
        const OWNER: u32 = 71;
        let (mut fixture, hunter, master) = stable_fixture(OWNER);
        fixture.map().sim.saved_pets.seed(
            OWNER,
            vec![SavedPet {
                pet_number: 900,
                entry: 1_109,
                cur_health: 0,
                created_by_spell: 0,
                pet_type: PetType::Hunter,
                slot: pets::slot::NOT_IN_SLOT,
                template_exists: true,
                tameable: true,
            }],
        );
        let _ = fixture.drain_packets(hunter);

        super::stable_pet(fixture.map(), hunter, master).await;

        assert_eq!(
            sent(&mut fixture, hunter),
            vec![
                wire::server::pet::pet_tame_failure(PETTAME_DEAD),
                wire::server::pet_stable::stable_result(
                    wire::server::pet_stable::stable_result::ERR_STABLE
                ),
            ],
            "the dead dismissed pet is refused with PETTAME_DEAD, then STABLE_ERR_STABLE"
        );
    }

    /// Seeds `rows` for `owner` into the live database (after clearing it) and into the map's
    /// [`pets::SavedPets`] mirror, with two purchased stable slots, and points the map at `pool`.
    async fn seed_live(
        fixture: &mut TestMap,
        pool: &db::PgPool,
        owner: u32,
        rows: &[PetRow],
    ) -> anyhow::Result<()> {
        clear_live(pool, owner).await?;
        for row in rows {
            pets::save_pet(pool, row).await?;
        }
        pets::set_stable_slot_count(pool, owner, 2).await?;
        fixture.map().sim.pool = pool.clone();
        let saved = pets::load_saved_pets(pool, owner).await?;
        fixture.map().sim.saved_pets.seed(owner, saved);
        Ok(())
    }

    /// Removes every pet and stable row of the probe `owner`.
    async fn clear_live(pool: &db::PgPool, owner: u32) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM vanilla.character_pet WHERE owner_guid = $1")
            .bind(i64::from(owner))
            .execute(pool)
            .await?;
        sqlx::query("DELETE FROM vanilla.character_stable WHERE owner_guid = $1")
            .bind(i64::from(owner))
            .execute(pool)
            .await?;
        Ok(())
    }

    /// A pool on the local dev database.
    async fn live_pool() -> anyhow::Result<db::PgPool> {
        Ok(db::DbConfig {
            url: DATABASE_URL.to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?)
    }

    /// `(pet_number, slot)` of `owner`'s rows in the live database.
    async fn slots(pool: &db::PgPool, owner: u32) -> anyhow::Result<Vec<(i32, i16)>> {
        Ok(sqlx::query_as(
            "SELECT pet_number, slot FROM vanilla.character_pet WHERE owner_guid = $1 \
             ORDER BY pet_number",
        )
        .bind(i64::from(owner))
        .fetch_all(pool)
        .await?)
    }

    /// `CMSG_STABLE_SWAP_PET` names the stabled pet by its *number*, and with no pet summoned the
    /// dismissed one moves into the freed stable slot: a hunter with dismissed pet A and pet B in
    /// stable slot 1 ends with B current and A stabled.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp `HandleStableSwapPet` (:883
    /// `recv_data >> npcGUID >> pet_number`, :913-927 the `TryLoadFromDB` arm, :930 the by-id
    /// query, :959-967 the direct slot change)
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn swapping_names_the_pet_number_and_stables_the_dismissed_pet() -> anyhow::Result<()> {
        const OWNER: u32 = 0x7FF1_0001;
        const DISMISSED: u32 = 0x7FF1_0101;
        const STABLED: u32 = 0x7FF1_0102;
        let pool = live_pool().await?;
        let (mut fixture, hunter, master) = stable_fixture(OWNER);
        seed_live(
            &mut fixture,
            &pool,
            OWNER,
            &[
                PetRow::test_hunter(OWNER, DISMISSED, pets::slot::NOT_IN_SLOT, 100),
                PetRow::test_hunter(OWNER, STABLED, pets::slot::FIRST_STABLE, 100),
            ],
        )
        .await?;
        let _ = fixture.drain_packets(hunter);

        super::stable_swap_pet(fixture.map(), hunter, master, STABLED).await;

        let after = slots(&pool, OWNER).await?;
        let result = sent(&mut fixture, hunter);
        clear_live(&pool, OWNER).await?;
        assert_eq!(
            after,
            vec![
                (i32::try_from(DISMISSED)?, pets::slot::FIRST_STABLE),
                (i32::try_from(STABLED)?, pets::slot::CURRENT),
            ],
            "the swapped-in pet is current, the dismissed one took its stable slot"
        );
        assert!(
            result.contains(&wire::server::pet_stable::stable_result(
                wire::server::pet_stable::stable_result::SUCCESS_UNSTABLE
            )),
            "the swap succeeds"
        );
        Ok(())
    }

    /// A dismissed pet can be stabled — upstream's no-pet arm of `HandleStablePet` moves the
    /// `PET_SAVE_NOT_IN_SLOT` row straight into the first free stable slot.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp `HandleStablePet` (:662-676, :704-713)
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn a_dismissed_pet_can_be_stabled() -> anyhow::Result<()> {
        const OWNER: u32 = 0x7FF1_0002;
        const DISMISSED: u32 = 0x7FF1_0201;
        let pool = live_pool().await?;
        let (mut fixture, hunter, master) = stable_fixture(OWNER);
        seed_live(
            &mut fixture,
            &pool,
            OWNER,
            &[PetRow::test_hunter(
                OWNER,
                DISMISSED,
                pets::slot::NOT_IN_SLOT,
                100,
            )],
        )
        .await?;
        let _ = fixture.drain_packets(hunter);

        super::stable_pet(fixture.map(), hunter, master).await;

        let after = slots(&pool, OWNER).await?;
        let result = sent(&mut fixture, hunter);
        clear_live(&pool, OWNER).await?;
        assert_eq!(
            after,
            vec![(i32::try_from(DISMISSED)?, pets::slot::FIRST_STABLE)],
            "the dismissed pet sits in the first stable slot"
        );
        assert_eq!(
            result,
            vec![wire::server::pet_stable::stable_result(
                wire::server::pet_stable::stable_result::SUCCESS_STABLE
            )],
        );
        Ok(())
    }

    /// Unstabling while a pet is dismissed moves the dismissed one into the freed stable slot —
    /// left at `PET_SAVE_NOT_IN_SLOT`, the next save of the new current pet would purge it.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp `HandleUnstablePet` (:792-822)
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn unstabling_stables_the_dismissed_pet_into_the_freed_slot() -> anyhow::Result<()> {
        const OWNER: u32 = 0x7FF1_0003;
        const DISMISSED: u32 = 0x7FF1_0301;
        const STABLED: u32 = 0x7FF1_0302;
        let pool = live_pool().await?;
        let (mut fixture, hunter, master) = stable_fixture(OWNER);
        seed_live(
            &mut fixture,
            &pool,
            OWNER,
            &[
                PetRow::test_hunter(OWNER, DISMISSED, pets::slot::NOT_IN_SLOT, 100),
                PetRow::test_hunter(OWNER, STABLED, pets::slot::FIRST_STABLE, 100),
            ],
        )
        .await?;
        let _ = fixture.drain_packets(hunter);

        super::unstable_pet(fixture.map(), hunter, master, STABLED).await;

        let after = slots(&pool, OWNER).await?;
        clear_live(&pool, OWNER).await?;
        assert_eq!(
            after,
            vec![
                (i32::try_from(DISMISSED)?, pets::slot::FIRST_STABLE),
                (i32::try_from(STABLED)?, pets::slot::CURRENT),
            ],
            "the dismissed pet is stabled into the freed slot, not left to be purged"
        );
        Ok(())
    }
}
