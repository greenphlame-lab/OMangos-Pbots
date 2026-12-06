//! Character lifecycle: death and resurrection, environmental damage, level-ups and XP, logout and
//! the save/load round trip, and the travel arms (near/far teleport, taxi, area triggers).

use shared::ObjectGuid;

use super::harness::TestMap;
use super::{DurabilityLoss, resurrect_ops};
use crate::entities::Entity;

/// A player lying dead where `kill_player` left it: rooted, health 0, never released.
fn dead_unreleased(fixture: &mut TestMap, class: u8) -> ObjectGuid {
    let player = fixture.spawn_player(|p| {
        p.class = class;
        p.max_health = 1_000;
        p.max_power = 1_000;
    });
    if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(player) {
        p.health = 0;
    }
    fixture.map().kill_player(player, false, DurabilityLoss::No);
    let _ = fixture.drain_packets(player);
    player
}

/// `KillPlayer` roots the body and only `ResurrectPlayer` (and release) frees it. A body brought
/// back without ever being released — a Soulstone or Reincarnation self-res, an accepted
/// Resurrection, a GM `.revive` — must get the `SMSG_FORCE_MOVE_UNROOT`, or the client stays
/// pinned where it died.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ResurrectPlayer` (:4309-4317,
/// `SendMoveRoot(false)`) + `Player::KillPlayer` (:4418-4420, `SendMoveRoot(true)`)
#[tokio::test]
async fn a_body_revived_before_release_is_unrooted() {
    use wire::opcodes::SMSG_FORCE_MOVE_UNROOT;

    let mut fixture = TestMap::new();
    let warlock = dead_unreleased(&mut fixture, 9);
    resurrect_ops::self_resurrect(fixture.map(), warlock, 20, 0);
    assert!(
        fixture
            .sent_opcodes(warlock)
            .contains(&SMSG_FORCE_MOVE_UNROOT),
        "a Soulstone self-res frees the body"
    );

    let mut fixture = TestMap::new();
    let warrior = dead_unreleased(&mut fixture, 1);
    fixture.map().revive_player(warrior, false);
    assert!(
        fixture
            .sent_opcodes(warrior)
            .contains(&SMSG_FORCE_MOVE_UNROOT),
        "a GM revive frees the body"
    );
}

/// GM `.revive` brings the player back at full health and full mana.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleReviveCommand` (:3290,
/// `ResurrectPlayer(1.0f)`)
#[tokio::test]
#[cfg(not(feature = "plugins"))]
async fn a_gm_revive_restores_full_vitals() {
    let mut fixture = TestMap::new();
    let mage = dead_unreleased(&mut fixture, 8);

    super::gm_state::gm_revive(fixture.map(), mage);

    let vitals = match fixture.map().sim.map.get(mage) {
        Some(Entity::Player(p)) => (p.health, p.power),
        _ => (0, 0),
    };
    assert_eq!(vitals, (1_000, 1_000));
}

/// The random-bot refresh's repair mends every worn, bag and backpack item to full for free (no
/// vendor, no bill); an item in the bank is left alone.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::DurabilityRepairAll(cost = false)`,
/// from classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp `RandomPlayerbotMgr::Refresh`
#[tokio::test]
async fn the_bot_refresh_repairs_everything_for_free() {
    use crate::entities::OwnedItem;

    let worn = |counter: u32, slot: u8, durability: u32| {
        let mut item = OwnedItem::test_dummy(counter);
        item.slot = slot;
        item.max_durability = 50;
        item.durability = durability;
        item
    };
    let mut fixture = TestMap::new();
    let player = fixture.spawn_player(|p| {
        p.money = 123;
        p.items = vec![
            worn(1, 15, 0),  // a broken main hand
            worn(2, 4, 20),  // a worn chest
            worn(3, 23, 10), // a damaged item in the backpack
            worn(4, 39, 5),  // in the bank
        ];
    });
    let _ = fixture.drain_packets(player);

    let mended = fixture.map().repair_all_free(player);

    assert_eq!(mended, 3);
    let (durability, money) = match fixture.map().sim.map.get(player) {
        Some(Entity::Player(p)) => (
            p.items.iter().map(|i| i.durability).collect::<Vec<_>>(),
            p.money,
        ),
        _ => (Vec::new(), 0),
    };
    assert_eq!(durability, vec![50, 50, 50, 5], "the bank is not repaired");
    assert_eq!(money, 123, "free");
}

/// A player at full `health` with `max_health`, standing at `z`.
fn standing_player(fixture: &mut TestMap, max_health: u32, z: f32) -> ObjectGuid {
    fixture.spawn_player(|p| {
        p.max_health = max_health;
        p.health = max_health;
        p.position.z = z;
    })
}

/// A fall is `EnvironmentalDamage(DAMAGE_FALL, …)`: it logs the hit to the client, and a fall that
/// kills wears every equipped item by 10% and pops the durability-death notice — `DealDamage`
/// charges no durability for self-damage, so this is the only place a fall death pays it.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::HandleFall` (:19635) →
/// `Player::EnvironmentalDamage` (:1031-1043)
#[tokio::test]
async fn a_fall_is_logged_and_a_fall_death_costs_durability() {
    use wire::opcodes::{SMSG_DURABILITY_DAMAGE_DEATH, SMSG_ENVIRONMENTALDAMAGELOG};

    let mut fixture = TestMap::new();
    let survivor = standing_player(&mut fixture, 1_500, 0.0);
    let _ = fixture.drain_packets(survivor);
    fixture
        .map()
        .handle_fall(survivor, 60.0, 1_500, tokio::time::Instant::now());
    let sent = fixture.sent_opcodes(survivor);
    assert!(
        sent.contains(&SMSG_ENVIRONMENTALDAMAGELOG),
        "'You fall and lose N health' reaches the client: {sent:?}"
    );
    assert!(
        !sent.contains(&SMSG_DURABILITY_DAMAGE_DEATH),
        "a fall that does not kill wears nothing"
    );

    let faller = standing_player(&mut fixture, 1_500, 0.0);
    let _ = fixture.drain_packets(faller);
    fixture
        .map()
        .handle_fall(faller, 100.0, 1_500, tokio::time::Instant::now());
    assert!(fixture.map().unit_is_dead(faller), "a 100 yd fall kills");
    assert!(
        fixture
            .sent_opcodes(faller)
            .contains(&SMSG_DURABILITY_DAMAGE_DEATH),
        "a fall death costs 10% durability and says so"
    );
}

/// Below `z = -500` a living player takes `DAMAGE_FALL_TO_VOID` for its whole pool — logged as a
/// fall — and is released on the spot; a ghost that fell through the world is sent back to its
/// graveyard instead of falling forever.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp `HandleMoverRelocation`
/// (:741-766) + classic/src/game/Entities/Unit.cpp `Unit::SendEnvironmentalDamageLog` (:6962)
#[tokio::test]
async fn falling_out_of_the_world_releases_to_the_graveyard() {
    use super::MapCommand;
    use crate::entities::PLAYER_FLAGS_GHOST;
    use wire::opcodes::SMSG_ENVIRONMENTALDAMAGELOG;

    let mut fixture = TestMap::new();
    let living = standing_player(&mut fixture, 2_000, -600.0);
    let _ = fixture.drain_packets(living);
    let _ = fixture.drain_self_commands();
    let below = position_of(&mut fixture, living);
    fixture.map().apply_fall_effects(living, &below, true, None);
    assert!(fixture.map().unit_is_dead(living), "the void kills");
    assert!(
        fixture
            .sent_opcodes(living)
            .contains(&SMSG_ENVIRONMENTALDAMAGELOG),
        "the void kill is logged as a fall"
    );
    assert!(
        fixture
            .drain_self_commands()
            .iter()
            .any(|command| matches!(command, MapCommand::Repop { player } if *player == living)),
        "the void death is released at once (BuildPlayerRepop + RepopAtGraveyard)"
    );

    let ghost = fixture.spawn_player(|p| {
        p.max_health = 2_000;
        p.health = 1;
        p.player_flags |= PLAYER_FLAGS_GHOST;
        p.position.z = -600.0;
    });
    let below = position_of(&mut fixture, ghost);
    fixture.map().apply_fall_effects(ghost, &below, true, None);
    assert!(
        fixture.drain_self_commands().iter().any(
            |command| matches!(command, MapCommand::RepopFromVoid { player } if *player == ghost)
        ),
        "a ghost under the world goes back to its graveyard"
    );
}

/// Where `who` stands.
fn position_of(fixture: &mut TestMap, who: ObjectGuid) -> crate::entities::Position {
    fixture
        .map()
        .sim
        .map
        .get(who)
        .map(Entity::position)
        .expect("the unit is on the map")
}

/// `(level, xp, health, max_health, power, max_power)` of `who`.
fn progress(fixture: &mut TestMap, who: ObjectGuid) -> (u8, u32, u32, u32, u32, u32) {
    match fixture.map().sim.map.get(who) {
        Some(Entity::Player(p)) => (p.level, p.xp, p.health, p.max_health, p.power, p.max_power),
        _ => (0, 0, 0, 0, 0, 0),
    }
}

/// `GiveLevel` runs `UpdateAllStats` and only then fills health, mana and energy to the new
/// maximum — the one gear and auras give. A paladin holding +400 health and a mana pool past its
/// naked one dings full, not at the naked maximum the level's stat row alone gives.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GiveLevel` (:2753-2759)
#[tokio::test]
async fn a_geared_player_dings_at_full_health_and_mana() {
    /// `SPELL_AURA_MOD_INCREASE_HEALTH` and `SPELL_AURA_MOD_INCREASE_ENERGY`.
    const MOD_INCREASE_HEALTH: u32 = 34;
    const MOD_INCREASE_ENERGY: u32 = 35;
    let mut boon = crate::spells::SpellTemplate::test_zeroed();
    boon.id = 90_001;
    boon.apply_aura = [MOD_INCREASE_HEALTH, MOD_INCREASE_ENERGY, 0];
    let mut fixture = TestMap::new().with_spells([boon.clone()]);
    let paladin = fixture.spawn_player(|p| {
        p.class = 2;
        p.level = 19;
        p.next_level_xp = 1_000;
    });
    fixture.map().sim.aura.book.apply_passive(
        paladin,
        &boon,
        [
            (MOD_INCREASE_HEALTH, 400),
            (MOD_INCREASE_ENERGY, 300),
            (0, 0),
        ],
        tokio::time::Instant::now().into(),
        None,
        None,
    );
    let stats = crate::entities::Stats {
        strength: 40,
        agility: 30,
        stamina: 40,
        intellect: 30,
        spirit: 30,
    };

    fixture
        .map()
        .apply_level_up(paladin, 20, stats, 300, 400, 2_000);

    let (level, _, health, max_health, mana, max_mana) = progress(&mut fixture, paladin);
    assert_eq!(level, 20);
    assert!(
        max_health >= 300 + 400,
        "the +400 is in the maximum: {max_health}"
    );
    assert_eq!(health, max_health, "dinged at full health");
    assert!(
        max_mana >= 400 + 300,
        "the +300 is in the maximum: {max_mana}"
    );
    assert_eq!(mana, max_mana, "dinged at full mana");
}

/// A ding refills energy to the top, and refills health only for the living: an award that lands
/// after its earner died (the level row is read off-task) must not stand the body back up.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GiveLevel` (:2756-2760, `if (IsAlive())
/// SetHealth(GetMaxHealth()); … SetPower(POWER_ENERGY, GetMaxPower(POWER_ENERGY));`)
#[tokio::test]
async fn a_ding_refills_energy_and_leaves_the_dead_dead() {
    let stats = crate::entities::Stats {
        strength: 40,
        agility: 30,
        stamina: 40,
        intellect: 30,
        spirit: 30,
    };
    let mut fixture = TestMap::new();
    let rogue = fixture.spawn_player(|p| {
        p.class = 4;
        p.level = 19;
        p.next_level_xp = 1_000;
        p.max_power = 100;
        p.power = 15;
    });
    fixture
        .map()
        .apply_level_up(rogue, 20, stats, 300, 0, 2_000);
    let (_, _, _, _, energy, max_energy) = progress(&mut fixture, rogue);
    assert_eq!(
        (energy, max_energy),
        (100, 100),
        "the rogue dings at full energy"
    );

    let corpse = fixture.spawn_player(|p| {
        p.class = 1;
        p.level = 19;
        p.next_level_xp = 1_000;
        p.health = 0;
    });
    fixture
        .map()
        .apply_level_up(corpse, 20, stats, 300, 0, 2_000);
    let (level, _, health, ..) = progress(&mut fixture, corpse);
    assert_eq!(level, 20, "the level still lands");
    assert_eq!(health, 0, "a dead player stays dead through the ding");
}

/// A timed shutdown hands the world registry its schedule as it arms — which is what a player
/// logging in mid-countdown is told from — and takes it back when it is cancelled. The notice that
/// login reads is the remaining time in the countdown's own wording, and idle mode shows none.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `HandlePlayerLogin`
/// (`if (sWorld.IsShutdowning()) sWorld.ShutdownMsg(true, pCurrChar);`) +
/// classic/src/game/World/World.cpp `World::ShutdownMsg` (idle shows nothing) / `ShutdownCancel`
#[tokio::test(start_paused = true)]
async fn a_login_mid_countdown_is_told_the_time_left() {
    use crate::shutdown::{ServerMessage, ShutdownOptions, ShutdownSchedule};
    let (world, mut commands) = super::WorldHandle::listening();
    let (stop, _stop_rx) = tokio::sync::watch::channel(false);
    let (progress, _progress_rx) =
        tokio::sync::watch::channel(crate::shutdown::ShutdownProgress::default());
    let cancel = tokio_util::sync::CancellationToken::new();
    let armed_at = tokio::time::Instant::now();
    let countdown = tokio::spawn(crate::shutdown::run_countdown(
        world,
        stop,
        progress,
        cancel.clone(),
        1_800,
        ShutdownOptions::default(),
    ));
    tokio::time::sleep(std::time::Duration::from_mins(5)).await;
    cancel.cancel();
    countdown.await.expect("the countdown task ran");

    let mut schedules = Vec::new();
    while let Ok(command) = commands.try_recv() {
        if let super::WorldCommand::SetShutdownSchedule { schedule } = command {
            schedules.push(schedule);
        }
    }
    let armed = ShutdownSchedule {
        ends_at: armed_at + std::time::Duration::from_mins(30),
        options: ShutdownOptions::default(),
    };
    assert_eq!(schedules, vec![Some(armed), None], "armed, then cancelled");
    assert_eq!(
        armed.login_notice(armed_at + std::time::Duration::from_mins(5)),
        Some((ServerMessage::ShutdownTime, "25 Minute(s) ".to_owned())),
        "25 minutes left"
    );
    let restart = ShutdownSchedule {
        options: ShutdownOptions {
            restart: true,
            idle: false,
        },
        ..armed
    };
    assert_eq!(
        restart.login_notice(armed_at).map(|(kind, _)| kind),
        Some(ServerMessage::RestartTime)
    );
    let idle = ShutdownSchedule {
        options: ShutdownOptions {
            restart: false,
            idle: true,
        },
        ..armed
    };
    assert_eq!(idle.login_notice(armed_at), None, "idle mode shows nothing");
}

/// A three-member group kill writes the group bracket rate (1.166) into each member's
/// `SMSG_LOG_XPGAIN`, which is what makes the client print the group-bonus line; a solo kill sends
/// 1.0.
///
/// upstream: classic/src/game/Groups/Group.cpp `RewardGroupAtKill_helper` (:1510,
/// `GiveXP(…, creatureVictim, group_rate)`) → classic/src/game/Entities/Player.cpp
/// `Player::SendLogXPGain` (`data << float(groupRate)`)
#[tokio::test]
async fn a_group_kill_logs_the_group_rate() {
    use wire::opcodes::SMSG_LOG_XPGAIN;
    let logged_rate = |fixture: &mut TestMap, who: ObjectGuid| -> Option<f32> {
        fixture
            .drain_packets(who)
            .into_iter()
            .find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body } if opcode == SMSG_LOG_XPGAIN => {
                    let tail = body.get(body.len() - 4..)?;
                    Some(f32::from_le_bytes(tail.try_into().ok()?))
                }
                _ => None,
            })
    };
    let mut fixture = TestMap::new();
    let party: Vec<ObjectGuid> = (0..3)
        .map(|_| {
            fixture.spawn_player(|p| {
                p.level = 10;
                p.next_level_xp = 100_000;
            })
        })
        .collect();
    let [killer, second, third] = party[..] else {
        unreachable!("three members");
    };
    let at = position_of(&mut fixture, killer);
    let reward = super::loot_state::KillReward {
        mob_level: 10,
        elite: false,
        in_5man_dungeon: false,
        experience_multiplier: 1.0,
        damage_done_fraction: 0.0,
        kill_rate: 1.0,
        position: at,
    };
    let victim = ObjectGuid::from_high_counter(shared::HighGuid::Unit, 77);

    fixture
        .map()
        .award_group_kill_xp(killer, victim, &[second, third], &reward);

    for member in party {
        assert_eq!(logged_rate(&mut fixture, member), Some(1.166), "{member:?}");
    }
}

/// `GiveXP` levels in a loop: each step pays for its level out of the bar, and an award that
/// clears two bars dings twice. Here the next level's row is read off-task, so only one step may
/// be in flight: a second award before it lands must not ding the same level again, and the
/// step that lands keeps the carry-over and starts the next one when the remainder still clears
/// the new bar.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GiveXP` (:2687-2702)
#[tokio::test]
async fn awards_before_a_ding_lands_neither_double_ding_nor_eat_the_carry_over() {
    let mut fixture = TestMap::new();
    let mage = fixture.spawn_player(|p| {
        p.class = 8;
        p.level = 30;
        p.xp = 999;
        p.next_level_xp = 1_000;
    });
    let level_31 = crate::entities::Stats::default();

    // Two awards land before the first ding's row returns: one step in flight, the bar keeps both.
    fixture.map().apply_xp(mage, 300, None);
    fixture.map().apply_xp(mage, 300, None);
    assert!(fixture.map().sim.pending_dings.contains(&mage));
    assert_eq!(progress(&mut fixture, mage).1, 1_599);

    // The step lands: level 31 paid for out of the bar, 599 carried over below its 2000 bar.
    fixture
        .map()
        .apply_xp_ding(mage, 31, level_31, 300, 400, 2_000);
    let (level, xp, ..) = progress(&mut fixture, mage);
    assert_eq!((level, xp), (31, 599), "one ding, the carry-over kept");
    assert!(
        !fixture.map().sim.pending_dings.contains(&mage),
        "nothing more to level"
    );

    // A stale second step for the same level is dropped, never charged against the new bar.
    fixture
        .map()
        .apply_xp_ding(mage, 31, level_31, 300, 400, 2_000);
    assert_eq!(progress(&mut fixture, mage).0, 31);
    assert_eq!(
        progress(&mut fixture, mage).1,
        599,
        "the carry-over survives"
    );

    // An award clearing the new bar and the one after it cascades: the next step starts itself.
    fixture.map().apply_xp(mage, 5_000, None);
    fixture
        .map()
        .apply_xp_ding(mage, 32, level_31, 300, 400, 2_100);
    let (level, xp, ..) = progress(&mut fixture, mage);
    assert_eq!((level, xp), (32, 3_599));
    assert!(
        fixture.map().sim.pending_dings.contains(&mage),
        "3599 still clears the 2100 bar: level 33 is on its way"
    );
}

/// Registers `pet` as `owner`'s level-`level` hunter pet.
pub(super) fn tame(fixture: &mut TestMap, owner: ObjectGuid, pet: ObjectGuid, level: u8) {
    use crate::pets;
    let now = tokio::time::Instant::now();
    fixture.map().sim.controlled.insert(
        pet,
        pets::Controlled {
            owner,
            command: pets::COMMAND_FOLLOW,
            react: pets::REACT_DEFENSIVE,
            spells: Vec::new(),
            autocast: Vec::new(),
            teach: Vec::new(),
            spells_disabled_until: now,
            next_follow_at: now,
            next_happiness_at: now,
            next_loyalty_at: now,
            next_focus_at: now,
            last_attack_command_at: None,
            stay_pos: None,
            mode_flags: pets::mode::DEFAULT,
            name_timestamp: 0,
            aspect: pets::Aspect::HunterPet(pets::HunterPet {
                pet_number: 1,
                name: "Broken Tooth".to_owned(),
                level,
                experience: 0,
                loyalty_level: pets::LOYALTY_MIN,
                loyalty_points: 0,
                xp_for_next_loyalty: 0,
                training_points: 0,
                happiness: pets::MAX_HAPPINESS,
                created_by_spell: 0,
                renamed: false,
                focus: pets::POWER_FOCUS_DEFAULT,
            }),
        },
    );
}

/// A hunter pet's kill experience is its own `MaNGOS::XP::Gain(pet, victim)`, awarded beside the
/// owner's and not out of it: a level-60 hunter earns nothing for a kill, and her level-55 pet
/// still earns toward 60.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::RewardSinglePlayerAtKill`
/// (:18813-18816) + classic/src/game/Entities/Pet.cpp `Pet::GivePetXP` (:1087-1126)
#[tokio::test]
async fn a_max_level_hunters_pet_still_earns_kill_experience() {
    use crate::pets;

    let mut fixture = TestMap::new();
    let hunter = fixture.spawn_player(|p| {
        p.class = 3;
        p.level = 60;
    });
    let pet = fixture.spawn_creature(|c| {
        c.name = "Broken Tooth".to_owned();
        c.level = 55;
    });
    let mob = fixture.spawn_creature(|c| {
        c.level = 58;
        c.rank = 0;
        c.experience_multiplier = 1.0;
        c.health = 0;
    });
    tame(&mut fixture, hunter, pet, 55);

    fixture.map().award_kill_xp(hunter, mob);

    let experience = match fixture.map().sim.controlled.get(pet).map(|c| &c.aspect) {
        Some(pets::Aspect::HunterPet(beast)) => beast.experience,
        _ => 0,
    };
    assert!(
        experience > 0,
        "the pet earns its own Gain at level 55 though its level-60 owner earns none"
    );
    assert_eq!(progress(&mut fixture, hunter).1, 0, "the hunter earns none");
}

/// A reserved name is refused for a pet rename with `SMSG_PET_NAME_INVALID`, and the pet keeps
/// its name and its one rename; an unreserved name still renames it.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetRename` (:605-609)
#[tokio::test]
async fn a_reserved_pet_name_is_refused() {
    use crate::pets;
    crate::names::install(crate::names::NameBlocklists::new(["Hogger".to_owned()], []));
    let mut fixture = TestMap::new();
    let hunter = fixture.spawn_player(|p| p.class = 3);
    let pet = fixture.spawn_creature(|c| c.name = "Broken Tooth".to_owned());
    tame(&mut fixture, hunter, pet, 10);
    let pet_name = |fixture: &mut TestMap| match fixture.map().sim.controlled.get(pet) {
        Some(pets::Controlled {
            aspect: pets::Aspect::HunterPet(beast),
            ..
        }) => (beast.name.clone(), beast.renamed),
        _ => (String::new(), false),
    };
    let _ = fixture.drain_packets(hunter);

    super::pet_ops::pet_rename(fixture.map(), hunter, pet, "Hogger");
    let refused: Vec<_> = fixture
        .drain_packets(hunter)
        .into_iter()
        .filter_map(|packet| match packet {
            super::Outgoing::Packet { opcode, .. } => Some(opcode),
            _ => None,
        })
        .collect();
    let after_reserved = pet_name(&mut fixture);
    super::pet_ops::pet_rename(fixture.map(), hunter, pet, "Snarl");

    assert_eq!(refused, vec![wire::server::pet::pet_name_invalid().0]);
    assert_eq!(after_reserved, ("Broken Tooth".to_owned(), false));
    assert_eq!(pet_name(&mut fixture), ("Snarl".to_owned(), true));
}

/// A level-15 hunter pet row: every stat distinct so a field mix-up shows.
fn hunter_pet_row() -> crate::entities::PetLevelStats {
    crate::entities::PetLevelStats {
        health: 500,
        mana: 0,
        armor: 300,
        strength: 30,
        stamina: 31,
        intellect: 20,
        agility: 15,
        spirit: 10,
    }
}

/// The fields of the single create block `observer` is sent for `object`.
fn create_fields_for(
    fixture: &mut TestMap,
    object: ObjectGuid,
    observer: ObjectGuid,
) -> Vec<(u16, u32)> {
    match fixture.map().build_create(object, observer) {
        Some(super::Outgoing::Packet { body, .. }) => crate::update::create_block_values(&body),
        _ => panic!("the create builds"),
    }
}

/// A pet's create carries its `OWNER_ONLY` (and `PRIVATE | OWNER_ONLY`) fields to its owner —
/// the five stats, the create health, the attack power, the XP bar and the training points — and
/// none of them to anyone else.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::_SetCreateBits` (:824-833) over
/// `GetUpdateFieldFlagsForTarget` (`GetMasterGuid() == target` → `UF_FLAG_OWNER_ONLY`);
/// classic/src/game/Entities/Pet.cpp `Pet::InitStatsForLevel` (`HUNTER_PET`: `PETNEXTLEVELEXP`,
/// the `pet_levelstats` create stats) and StatSystem.cpp `Pet::UpdateAttackPowerAndDamage`
#[tokio::test]
async fn a_pets_create_shows_its_owner_the_owner_only_fields() {
    use crate::pets;
    use wire::server::update_object::fields as uf;
    let mut curve = vec![0; 61];
    if let Some(bar) = curve.get_mut(15) {
        *bar = 4_000;
    }
    let mut fixture = TestMap::new().with_pet_levelstats([((1, 15), hunter_pet_row())], curve);
    let hunter = fixture.spawn_player(|p| {
        p.class = 3;
        p.level = 20;
        p.position.x = 1.0;
    });
    let stranger = fixture.spawn_player(|p| p.position.x = 2.0);
    let pet = fixture.spawn_creature(|c| {
        c.level = 15;
        // What `apply_pet_scaling` stores from the row on a real tame.
        c.strength = 30;
        c.position.x = 3.0;
    });
    tame(&mut fixture, hunter, pet, 15);
    if let Some(state) = fixture.map().sim.controlled.get_mut(pet)
        && let pets::Aspect::HunterPet(beast) = &mut state.aspect
    {
        beast.experience = 120;
        beast.training_points = 5;
    }
    let next_level_xp = fixture.map().sim.pet_levelstats.xp_for_pet_level(15);
    // The client's negated encoding of the 5-point budget (`Pet::SetTP`).
    let shown_training_points =
        pets::disp_training_points(pets::PetType::Hunter, 5).cast_unsigned();
    assert!(next_level_xp > 0, "the curve seeds a real bar");

    let owner_sees = create_fields_for(&mut fixture, pet, hunter);
    let stranger_sees = create_fields_for(&mut fixture, pet, stranger);

    let value = |fields: &[(u16, u32)], index: u16| {
        fields
            .iter()
            .find(|&&(at, _)| at == index)
            .map(|&(_, value)| value)
    };
    for (index, want) in [
        (uf::FIELD_UNIT_STAT0, 30),
        (uf::FIELD_UNIT_STAT0 + 1, 15),
        (uf::FIELD_UNIT_STAT0 + 2, 31),
        (uf::FIELD_UNIT_STAT0 + 3, 20),
        (uf::FIELD_UNIT_STAT0 + 4, 10),
        (uf::FIELD_UNIT_BASE_HEALTH, 500),
        (uf::FIELD_UNIT_ATTACK_POWER, 40),
        (uf::FIELD_UNIT_PETEXPERIENCE, 120),
        (uf::FIELD_UNIT_PETNEXTLEVELEXP, next_level_xp),
        (uf::FIELD_UNIT_TRAINING_POINTS, shown_training_points),
    ] {
        assert_eq!(
            value(&owner_sees, index),
            Some(want),
            "the owner sees field {index}"
        );
        assert_eq!(
            value(&stranger_sees, index),
            None,
            "a stranger never sees field {index}"
        );
    }
}

/// A kill's pet experience reaches the owner's pet bar as a values update of
/// `UNIT_FIELD_PETEXPERIENCE`, and nobody else's client.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::GivePetXP` (:1121, `SetUInt32Value(
/// UNIT_FIELD_PETEXPERIENCE, …)`)
#[tokio::test]
async fn pet_experience_reaches_only_the_owners_pet_bar() {
    use crate::pets;
    use wire::server::update_object::fields as uf;
    let mut curve = vec![0; 61];
    if let Some(bar) = curve.get_mut(15) {
        *bar = 400_000;
    }
    let mut fixture = TestMap::new().with_pet_levelstats([((1, 15), hunter_pet_row())], curve);
    let hunter = fixture.spawn_player(|p| {
        p.class = 3;
        p.level = 20;
        p.position.x = 1.0;
    });
    let stranger = fixture.spawn_player(|p| p.position.x = 2.0);
    let pet = fixture.spawn_creature(|c| {
        c.level = 15;
        c.position.x = 3.0;
    });
    tame(&mut fixture, hunter, pet, 15);
    let _ = fixture.drain_packets(hunter);
    let _ = fixture.drain_packets(stranger);

    fixture.map().give_pet_xp(hunter, 50);
    let experience = match fixture.map().sim.controlled.get(pet).map(|c| &c.aspect) {
        Some(pets::Aspect::HunterPet(beast)) => beast.experience,
        _ => 0,
    };
    assert!(experience > 0, "the pet earned toward its bar");

    let carries = |fixture: &mut TestMap, who: ObjectGuid| {
        fixture
            .drain_packets(who)
            .iter()
            .any(|packet| match packet {
                super::Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_UPDATE_OBJECT =>
                {
                    wire::server::update_object::values_blocks_of(body).is_some_and(|blocks| {
                        blocks.iter().any(|block| {
                            block.guid == pet.raw()
                                && block
                                    .fields
                                    .contains(&(uf::FIELD_UNIT_PETEXPERIENCE, experience))
                        })
                    })
                }
                _ => false,
            })
    };
    assert!(carries(&mut fixture, hunter), "the owner's pet bar moves");
    assert!(
        !carries(&mut fixture, stranger),
        "a stranger learns nothing"
    );
}

/// A `HeightMap` over a flat scratch tile at z = 0 whose every cell is area 1, covering world
/// (-20, -20) on map 0.
fn area_one_terrain(scratch: &str) -> terrain::HeightMap {
    let root = std::env::temp_dir().join(format!(
        "omangos-lifecycle-{scratch}-{}",
        std::process::id()
    ));
    let dir = root.join("maps").join("0");
    std::fs::create_dir_all(&dir).expect("creating the scratch map directory");
    let tile = terrain::HeightTile::from_grids(
        vec![0.0; 129 * 129],
        vec![0.0; 128 * 128],
        vec![1; 16 * 16],
        terrain::LiquidGrids {
            kinds: vec![0; 16 * 16],
            show: vec![0; 128 * 128 / 8],
            heights: vec![0.0; 129 * 129],
        },
    )
    .expect("the grids are the documented lengths");
    let mut bytes = Vec::new();
    tile.write(&mut bytes).expect("serialising the tile");
    std::fs::write(dir.join("32_32.map"), &bytes).expect("writing the tile");
    terrain::HeightMap::new(root.join("maps"), 0)
}

/// `CheckAreaExploreAndOutdoor` returns at once for the dead: a ghost running through an
/// unexplored area discovers nothing, so the bit (and its XP) is still there for the first living
/// visit. Lighting it as a ghost loses the XP for good, since the dead earn none.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CheckAreaExploreAndOutdoor`
/// (:6150-6154)
#[tokio::test]
async fn a_ghost_explores_nothing() {
    use crate::entities::PLAYER_FLAGS_GHOST;

    let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_area(1, 0));
    fixture.map().sim.height = area_one_terrain("ghost-explore");
    let at = |p: &mut crate::entities::Player| {
        p.level = 20;
        p.position.x = -20.0;
        p.position.y = -20.0;
        p.position.z = 0.0;
    };
    let ghost = fixture.spawn_player(|p| {
        at(p);
        p.health = 1;
        p.player_flags |= PLAYER_FLAGS_GHOST;
    });
    let living = fixture.spawn_player(at);
    let explored = |fixture: &mut TestMap, who| match fixture.map().sim.map.get(who) {
        Some(Entity::Player(p)) => p.explored_zones.first().is_some_and(|word| word & 1 != 0),
        _ => false,
    };

    let here = position_of(&mut fixture, ghost);
    fixture.map().check_exploration(ghost, &here);
    fixture.map().check_exploration(living, &here);

    assert!(
        !explored(&mut fixture, ghost),
        "the ghost leaves the area unexplored"
    );
    assert!(explored(&mut fixture, living), "the living discover it");
}

/// Tavern rest ends only outdoors and only outside the inn trigger itself, with no slack: a player
/// 33 yd out of a 30 yd inn trigger is no longer resting, while one still under the inn's roof
/// keeps resting even where the room runs past the trigger sphere.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CheckAreaExploreAndOutdoor`
/// (:6159-6168 — `if (isOutdoor)` … `IsPointInAreaTriggerZone(at, …)` with the default delta 0)
#[tokio::test]
async fn tavern_rest_ends_outdoors_at_the_trigger_edge() {
    const INN: u32 = 562;
    let resting_at = |x: f32| {
        move |p: &mut crate::entities::Player| {
            (p.position.x, p.position.y, p.position.z) = (x, 0.0, 0.0);
            p.rest_source = 1;
            p.rest_trigger = INN;
            p.player_flags |= crate::entities::PLAYER_FLAGS_RESTING;
        }
    };
    let rest_source = |fixture: &mut TestMap, who| match fixture.map().sim.map.get(who) {
        Some(Entity::Player(p)) => p.rest_source,
        _ => u8::MAX,
    };

    let mut fixture =
        TestMap::new().with_dbc(|dbc| dbc.push_area_trigger(INN, 0, (0.0, 0.0, 0.0), 30.0));
    let outside = fixture.spawn_player(resting_at(33.0));
    let at = position_of(&mut fixture, outside);
    fixture.map().check_tavern_rest_end(outside, &at);
    assert_eq!(
        rest_source(&mut fixture, outside),
        0,
        "3 yd past the trigger, outdoors"
    );

    let floor = [
        [
            (-20.0, -20.0, -5.0),
            (20.0, -20.0, -5.0),
            (20.0, 20.0, -5.0),
        ],
        [
            (-20.0, -20.0, -5.0),
            (20.0, 20.0, -5.0),
            (-20.0, 20.0, -5.0),
        ],
    ];
    let mut fixture = TestMap::new()
        .with_dbc(|dbc| dbc.push_area_trigger(INN, 0, (0.0, 0.0, 0.0), 5.0))
        .with_indoor_occluders(&floor);
    let indoors = fixture.spawn_player(resting_at(15.0));
    let at = position_of(&mut fixture, indoors);
    fixture.map().check_tavern_rest_end(indoors, &at);
    assert_eq!(
        rest_source(&mut fixture, indoors),
        1,
        "still under the inn's roof"
    );
}

/// Battleground triggers — the WSG capture points and the faction exit portals — pass the same
/// range gate as every other trigger before the battleground sees them: a Horde player sending the
/// Alliance exit from across the map is ignored, while one standing in it is told it is not theirs.
///
/// upstream: classic/src/game/Handlers/MiscHandler.cpp `HandleAreaTriggerOpcode` — the
/// `IsPointInAreaTriggerZone(…, delta)` refusal (:685-690) comes before
/// `bg->HandleAreaTrigger(player, Trigger_ID)` (:720-723)
#[tokio::test]
async fn a_battleground_trigger_sent_from_afar_is_ignored() {
    use wire::opcodes::SMSG_NOTIFICATION;
    const WSG: u32 = 489;
    const AT_WSG_ALLIANCE_EXIT: u32 = 3671;
    let mut fixture = TestMap::new()
        .with_dbc(|dbc| dbc.push_area_trigger(AT_WSG_ALLIANCE_EXIT, WSG, (500.0, 500.0, 0.0), 5.0))
        .with_map_id(WSG, 1);
    let far = fixture.spawn_player(|p| p.race = 2);
    let near = fixture.spawn_player(|p| {
        p.race = 2;
        (p.position.x, p.position.y) = (500.0, 501.0);
    });

    fixture.map().area_trigger(far, AT_WSG_ALLIANCE_EXIT);
    fixture.map().area_trigger(near, AT_WSG_ALLIANCE_EXIT);

    assert!(
        !fixture.sent_opcodes(far).contains(&SMSG_NOTIFICATION),
        "too far: the battleground never sees it"
    );
    assert!(
        fixture.sent_opcodes(near).contains(&SMSG_NOTIFICATION),
        "in range: only the Alliance can use that portal"
    );
}

/// A native area-trigger script that answers `true` has fully handled the crossing: the handler
/// returns before the quest exploration credit, so `at_twiggy_flathead`'s refusal (the Affray
/// already running for someone else, no Twiggy, a GM) gives no explore credit for The Affray
/// (1719, areatrigger 522). A script that answers `false` lets the credit through. The credit
/// itself is only for a quest the player holds, INCOMPLETE.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `HandleAreaTriggerOpcode` (:696-706)
#[tokio::test]
async fn an_area_trigger_script_that_handles_the_crossing_withholds_the_explore_credit() {
    use std::sync::Arc;

    const AFFRAY_TRIGGER: u32 = 522;
    const AFFRAY: u32 = 1719;
    /// An area-trigger script answering a fixed verdict.
    struct Verdict(bool);
    impl crate::scripts::AreaTriggerScript for Verdict {
        fn on_trigger(&self, _ctx: &mut super::EventCtx<'_>) -> bool {
            self.0
        }
    }
    let fixture_with = |handled: bool| {
        let mut fixture = TestMap::new()
            .with_dbc(|dbc| dbc.push_area_trigger(AFFRAY_TRIGGER, 0, (0.0, 0.0, 0.0), 30.0))
            .with_quest_store(crate::quests::QuestStore::with_trigger_quests(
                [crate::quests::QuestTemplate {
                    entry: AFFRAY,
                    ..crate::quests::QuestTemplate::default()
                }],
                [(AFFRAY_TRIGGER, AFFRAY)],
            ));
        let mut registry = crate::scripts::ScriptRegistry::default();
        registry.bind_area_trigger(AFFRAY_TRIGGER, Box::new(Verdict(handled)));
        fixture.map().sim.script_services.registry = Arc::new(registry);
        fixture
    };
    let explored = |fixture: &mut TestMap, who| match fixture.map().sim.map.get(who) {
        Some(Entity::Player(p)) => p
            .quest_log
            .iter()
            .any(|slot| slot.quest == AFFRAY && slot.explored),
        _ => false,
    };
    let on_the_affray = |p: &mut crate::entities::Player| {
        p.quest_log.push(crate::entities::QuestSlot {
            quest: AFFRAY,
            status: crate::quests::status::INCOMPLETE,
            counts: [0; 4],
            explored: false,
            fail_at: 0,
        });
    };

    // A refusing script: no credit.
    let mut fixture = fixture_with(true);
    let refused = fixture.spawn_player(on_the_affray);
    fixture.map().area_trigger(refused, AFFRAY_TRIGGER);
    assert!(
        !explored(&mut fixture, refused),
        "the script handled it: no explore credit"
    );

    // A script that lets the handler go on: credit.
    let mut fixture = fixture_with(false);
    let started = fixture.spawn_player(on_the_affray);
    let stranger = fixture.spawn_player(|_| {});
    fixture.map().area_trigger(started, AFFRAY_TRIGGER);
    fixture.map().area_trigger(stranger, AFFRAY_TRIGGER);
    assert!(explored(&mut fixture, started));
    assert!(
        matches!(fixture.map().sim.map.get(stranger), Some(Entity::Player(p))
            if !p.completed_quests.contains(&AFFRAY)),
        "a quest the player does not hold is not credited"
    );
}

/// The engine hands every crossing to the area-trigger script, a dead player's too: the alive
/// check belongs to each script (`at_childrens_week_spot` has none), not the dispatcher.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `HandleAreaTriggerOpcode` (:704,
/// `sScriptDevAIMgr.OnAreaTrigger(player, atEntry)` with no alive gate)
#[tokio::test]
async fn an_area_trigger_script_hears_a_dead_player_cross() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    const TRIGGER: u32 = 3546;
    /// Records that it was asked.
    struct Heard(Arc<AtomicBool>);
    impl crate::scripts::AreaTriggerScript for Heard {
        fn on_trigger(&self, _ctx: &mut super::EventCtx<'_>) -> bool {
            self.0.store(true, Ordering::SeqCst);
            false
        }
    }
    let heard = Arc::new(AtomicBool::new(false));
    let mut fixture =
        TestMap::new().with_dbc(|dbc| dbc.push_area_trigger(TRIGGER, 0, (0.0, 0.0, 0.0), 30.0));
    let mut registry = crate::scripts::ScriptRegistry::default();
    registry.bind_area_trigger(TRIGGER, Box::new(Heard(Arc::clone(&heard))));
    fixture.map().sim.script_services.registry = Arc::new(registry);
    let corpse = fixture.spawn_player(|p| p.health = 0);

    fixture.map().area_trigger(corpse, TRIGGER);

    assert!(
        heard.load(Ordering::SeqCst),
        "the script decides, not the engine"
    );
}

/// A bind records and announces the AREA the player stands in (Goldshire, not Elwynn Forest): the
/// sub-area id rides `SMSG_BINDPOINTUPDATE`'s last word and `SMSG_PLAYERBOUND`'s, and is what the
/// homebind keeps.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectBind` (:5544-5578,
/// `area_id = player->GetAreaId()`)
#[tokio::test]
async fn a_bind_names_the_area_not_the_zone() {
    use wire::opcodes::{SMSG_BINDPOINTUPDATE, SMSG_PLAYERBOUND};
    const ELWYNN: u32 = 12;
    let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_area(1, 0));
    fixture.map().sim.height = area_one_terrain("bind-area");
    let player = fixture.spawn_player(|p| {
        (p.position.x, p.position.y, p.position.z) = (-20.0, -20.0, 0.0);
        p.position.zone = ELWYNN;
    });
    let _ = fixture.drain_packets(player);

    fixture.map().effect_bind(player, player);

    let last_word = |body: &[u8]| {
        body.get(body.len() - 4..)
            .and_then(|tail| tail.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let sent = fixture.drain_packets(player);
    for wanted in [SMSG_BINDPOINTUPDATE, SMSG_PLAYERBOUND] {
        let area = sent.iter().find_map(|packet| match packet {
            crate::world::Outgoing::Packet { opcode, body } if *opcode == wanted => last_word(body),
            _ => None,
        });
        assert_eq!(area, Some(1), "{wanted:?} carries the area");
    }
    let home = match fixture.map().sim.map.get(player) {
        Some(Entity::Player(p)) => p.home.zone,
        _ => 0,
    };
    assert_eq!(home, 1, "the homebind keeps the area");
}

/// `CMSG_ZONEUPDATE` names the zone the client believes it is in, but the terrain decides: a
/// player standing in zone 1 who claims Stormwind City is put in zone 1 (no capital rest, no
/// instant logout). Where the terrain names no zone, the client's word is all there is.
///
/// upstream: classic/src/game/Handlers/MiscHandler.cpp `HandleZoneUpdateOpcode` →
/// classic/src/game/Entities/Player.cpp `Player::SetPosition` (:6054-6065, "Client sent invalid
/// zoneId" → `m_newZone = newzone`)
#[tokio::test]
async fn a_client_zone_the_terrain_contradicts_is_overruled() {
    const STORMWIND: u32 = 1519;
    let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_area(1, 0));
    fixture.map().sim.height = area_one_terrain("zone-update");
    let player = fixture.spawn_player(|p| {
        p.position.x = -20.0;
        p.position.y = -20.0;
        p.position.z = 0.0;
        p.position.zone = 1;
    });
    let off_the_map = fixture.spawn_player(|p| {
        p.position.x = 5_000.0;
        p.position.y = 5_000.0;
    });

    fixture.map().client_zone_update(player, STORMWIND);
    fixture.map().client_zone_update(off_the_map, STORMWIND);

    assert_eq!(
        position_of(&mut fixture, player).zone,
        1,
        "the terrain's zone"
    );
    assert_eq!(
        position_of(&mut fixture, off_the_map).zone,
        STORMWIND,
        "no terrain: the client's zone"
    );
}

/// `CMSG_ZONEUPDATE` is only recorded; the zone changes on the player's next relocation, checked
/// against the terrain where the player then stands.
///
/// upstream: classic/src/game/Handlers/MiscHandler.cpp `HandleZoneUpdateOpcode`
/// (`SetDelayedZoneUpdate(true, newZone)`) → classic/src/game/Entities/Player.cpp
/// `Player::SetPosition` (:6054-6067, the `m_needsZoneUpdate` arm after `PlayerRelocation`)
#[tokio::test]
async fn a_client_zone_update_waits_for_the_next_relocation() {
    const STORMWIND: u32 = 1519;
    let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_area(1, 0));
    fixture.map().sim.height = area_one_terrain("delayed-zone-update");
    let player = fixture.spawn_player(|p| {
        p.position.x = -20.0;
        p.position.y = -20.0;
        p.position.z = 0.0;
        p.position.zone = 7;
    });

    // The opcode's whole effect. upstream: `SetDelayedZoneUpdate(true, newZone)`.
    fixture
        .map()
        .sim
        .pending_zone_updates
        .insert(player, STORMWIND);
    let before_moving = position_of(&mut fixture, player).zone;
    let mut step = position_of(&mut fixture, player);
    step.x = -19.0;
    fixture.map().move_player(
        player,
        player,
        step,
        true,
        false,
        false,
        wire::MovementInfo::default(),
        None,
    );

    assert_eq!(before_moving, 7, "nothing changes until the player moves");
    assert_eq!(
        position_of(&mut fixture, player).zone,
        1,
        "the relocation applies the zone, the terrain's over the client's"
    );
    assert!(
        fixture.map().sim.pending_zone_updates.is_empty(),
        "and the update is spent"
    );
}

/// The other half of the load contract: a caster loaded with its saved 4000 mana over a naked
/// 1500 maximum keeps it once its bonuses are folded in and the vitals are clamped to the real
/// maximum — the recompute only ever lowers a pool to the new maximum, never to the naked one.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB` (`UpdateAllStats()`, then
/// the saved power clamped against the full maximum)
#[tokio::test]
async fn saved_mana_survives_entering_the_world_with_its_bonuses() {
    const MOD_INCREASE_ENERGY: u32 = 35;
    let mut wisdom = crate::spells::SpellTemplate::test_zeroed();
    wisdom.id = 90_002;
    wisdom.apply_aura = [MOD_INCREASE_ENERGY, 0, 0];
    let mut fixture = TestMap::new().with_spells([wisdom.clone()]);
    let mage = fixture.spawn_player(|p| {
        p.class = 8;
        p.base_mana = 1_500;
        p.stats.intellect = 0;
        p.max_power = 1_500;
        p.power = 4_000;
    });
    fixture.map().sim.aura.book.apply_passive(
        mage,
        &wisdom,
        [(MOD_INCREASE_ENERGY, 2_500), (0, 0), (0, 0)],
        tokio::time::Instant::now().into(),
        None,
        None,
    );

    super::aura_state::refresh_aura_modifiers(fixture.map(), mage);
    fixture.map().clamp_vitals_to_max(mage);

    let (.., mana, max_mana) = progress(&mut fixture, mage);
    assert_eq!((mana, max_mana), (4_000, 4_000));
}

/// Logging out while lying dead with the release timer running releases the spirit on the way
/// out: the corpse stays at the death spot and the character is saved as a ghost, so the next
/// login is a corpse run and not a body still lying dead with no release timer.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::LogoutPlayer` (:646-651)
#[tokio::test]
async fn logging_out_dead_releases_the_spirit() {
    let mut fixture = TestMap::new();
    let player = dead_unreleased(&mut fixture, 1);

    resurrect_ops::release_at_logout(fixture.map(), player).await;

    assert!(
        matches!(fixture.map().sim.map.get(player), Some(Entity::Player(p)) if p.is_ghost()),
        "the logout saves a ghost"
    );
    assert!(
        fixture.map().sim.corpse.corpses.contains_key(&player),
        "the body stays behind as a corpse"
    );

    // A living player's logout releases nothing.
    let living = fixture.spawn_player(|_| {});
    resurrect_ops::release_at_logout(fixture.map(), living).await;
    assert!(!fixture.map().sim.corpse.corpses.contains_key(&living));
}

/// Whether `creature`'s threat list holds `player`.
fn on_threat_list(fixture: &mut TestMap, creature: ObjectGuid, player: ObjectGuid) -> bool {
    fixture
        .map()
        .sim
        .threat_state
        .table
        .get(&creature)
        .is_some_and(|list| list.contains_key(&player))
}

/// `NearTeleportTo` makes a hop shorter than 100 yd `TELE_TO_NOT_LEAVE_COMBAT`: a player who sits
/// on a bench beside the mob it is fighting stays on the mob's threat list. A longer hop, or a
/// plain `TeleportTo`, still ends combat.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::NearTeleportTo` (:10604-10611) +
/// classic/src/game/Entities/Player.cpp `Player::TeleportTo` (:2016)
#[tokio::test]
async fn a_short_near_teleport_keeps_combat() {
    use tokio::time::Instant;

    let mut fixture = TestMap::new();
    let player = fixture.spawn_player(|_| {});
    let mob = fixture.spawn_creature(|c| {
        c.level = 10;
        c.faction = 21;
    });
    super::threat_state::add_threat(fixture.map(), mob, player, 100.0, Instant::now());
    let here = position_of(&mut fixture, player);

    fixture.map().near_teleport_player(
        player,
        crate::entities::Position {
            x: here.x + 2.0,
            ..here
        },
    );
    assert!(
        on_threat_list(&mut fixture, mob, player),
        "a 2 yd hop onto a bench keeps the fight"
    );

    fixture.map().near_teleport_player(
        player,
        crate::entities::Position {
            x: here.x + 150.0,
            ..here
        },
    );
    assert!(
        !on_threat_list(&mut fixture, mob, player),
        "a 150 yd hop ends it"
    );
}

/// The near arm of `TeleportTo` puts a pet left more than 50 yd behind away, to come back beside
/// the player at the teleport ack, instead of leaving it to walk across the continent.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` (:1972-1988)
#[tokio::test]
async fn a_same_map_teleport_stores_a_pet_left_behind() {
    let mut fixture = TestMap::new();
    let hunter = fixture.spawn_player(|p| p.class = 3);
    let pet = fixture.spawn_creature(|c| c.level = 10);
    tame(&mut fixture, hunter, pet, 10);
    let here = position_of(&mut fixture, hunter);

    // A short hop keeps the pet out.
    fixture.map().teleport_player(
        hunter,
        crate::entities::Position {
            x: here.x + 20.0,
            ..here
        },
    );
    assert!(fixture.map().sim.controlled.has_active_pet(hunter));

    // A same-continent hearth stores it.
    fixture.map().teleport_player(
        hunter,
        crate::entities::Position {
            x: here.x + 2_000.0,
            ..here
        },
    );
    assert!(
        !fixture.map().sim.controlled.has_active_pet(hunter),
        "the pet is put away"
    );
    assert!(
        fixture.map().sim.map.get(pet).is_none(),
        "and leaves the world"
    );
    assert!(
        fixture
            .map()
            .sim
            .temporary_unsummoned_pet
            .contains_key(&hunter),
        "and is owed back at the teleport ack"
    );
}

/// `SPELL_AURA_MOUNTED`.
const AURA_MOUNTED: u32 = 78;
/// Summon Charger, a paladin's mount (`SPELL_AURA_MOUNTED`, no `LEAVE_WORLD` interrupt flag, so
/// it rides through a far teleport).
const SUMMON_CHARGER: u32 = 23_214;
/// Honorless Target (`SPELL_AURA_NO_PVP_CREDIT`).
const HONORLESS_TARGET: u32 = 2_479;
/// `SPELL_AURA_NO_PVP_CREDIT`.
const AURA_NO_PVP_CREDIT: u32 = 159;

/// A self-cast aura spell `id` applying `aura`.
fn self_aura(id: u32, aura: u32) -> crate::spells::SpellTemplate {
    /// `SPELL_EFFECT_APPLY_AURA`.
    const EFFECT_APPLY_AURA: i32 = 6;
    /// `TARGET_UNIT_CASTER`.
    const TARGET_UNIT_CASTER: u32 = 1;
    let mut spell = crate::spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.effect = [EFFECT_APPLY_AURA, 0, 0];
    spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    spell.apply_aura = [aura, 0, 0];
    spell
}

fn holds_aura(fixture: &mut TestMap, who: ObjectGuid, spell: u32) -> bool {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(who)
        .iter()
        .any(|aura| aura.spell == spell)
}

/// A rider arriving through a portal on a dungeon whose `instance_template.mountAllowed` is 0
/// (Stratholme) is dismounted by the worldport ack. A login is not a worldport and keeps the mount.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::HandleMoveWorldportAckOpcode` (:237-239) + classic/src/game/Maps/Map.cpp
/// `Map::IsMountAllowed` (:2955)
#[tokio::test]
async fn a_mount_carried_into_a_no_mount_dungeon_comes_off() {
    const STRATHOLME: u32 = 329;
    for (fresh_login, mounted_after) in [(false, false), (true, true)] {
        let mut fixture = TestMap::new()
            .with_map_id(STRATHOLME, 1)
            .with_dbc(|dbc| {
                dbc.push_race(1, 49, 50, 1);
                dbc.push_map(STRATHOLME, 1, false);
            })
            .with_spells([self_aura(SUMMON_CHARGER, AURA_MOUNTED)]);
        fixture.map().sim.mount_allowed = false;
        let mut rider = crate::entities::Player::test_dummy();
        rider.position.map = STRATHOLME;
        rider.stored_auras = vec![crate::entities::StoredAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            spell: SUMMON_CHARGER,
            caster: rider.guid.raw(),
            rolled: [0, 0, 0],
            remaining_ms: crate::entities::StoredAura::PERMANENT,
            loaded: None,
        }];
        let guid = rider.guid;
        let (session, _rx) = crate::session_channel::session_channel(0, "client");
        fixture.map().enter(
            rider,
            session,
            super::EnterState {
                fresh_login,
                ..super::EnterState::default()
            },
        );
        assert_eq!(
            holds_aura(&mut fixture, guid, SUMMON_CHARGER),
            mounted_after,
            "fresh_login = {fresh_login}"
        );
    }
}

/// The login self-create already carries what the stored auras make of the character: upstream
/// loads them into the `Player` (`_LoadAuras`) inside `LoadFromDB`, before `Map::Add` builds the
/// create, so its `PLAYER_DODGE_PERCENTAGE` includes a saved `SPELL_AURA_MOD_DODGE_PERCENT`. The
/// port built the create first and corrected the field in a later values update.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB` (`_LoadAuras`) ahead of
/// classic/src/game/Maps/Map.cpp `Map::Add(Player*)` → `SendInitSelf`
#[tokio::test]
async fn the_login_self_create_carries_the_stored_auras_percentages() {
    use wire::server::update_object::fields as uf;
    /// `SPELL_AURA_MOD_DODGE_PERCENT`.
    const AURA_MOD_DODGE_PERCENT: u32 = 49;
    const ELUSIVE: u32 = 900_601;
    let mut fixture = TestMap::new()
        .with_dbc(|dbc| dbc.push_race(1, 49, 50, 1))
        .with_spells([self_aura(ELUSIVE, AURA_MOD_DODGE_PERCENT)]);
    let mut player = crate::entities::Player::test_dummy();
    player.stored_auras = vec![crate::entities::StoredAura {
        effect_mask: crate::spells::ALL_EFFECTS,
        spell: ELUSIVE,
        caster: player.guid.raw(),
        rolled: [50, 0, 0],
        remaining_ms: crate::entities::StoredAura::PERMANENT,
        loaded: None,
    }];
    let guid = player.guid;
    let (session, mut rx) = crate::session_channel::session_channel(0, "client");
    fixture.map().enter(
        player,
        session,
        super::EnterState {
            fresh_login: true,
            ..super::EnterState::default()
        },
    );
    assert!(holds_aura(&mut fixture, guid, ELUSIVE), "the aura is back");

    // The first packet that writes the player's own dodge field is its create.
    let mut first_dodge = None;
    while let Ok(message) = rx.try_recv() {
        if let super::Outgoing::Packet { opcode, body } = message
            && opcode == wire::opcodes::SMSG_UPDATE_OBJECT
            && let Some(dodge) =
                crate::update::create_blocks_values(&body)
                    .last()
                    .and_then(|fields| {
                        fields
                            .iter()
                            .find(|&&(index, _)| index == uf::FIELD_PLAYER_DODGE_PERCENTAGE)
                            .map(|&(_, bits)| f32::from_bits(bits))
                    })
        {
            first_dodge = Some(dodge);
            break;
        }
    }
    let dodge = first_dodge.expect("the self-create carries the dodge field");
    assert!(
        dodge >= 50.0,
        "the create's dodge includes the stored +50% aura, got {dodge}"
    );
}

/// Honorless Target lands on every arrival in a PvP-enforced area: the worldport ack, a near
/// teleport's ack when it changed the zone, and the end of a flight.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp (:244-245, :344-351) +
/// classic/src/game/Entities/Player.cpp `Player::OnTaxiFlightEnd` (:17276-17277)
#[tokio::test]
async fn arriving_in_a_pvp_enforced_area_is_honorless() {
    let enforced = |p: &mut crate::entities::Player| p.pvp.in_pvp_enforced_area = true;

    // A worldport into an enforced area.
    let mut fixture = TestMap::new()
        .with_dbc(|dbc| dbc.push_race(1, 49, 50, 1))
        .with_spells([self_aura(HONORLESS_TARGET, AURA_NO_PVP_CREDIT)]);
    let mut arrival = crate::entities::Player::test_dummy();
    enforced(&mut arrival);
    let guid = arrival.guid;
    let (session, _rx) = crate::session_channel::session_channel(0, "client");
    fixture
        .map()
        .enter(arrival, session, super::EnterState::default());
    assert!(
        holds_aura(&mut fixture, guid, HONORLESS_TARGET),
        "worldport"
    );

    // A flight landing in one.
    let mut fixture = TestMap::new().with_spells([self_aura(HONORLESS_TARGET, AURA_NO_PVP_CREDIT)]);
    let rider = fixture.spawn_player(enforced);
    fixture.map().land_taxi(rider);
    assert!(holds_aura(&mut fixture, rider, HONORLESS_TARGET), "flight");

    // A near teleport into a contested zone on a PvP realm.
    let mut fixture = TestMap::new()
        .with_dbc(|dbc| dbc.push_area(1, 0))
        .with_config(|config| config.server.game_type = 1)
        .with_spells([self_aura(HONORLESS_TARGET, AURA_NO_PVP_CREDIT)]);
    fixture.map().sim.height = area_one_terrain("honorless");
    let traveller = fixture.spawn_player(|p| {
        p.position.x = 100.0;
        p.position.y = 100.0;
    });
    let from = position_of(&mut fixture, traveller);
    fixture.map().teleport_player(
        traveller,
        crate::entities::Position {
            x: -20.0,
            y: -20.0,
            z: 0.0,
            ..from
        },
    );
    assert!(
        !holds_aura(&mut fixture, traveller, HONORLESS_TARGET),
        "not before the client lands"
    );
    fixture.map().teleport_acknowledged(traveller);
    assert!(
        holds_aura(&mut fixture, traveller, HONORLESS_TARGET),
        "near teleport"
    );
}

/// A flight-master scenario: a friendly gryphon master at node 1, a known route 1 → 2 (and a node
/// 3 no path reaches), and a player beside it carrying enough money. `build` shapes the player.
fn at_the_flight_master(
    build: impl FnOnce(&mut crate::entities::Player),
) -> (TestMap, ObjectGuid, ObjectGuid) {
    /// The paladin charger's `creature_template` entry and display.
    const CHARGER_ENTRY: u32 = 14_565;
    const CHARGER_DISPLAY: u32 = 14_584;
    /// The taxi mount creature both test nodes name, and its gryphon model.
    const GRYPHON_ENTRY: u32 = 1;
    const GRYPHON_DISPLAY: u32 = 1_149;
    /// `UNIT_NPC_FLAG_FLIGHTMASTER`.
    const FLIGHTMASTER: u32 = 0x08;
    const TEMPLATE: u32 = 1;
    let mut charger = self_aura(SUMMON_CHARGER, AURA_MOUNTED);
    charger.misc_value = [i32::try_from(CHARGER_ENTRY).unwrap_or(0), 0, 0];
    let mut fixture = TestMap::new()
        .with_creature_displays([
            (CHARGER_ENTRY, CHARGER_DISPLAY),
            (GRYPHON_ENTRY, GRYPHON_DISPLAY),
        ])
        .with_spells([charger])
        .with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, TEMPLATE);
            dbc.push_faction_template(TEMPLATE, 10, 0b01, 0b01, 0);
            dbc.push_map(0, 0, false);
            dbc.push_taxi_node(1, 0, (1.0, 0.0, 0.0), [1, 1]);
            dbc.push_taxi_node(2, 0, (300.0, 0.0, 0.0), [1, 1]);
            // A third node no flight path reaches.
            dbc.push_taxi_node(3, 0, (600.0, 0.0, 0.0), [1, 1]);
            dbc.push_taxi_path(1, 1, 2, 0);
            for i in 0..4_u16 {
                dbc.push_taxi_path_node(1, u32::from(i), 0, (f32::from(i) * 100.0, 0.0, 0.0));
            }
        });
    let player = fixture.spawn_player(|p| {
        p.race = 1;
        p.money = 1_000_000;
        if let Some(first) = p.taximask.first_mut() {
            *first = 0b11;
        }
        build(p);
    });
    let npc = fixture.spawn_creature(|c| {
        c.faction = TEMPLATE;
        c.npc_flags = FLIGHTMASTER;
        c.position.x = 1.0;
    });
    let _ = fixture.drain_packets(player);
    (fixture, player, npc)
}

/// The `SMSG_ACTIVATETAXIREPLY` codes `who` was sent.
fn taxi_replies(fixture: &mut TestMap, who: ObjectGuid) -> Vec<u32> {
    use super::Outgoing;
    fixture
        .drain_packets(who)
        .into_iter()
        .filter_map(|out| match out {
            Outgoing::Packet { opcode, body }
                if opcode == wire::opcodes::SMSG_ACTIVATETAXIREPLY =>
            {
                body.get(..4)
                    .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
                    .map(u32::from_le_bytes)
            }
            _ => None,
        })
        .collect()
}

/// A flight master turns away a rider who is still mounted, in a form a mount refuses, or whose
/// session is logging out — so a rider never boards with the mount aura (and its speed) still on.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17096-17125)
#[tokio::test]
async fn a_flight_master_refuses_the_mounted_and_the_shapeshifted() {
    use super::taxi_state;
    use wire::server::taxi::taxi_reply;

    // Mounted on Summon Charger.
    let (mut fixture, rider, npc) = at_the_flight_master(|_| {});
    let charger = [crate::entities::StoredAura {
        effect_mask: crate::spells::ALL_EFFECTS,
        spell: SUMMON_CHARGER,
        caster: rider.raw(),
        rolled: [0, 0, 0],
        remaining_ms: crate::entities::StoredAura::PERMANENT,
        loaded: None,
    }];
    fixture.map().reapply_stored_auras(rider, &charger);
    let _ = fixture.drain_packets(rider);
    taxi_state::activate_taxi(fixture.map(), rider, npc, vec![1, 2], false).await;
    assert_eq!(
        taxi_replies(&mut fixture, rider),
        [taxi_reply::PLAYER_ALREADY_MOUNTED]
    );
    assert!(
        !fixture
            .map()
            .sim
            .transport
            .taxi_flights
            .contains_key(&rider)
    );

    // In cat form.
    let (mut fixture, druid, npc) = at_the_flight_master(|p| p.shapeshift_form = 0x01);
    taxi_state::activate_taxi(fixture.map(), druid, npc, vec![1, 2], false).await;
    assert_eq!(
        taxi_replies(&mut fixture, druid),
        [taxi_reply::PLAYER_SHAPESHIFTED]
    );

    // Logging out.
    let (mut fixture, leaving, npc) = at_the_flight_master(|_| {});
    taxi_state::activate_taxi(fixture.map(), leaving, npc, vec![1, 2], true).await;
    assert_eq!(
        taxi_replies(&mut fixture, leaving),
        [taxi_reply::PLAYER_BUSY]
    );

    // A bot dismounts before it asks, and flies.
    let (mut fixture, bot, npc) = at_the_flight_master(|_| {});
    fixture.map().reapply_stored_auras(
        bot,
        &[crate::entities::StoredAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            caster: bot.raw(),
            ..charger[0]
        }],
    );
    fixture.map().leave_mount_and_form_for_taxi(bot);
    taxi_state::activate_taxi(fixture.map(), bot, npc, vec![1, 2], false).await;
    assert!(
        fixture.map().sim.transport.taxi_flights.contains_key(&bot),
        "{:?}",
        taxi_replies(&mut fixture, bot)
    );
}

/// A chain whose middle leg has no flight path flies the legs before it: `Tracker::AddRoutes`
/// stops at the first bad leg and refuses only a chain left with no route at all, which is then
/// `ERR_TAXIUNSPECIFIEDSERVERERROR` (not `ERR_TAXINOSUCHPATH`).
///
/// upstream: classic/src/game/Entities/Taxi.cpp `Tracker::AddRoutes` (:191-205, "Stop on bad
/// input") from classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17188-17192)
#[tokio::test]
async fn a_taxi_chain_flies_up_to_its_first_missing_leg() {
    use super::taxi_state;
    use wire::server::taxi::taxi_reply;

    let (mut fixture, rider, npc) = at_the_flight_master(|p| {
        if let Some(first) = p.taximask.first_mut() {
            *first = 0b111;
        }
    });

    // 1 -> 2 exists, 2 -> 3 does not: the first leg flies.
    taxi_state::activate_taxi(fixture.map(), rider, npc, vec![1, 2, 3], false).await;
    assert_eq!(taxi_replies(&mut fixture, rider), [taxi_reply::OK]);
    assert!(
        fixture
            .map()
            .sim
            .transport
            .taxi_flights
            .contains_key(&rider)
    );

    // 2 -> 3 is the FIRST leg: nothing to fly.
    let (mut fixture, rider, npc) = at_the_flight_master(|p| {
        if let Some(first) = p.taximask.first_mut() {
            *first = 0b111;
        }
    });
    taxi_state::activate_taxi(fixture.map(), rider, npc, vec![1, 3], false).await;
    assert_eq!(
        taxi_replies(&mut fixture, rider),
        [taxi_reply::UNSPECIFIED_SERVER_ERROR]
    );
}

/// The flight-master packet handlers test the taximask BEFORE `ActivateTaxiPathTo` runs its rider
/// refusals, so a mounted rider (or one whose session is logging out) asking for a node it never
/// discovered is told `ERR_TAXINOTVISITED`, not that it is mounted or busy.
///
/// upstream: classic/src/game/Maps/TaxiHandler.cpp `WorldSession::HandleActivateTaxiOpcode`
/// (:212-219) / `HandleActivateTaxiExpressOpcode` (:163-168), both ahead of
/// classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17096-17125)
#[tokio::test]
async fn an_undiscovered_node_is_refused_before_the_rider_checks() {
    use super::taxi_state;
    use wire::server::taxi::taxi_reply;

    let (mut fixture, rider, npc) = at_the_flight_master(|p| {
        if let Some(first) = p.taximask.first_mut() {
            *first = 0;
        }
    });
    fixture.map().reapply_stored_auras(
        rider,
        &[crate::entities::StoredAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            spell: SUMMON_CHARGER,
            caster: rider.raw(),
            rolled: [0, 0, 0],
            remaining_ms: crate::entities::StoredAura::PERMANENT,
            loaded: None,
        }],
    );
    let _ = fixture.drain_packets(rider);
    taxi_state::activate_taxi(fixture.map(), rider, npc, vec![1, 2], false).await;
    assert_eq!(
        taxi_replies(&mut fixture, rider),
        [taxi_reply::NOT_VISITED],
        "a mounted rider is told the node is undiscovered"
    );
    taxi_state::activate_taxi(fixture.map(), rider, npc, vec![1, 2], true).await;
    assert_eq!(
        taxi_replies(&mut fixture, rider),
        [taxi_reply::NOT_VISITED],
        "so is one whose session is logging out"
    );
    // The express handler refuses on the first unknown node even when the chain is too short for
    // `ActivateTaxiPathTo`'s silent `nodes.size() < 2` return.
    taxi_state::activate_taxi(fixture.map(), rider, npc, vec![2], false).await;
    assert_eq!(taxi_replies(&mut fixture, rider), [taxi_reply::NOT_VISITED]);
}

/// A `SCRIPT_COMMAND_SEND_TAXI_PATH` dbscript flies the player endpoint along the `TaxiPath.dbc`
/// row it names, as `ActivateTaxiPathTo(path_id)` with no npc and no spell: free and blind to the
/// taximask like a cast, the rider pulled off its mount — but, unlike a cast, the route must carry
/// a mount model, so a node with none refuses with `ERR_TAXIUNSPECIFIEDSERVERERROR`. A flight
/// master is held to the same model rule (`requireModel = !spellid`).
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_SEND_TAXI_PATH` (:2559-2566)
/// → classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo(path_id)` (:17214) /
/// `ActivateTaxiPathTo(nodes, npc, spellid)` (:17126-17145, :17188 `AddRoutes(…, !spellid)`) →
/// classic/src/game/Entities/Taxi.cpp `Tracker::AddRoute` (`requireModel && !displayId`)
#[tokio::test]
async fn a_scripted_taxi_path_flies_free_but_needs_a_mount_model() {
    use super::taxi_state;
    use crate::dbscripts;
    use wire::server::taxi::taxi_reply;
    const SEND_TAXI_PATH: u32 = 30;
    const TAXI_PATH: u32 = 1;

    // The dbscript resolves the path to its node pair and queues the flight for the player.
    let (mut fixture, rider, npc) = at_the_flight_master(|p| {
        p.money = 0;
        if let Some(first) = p.taximask.first_mut() {
            *first = 0;
        }
    });
    let now = tokio::time::Instant::now();
    fixture.map().run_script_step(
        &super::PendingScriptStep {
            fire_at: now,
            instance: 1,
            step: dbscripts::Step {
                delay: 0,
                condition_id: 0,
                speed: 0.0,
                command: SEND_TAXI_PATH,
                datalong: [TAXI_PATH, 0, 0],
                buddy_entry: 0,
                search_radius: 0,
                data_flags: 0,
                dataint: [0; 4],
                x: 0.0,
                y: 0.0,
                z: 0.0,
                o: 0.0,
            },
            source: npc,
            target: rider,
            source_position: None,
            script: None,
        },
        now,
    );
    let queued: Vec<_> = fixture
        .drain_self_commands()
        .into_iter()
        .filter_map(|command| match command {
            super::MapCommand::ScriptTaxi { player, nodes } => Some((player, nodes)),
            _ => None,
        })
        .collect();
    assert_eq!(queued, [(rider, vec![1, 2])]);

    // Undiscovered nodes and no money: the scripted call flies anyway, for nothing.
    taxi_state::activate_taxi_by_script(fixture.map(), rider, vec![1, 2]).await;
    assert!(
        fixture
            .map()
            .sim
            .transport
            .taxi_flights
            .contains_key(&rider),
        "{:?}",
        taxi_replies(&mut fixture, rider)
    );

    // A node with no mount model refuses it, and a flight master's ride alike.
    let (mut fixture, rider, npc) = at_the_flight_master(|_| {});
    fixture.map().sim.npc_store = std::sync::Arc::new(crate::npc::NpcStore::default());
    taxi_state::activate_taxi_by_script(fixture.map(), rider, vec![1, 2]).await;
    assert_eq!(
        taxi_replies(&mut fixture, rider),
        [taxi_reply::UNSPECIFIED_SERVER_ERROR]
    );
    taxi_state::activate_taxi(fixture.map(), rider, npc, vec![1, 2], false).await;
    assert_eq!(
        taxi_replies(&mut fixture, rider),
        [taxi_reply::UNSPECIFIED_SERVER_ERROR]
    );
    assert!(
        !fixture
            .map()
            .sim
            .transport
            .taxi_flights
            .contains_key(&rider)
    );

    // A SEND_TAXI cast needs no model.
    taxi_state::activate_taxi_by_spell(fixture.map(), rider, vec![1, 2], 27_998).await;
    assert!(
        fixture
            .map()
            .sim
            .transport
            .taxi_flights
            .contains_key(&rider)
    );
}

/// A `SPELL_EFFECT_SEND_TAXI` cast still meets `ActivateTaxiPathTo`'s first rung: a session whose
/// logout countdown is running is told it is busy. The countdown lives in the session, which
/// mirrors it onto the map ([`MapState::set_logging_out`]), so the cast arm can read it.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17096-17100,
/// `GetSession()->isLogingOut() || IsInCombat()` → `ERR_TAXIPLAYERBUSY`)
#[tokio::test]
async fn a_send_taxi_cast_refuses_a_rider_who_is_logging_out() {
    use super::taxi_state;
    use wire::server::taxi::taxi_reply;
    const FLIGHT_PATH: u32 = 27_998;

    let (mut fixture, rider, _npc) = at_the_flight_master(|_| {});
    fixture.map().set_logging_out(rider, true);
    taxi_state::activate_taxi_by_spell(fixture.map(), rider, vec![1, 2], FLIGHT_PATH).await;
    assert_eq!(taxi_replies(&mut fixture, rider), [taxi_reply::PLAYER_BUSY]);
    assert!(
        !fixture
            .map()
            .sim
            .transport
            .taxi_flights
            .contains_key(&rider)
    );

    // `CMSG_LOGOUT_CANCEL` clears it, and the same cast flies.
    fixture.map().set_logging_out(rider, false);
    taxi_state::activate_taxi_by_spell(fixture.map(), rider, vec![1, 2], FLIGHT_PATH).await;
    assert!(
        fixture
            .map()
            .sim
            .transport
            .taxi_flights
            .contains_key(&rider),
        "{:?}",
        taxi_replies(&mut fixture, rider)
    );
}

/// An `areatrigger_teleport` row `entry` leading to `(map, 1, 2, 3)` with no requirements, carrying
/// `failed_text`.
fn door(entry: u32, map: u32, failed_text: &str) -> crate::entities::AreaTriggerTeleport {
    crate::entities::AreaTriggerTeleport {
        entry,
        target: crate::entities::Position {
            map,
            zone: 0,
            x: 1.0,
            y: 2.0,
            z: 3.0,
            orientation: 0.0,
        },
        required_level: 0,
        required_item: 0,
        required_item2: 0,
        required_quest: 0,
        condition_id: 0,
        status_failed_text: crate::locales::LocaleText::new(failed_text.to_owned()),
    }
}

/// Whether a far teleport has been queued on the map.
fn far_teleport_queued(fixture: &mut TestMap) -> bool {
    fixture
        .drain_self_commands()
        .iter()
        .any(|command| matches!(command, super::MapCommand::TeleportFar { .. }))
}

/// A dungeon door asks the registry before it opens, because only the registry sees the live copy
/// behind it: a full copy (`AREA_LOCKSTATUS_INSTANCE_IS_FULL`) is refused with
/// `TRANSFER_ABORT_MAX_PLAYERS`, and the door opens on `Ok`.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` (:1940-1946) →
/// `GetAreaTriggerLockStatus` (:20057-20073) + `SendTransferAbortedByLockStatus` (:18182-18183)
#[tokio::test]
async fn a_dungeon_door_waits_for_the_live_copy_rungs() {
    use super::WorldCommand;
    use super::area_lock::AreaLockStatus;
    use std::collections::HashMap;

    const SCHOLOMANCE: u32 = 289;
    const ENTRANCE: u32 = 2_567;
    let mut fixture = TestMap::new()
        .with_dbc(|dbc| dbc.push_map(SCHOLOMANCE, 1, false))
        .with_areatrigger_teleports(HashMap::from([(ENTRANCE, door(ENTRANCE, SCHOLOMANCE, ""))]));
    let player = fixture.spawn_player(|p| p.level = 60);

    for (verdict, enters) in [
        (AreaLockStatus::InstanceIsFull, false),
        (AreaLockStatus::Ok, true),
    ] {
        let _ = fixture.drain_packets(player);
        fixture.map().try_areatrigger_teleport(player, ENTRANCE);
        assert!(
            !far_teleport_queued(&mut fixture),
            "nothing moves before the registry answers"
        );
        let reply = fixture
            .drain_world_commands()
            .into_iter()
            .find_map(|command| match command {
                WorldCommand::AreaTriggerLock { reply, .. } => Some(reply),
                _ => None,
            })
            .expect("the registry is asked for the live-copy rungs");
        let _ = reply.send(verdict);
        let mut answered = None;
        for _ in 0..16 {
            tokio::task::yield_now().await;
            answered =
                fixture
                    .drain_self_commands()
                    .into_iter()
                    .find_map(|command| match command {
                        super::MapCommand::AreaTriggerLocked { player, at, status } => {
                            Some((player, at, status))
                        }
                        _ => None,
                    });
            if answered.is_some() {
                break;
            }
        }
        let (who, at, status) = answered.expect("the verdict comes back to the map");
        fixture
            .map()
            .finish_areatrigger_dungeon_entry(who, &at, status);
        assert_eq!(far_teleport_queued(&mut fixture), enters, "{verdict:?}");
        assert_eq!(
            fixture
                .sent_opcodes(player)
                .contains(&wire::opcodes::SMSG_TRANSFER_ABORTED),
            !enters,
            "{verdict:?}"
        );
    }
}

/// The honour halls stay shut below visual rank 6, with the door's own text.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetAreaTriggerLockStatus`
/// (:20041-20043) + `SendTransferAbortedByLockStatus` (:18162)
#[tokio::test]
async fn the_champions_hall_refuses_a_low_rank() {
    use std::collections::HashMap;

    const CHAMPIONS_HALL_DOOR: u32 = 2_532;
    const CHAMPIONS_HALL: u32 = 449;
    let mut fixture = TestMap::new()
        .with_dbc(|dbc| dbc.push_map(CHAMPIONS_HALL, 0, false))
        .with_areatrigger_teleports(HashMap::from([(
            CHAMPIONS_HALL_DOOR,
            door(
                CHAMPIONS_HALL_DOOR,
                CHAMPIONS_HALL,
                "You must be a Knight or higher rank in order to enter the Champions' Hall.",
            ),
        )]));
    let private = fixture.spawn_player(|p| p.level = 60);
    let _ = fixture.drain_packets(private);

    fixture
        .map()
        .try_areatrigger_teleport(private, CHAMPIONS_HALL_DOOR);

    assert!(!far_teleport_queued(&mut fixture), "the door stays shut");
    assert!(
        fixture
            .sent_opcodes(private)
            .contains(&wire::opcodes::SMSG_AREA_TRIGGER_MESSAGE),
        "with the door's own text"
    );
}

/// What a reload hands back: every holder `guid` carries, by spell, as `(stacks, charges,
/// first modifier amount)`.
fn holder_readout(fixture: &mut TestMap, guid: ObjectGuid, spell: u32) -> Option<(u32, u32, i32)> {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(guid)
        .iter()
        .find(|aura| aura.spell == spell)
        .map(|aura| {
            (
                aura.stacks,
                aura.charges,
                aura.modifiers.first().map_or(0, |&(.., amount)| amount),
            )
        })
}

/// A relog or a far teleport reloads the saved auras, and each comes back as it was saved: a
/// Lightning Shield with one charge left keeps one, a Power Word: Shield that has soaked 400 of
/// 500 keeps its last 100, and a five-stack Sunder Armor stays at five. The port's table had no
/// column for any of them, so every holder came back as a fresh cast.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_SaveAuras` (:15856-15923) /
/// `Player::_LoadAuras` (:14707-14731) → `SetLoadedState`
#[tokio::test]
async fn a_reloaded_aura_keeps_its_charges_stacks_and_shield() {
    /// `SPELL_AURA_SCHOOL_ABSORB`.
    const SCHOOL_ABSORB: u32 = 69;
    /// `SPELL_AURA_MOD_RESISTANCE`.
    const MOD_RESISTANCE: u32 = 22;
    /// `SPELL_AURA_DUMMY`.
    const DUMMY: u32 = 4;
    const LIGHTNING_SHIELD: u32 = 324;
    const POWER_WORD_SHIELD: u32 = 17;
    const SUNDER_ARMOR: u32 = 7_386;
    let mut lightning = self_aura(LIGHTNING_SHIELD, DUMMY);
    lightning.proc_charges = 3;
    let mut shield = self_aura(POWER_WORD_SHIELD, SCHOOL_ABSORB);
    shield.misc_value = [127, 0, 0];
    let mut sunder = self_aura(SUNDER_ARMOR, MOD_RESISTANCE);
    sunder.stack_amount = 5;
    let mut fixture = TestMap::new().with_spells([lightning, shield, sunder.clone()]);
    let player = fixture.spawn_player(|_| {});
    let fresh = |spell: u32, rolled: u32| crate::entities::StoredAura {
        effect_mask: crate::spells::ALL_EFFECTS,
        spell,
        caster: player.raw(),
        rolled: [rolled, 0, 0],
        remaining_ms: 600_000,
        loaded: None,
    };
    fixture.map().reapply_stored_auras(
        player,
        &[
            fresh(LIGHTNING_SHIELD, 0),
            fresh(POWER_WORD_SHIELD, 500),
            fresh(SUNDER_ARMOR, 90),
        ],
    );
    // Play: two lightning charges spent, 400 soaked, four more sunders.
    let book = &mut fixture.map().sim.aura.book;
    book.consume_charge(player, LIGHTNING_SHIELD);
    book.consume_charge(player, LIGHTNING_SHIELD);
    let _ = book.absorb(player, 400, 1);
    for _ in 0..4 {
        let application = crate::auras::Application {
            effect_mask: crate::spells::ALL_EFFECTS,
            target: player,
            caster: player,
            spell: &sunder,
            positive: false,
            duration_ms: 600_000,
            rolled: [(MOD_RESISTANCE, 90), (0, 0), (0, 0)],
            caster_level: 60,
            stacks_across_casters: false,
            cast_item: None,
            triggered_by: None,
            diminish_group: crate::spells::DiminishingGroup::None,
        };
        let _ = book.apply_holder(&application, false, std::time::Instant::now());
    }
    let before = [LIGHTNING_SHIELD, POWER_WORD_SHIELD, SUNDER_ARMOR]
        .map(|spell| holder_readout(&mut fixture, player, spell));
    assert_eq!(
        before,
        [Some((1, 1, 0)), Some((1, 0, 100)), Some((5, 0, 450))],
        "precondition: the played state"
    );

    // Save, drop everything, reload — what `leave` and the far teleport's arrival do.
    let saved: Vec<crate::entities::StoredAura> = fixture
        .map()
        .aura_save_snapshot(player)
        .into_iter()
        .map(|row| crate::entities::StoredAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            spell: row.spell,
            caster: row.caster,
            // The rolled values `save_aura` wrote at apply.
            rolled: [
                match row.spell {
                    POWER_WORD_SHIELD => 500,
                    SUNDER_ARMOR => 90,
                    _ => 0,
                },
                0,
                0,
            ],
            remaining_ms: row.remaining_ms,
            loaded: Some(row.state),
        })
        .collect();
    let _ = fixture.map().sim.aura.book.clear(player);
    fixture.map().reapply_stored_auras(player, &saved);

    let after = [LIGHTNING_SHIELD, POWER_WORD_SHIELD, SUNDER_ARMOR]
        .map(|spell| holder_readout(&mut fixture, player, spell));
    assert_eq!(after, before, "the reload restores the saved holders");
}

/// A saved holder comes back with only the slots it was built from: a two-aura buff whose second
/// slot the cast stripped (the holder was immune to it) is saved with effect mask `0b001`, and the
/// relog rebuilds the first slot alone — the stripped slot does not reappear, and its amount column
/// does not shift onto the surviving modifier.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_SaveAuras` (`effIndexMask`) /
/// `Player::_LoadAuras` (`if ((effIndexMask & (1 << i)) == 0) continue;`)
#[tokio::test]
async fn a_reloaded_holder_keeps_only_the_slots_its_cast_applied() {
    /// `SPELL_AURA_MOD_RESISTANCE` / `SPELL_AURA_MOD_STAT`.
    const MOD_RESISTANCE: u32 = 22;
    const MOD_STAT: u32 = 29;
    const WARD: u32 = 90_401;
    let mut ward = self_aura(WARD, MOD_RESISTANCE);
    ward.effect[1] = ward.effect[0];
    ward.implicit_target_a[1] = ward.implicit_target_a[0];
    ward.apply_aura[1] = MOD_STAT;
    let mut fixture = TestMap::new().with_spells([ward]);
    let player = fixture.spawn_player(|_| {});

    fixture.map().reapply_stored_auras(
        player,
        &[crate::entities::StoredAura {
            effect_mask: 0b001,
            spell: WARD,
            caster: player.raw(),
            rolled: [40, 7, 0],
            remaining_ms: crate::entities::StoredAura::PERMANENT,
            loaded: Some(crate::auras::HolderState {
                stacks: 1,
                charges: 0,
                amounts: [40, 0, 0],
                max_duration_ms: -1,
            }),
        }],
    );

    let aura = fixture
        .map()
        .sim
        .aura
        .book
        .of(player)
        .iter()
        .find(|aura| aura.spell == WARD)
        .cloned()
        .expect("the surviving slot reloads");
    assert_eq!(aura.effect_mask, 0b001, "the holder remembers its slots");
    assert!(
        aura.modifiers
            .iter()
            .any(|&(kind, _, amount)| kind == MOD_RESISTANCE && amount == 40),
        "the applied slot is back with its saved amount"
    );
    assert!(
        !aura.modifiers.iter().any(|&(kind, ..)| kind == MOD_STAT),
        "the stripped slot stays stripped across the relog"
    );
}

/// A reloaded periodic aura resumes its tick count: a 24 s Curse of Agony (2 s ticks) saved with
/// 12 s left comes back six ticks in, so its next tick is tick 7 — the late band — not tick 1, and
/// the holder keeps its full 24 s maximum rather than shrinking to what was left.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadAuras` (:14719-14730) →
/// classic/src/game/Spells/SpellAuras.h `Aura::SetLoadedState`
/// (`m_periodicTick = maxticks - GetAuraDuration() / m_modifier.periodictime`)
#[tokio::test]
async fn a_reloaded_periodic_aura_resumes_its_tick_count() {
    /// `SPELL_AURA_PERIODIC_DAMAGE`.
    const PERIODIC_DAMAGE: u32 = 3;
    const CURSE_OF_AGONY: u32 = 11_713;
    let mut agony = self_aura(CURSE_OF_AGONY, PERIODIC_DAMAGE);
    agony.amplitude = [2_000, 0, 0];
    let mut fixture = TestMap::new().with_spells([agony]);
    let player = fixture.spawn_player(|_| {});
    let warlock = fixture.spawn_player(|_| {});
    fixture.map().reapply_stored_auras(
        player,
        &[crate::entities::StoredAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            spell: CURSE_OF_AGONY,
            caster: warlock.raw(),
            rolled: [50, 0, 0],
            remaining_ms: 12_000,
            loaded: Some(crate::auras::HolderState {
                stacks: 1,
                charges: 0,
                amounts: [0; 3],
                max_duration_ms: 24_000,
            }),
        }],
    );

    let holder = fixture
        .map()
        .sim
        .aura
        .book
        .of(player)
        .iter()
        .find(|aura| aura.spell == CURSE_OF_AGONY)
        .map(|aura| (aura.tick_count(), aura.max_duration));
    assert_eq!(
        holder,
        Some((6, Some(std::time::Duration::from_secs(24)))),
        "12 of 24 s left at 2 s a tick: six ticks are behind it"
    );
}

/// A `SPELL_EFFECT_SEND_TAXI` cast (27998 Flight Path) flies a rider no flight master would: one
/// who has discovered neither node, cannot pay the 500-copper fare and is mounted. The cast case
/// pulls the rider off the mount instead of refusing it, waives the discovered-node gate (that
/// lives in the flight-master packet handlers) and charges nothing (no discount → not
/// commercial). Before, the effect went through the flight-master lane with an empty npc guid
/// and `GetNPCIfCanInteractWith` turned every such flight away in silence.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSendTaxi` (:5128) →
/// classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17128-17145 the cast case,
/// :17188 `AddRoutes(nodes, npc ? … : 0.0f, !spellid)`) and classic/src/game/Entities/Taxi.cpp
/// `Tracker::AddRoute` (`commercial = int32(discountMulti) != 0`)
#[tokio::test]
async fn a_send_taxi_cast_flies_an_unpaid_undiscovered_mounted_rider() {
    use super::taxi_state;
    /// The paladin charger's `creature_template` entry and display.
    const CHARGER_ENTRY: u32 = 14_565;
    const CHARGER_DISPLAY: u32 = 14_584;
    const FLIGHT_PATH: u32 = 27_998;
    let mut charger = self_aura(SUMMON_CHARGER, AURA_MOUNTED);
    charger.misc_value = [i32::try_from(CHARGER_ENTRY).unwrap_or(0), 0, 0];
    let mut fixture = TestMap::new()
        .with_creature_displays([(CHARGER_ENTRY, CHARGER_DISPLAY)])
        .with_spells([charger])
        .with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, 1);
            dbc.push_map(0, 0, false);
            dbc.push_taxi_node(1, 0, (1.0, 0.0, 0.0), [1, 1]);
            dbc.push_taxi_node(2, 0, (300.0, 0.0, 0.0), [1, 1]);
            dbc.push_taxi_path(1, 1, 2, 500);
            for i in 0..4_u16 {
                dbc.push_taxi_path_node(1, u32::from(i), 0, (f32::from(i) * 100.0, 0.0, 0.0));
            }
        });
    let rider = fixture.spawn_player(|p| {
        p.race = 1;
        p.money = 0;
    });
    fixture.map().reapply_stored_auras(
        rider,
        &[crate::entities::StoredAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            spell: SUMMON_CHARGER,
            caster: rider.raw(),
            rolled: [0, 0, 0],
            remaining_ms: crate::entities::StoredAura::PERMANENT,
            loaded: None,
        }],
    );
    assert!(holds_aura(&mut fixture, rider, SUMMON_CHARGER));

    taxi_state::activate_taxi_by_spell(fixture.map(), rider, vec![1, 2], FLIGHT_PATH).await;

    assert!(
        fixture
            .map()
            .sim
            .transport
            .taxi_flights
            .contains_key(&rider),
        "the flight started"
    );
    assert!(
        !holds_aura(&mut fixture, rider, SUMMON_CHARGER),
        "the mount came off rather than refusing the ride"
    );
    let money = match fixture.map().sim.map.get(rider) {
        Some(Entity::Player(p)) => p.money,
        _ => u32::MAX,
    };
    assert_eq!(money, 0, "a cast flight is free");
}

/// Whether `kill_player` told the dying player's client that the release-spirit countdown is
/// running (`PLAYER_FIELD_BYTES` byte 0 carrying `PLAYER_FIELD_BYTE_RELEASE_TIMER`).
fn death_sends_release_timer(mut fixture: TestMap) -> bool {
    let player = fixture.spawn_player(|p| {
        p.max_health = 1_000;
        p.health = 0;
    });
    let _ = fixture.drain_packets(player);
    fixture.map().kill_player(player, false, DurabilityLoss::No);
    let (_, with_timer) = crate::update::player_field_bytes_update(player, 0x08, 0, 0, 0);
    fixture.drain_packets(player).iter().any(|packet| {
        matches!(packet, crate::world::Outgoing::Packet { body, .. } if *body == with_timer)
    })
}

/// The release timer only runs where the server auto-releases: outdoors. A death in a dungeon,
/// raid or battleground leaves the flag clear, because nothing there ever fires it.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::KillPlayer` (:4425,
/// `ApplyModByteFlag(PLAYER_FIELD_BYTES, 0, PLAYER_FIELD_BYTE_RELEASE_TIMER, !Instanceable())`)
#[tokio::test]
async fn the_release_timer_runs_only_for_an_outdoor_death() {
    assert!(death_sends_release_timer(TestMap::new()), "outdoors");
    let dungeon = TestMap::new()
        .with_dbc(|dbc| dbc.push_map(33, 1, false))
        .with_map_id(33, 1);
    assert!(!death_sends_release_timer(dungeon), "in a dungeon");
}

/// Puts `who` in deep, dark (high-sea) water, which drains the fatigue bar.
fn in_high_sea(fixture: &mut TestMap, who: ObjectGuid) {
    let status = terrain::LiquidStatus {
        kind: terrain::LIQUID_OCEAN | terrain::LIQUID_DARK,
        surface: 10.0,
        ground: -100.0,
        state: terrain::LiquidState::Under,
        entry: 0,
    };
    if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(who) {
        p.environment
            .apply_liquid_status(Some(status), crate::environment::DEFAULT_COLLISION_HEIGHT);
    }
}

/// A ghost that exhausts the fatigue bar in deep water is sent back to its graveyard.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::OnMirrorTimerExpirationPulse`
/// (:1306-1311, `else if (HasFlag(PLAYER_FLAGS, PLAYER_FLAGS_GHOST)) RepopAtGraveyard();`)
#[tokio::test]
async fn a_ghost_exhausted_in_deep_water_returns_to_its_graveyard() {
    let mut fixture = TestMap::new();
    let ghost = fixture.spawn_player(|p| {
        p.max_health = 1_000;
        p.health = 1;
        p.player_flags |= crate::entities::PLAYER_FLAGS_GHOST;
    });
    in_high_sea(&mut fixture, ghost);
    let _ = fixture.drain_self_commands();
    let now = super::Instant::now();

    fixture.map().update_mirror_timers(ghost, 500, now);
    fixture.map().update_mirror_timers(ghost, 600_000, now);

    assert!(
        fixture.drain_self_commands().iter().any(
            |command| matches!(command, super::MapCommand::RepopAtGraveyard { player } if *player == ghost)
        ),
        "the exhausted ghost repops at its graveyard"
    );
}

/// Health after `who` spends two minutes fully under plain water.
fn health_after_two_minutes_under_water(is_bot: bool) -> u32 {
    let mut fixture = TestMap::new();
    let swimmer = fixture.spawn_player(|p| {
        p.is_bot = is_bot;
        p.max_health = 1_000;
        p.health = 1_000;
    });
    let status = terrain::LiquidStatus {
        kind: terrain::LIQUID_WATER,
        surface: 10.0,
        ground: -100.0,
        state: terrain::LiquidState::Under,
        entry: 0,
    };
    if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(swimmer) {
        p.environment
            .apply_liquid_status(Some(status), crate::environment::DEFAULT_COLLISION_HEIGHT);
    }
    let now = super::Instant::now();
    for _ in 0..240 {
        fixture.map().update_mirror_timers(swimmer, 500, now);
    }
    vitals(&mut fixture, swimmer).0
}

/// A player out of breath drowns; a server-side bot has the playerbots `breath` cheat and never
/// does (Dec 6: ~160 bot deaths an hour with no attacker, bots drowning in Menethil's harbour).
///
/// upstream: playerbots `BotCheatMask::breath` (`AiPlayerbot.BotCheats = "taxi,item,breath"`)
#[tokio::test]
async fn a_bot_never_drowns() {
    assert!(
        health_after_two_minutes_under_water(false) < 1_000,
        "a player out of breath takes drowning damage"
    );
    assert_eq!(
        health_after_two_minutes_under_water(true),
        1_000,
        "a bot does not"
    );
}

/// A hunter lying in Feign Death sees the feign bar (mirror timer 2, carrying the aura's remaining
/// and full duration and its spell id), and staying down until it runs out kills him.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateMirrorTimers` (:1213-1240,
/// `GetMirrorTimerBuff` → `Start(duration, max, spellId)`) + `OnMirrorTimerExpirationPulse`
/// (:1322-1325, "Vanilla: kill player on feigning death for too long" →
/// `DealDamage(this, this, GetHealth(), INSTAKILL)`)
#[tokio::test]
async fn feigning_death_too_long_kills() {
    use wire::opcodes::SMSG_START_MIRROR_TIMER;
    const FEIGN_DEATH: u32 = 5384;
    const AURA_FEIGN_DEATH: u32 = 66;
    let feign = self_aura(FEIGN_DEATH, AURA_FEIGN_DEATH);
    let mut fixture = TestMap::new().with_spells([feign.clone()]);
    let hunter = fixture.spawn_player(|p| {
        p.class = 3;
        p.max_health = 1_000;
        p.health = 1_000;
    });
    let start = super::Instant::now();
    fixture.map().sim.aura.book.apply(
        &crate::auras::Application {
            effect_mask: crate::spells::ALL_EFFECTS,
            target: hunter,
            caster: hunter,
            spell: &feign,
            positive: true,
            duration_ms: 360_000,
            rolled: [(AURA_FEIGN_DEATH, 0), (0, 0), (0, 0)],
            caster_level: 60,
            stacks_across_casters: false,
            cast_item: None,
            triggered_by: None,
            diminish_group: crate::spells::DiminishingGroup::None,
        },
        start.into_std(),
    );
    fixture.map().sim.threat_state.feigning.insert(hunter);
    let _ = fixture.drain_packets(hunter);

    fixture.map().update_mirror_timers(hunter, 500, start);
    let bar = fixture
        .drain_packets(hunter)
        .into_iter()
        .find_map(|packet| match packet {
            crate::world::Outgoing::Packet { opcode, body }
                if opcode == SMSG_START_MIRROR_TIMER =>
            {
                Some(body)
            }
            _ => None,
        });
    let bar = bar.expect("the feign bar is shown");
    assert_eq!(
        bar.get(0..4),
        Some(&2u32.to_le_bytes()[..]),
        "type FEIGNDEATH"
    );
    assert_eq!(
        bar.get(8..12),
        Some(&360_000u32.to_le_bytes()[..]),
        "the aura's full duration"
    );

    // The last tick before the aura would run out.
    let nearly_out = start + std::time::Duration::from_millis(359_800);
    fixture.map().update_mirror_timers(hunter, 500, nearly_out);

    assert_eq!(
        vitals(&mut fixture, hunter).0,
        0,
        "feigning too long is an instakill"
    );
}

/// A creature's near teleport is a relocation: an onlooker who keeps it in sight is sent one
/// `MSG_MOVE_HEARTBEAT` at the new spot and never a destroy and re-create (which would drop its
/// target on the creature).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::NearTeleportTo` (:10613-10632, the creature
/// arm's `CreatureRelocation` + `SendHeartBeat`)
#[tokio::test]
async fn an_onlooker_sees_a_creatures_near_teleport_as_a_heartbeat() {
    use wire::opcodes::{MSG_MOVE_HEARTBEAT, SMSG_DESTROY_OBJECT, SMSG_UPDATE_OBJECT};
    let mut fixture = TestMap::new();
    let watcher = fixture.spawn_player(|_| {});
    let wolf = fixture.spawn_creature(|creature| creature.position.x = 3.0);
    fixture.map().refresh(watcher);
    let _ = fixture.drain_packets(watcher);

    fixture
        .map()
        .creature_near_teleport(wolf, 6.0, 2.0, 0.0, 1.0);

    let seen = fixture.drain_packets(watcher);
    let beat = seen.iter().find_map(|packet| match packet {
        crate::world::Outgoing::Packet { opcode, body } if *opcode == MSG_MOVE_HEARTBEAT => {
            Some(body.clone())
        }
        _ => None,
    });
    let beat = beat.expect("the onlooker is sent the heartbeat");
    let mut packed = Vec::new();
    wire::write_packed_guid(wolf.raw(), &mut packed);
    assert_eq!(beat.get(..packed.len()), Some(&packed[..]), "the mover");
    assert!(
        !seen.iter().any(|packet| matches!(
            packet,
            crate::world::Outgoing::Packet { opcode, .. }
                if *opcode == SMSG_DESTROY_OBJECT || *opcode == SMSG_UPDATE_OBJECT
        )),
        "no destroy, no re-create"
    );
}

/// R13: a standing bot that turns to its target is seen turning — its new heading reaches every
/// onlooker as a `MSG_MOVE_HEARTBEAT` — not only the server (whose swing facing check it then
/// passed while every client showed its back to the mob).
///
/// upstream: classic/src/modules/PlayerBots/playerbot/ServerFacade.cpp `ServerFacade::SetFacingTo`
/// (the stopped arm: `SetOrientation` + `SendHeartBeat`)
#[tokio::test]
async fn an_onlooker_sees_a_standing_bot_turn() {
    use crate::bot_host::MapAccess as _;
    use wire::opcodes::MSG_MOVE_HEARTBEAT;
    let mut fixture = TestMap::new();
    let watcher = fixture.spawn_player(|_| {});
    let bot = fixture.spawn_player(|p| p.position.x = 3.0);
    fixture.map().refresh(watcher);
    let _ = fixture.drain_packets(watcher);

    fixture.map().bot_set_facing(bot.raw(), 1.5);

    assert!((position_of(&mut fixture, bot).orientation - 1.5).abs() < 1e-4);
    let seen = fixture.drain_packets(watcher);
    let beat = seen
        .iter()
        .find_map(|packet| match packet {
            crate::world::Outgoing::Packet { opcode, body } if *opcode == MSG_MOVE_HEARTBEAT => {
                Some(body.clone())
            }
            _ => None,
        })
        .expect("the onlooker is sent the turn");
    let mut packed = Vec::new();
    wire::write_packed_guid(bot.raw(), &mut packed);
    assert_eq!(beat.get(..packed.len()), Some(&packed[..]), "the bot");
}

#[tokio::test]
async fn a_standing_self_bot_receives_normalized_facing_on_its_own_session() {
    use crate::bot_host::MapAccess as _;
    use wire::opcodes::SMSG_MONSTER_MOVE;
    let mut fixture = TestMap::new();
    let self_bot = fixture.spawn_player(|_| {});
    let _ = fixture.drain_packets(self_bot);

    // Negative raw atan2 angle (-π/2) must normalize into [0, 2π) and reach the player's own client.
    fixture
        .map()
        .bot_set_facing(self_bot.raw(), -std::f32::consts::FRAC_PI_2);

    let ori = position_of(&mut fixture, self_bot).orientation;
    let want = 3.0 * std::f32::consts::FRAC_PI_2;
    assert!(
        (ori - want).abs() < 1e-4,
        "stored orientation must normalize to 3π/2 ({want}), got {ori}"
    );
    let own_packets = fixture.drain_packets(self_bot);
    assert!(
        own_packets.iter().any(|packet| matches!(
            packet,
            crate::world::Outgoing::Packet { opcode, .. } if *opcode == SMSG_MONSTER_MOVE
        )),
        "a connected self-bot must receive SMSG_MONSTER_MOVE facing update on its own session"
    );
}

/// A chaser that arrives facing away from its victim is turned to it (`SetInFront`); one already
/// facing it is left as it is.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `ChaseMovementGenerator::HandleFinalizedMovement`
#[tokio::test]
async fn an_arriving_chaser_turns_to_face_its_victim() {
    let mut fixture = TestMap::new();
    let victim = fixture.spawn_player(|p| p.position.x = 2.0);
    let chaser = fixture.spawn_creature(|c| c.position.orientation = std::f32::consts::PI);
    super::motion_state::set_in_front(fixture.map(), chaser, victim);
    let o = position_of(&mut fixture, chaser).orientation;
    assert!(
        o.abs() < 1e-3 || (o - std::f32::consts::TAU).abs() < 1e-3,
        "faces +x: {o}"
    );
}

/// An onlooker sees a near teleport as one `MSG_MOVE_TELEPORT` hop of the unit it already knows —
/// never a destroy and re-create, which would drop its target on the mover (a healer watching a
/// tank sit on a bench).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendTeleportPacket` (:10661-10664,
/// `SendMessageToSetExcept(moveUpdateTeleport, player)`)
#[tokio::test]
async fn an_onlooker_sees_a_near_teleport_as_a_hop() {
    use wire::opcodes::{MSG_MOVE_TELEPORT, SMSG_DESTROY_OBJECT};
    let mut fixture = TestMap::new();
    let tank = fixture.spawn_player(|_| {});
    let healer = fixture.spawn_player(|p| p.position.x = 2.0);
    fixture.map().refresh(healer);
    let _ = fixture.drain_packets(healer);
    let bench = crate::entities::Position {
        y: 2.0,
        ..position_of(&mut fixture, tank)
    };

    fixture.map().teleport_player(tank, bench);

    let seen = fixture.drain_packets(healer);
    let hop = seen.iter().find_map(|packet| match packet {
        crate::world::Outgoing::Packet { opcode, body } if *opcode == MSG_MOVE_TELEPORT => {
            Some(body.clone())
        }
        _ => None,
    });
    let hop = hop.expect("the onlooker is shown the hop");
    let mut packed = Vec::new();
    wire::write_packed_guid(tank.raw(), &mut packed);
    assert_eq!(
        hop.get(..packed.len()),
        Some(&packed[..]),
        "the mover's packed guid"
    );
    assert!(
        !seen.iter().any(|packet| matches!(
            packet,
            crate::world::Outgoing::Packet { opcode, .. } if *opcode == SMSG_DESTROY_OBJECT
        )),
        "the onlooker keeps the mover (and its target on it)"
    );
}

/// The end of a flight puts the rider on the destination node itself, not on the last waypoint of
/// the path (here 10 yd short of it), with a teleport the client is told about.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::OnTaxiFlightEnd` (:17270-17274,
/// `TeleportTo(GetMap()->GetId(), destination->x, destination->y, destination->z, …)`)
#[tokio::test]
async fn a_landing_rider_is_put_on_the_destination_node() {
    use super::taxi_state;
    use wire::opcodes::MSG_MOVE_TELEPORT_ACK;
    const CHARGER_ENTRY: u32 = 14_565;
    const CHARGER_DISPLAY: u32 = 14_584;
    const FLIGHT_PATH: u32 = 27_998;
    let mut charger = self_aura(SUMMON_CHARGER, AURA_MOUNTED);
    charger.misc_value = [i32::try_from(CHARGER_ENTRY).unwrap_or(0), 0, 0];
    let mut fixture = TestMap::new()
        .with_creature_displays([(CHARGER_ENTRY, CHARGER_DISPLAY)])
        .with_spells([charger])
        .with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, 1);
            dbc.push_map(0, 0, false);
            dbc.push_taxi_node(1, 0, (1.0, 0.0, 0.0), [1, 1]);
            dbc.push_taxi_node(2, 0, (310.0, 0.0, 0.0), [1, 1]);
            dbc.push_taxi_path(1, 1, 2, 500);
            for i in 0..4_u16 {
                dbc.push_taxi_path_node(1, u32::from(i), 0, (f32::from(i) * 100.0, 0.0, 0.0));
            }
        });
    let rider = fixture.spawn_player(|p| p.race = 1);
    fixture.map().reapply_stored_auras(
        rider,
        &[crate::entities::StoredAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            spell: SUMMON_CHARGER,
            caster: rider.raw(),
            rolled: [0, 0, 0],
            remaining_ms: crate::entities::StoredAura::PERMANENT,
            loaded: None,
        }],
    );
    taxi_state::activate_taxi_by_spell(fixture.map(), rider, vec![1, 2], FLIGHT_PATH).await;
    let _ = fixture.drain_packets(rider);

    fixture
        .map()
        .tick_taxi_flights(super::Instant::now() + std::time::Duration::from_secs(3_600));

    assert!(
        !fixture
            .map()
            .sim
            .transport
            .taxi_flights
            .contains_key(&rider),
        "landed"
    );
    let at = position_of(&mut fixture, rider);
    assert_eq!((at.x, at.y, at.z), (310.0, 0.0, 0.0), "on the node");
    assert!(fixture.sent_opcodes(rider).contains(&MSG_MOVE_TELEPORT_ACK));
}

/// A ghost whose released body lies at `corpse_at`, its reclaim delay already served, standing at
/// `ghost_at`.
fn released_ghost(
    fixture: &mut TestMap,
    class: u8,
    corpse_at: (f32, f32, f32),
    ghost_at: (f32, f32, f32),
) -> ObjectGuid {
    use crate::entities::PLAYER_FLAGS_GHOST;
    let player = fixture.spawn_player(|p| {
        p.class = class;
        p.max_health = 1_000;
        p.max_power = 1_000;
        p.health = 1;
        p.power = 0;
        p.player_flags |= PLAYER_FLAGS_GHOST;
    });
    let map = fixture.map();
    let Some(Entity::Player(snapshot)) = map.sim.map.get(player) else {
        unreachable!("just spawned");
    };
    let mut body_at = snapshot.position;
    (body_at.x, body_at.y, body_at.z) = corpse_at;
    let corpse = map.player_corpse_snapshot(snapshot, body_at);
    map.sim.corpse.corpses.insert(player, corpse);
    let map_id = map.sim.map_id;
    if let Some(Entity::Player(p)) = map.sim.map.get_mut(player) {
        p.corpse = Some((map_id, corpse_at.0, corpse_at.1, corpse_at.2));
        (p.position.x, p.position.y, p.position.z) = ghost_at;
    }
    let _ = fixture.drain_packets(player);
    player
}

/// `(health, power, still a ghost)`.
fn vitals(fixture: &mut TestMap, who: ObjectGuid) -> (u32, u32, bool) {
    match fixture.map().sim.map.get(who) {
        Some(Entity::Player(p)) => (p.health, p.power, p.is_ghost()),
        _ => unreachable!("the player is on the map"),
    }
}

/// Reclaiming a corpse inside a battleground brings the player back at full health and mana;
/// everywhere else it is half.
///
/// upstream: classic/src/game/Handlers/MiscHandler.cpp `HandleReclaimCorpseOpcode` (:631,
/// `ResurrectPlayer(InBattleGround() ? 1.0f : 0.5f)`)
#[tokio::test]
async fn a_battleground_corpse_reclaim_restores_everything() {
    let mut fixture = TestMap::new().with_map_id(489, 1);
    let mage = released_ghost(&mut fixture, 8, (0.0, 0.0, 0.0), (5.0, 0.0, 0.0));
    resurrect_ops::reclaim_corpse(fixture.map(), mage);
    assert_eq!(vitals(&mut fixture, mage), (1_000, 1_000, false));

    let mut fixture = TestMap::new();
    let mage = released_ghost(&mut fixture, 8, (0.0, 0.0, 0.0), (5.0, 0.0, 0.0));
    resurrect_ops::reclaim_corpse(fixture.map(), mage);
    assert_eq!(vitals(&mut fixture, mage), (500, 500, false));
}

/// Whether `owner`'s released body is gone and a bones object lies where it was.
fn body_became_bones(fixture: &mut TestMap, owner: ObjectGuid) -> bool {
    let corpse = &fixture.map().sim.corpse;
    !corpse.corpses.contains_key(&owner) && corpse.bones.len() == 1
}

/// Every way back to life after a release ends in `SpawnCorpseBones`: the released body becomes
/// bones (with `Death.Bones.World` on, the default), not a vanished corpse — an accepted
/// resurrection, a Soulstone self-res, and a GM `.revive` alike.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ResurrectUsingRequestDataFinish`
/// (:18941), classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSelfResurrect` (:4966),
/// classic/src/game/Chat/Level3.cpp `ChatHandler::HandleReviveCommand` (:3291) — each
/// `SpawnCorpseBones()` → `ObjectAccessor::ConvertCorpseForPlayer`
#[tokio::test]
async fn a_released_body_turns_to_bones_however_its_owner_returns() {
    let mut fixture = TestMap::new();
    let accepted = released_ghost(&mut fixture, 8, (0.0, 0.0, 0.0), (20.0, 0.0, 0.0));
    let priest = fixture.spawn_player(|_| {});
    let at = position_of(&mut fixture, accepted);
    fixture.map().sim.resurrect_requests.insert(
        accepted,
        super::ResurrectRequest {
            caster: priest,
            position: at,
            health: 300,
            mana: 300,
        },
    );
    resurrect_ops::resurrect_response(fixture.map(), accepted, priest, true);
    assert!(
        body_became_bones(&mut fixture, accepted),
        "an accepted resurrection"
    );

    let mut fixture = TestMap::new();
    let soulstoned = released_ghost(&mut fixture, 9, (0.0, 0.0, 0.0), (0.0, 0.0, 0.0));
    resurrect_ops::self_resurrect(fixture.map(), soulstoned, 20, 0);
    assert!(
        body_became_bones(&mut fixture, soulstoned),
        "a self-resurrection"
    );

    let mut fixture = TestMap::new();
    let revived = released_ghost(&mut fixture, 1, (0.0, 0.0, 0.0), (20.0, 0.0, 0.0));
    fixture.map().revive_player(revived, false);
    assert!(body_became_bones(&mut fixture, revived), "a GM revive");
}

/// A body lying on another map is still turned to bones when its owner comes back to life here:
/// `ConvertCorpseForPlayer` finds the corpse globally, so the map holding it is told.
///
/// upstream: classic/src/game/Globals/ObjectAccessor.cpp `ObjectAccessor::ConvertCorpseForPlayer`
#[tokio::test]
async fn a_body_on_another_map_is_converted_there() {
    const DEADMINES: u32 = 36;
    let mut fixture = TestMap::new();
    let ghost = fixture.spawn_player(|p| {
        p.max_health = 1_000;
        p.health = 1;
        p.player_flags |= crate::entities::PLAYER_FLAGS_GHOST;
        p.corpse = Some((DEADMINES, 1.0, 2.0, 3.0));
    });
    let _ = fixture.drain_world_commands();

    fixture.map().revive_player(ghost, false);

    assert!(
        fixture
            .drain_world_commands()
            .iter()
            .any(|command| matches!(
                command,
                super::WorldCommand::ConvertCorpseForPlayer { owner, map }
                    if *owner == ghost && *map == DEADMINES
            )),
        "the map holding the body is told to convert it"
    );
}

/// The reclaim radius is a 3D 39 yd plus both objects' combat reach (the player's 1.5, the
/// corpse's 0): a ghost on a ledge straight above its body is too far, while one 40 yd away on the
/// level is inside the reach-padded radius.
///
/// upstream: classic/src/game/Handlers/MiscHandler.cpp `HandleReclaimCorpseOpcode` (:627,
/// `IsWithinDistInMap(GetPlayer(), CORPSE_RECLAIM_RADIUS, true)`) →
/// classic/src/game/Entities/Object.cpp `WorldObject::_IsWithinDist` (:1361-1367)
#[tokio::test]
async fn the_corpse_reclaim_radius_is_three_dimensional_and_reach_padded() {
    let mut fixture = TestMap::new();
    let on_the_ledge = released_ghost(&mut fixture, 8, (0.0, 0.0, 0.0), (0.0, 0.0, 60.0));
    resurrect_ops::reclaim_corpse(fixture.map(), on_the_ledge);
    assert!(
        vitals(&mut fixture, on_the_ledge).2,
        "60 yd overhead is out of reach"
    );

    let mut fixture = TestMap::new();
    let at_the_edge = released_ghost(&mut fixture, 8, (0.0, 0.0, 0.0), (40.0, 0.0, 0.0));
    resurrect_ops::reclaim_corpse(fixture.map(), at_the_edge);
    assert!(
        !vitals(&mut fixture, at_the_edge).2,
        "40 yd is inside 39 + the player's 1.5 reach"
    );
}

/// A script polling a third party's death reads the death state, not health: a released ghost
/// keeps 1 health but is not alive, as `Unit::IsAlive` (`m_deathState == ALIVE`) says.
///
/// upstream: classic/src/game/Entities/Unit.h `Unit::IsAlive`
#[tokio::test]
async fn a_script_sees_a_released_ghost_as_dead() {
    let mut fixture = TestMap::new();
    let ghost = fixture.spawn_player(|p| {
        p.health = 1;
        p.player_flags |= crate::entities::PLAYER_FLAGS_GHOST;
    });
    let living = fixture.spawn_player(|_| {});
    let observer = fixture.spawn_creature(|_| {});

    let ctx = super::ScriptCtx::new(fixture.map(), observer);

    assert!(!ctx.unit_alive(ghost), "a released ghost is dead");
    assert!(ctx.unit_alive(living));
}

/// What a [`SelfKiller`] heard, in order.
#[derive(Debug, PartialEq, Eq)]
enum DeathHeard {
    Died(ObjectGuid),
    Killed(ObjectGuid),
}

/// A creature script that, on notify `1`, kills `victim` (itself when `None`) from inside the hook,
/// and records every death hook it is handed.
struct SelfKiller {
    victim: Option<ObjectGuid>,
    heard: std::sync::Arc<parking_lot::Mutex<Vec<DeathHeard>>>,
}

impl crate::scripts::CreatureScript for SelfKiller {
    fn on_notify(&mut self, ctx: &mut super::ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == 1 {
            let me = ctx.me();
            ctx.instakill(self.victim.unwrap_or(me));
        }
    }

    fn just_died(&mut self, _ctx: &mut super::ScriptCtx<'_>, killer: ObjectGuid) {
        self.heard.lock().push(DeathHeard::Died(killer));
    }

    fn killed_unit(&mut self, _ctx: &mut super::ScriptCtx<'_>, victim: ObjectGuid) {
        self.heard.lock().push(DeathHeard::Killed(victim));
    }
}

/// A creature that kills itself from inside one of its own hooks (a Quiet Suicide cast from its
/// gossip, a Damaged Necrotic Shard dealing itself the killing quarter from inside its `SpellHit`)
/// still hears its own `JustDied` — and its `KilledUnit`, being its own killer — once that hook
/// returns. Upstream calls both synchronously; a checked-out script cannot be re-entered, so the
/// engine used to drop them.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::Kill` (`ai->KilledUnit(victim)`) and
/// `Unit::JustKilledCreature` (`victim->AI()->JustDied(killer)`)
#[tokio::test]
async fn a_creature_that_kills_itself_inside_a_hook_hears_its_own_death() {
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let mut fixture = TestMap::new();
    let creature = fixture.spawn_creature(|_| {});
    fixture.map().sim.scripts.creatures.insert(
        creature,
        Box::new(SelfKiller {
            victim: None,
            heard: std::sync::Arc::clone(&heard),
        }),
    );

    fixture
        .map()
        .dispatch_script(creature, |script, ctx| script.on_notify(ctx, creature, 1));

    assert_eq!(
        *heard.lock(),
        vec![DeathHeard::Killed(creature), DeathHeard::Died(creature)],
        "both death hooks arrive once the killing hook returns, in the order they fired"
    );
    assert!(fixture.map().sim.scripts.deferred_death_hooks.is_empty());
}

/// A creature landing a killing blow from inside its own hook hears its `KilledUnit` once that hook
/// returns. upstream: classic/src/game/Entities/Unit.cpp `Unit::Kill` (`ai->KilledUnit(victim)`).
#[tokio::test]
async fn a_killing_blow_landed_inside_a_hook_reaches_the_killers_killed_unit() {
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let mut fixture = TestMap::new();
    let victim = fixture.spawn_creature(|c| c.position.x = 3.0);
    let killer = fixture.spawn_creature(|_| {});
    fixture.map().sim.scripts.creatures.insert(
        killer,
        Box::new(SelfKiller {
            victim: Some(victim),
            heard: std::sync::Arc::clone(&heard),
        }),
    );

    fixture
        .map()
        .dispatch_script(killer, |script, ctx| script.on_notify(ctx, killer, 1));

    assert_eq!(*heard.lock(), vec![DeathHeard::Killed(victim)]);
}

/// The killer hears its kill before the victim hears its own death: `Unit::Kill` runs the
/// killer's `KilledUnit` among the killer's actions, and only then the victim's, whose
/// `JustKilledCreature` calls `JustDied`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::Kill` (`ai->KilledUnit(victim)`, :1127,
/// before `JustKilledCreature`, :1196) and `Unit::JustKilledCreature`
/// (`victim->AI()->JustDied(killer)`, :1361)
#[tokio::test]
async fn the_killer_hears_its_kill_before_the_victim_hears_its_death() {
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let mut fixture = TestMap::new();
    let victim = fixture.spawn_creature(|c| c.position.x = 3.0);
    let killer = fixture.spawn_creature(|_| {});
    for creature in [victim, killer] {
        fixture.map().sim.scripts.creatures.insert(
            creature,
            Box::new(SelfKiller {
                victim: None,
                heard: std::sync::Arc::clone(&heard),
            }),
        );
    }

    fixture.map().instakill(victim, killer);

    assert_eq!(
        *heard.lock(),
        vec![DeathHeard::Killed(victim), DeathHeard::Died(killer)]
    );
}

/// A creature script whose `JustDied` records whether the dying creature still carries `spell`.
struct AuraWitness {
    spell: u32,
    saw: std::sync::Arc<parking_lot::Mutex<Option<bool>>>,
}

impl crate::scripts::CreatureScript for AuraWitness {
    fn just_died(&mut self, ctx: &mut super::ScriptCtx<'_>, _killer: ObjectGuid) {
        *self.saw.lock() = Some(ctx.has_aura(self.spell));
    }
}

/// A dying creature's `JustDied` still sees its own auras: `Unit::JustKilledCreature` informs the
/// victim's AI before `SetDeathState(JUST_DIED)` runs `RemoveAllAurasOnDeath`, and only then are
/// they gone.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::JustKilledCreature`
/// (`victim->AI()->JustDied(killer)` before `victim->SetDeathState(JUST_DIED)`) and
/// `Unit::SetDeathState` (`RemoveAllAurasOnDeath`)
#[tokio::test]
async fn a_dying_creatures_just_died_still_sees_its_own_auras() {
    /// `SPELL_AURA_DUMMY`.
    const AURA_DUMMY: u32 = 4;
    const MARK: u32 = 90_002;
    let saw = std::sync::Arc::new(parking_lot::Mutex::new(None));
    let mut fixture = TestMap::new().with_spells([self_aura(MARK, AURA_DUMMY)]);
    let victim = fixture.spawn_creature(|c| c.position.x = 3.0);
    let killer = fixture.spawn_creature(|_| {});
    super::aura_state::add_aura(fixture.map(), victim, MARK);
    assert!(holds_aura(&mut fixture, victim, MARK));
    fixture.map().sim.scripts.creatures.insert(
        victim,
        Box::new(AuraWitness {
            spell: MARK,
            saw: std::sync::Arc::clone(&saw),
        }),
    );

    fixture.map().instakill(victim, killer);

    assert_eq!(
        *saw.lock(),
        Some(true),
        "JustDied ran before the auras went"
    );
    assert!(
        !holds_aura(&mut fixture, victim, MARK),
        "the death still strips them"
    );
}

/// A player bot has no client to send `CMSG_ZONEUPDATE`, so the server names its zone from the
/// terrain on the one-second zone clock, as upstream does for every player: a bot moved into a new
/// zone reads that zone (a bot drifted into Stormwind used to keep reading the zone it logged in
/// with, so it was never in a capital). A real player's zone stays the client's to send.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::Update` (the `m_zoneUpdateTimer` block)
#[tokio::test]
async fn a_bot_learns_its_zone_from_the_terrain() {
    let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_area(1, 0));
    fixture.map().sim.height = area_one_terrain("bot-zone");
    let at = |p: &mut crate::entities::Player| {
        p.position.x = -20.0;
        p.position.y = -20.0;
        p.position.z = 0.0;
        p.position.zone = 12;
    };
    let bot = fixture.spawn_player(|p| {
        at(p);
        p.is_bot = true;
    });
    let human = fixture.spawn_player(at);
    fixture.map().tick_area_updates();
    let zone = |fixture: &mut TestMap, who| match fixture.map().sim.map.get(who) {
        Some(Entity::Player(p)) => p.position.zone,
        _ => 0,
    };
    assert_eq!(zone(&mut fixture, bot), 1, "the bot now stands in zone 1");
    assert_eq!(
        zone(&mut fixture, human),
        12,
        "a client's zone is the client's to send"
    );
}

/// On the tick a bot is relocated into a capital its recorded zone still names the zone it came
/// from (the zone clock runs once a second), and that tick is the one its purpose is picked on: the
/// capital test reads the terrain under it as well, so the bot starts a town visit there.
#[tokio::test]
async fn a_bot_relocated_into_a_capital_is_in_it_before_the_zone_clock_runs() {
    /// `AREA_FLAG_CAPITAL`.
    const CAPITAL: u16 = 0x0100;
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_area(1, 0);
        dbc.set_area_flags(1, CAPITAL);
    });
    fixture.map().sim.height = area_one_terrain("bot-capital");
    let bot = fixture.spawn_player(|p| {
        p.position.x = -20.0;
        p.position.y = -20.0;
        p.position.z = 0.0;
        p.position.zone = 12;
        p.is_bot = true;
    });
    // The bot's own tile is resident, as its movement and spawn keep it.
    assert_eq!(fixture.map().area_at(-20.0, -20.0, 0.0), Some(1));
    assert!(fixture.map().sim.bot_in_capital(bot.raw()));
}

/// A killer script whose `KilledUnit` has the slain unit cast `spell` at itself on the killer's
/// behalf, the way Emeriss plants a Putrid Mushroom on each player she kills.
struct VictimCaster {
    spell: u32,
}

impl crate::scripts::CreatureScript for VictimCaster {
    fn killed_unit(&mut self, ctx: &mut super::ScriptCtx<'_>, victim: ObjectGuid) {
        let me = ctx.me();
        ctx.creature_cast_triggered_for_at_self(victim, self.spell, me);
    }
}

/// A slain player is still alive when its killer's `KilledUnit` runs: `Unit::Kill` zeroes the
/// health, calls `KilledUnit`, and only then runs `SetDeathState(JUST_DIED)`, and `IsAlive` reads
/// the death state. So a triggered cast the victim makes from that hook, of a spell without
/// `SPELL_ATTR_ALLOW_CAST_WHILE_DEAD` (Emeriss's Putrid Mushroom, 24904), goes off rather than
/// being refused `SPELL_FAILED_CASTER_DEAD`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::Kill` (`SetHealth(0)` :1121,
/// `ai->KilledUnit(victim)` :1127, `SetDeathState(JUST_DIED)` :1168),
/// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (`!m_caster->IsAlive()` →
/// `SPELL_FAILED_CASTER_DEAD`),
/// `classic/src/game/AI/ScriptDevAI/scripts/world/bosses_emerald_dragons.cpp`
/// `boss_emerissAI::KilledUnit`
#[tokio::test]
async fn a_slain_players_cast_from_its_killers_killed_unit_goes_off() {
    const MUSHROOM: u32 = 900_095;
    let mut spell = crate::spells::SpellTemplate::test_zeroed();
    spell.id = MUSHROOM;
    spell.effect = [3, 0, 0]; // SPELL_EFFECT_DUMMY
    spell.implicit_target_a = [crate::spells::TARGET_UNIT_CASTER, 0, 0];
    spell.spell_visual = 1; // the clients are sent its SMSG_SPELL_GO
    let mut fixture = TestMap::new().with_spells([spell]);
    let victim = fixture.spawn_player(|p| p.position.x = 3.0);
    let killer = fixture.spawn_creature(|_| {});
    fixture
        .map()
        .sim
        .scripts
        .creatures
        .insert(killer, Box::new(VictimCaster { spell: MUSHROOM }));
    let _ = fixture.drain_packets(victim);

    fixture.map().instakill(victim, killer);

    assert!(
        fixture.sent_opcodes(victim).contains(&wire::SMSG_SPELL_GO),
        "the victim's triggered cast goes off from inside the killer's KilledUnit"
    );
    assert!(
        matches!(fixture.map().sim.map.get(victim), Some(Entity::Player(p)) if p.is_dead()),
        "and the victim then dies"
    );
}

/// A player's regenerated mana reaches everyone who sees him, not his own client alone: the
/// party's frames and every onlooker read the same `UNIT_FIELD_POWER1` he does. Live (R13 run12):
/// the party saw a drinking priest's mana bar stand at 70% for minutes while the server had him
/// full. upstream: classic/src/game/Entities/Unit.cpp `Unit::SetPower` (a public update field).
#[tokio::test]
async fn regenerated_mana_reaches_the_players_who_see_it() {
    let mut fixture = TestMap::new();
    let priest = fixture.spawn_player(|p| {
        p.class = 5;
        p.max_power = 1_760;
        p.power = 1_000;
        p.stats.spirit = 40;
    });
    let onlooker = fixture.spawn_player(|p| p.position.x += 5.0);
    let _ = fixture.drain_packets(priest);
    let _ = fixture.drain_packets(onlooker);

    fixture.map().regenerate_players();

    let mana = match fixture.map().sim.map.get(priest) {
        Some(Entity::Player(p)) => p.power,
        _ => 0,
    };
    assert!(mana > 1_000, "arrange: the priest regenerated ({mana})");
    let (opcode, body) = crate::update::power_update_of(priest, 0, mana);
    let heard = |packets: Vec<super::Outgoing>| {
        packets.iter().any(|packet| {
            matches!(packet, super::Outgoing::Packet { opcode: o, body: b }
                if *o == opcode && *b == body)
        })
    };
    assert!(
        heard(fixture.drain_packets(priest)),
        "the priest hears his mana"
    );
    assert!(
        heard(fixture.drain_packets(onlooker)),
        "and so does the player beside him"
    );
}

/// A map tick never blocks on the world actor for the followable masters: it asks, carries on, and
/// takes the answer on a later tick. A copy parked on the actor while the actor waited on the copy
/// deadlocked the two, and every map behind them (live R13 run14, read off a core).
#[cfg(feature = "playerbots")]
#[tokio::test]
async fn a_map_polls_for_the_masters_and_never_blocks_on_the_world_actor() {
    use crate::bot_host::MapAccess as _;
    let mut fixture = TestMap::new();
    fixture.map().refresh_cross_map_masters();
    fixture.map().refresh_cross_map_masters();
    let mut asks = fixture.drain_world_commands();
    assert_eq!(asks.len(), 1, "one question stands at a time");
    let Some(super::WorldCommand::BotMasterInfos { reply }) = asks.pop() else {
        panic!("the map asked the actor for the masters");
    };
    let row = super::social_state::BotMasterInfoRow {
        guid: 7,
        map_id: 0,
        instance_id: 0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        is_bot: false,
    };
    reply.send(vec![row]).expect("the map still waits");
    fixture.map().refresh_cross_map_masters();
    assert!(fixture.map().sim.bot_mirror.masters.contains_key(&7));
    assert_eq!(fixture.drain_world_commands().len(), 1, "and it asks again");
}
