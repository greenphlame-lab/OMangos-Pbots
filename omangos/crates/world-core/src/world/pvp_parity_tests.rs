//! PvP parity pins: battleground rules (Alterac Valley reinforcements and premature finish,
//! Warsong Gulch flag handling, the spirit-healer resurrection wave), honor, duels, the defense
//! channels and the outdoor-PvP capture points.

use shared::ObjectGuid;
use tokio::time::Instant;

use super::DurabilityLoss;
use super::battlegrounds::{BgMode, BgState};
use super::harness::TestMap;
use crate::bg_wsg;

/// Alterac Valley.
const ALTERAC_VALLEY: u32 = 30;

/// An Alterac Valley instance past its start-delay warmup (`STATUS_IN_PROGRESS`).
fn running_av() -> TestMap {
    let mut fixture = TestMap::new().with_map_id(ALTERAC_VALLEY, 1);
    fixture
        .map()
        .with_battleground(|bg, _| bg.shared.warmup = None);
    fixture
}

/// A team's remaining Alterac Valley reinforcements.
fn av_reinforcements(fixture: &mut TestMap, team: bg_wsg::Team) -> u32 {
    fixture
        .map()
        .with_battleground(|bg, _| {
            let BgState { mode, .. } = bg;
            let BgMode::Av(av) = mode else {
                unreachable!("the fixture was built on map 30")
            };
            av.game.reinforcements(team)
        })
        .expect("the fixture was built on a battleground map")
}

/// Upstream takes an Alterac Valley reinforcement only for a death with a responsible player — a
/// player (or player-controlled) killer, or the victim itself (fall, drowning). A player killed by
/// a creature (a tower guard, a captain, Drek'Thar) costs his team nothing.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::Kill` (:1027 `responsiblePlayer`, :1181
/// `if (responsiblePlayer) bg->HandleKillPlayer(..)`) → classic/src/game/BattleGround/
/// BattleGroundAV.cpp `BattleGroundAV::HandleKillPlayer` (`UpdateScore(team, -1)`).
#[tokio::test]
async fn an_av_death_to_a_creature_costs_no_reinforcement_but_a_pvp_death_does() {
    // Arrange: an alliance player, a horde player and an NPC guard on a running AV.
    let mut fixture = running_av();
    let alliance = fixture.spawn_player(|player| player.race = 1);
    let horde = fixture.spawn_player(|player| player.race = 2);
    let guard = fixture.spawn_creature(|_| {});
    let before = av_reinforcements(&mut fixture, bg_wsg::Team::Alliance);

    // Act: the guard lands the killing blow.
    fixture
        .map()
        .handle_lethal_blow(alliance, guard, true, DurabilityLoss::No, Instant::now());

    // Assert: no reinforcement lost.
    assert_eq!(
        av_reinforcements(&mut fixture, bg_wsg::Team::Alliance),
        before,
        "a death to a creature has no responsible player and costs nothing"
    );

    // Act: revive, and this time the horde player kills him.
    let second = fixture.spawn_player(|player| player.race = 1);
    fixture
        .map()
        .handle_lethal_blow(second, horde, true, DurabilityLoss::No, Instant::now());

    // Assert: a PvP death costs one.
    assert_eq!(
        av_reinforcements(&mut fixture, bg_wsg::Team::Alliance),
        before - 1,
        "a PvP death costs the victim's team one reinforcement"
    );
}

/// A self-inflicted death (falling, drowning) has the victim as its own responsible player, so it
/// still costs a reinforcement. upstream: classic/src/game/Entities/Player.cpp
/// `Player::EnvironmentalDamage` → `DealDamage(this, this, ..)`.
#[tokio::test]
async fn an_av_environmental_death_still_costs_a_reinforcement() {
    let mut fixture = running_av();
    let alliance = fixture.spawn_player(|player| player.race = 1);
    let before = av_reinforcements(&mut fixture, bg_wsg::Team::Alliance);

    fixture
        .map()
        .handle_lethal_blow(alliance, alliance, true, DurabilityLoss::No, Instant::now());

    assert_eq!(
        av_reinforcements(&mut fixture, bg_wsg::Team::Alliance),
        before - 1
    );
}

/// Seats `player` on `team` in the battleground roster (the `m_players` count that drives the
/// premature-finish countdown).
fn seat(fixture: &mut TestMap, player: ObjectGuid, team: bg_wsg::Team) {
    fixture.map().with_battleground(|bg, _| {
        bg.shared.roster.insert(
            player,
            super::battlegrounds::BgRosterPlayer {
                team,
                queue_slot: 0,
                client_instance_id: 1,
            },
        );
    });
}

/// Ticks the battleground once with its premature-finish countdown already expired.
fn expire_premature_countdown(fixture: &mut TestMap) {
    fixture.map().with_battleground(|bg, world| {
        let now = Instant::now();
        bg.shared.premature_at = Some(now);
        bg.tick(world, now);
    });
}

/// The decided winner, once the match has ended.
fn decided_winner(fixture: &mut TestMap) -> Option<bg_wsg::Team> {
    fixture
        .map()
        .with_battleground(|bg, _| {
            assert!(bg.shared.end_at.is_some(), "the match has ended");
            bg.shared.winner
        })
        .expect("a battleground map")
}

/// Alterac Valley overrides `GetPrematureWinner`: the side with more reinforcements wins a premature
/// finish, and the roster count only breaks a tie. Here the alliance is outnumbered (1 vs 2) but
/// holds more reinforcements, so it wins.
///
/// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp `BattleGroundAV::GetPrematureWinner`
/// (:936-948), reached from `BattleGround::Update` (BattleGround.cpp:324).
#[tokio::test]
async fn an_av_premature_finish_goes_to_the_side_with_more_reinforcements() {
    // Arrange: alliance 1 player / full reinforcements; horde 2 players / 100 fewer.
    let mut fixture = running_av();
    let alliance = fixture.spawn_player(|player| player.race = 1);
    let horde_a = fixture.spawn_player(|player| player.race = 2);
    let horde_b = fixture.spawn_player(|player| player.race = 2);
    seat(&mut fixture, alliance, bg_wsg::Team::Alliance);
    seat(&mut fixture, horde_a, bg_wsg::Team::Horde);
    seat(&mut fixture, horde_b, bg_wsg::Team::Horde);
    fixture.map().with_battleground(|bg, _| {
        let BgMode::Av(av) = &mut bg.mode else {
            unreachable!("map 30")
        };
        let _ = av.game.update_score(bg_wsg::Team::Horde, -100);
    });

    // Act
    expire_premature_countdown(&mut fixture);

    // Assert
    assert_eq!(
        decided_winner(&mut fixture),
        Some(bg_wsg::Team::Alliance),
        "reinforcements decide an AV premature finish, not the player count"
    );
}

/// Warsong Gulch overrides `GetPrematureWinner` with the capture count.
///
/// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp `BattleGroundWS::GetPrematureWinner`
/// (:577-589).
#[tokio::test]
async fn a_wsg_premature_finish_goes_to_the_side_with_more_captures() {
    // Arrange: one alliance capture; horde outnumbers the alliance 2 to 1.
    let mut fixture = TestMap::new().with_map_id(489, 1);
    fixture
        .map()
        .with_battleground(|bg, _| bg.shared.warmup = None);
    let alliance = fixture.spawn_player(|player| player.race = 1);
    let horde_a = fixture.spawn_player(|player| player.race = 2);
    let horde_b = fixture.spawn_player(|player| player.race = 2);
    seat(&mut fixture, alliance, bg_wsg::Team::Alliance);
    seat(&mut fixture, horde_a, bg_wsg::Team::Horde);
    seat(&mut fixture, horde_b, bg_wsg::Team::Horde);
    fixture.map().with_battleground(|bg, world| {
        let BgState { shared, mode } = bg;
        let BgMode::Wsg(wsg) = mode else {
            unreachable!("map 489")
        };
        let taken = wsg
            .game
            .touch_flag(alliance, bg_wsg::Team::Alliance, bg_wsg::Team::Horde);
        wsg.apply_events(shared, world, alliance, taken);
        let capped = wsg.game.try_capture(alliance, bg_wsg::Team::Alliance);
        wsg.apply_events(shared, world, alliance, capped);
    });

    // Act
    expire_premature_countdown(&mut fixture);

    // Assert
    assert_eq!(
        decided_winner(&mut fixture),
        Some(bg_wsg::Team::Alliance),
        "captures decide a WSG premature finish, not the player count"
    );
}

/// A premature finish ends the match through the mode's own `EndBattleGround`, so Alterac Valley
/// still pays its end-of-match bonuses (surviving towers, living captains, held graveyards and
/// mines). An untouched AV leaves the alliance four standing bunkers: 4 x 2 bonus kills.
///
/// upstream: classic/src/game/BattleGround/BattleGround.cpp:324 `EndBattleGround(
/// GetPrematureWinner())` — virtual, so classic/src/game/BattleGround/BattleGroundAV.cpp
/// `BattleGroundAV::EndBattleGround` (:367-419) runs its bonus loop first.
#[tokio::test]
async fn an_av_premature_finish_still_pays_the_end_of_match_bonuses() {
    // Arrange: a single alliance player, below the 20-a-side minimum.
    let mut fixture = running_av();
    let stormpike = fixture.spawn_player(|player| player.race = 1);
    seat(&mut fixture, stormpike, bg_wsg::Team::Alliance);

    // Act
    expire_premature_countdown(&mut fixture);

    // Assert
    let bonus = fixture
        .map()
        .with_battleground(|bg, _| {
            bg.shared
                .scores
                .get(&stormpike)
                .map_or(0, |score| score.bonus_honor)
        })
        .expect("a battleground map");
    assert!(
        bonus > 0,
        "the surviving-tower bonus is paid on a premature finish too"
    );
}

/// `creature_template` 13116 / 13117. upstream: `BG_NPC_SPIRIT_GUIDE_ALLIANCE` / `_HORDE`.
const ALLIANCE_SPIRIT_GUIDE: u32 = 13116;
const HORDE_SPIRIT_GUIDE: u32 = 13117;

/// A released ghost of `race` standing at `(x, 0, 0)`.
fn spawn_ghost(fixture: &mut TestMap, race: u8, x: f32) -> ObjectGuid {
    fixture.spawn_player(|player| {
        player.race = race;
        player.position.x = x;
        player.health = 1;
        // Ghost (8326)'s `SPELL_AURA_GHOST` sets both: the player flag and `UNIT_VIS_FLAG_GHOST`,
        // which Spirit Heal's `SPELL_ATTR_EX3_ONLY_ON_GHOSTS` reads in `Spell::CheckTarget`.
        player.player_flags |= crate::entities::PLAYER_FLAGS_GHOST;
        player.vis_flags |= 0x01;
    })
}

/// `Waiting to Resurrect`, `Spirit Heal Channel` and `Spirit Heal`. upstream: battlegrounds.cpp.
const WAITING_TO_RESURRECT: u32 = 2584;
const SPIRIT_HEAL_CHANNEL: u32 = 22_011;
const SPIRIT_HEAL: u32 = 22_012;
/// The alliance and horde player (and spirit guide) faction templates of the spirit-heal fixture.
const ALLIANCE_TEMPLATE: u32 = 1;
const HORDE_TEMPLATE: u32 = 2;

/// The three spirit-guide spells, as `spell_template` carries them (the fields the engine reads).
fn spirit_heal_spells() -> [crate::spells::SpellTemplate; 3] {
    use crate::spells::SpellTemplate;
    /// `SPELL_EFFECT_APPLY_AURA` / `SPELL_EFFECT_SPIRIT_HEAL`.
    const APPLY_AURA: i32 = 6;
    const EFFECT_SPIRIT_HEAL: i32 = 117;
    /// `SPELL_AURA_DUMMY` / `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
    const AURA_DUMMY: u32 = 4;
    const AURA_PERIODIC_TRIGGER: u32 = 23;
    let mut waiting = SpellTemplate::test_zeroed();
    waiting.id = WAITING_TO_RESURRECT;
    waiting.attributes = 0x0080_0100;
    waiting.attributes_ex3 = 0x0010_0000;
    waiting.aura_interrupt_flags = 0x0008_0000;
    waiting.duration_index = 21;
    waiting.effect = [APPLY_AURA, 0, 0];
    waiting.apply_aura = [AURA_DUMMY, 0, 0];
    waiting.implicit_target_a = [1, 0, 0];
    let mut channel = SpellTemplate::test_zeroed();
    channel.id = SPIRIT_HEAL_CHANNEL;
    channel.attributes = 0x0000_0100;
    channel.attributes_ex = 0x0000_0040;
    channel.channel_interrupt_flags = 8;
    channel.duration_index = 9;
    channel.effect = [APPLY_AURA, 0, 0];
    channel.apply_aura = [AURA_PERIODIC_TRIGGER, 0, 0];
    channel.implicit_target_a = [1, 0, 0];
    channel.amplitude = [30_000, 0, 0];
    channel.effect_trigger_spell = [SPIRIT_HEAL, 0, 0];
    let mut heal = SpellTemplate::test_zeroed();
    heal.id = SPIRIT_HEAL;
    heal.attributes_ex2 = 0x0000_0001;
    heal.attributes_ex3 = 0x0000_1000;
    heal.targets = 0x0000_0400;
    heal.max_affected_targets = 10;
    heal.effect = [EFFECT_SPIRIT_HEAL, 0, 0];
    heal.base_points = [99, 0, 0];
    heal.base_dice = [1, 0, 0];
    heal.implicit_target_a = [18, 0, 0];
    heal.implicit_target_b = [31, 0, 0];
    heal.radius_index = [9, 0, 0];
    [waiting, channel, heal]
}

/// A battleground `map` past its warmup, carrying the spirit-guide spells and the DBC rows they
/// read: the battleground map row, the 30 s / infinite durations, the 20 yd radius, and an
/// alliance and a horde faction template for the two races.
fn spirit_heal_map(map: u32) -> TestMap {
    let mut fixture = TestMap::new()
        .with_map_id(map, 1)
        .with_dbc(|dbc| {
            dbc.push_map(map, 3, true);
            dbc.push_spell_radius(9, 20.0);
            for (index, duration) in [(9, 30_000_i32), (21, -1)] {
                dbc.spell_durations.rows.push(
                    wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                        id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(index),
                        duration,
                        duration_per_level: 0,
                        max_duration: duration,
                    },
                );
            }
            dbc.push_faction_template(ALLIANCE_TEMPLATE, 10, 0b01, 0b01, 0b10);
            dbc.push_faction_template(HORDE_TEMPLATE, 20, 0b10, 0b10, 0b01);
            dbc.push_race(1, 0, 0, ALLIANCE_TEMPLATE);
            dbc.push_race(2, 0, 0, HORDE_TEMPLATE);
        })
        .with_spells(spirit_heal_spells());
    fixture
        .map()
        .with_battleground(|bg, _| bg.shared.warmup = None);
    fixture
}

/// Whether `who` holds the Waiting to Resurrect (2584) aura.
fn is_waiting(fixture: &mut TestMap, who: ObjectGuid) -> bool {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(who)
        .iter()
        .any(|aura| aura.spell == WAITING_TO_RESURRECT)
}

/// A spirit guide of `entry` at `(x, 0, 0)`, registered as a spawn so a spawn event can retire it.
fn spawn_guide(fixture: &mut TestMap, entry: u32, x: f32) -> ObjectGuid {
    let guide = fixture.spawn_creature(|creature| {
        creature.entry = entry;
        creature.position.x = x;
        // `creature_template` 13116/13117 `NpcFlags` 64 (`UNIT_NPC_FLAG_SPIRITGUIDE`).
        creature.npc_flags = 0x40;
        creature.faction = if entry == HORDE_SPIRIT_GUIDE {
            HORDE_TEMPLATE
        } else {
            ALLIANCE_TEMPLATE
        };
    });
    fixture
        .map()
        .sim
        .spawns
        .creature_guids
        .insert(guide.counter(), guide);
    fixture
        .map()
        .sim
        .scripts
        .creatures
        .insert(guide, Box::new(QueueingGuide));
    guide
}

/// Stands in for the content crate's `npc_spirit_guide` gossip hello, which this crate cannot
/// name: the player casts Waiting to Resurrect on themselves.
/// upstream: `battlegrounds.cpp` `GossipHello_npc_spirit_guide` (:99-103)
struct QueueingGuide;

impl crate::scripts::CreatureScript for QueueingGuide {
    fn on_gossip_hello(&mut self, ctx: &mut super::ScriptCtx<'_>, player: ObjectGuid) -> bool {
        ctx.creature_cast_triggered(player, player, WAITING_TO_RESURRECT);
        true
    }
}

/// Queues `ghost` at `guide` (`CMSG_AREA_SPIRIT_HEALER_QUEUE` → the guide's gossip hello →
/// Waiting to Resurrect).
fn queue_at(fixture: &mut TestMap, guide: ObjectGuid, ghost: ObjectGuid) {
    fixture.map().with_battleground(|_, world| {
        super::battlegrounds::bg_spirit_healer_queue(world, ghost, guide);
    });
}

/// `CMSG_AREA_SPIRIT_HEALER_QUEUE` names the unit to queue at: a guid that is not on the map, or
/// a creature offering no spirit service, queues nothing, even when that creature's script would.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleAreaSpiritHealerQueueOpcode` (:629-636 — `GetCreature(guid)`,
/// `isSpiritService()`, then `OnGossipHello`)
#[tokio::test]
async fn the_spirit_healer_queue_needs_a_spirit_service_unit() {
    let mut fixture = spirit_heal_map(489);
    let guide = spawn_guide(&mut fixture, ALLIANCE_SPIRIT_GUIDE, 0.0);
    let impostor = spawn_guide(&mut fixture, ALLIANCE_SPIRIT_GUIDE, 1.0);
    if let Some(crate::entities::Entity::Creature(creature)) =
        fixture.map().sim.map.get_mut(impostor)
    {
        creature.npc_flags = 0;
    }
    let ghost = spawn_ghost(&mut fixture, 1, 5.0);

    queue_at(&mut fixture, ObjectGuid::from_raw(0xDEAD), ghost);
    let after_unknown = is_waiting(&mut fixture, ghost);
    queue_at(&mut fixture, impostor, ghost);
    let after_impostor = is_waiting(&mut fixture, ghost);
    queue_at(&mut fixture, guide, ghost);

    assert!(!after_unknown, "an unknown guid queues nothing");
    assert!(!after_impostor, "nor does a unit without spirit service");
    assert!(
        is_waiting(&mut fixture, ghost),
        "the guide queues the ghost"
    );
}

/// Every player the drained self-commands revive (the plugin-gated path) or that is alive again
/// (the direct path).
fn revived(fixture: &mut TestMap, candidates: &[ObjectGuid]) -> Vec<ObjectGuid> {
    let deferred = deferred_revives(fixture);
    candidates
        .iter()
        .copied()
        .filter(|&guid| {
            let alive = matches!(
                fixture.map().sim.map.get(guid),
                Some(crate::entities::Entity::Player(p)) if !p.is_dead()
            );
            alive || deferred.contains(&guid)
        })
        .collect()
}

/// The players whose revive was deferred to the plugin gate (`MapCommand::ReviveGhost`).
#[cfg(feature = "plugins")]
fn deferred_revives(fixture: &mut TestMap) -> Vec<ObjectGuid> {
    fixture
        .drain_self_commands()
        .into_iter()
        .filter_map(|command| match command {
            super::MapCommand::ReviveGhost { player, .. } => Some(player),
            _ => None,
        })
        .collect()
}

/// Without the plugin gate the revive lands at once, so nothing is deferred.
#[cfg(not(feature = "plugins"))]
fn deferred_revives(_fixture: &mut TestMap) -> Vec<ObjectGuid> {
    Vec::new()
}

/// Every player the drained self-commands send back to a graveyard.
fn repopped(commands: &[super::MapCommand]) -> Vec<ObjectGuid> {
    commands
        .iter()
        .filter_map(|command| match command {
            super::MapCommand::RepopAtGraveyard { player } => Some(*player),
            _ => None,
        })
        .collect()
}

/// The Spirit Heal (22012) a guide's channel pulses only reaches ghosts within 20 yd of that guide
/// (radius index 9) and friendly to it, and only those still Waiting to Resurrect (2584). A ghost
/// that queued and walked off, or a ghost of the other faction, is not revived in place.
///
/// The pulse is the guide's own Spirit Heal Channel (22011): its periodic trigger fires Spirit
/// Heal (22012) 30 s after the channel began.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSpiritHeal` (:5461-5478);
/// `spell_template` 22011 (`SPELL_AURA_PERIODIC_TRIGGER_SPELL`, amplitude 30000, trigger 22012)
/// and 22012 (effect 117, targets 18/31, radius index 9).
#[tokio::test]
async fn the_spirit_heal_pulse_revives_only_waiting_ghosts_beside_a_friendly_guide() {
    // Arrange: one alliance guide at the origin; an alliance ghost beside it, an alliance ghost
    // that queued and walked 100 yd away, a horde ghost beside the alliance guide, and an alliance
    // ghost beside it that never queued.
    let mut fixture = spirit_heal_map(489);
    let guide = spawn_guide(&mut fixture, ALLIANCE_SPIRIT_GUIDE, 0.0);
    let beside = spawn_ghost(&mut fixture, 1, 5.0);
    let wandered = spawn_ghost(&mut fixture, 1, 100.0);
    let enemy = spawn_ghost(&mut fixture, 2, 5.0);
    let unqueued = spawn_ghost(&mut fixture, 1, 6.0);
    for ghost in [beside, wandered, enemy] {
        queue_at(&mut fixture, guide, ghost);
    }
    let _ = fixture.drain_self_commands();
    // The guide's AI starts its channel (`npc_spirit_guideAI::UpdateAI`).
    super::cast_state::execute_cast(
        fixture.map(),
        guide,
        SPIRIT_HEAL_CHANNEL,
        guide,
        0,
        None,
        None,
        false,
    );

    // Act: before the channel's tick nothing happens; at 30 s its Spirit Heal lands.
    let start = Instant::now();
    super::aura_state::process_auras(fixture.map(), start + std::time::Duration::from_secs(29));
    assert!(
        revived(&mut fixture, &[beside]).is_empty(),
        "nobody is revived before the guide's channel ticks"
    );
    super::aura_state::process_auras(fixture.map(), start + std::time::Duration::from_secs(31));

    // Assert
    assert_eq!(
        revived(&mut fixture, &[beside, wandered, enemy, unqueued]),
        vec![beside],
        "only the waiting ghost within 20 yd of a friendly guide is resurrected"
    );
    assert!(
        is_waiting(&mut fixture, wandered),
        "a ghost that walked off keeps waiting (the 2584 aura does not lapse on movement)"
    );
}

/// Queueing at a spirit guide puts the real Waiting to Resurrect aura (2584) on the ghost — its
/// buff — and cancelling that aura is opting out: the next Spirit Heal passes the ghost by.
///
/// upstream: classic/src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp
/// `GossipHello_npc_spirit_guide` (:99-103, `CastSpell(pPlayer, SPELL_WAITING_TO_RESURRECT)` —
/// "players who cancel this aura don't want a resurrection") and
/// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSpiritHeal` (`!HasAura(2584)` → return)
#[tokio::test]
async fn waiting_to_resurrect_is_a_real_aura_and_cancelling_it_opts_out() {
    // Arrange
    let mut fixture = spirit_heal_map(489);
    let guide = spawn_guide(&mut fixture, ALLIANCE_SPIRIT_GUIDE, 0.0);
    let stays = spawn_ghost(&mut fixture, 1, 5.0);
    let cancels = spawn_ghost(&mut fixture, 1, 6.0);
    queue_at(&mut fixture, guide, stays);
    queue_at(&mut fixture, guide, cancels);
    assert!(is_waiting(&mut fixture, stays), "queueing applies 2584");
    super::aura_state::remove_aura(fixture.map(), cancels, WAITING_TO_RESURRECT);
    let _ = fixture.drain_self_commands();

    // Act: the guide's Spirit Heal.
    super::cast_state::execute_cast(
        fixture.map(),
        guide,
        SPIRIT_HEAL,
        guide,
        0,
        None,
        None,
        true,
    );

    // Assert
    assert_eq!(revived(&mut fixture, &[stays, cancels]), vec![stays]);
}

/// A resurrected player is no longer Waiting to Resurrect: the death-persistent 2584 aura comes off
/// on the way back to life, so it neither shows on a living player nor queues their next death.
/// See `docs/porting/UPSTREAM_BUGS.md` (Waiting to Resurrect outlives the resurrection).
#[cfg(not(feature = "plugins"))]
#[tokio::test]
async fn a_spirit_healed_ghost_is_no_longer_waiting_to_resurrect() {
    // Arrange
    let mut fixture = spirit_heal_map(489);
    let guide = spawn_guide(&mut fixture, ALLIANCE_SPIRIT_GUIDE, 0.0);
    let ghost = spawn_ghost(&mut fixture, 1, 5.0);
    queue_at(&mut fixture, guide, ghost);

    // Act
    super::cast_state::execute_cast(
        fixture.map(),
        guide,
        SPIRIT_HEAL,
        guide,
        0,
        None,
        None,
        true,
    );

    // Assert
    assert_eq!(
        revived(&mut fixture, &[ghost]),
        vec![ghost],
        "arrange: revived"
    );
    assert!(!is_waiting(&mut fixture, ghost));
}

/// `SMSG_AREA_SPIRIT_HEALER_TIME` reports the queried guide's OWN channel: the time left on its
/// current Spirit Heal Channel, or 0 when it is not channeling. Two guides that started their
/// channels at different moments answer differently.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SendAreaSpiritHealerQueryOpcode`
/// (:2700-2709 — `GetCurrentSpell(CURRENT_CHANNELED_SPELL)->GetCastedTime()`)
#[tokio::test]
async fn the_spirit_healer_time_is_the_queried_guides_own_channel() {
    // Arrange: one guide 10 s into its channel, one 25 s in, one idle.
    let mut fixture = spirit_heal_map(489);
    let early = spawn_guide(&mut fixture, ALLIANCE_SPIRIT_GUIDE, 0.0);
    let late = spawn_guide(&mut fixture, ALLIANCE_SPIRIT_GUIDE, 50.0);
    let idle = spawn_guide(&mut fixture, ALLIANCE_SPIRIT_GUIDE, 100.0);
    let asker = spawn_ghost(&mut fixture, 1, 5.0);
    let now = Instant::now();
    for (guide, left) in [(early, 20_u64), (late, 5)] {
        fixture.map().sim.cast.channels.insert(
            guide,
            super::cast_state::SpellChannel {
                spell: SPIRIT_HEAL_CHANNEL,
                target: guide,
                ends_at: now + std::time::Duration::from_secs(left),
                interrupt_flags: 0,
                pushback: false,
                pushbacks: 0,
                triggered: false,
                struck: Vec::new(),
                quest_targets: Vec::new(),
                finish: None,
            },
        );
    }
    fixture.drain_packets(asker);

    // Act
    let mut answer = |guide: ObjectGuid| {
        fixture.map().with_battleground(|_, world| {
            super::battlegrounds::bg_spirit_healer_query(world, asker, guide);
        });
        fixture
            .drain_packets(asker)
            .into_iter()
            .find_map(|out| match out {
                super::Outgoing::Packet { opcode, body }
                    if opcode == wire::SMSG_AREA_SPIRIT_HEALER_TIME =>
                {
                    Some(u32::from_le_bytes(body.get(8..12)?.try_into().ok()?))
                }
                _ => None,
            })
    };
    let (early_ms, late_ms, idle_ms) = (answer(early), answer(late), answer(idle));

    // Assert
    let early_ms = early_ms.expect("the early guide answers");
    let late_ms = late_ms.expect("the late guide answers");
    assert!(
        (19_000..=20_000).contains(&early_ms),
        "the early guide has ~20 s left, got {early_ms}"
    );
    assert!(
        (4_000..=5_000).contains(&late_ms),
        "the late guide has ~5 s left, got {late_ms}"
    );
    assert_eq!(idle_ms, Some(0), "an idle guide reports 0");
}

/// A spirit guide leaving the field repops every ghost Waiting to Resurrect within 20 yd of it to
/// another graveyard — an assaulted node's guide must not leave its queue to be revived in place.
///
/// upstream: classic/src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp
/// `npc_spirit_guideAI::CorpseRemoved` (:77-96).
#[tokio::test]
async fn a_despawning_spirit_guide_repops_its_waiting_ghosts() {
    // Arrange
    let mut fixture = spirit_heal_map(529);
    let guide = spawn_guide(&mut fixture, HORDE_SPIRIT_GUIDE, 0.0);
    let waiting = spawn_ghost(&mut fixture, 2, 5.0);
    let _not_queued = spawn_ghost(&mut fixture, 2, 5.0);
    let far = spawn_ghost(&mut fixture, 2, 60.0);
    for ghost in [waiting, far] {
        queue_at(&mut fixture, guide, ghost);
    }
    let _ = fixture.drain_self_commands();

    // Act: the node is assaulted and the guide's event is retired.
    fixture.map().deactivate_creature(guide.counter());

    // Assert
    let commands = fixture.drain_self_commands();
    assert_eq!(
        repopped(&commands),
        vec![waiting],
        "only the waiting ghost within 20 yd is sent to another graveyard"
    );
}

/// Records the last AI event a creature received (`0` = none yet).
struct NotifyProbe(std::sync::Arc<std::sync::atomic::AtomicU32>);

impl crate::scripts::CreatureScript for NotifyProbe {
    fn on_notify(&mut self, _ctx: &mut super::ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        self.0.store(event, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Assaulting an Alterac Valley graveyard tells the closest defending spirit guide within 100 yd
/// (`AI_EVENT_CUSTOM_A`), which casts Graveyard Teleport on the ghosts around it before its node
/// event despawns it.
///
/// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp
/// `BattleGroundAV::ProcessPlayerAssaultsPoint` (:704-708).
#[tokio::test]
async fn assaulting_an_av_graveyard_signals_the_defending_spirit_guide() {
    // Arrange: a horde player at an alliance graveyard banner, with the alliance guide 30 yd away
    // and a second alliance guide out of range.
    let mut fixture = running_av();
    let assailant = fixture.spawn_player(|player| player.race = 2);
    let near_guide = spawn_guide(&mut fixture, ALLIANCE_SPIRIT_GUIDE, 30.0);
    let far_guide = spawn_guide(&mut fixture, ALLIANCE_SPIRIT_GUIDE, 300.0);
    let near_seen = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let far_seen = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    fixture.map().sim.scripts.creatures.insert(
        near_guide,
        Box::new(NotifyProbe(std::sync::Arc::clone(&near_seen))),
    );
    fixture.map().sim.scripts.creatures.insert(
        far_guide,
        Box::new(NotifyProbe(std::sync::Arc::clone(&far_seen))),
    );
    let banner = ObjectGuid::from_high_counter(shared::HighGuid::GameObject, 9_999);

    // Act
    fixture.map().with_battleground(|bg, world| {
        let BgState { shared, mode } = bg;
        let BgMode::Av(av) = mode else {
            unreachable!("map 30")
        };
        av.banner_node
            .insert(banner, crate::bg_av::AvNode::StoneheartGrave);
        assert!(av.intercept_go_use(shared, world, assailant, banner));
    });

    // Assert
    assert_eq!(
        near_seen.load(std::sync::atomic::Ordering::Relaxed),
        crate::scripts::AI_EVENT_CUSTOM_A,
        "the closest defending guide is told to teleport its ghosts"
    );
    assert_eq!(
        far_seen.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "a guide beyond 100 yd is not"
    );
}

/// A self-targeted marker aura standing in for a flag-carrier spell (`SPELL_EFFECT_APPLY_AURA`,
/// `SPELL_AURA_DUMMY`), so a pickup lands an aura the test can then take away.
fn carrier_aura(id: u32) -> crate::spells::SpellTemplate {
    let mut spell = crate::spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.effect = [6, 0, 0];
    spell.implicit_target_a = [1, 0, 0];
    spell.apply_aura = [4, 0, 0];
    spell.attributes_ex3 |= crate::spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    spell
}

/// A running Warsong Gulch whose two flag-carrier auras (23333 / 23335) are in the spell store.
fn running_wsg_with_flag_auras() -> TestMap {
    let mut fixture = TestMap::new()
        .with_spells([
            carrier_aura(bg_wsg::SPELL_WARSONG_FLAG),
            carrier_aura(bg_wsg::SPELL_SILVERWING_FLAG),
        ])
        .with_map_id(489, 1);
    fixture
        .map()
        .with_battleground(|bg, _| bg.shared.warmup = None);
    fixture
}

/// Runs `f` against the fixture's Warsong Gulch match.
fn with_wsg<R>(
    fixture: &mut TestMap,
    f: impl FnOnce(
        &mut super::battlegrounds::BgWsg,
        &mut super::battlegrounds::BgShared,
        &mut super::MapState,
    ) -> R,
) -> R {
    fixture
        .map()
        .with_battleground(|bg, world| {
            let BgState { shared, mode } = bg;
            let BgMode::Wsg(wsg) = mode else {
                unreachable!("map 489")
            };
            f(wsg, shared, world)
        })
        .expect("a battleground map")
}

/// Losing the flag-carrier aura for ANY reason — a right-click cancel, Divine Shield or Ice Block
/// purging it — drops the flag: the carrier is cleared, the flag lies on the ground, and the
/// former carrier can no longer capture.
///
/// upstream: classic/src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp
/// `FlagAuraBg::OnApply(apply = false)` → classic/src/game/BattleGround/BattleGroundWS.cpp
/// `BattleGroundWS::HandlePlayerDroppedFlag` (:220-249).
#[tokio::test]
async fn removing_the_wsg_flag_aura_drops_the_flag() {
    // Arrange: an alliance player who took the horde flag off its stand (aura 23333).
    let mut fixture = running_wsg_with_flag_spells();
    let stand = warsong_flag_stand(&mut fixture);
    let alice = fixture.spawn_player(|player| player.race = 1);
    fixture.map().gameobject_use_unchecked(alice, stand);
    assert!(
        fixture
            .map()
            .sim
            .aura
            .book
            .of(alice)
            .iter()
            .any(|aura| aura.spell == bg_wsg::SPELL_WARSONG_FLAG),
        "arrange: the pickup landed the carrier aura"
    );

    // Act: the aura is cancelled (the same removal funnel a Divine Shield purge takes).
    super::aura_state::remove_aura(fixture.map(), alice, bg_wsg::SPELL_WARSONG_FLAG);

    // Assert
    with_wsg(&mut fixture, |wsg, _, _| {
        assert_eq!(
            wsg.game.flag(bg_wsg::Team::Horde),
            bg_wsg::FlagState::OnGround,
            "the flag drops when its aura goes"
        );
        assert!(
            wsg.game
                .try_capture(alice, bg_wsg::Team::Alliance)
                .is_empty(),
            "the former carrier cannot capture"
        );
    });
}

/// A carrier who leaves the match (exit portal, Leave Battleground, logout) while still on the map
/// drops the flag where they stand, exactly like a death: it lies on the ground on its 10 s timer
/// for a teammate to pick up or an enemy to return — it does not go straight home.
///
/// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp `BattleGroundWS::RemovePlayer`
/// (:348-380 — a non-null `player` takes `HandlePlayerDroppedFlag(player)`; only the offline
/// `!player` arm calls `RespawnFlagAtBase`), reached from `BattleGround::RemovePlayerAtLeave` and
/// `BattleGround::EventPlayerLoggedOut` with the player still in the world.
#[tokio::test]
async fn a_wsg_carrier_who_leaves_drops_the_flag_on_the_ground() {
    // Arrange: an alliance player carrying the horde flag.
    let mut fixture = running_wsg_with_flag_auras();
    let alice = fixture.spawn_player(|player| player.race = 1);
    with_wsg(&mut fixture, |wsg, shared, world| {
        let taken = wsg
            .game
            .touch_flag(alice, bg_wsg::Team::Alliance, bg_wsg::Team::Horde);
        wsg.apply_events(shared, world, alice, taken);
    });

    // Act: she leaves the match.
    with_wsg(&mut fixture, |wsg, shared, world| {
        wsg.player_left(shared, world, alice);
    });

    // Assert
    with_wsg(&mut fixture, |wsg, _, _| {
        assert_eq!(
            wsg.game.flag(bg_wsg::Team::Horde),
            bg_wsg::FlagState::OnGround,
            "the flag lies where she left, not back at its base"
        );
    });
}

/// A carrier who loses the flag once the match is over (here: leaving during the end linger) only
/// lets go of it: the carrier is cleared and the carrier aura stripped, but no drop spell summons a
/// flag, nothing is announced, and no ground timer starts. The port dropped the flag exactly as
/// mid-match. Upstream means the same but checks the wrong carrier slot, so its arm never runs:
/// fixed here, see `UPSTREAM_BUGS.md` (WSG end-of-match drop checks the carrier's own flag).
///
/// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp
/// `BattleGroundWS::HandlePlayerDroppedFlag` (:229-236, the `GetStatus() != STATUS_IN_PROGRESS`
/// arm), reached from `BattleGroundWS::RemovePlayer` (:376-377).
#[tokio::test]
async fn a_wsg_carrier_who_loses_the_flag_after_the_match_ends_only_lets_go_of_it() {
    // Arrange: alice (alliance) took the horde flag off its stand and wears its aura; then the
    // match ended.
    let mut fixture = running_wsg_with_flag_spells();
    let stand = warsong_flag_stand(&mut fixture);
    let alice = fixture.spawn_player(|player| player.race = 1);
    let onlooker = fixture.spawn_player(|player| player.race = 2);
    fixture.map().gameobject_use_unchecked(alice, stand);
    let wears = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(alice)
            .iter()
            .any(|aura| aura.spell == bg_wsg::SPELL_WARSONG_FLAG)
    };
    assert!(
        wears(&mut fixture),
        "arrange: the pickup landed the carrier aura"
    );
    fixture
        .map()
        .with_battleground(|bg, _| bg.shared.ended = true);
    let _ = fixture.drain_packets(onlooker);
    let summons = fixture.map().sim.next_summon_counter;

    // Act: she leaves during the end linger.
    with_wsg(&mut fixture, |wsg, shared, world| {
        wsg.player_left(shared, world, alice);
    });

    // Assert
    assert!(!wears(&mut fixture), "the carrier aura is stripped");
    with_wsg(&mut fixture, |wsg, _, _| {
        assert!(
            !wsg.game.is_flag_carrier(alice),
            "she is no longer the carrier"
        );
        assert_eq!(
            wsg.game.flag(bg_wsg::Team::Horde),
            bg_wsg::FlagState::Released,
            "the flag does not fall to the ground"
        );
        assert!(wsg.dropped_flags.is_empty(), "no ground timer starts");
    });
    assert_eq!(
        fixture.map().sim.next_summon_counter,
        summons,
        "no drop spell summons a flag"
    );
    let chat = fixture
        .drain_packets(onlooker)
        .into_iter()
        .filter(|out| {
            matches!(out, crate::world::Outgoing::Packet { opcode, .. }
                if *opcode == wire::opcodes::SMSG_MESSAGECHAT)
        })
        .count();
    assert_eq!(chat, 0, "no drop is announced");
}

/// A Silithus carrier (the silithyst aura on a player in Silithus) whose drop spell is a marker
/// aura, so the test can see whether the drop was cast.
fn silithus_carrier() -> (TestMap, ObjectGuid) {
    let mut fixture = TestMap::new().with_spells([
        carrier_aura(crate::outdoor_pvp::SPELL_SILITHYST),
        carrier_aura(crate::outdoor_pvp::SPELL_SILITHYST_FLAG_DROP),
    ]);
    let carrier = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.zone = crate::outdoor_pvp::ZONE_ID_SILITHUS;
        player.position.x = 100.0;
    });
    super::cast_state::execute_cast(
        fixture.map(),
        carrier,
        crate::outdoor_pvp::SPELL_SILITHYST,
        carrier,
        0,
        None,
        None,
        true,
    );
    (fixture, carrier)
}

/// How many silithyst drops `who` cast (holders of the marker drop aura).
fn silithyst_drops(fixture: &mut TestMap, who: ObjectGuid) -> usize {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(who)
        .iter()
        .filter(|aura| aura.spell == crate::outdoor_pvp::SPELL_SILITHYST_FLAG_DROP)
        .count()
}

/// Losing the silithyst for any reason — an immunity purge, death, a dispel — drops it as a
/// recoverable mound, not only a right-click cancel.
///
/// upstream: classic/src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp
/// `FlagAuraBg::OnApply(apply = false)` (bound to 29519 by `spell_scripts`) →
/// classic/src/game/OutdoorPvP/OutdoorPvPSI.cpp `OutdoorPvPSI::HandleDropFlag`.
#[tokio::test]
async fn losing_the_silithyst_aura_any_way_drops_it() {
    let (mut fixture, carrier) = silithus_carrier();

    // Act: the aura is purged (the removal funnel an Ice Block or a death takes).
    super::aura_state::remove_aura(fixture.map(), carrier, crate::outdoor_pvp::SPELL_SILITHYST);

    assert_eq!(silithyst_drops(&mut fixture, carrier), 1, "the mound drops");
}

/// A right-click cancel drops the silithyst exactly once.
#[tokio::test]
async fn cancelling_the_silithyst_drops_it_once() {
    let (mut fixture, carrier) = silithus_carrier();

    super::aura_state::cancel_aura(fixture.map(), carrier, crate::outdoor_pvp::SPELL_SILITHYST);

    assert_eq!(silithyst_drops(&mut fixture, carrier), 1);
}

/// Whether a gameobject of `entry` stands on the field.
fn object_on_field(fixture: &mut TestMap, entry: u32) -> bool {
    fixture.map().gameobject_by_entry(entry).is_some()
}

/// A capture that does not end the match takes BOTH base flags off the field — the scorer's own
/// too — and brings both back together 23 s later with "The flags are now placed at their
/// bases."; until then neither side can pick anything up.
///
/// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp
/// `BattleGroundWS::ProcessPlayerFlagScoreEvent` (:196-198 `SpawnEvent(WS_EVENT_FLAG_A/H, 0,
/// false)`) and `BattleGroundWS::RespawnFlagAtBase(team, wasCaptured = true)` (:110-121).
#[tokio::test]
async fn a_wsg_capture_takes_both_base_flags_off_the_field_until_the_respawn() {
    // Arrange: both base flags on their stands, an alliance carrier holding the horde flag.
    let mut fixture = running_wsg_with_flag_auras();
    let silverwing = super::battlegrounds::wsg_base_flag_entry(bg_wsg::Team::Alliance);
    let warsong = super::battlegrounds::wsg_base_flag_entry(bg_wsg::Team::Horde);
    for entry in [silverwing, warsong] {
        fixture.spawn_gameobject(|object| object.entry = entry);
    }
    let alice = fixture.spawn_player(|player| player.race = 1);
    with_wsg(&mut fixture, |wsg, shared, world| {
        let taken = wsg
            .game
            .touch_flag(alice, bg_wsg::Team::Alliance, bg_wsg::Team::Horde);
        wsg.apply_events(shared, world, alice, taken);
    });

    // Act: she captures (1-0, the match goes on).
    with_wsg(&mut fixture, |wsg, shared, world| {
        let capped = wsg.game.try_capture(alice, bg_wsg::Team::Alliance);
        wsg.apply_events(shared, world, alice, capped);
    });

    // Assert: neither flag is on the field.
    assert!(
        !object_on_field(&mut fixture, warsong),
        "the captured flag is held back"
    );
    assert!(
        !object_on_field(&mut fixture, silverwing),
        "the scorer's own flag leaves its stand too"
    );

    // Act: the 23 s respawn timer runs out.
    with_wsg(&mut fixture, |wsg, _, world| {
        for (_, at) in &mut wsg.flag_respawn_at {
            *at = Instant::now();
        }
        wsg.respawn_pending_flags(world, Instant::now());
    });

    // Assert: both come back together.
    assert!(object_on_field(&mut fixture, warsong));
    assert!(object_on_field(&mut fixture, silverwing));
}

/// Warsong Gulch's two base flags are off the field through the start countdown and come up with
/// the gates; a flag clicked before then does nothing.
///
/// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp `BattleGroundWS::Reset` (:509-512,
/// `m_activeEvents[WS_EVENT_FLAG_A/H] = BG_EVENT_NONE`), `BattleGroundWS::StartingEventOpenDoors`
/// (:74-76, `SpawnEvent(WS_EVENT_FLAG_A/H, 0, true)`) and `BattleGroundWS::HandlePlayerClickedOnFlag`
/// (:333-345, the `STATUS_IN_PROGRESS` gate).
#[tokio::test]
async fn wsg_base_flags_sit_out_the_warmup() {
    // Arrange: a fresh WSG in its warmup, both base flags spawned from the DB.
    let mut fixture = TestMap::new()
        .with_spells([
            carrier_aura(bg_wsg::SPELL_WARSONG_FLAG),
            carrier_aura(bg_wsg::SPELL_SILVERWING_FLAG),
        ])
        .with_map_id(489, 1);
    let silverwing = super::battlegrounds::wsg_base_flag_entry(bg_wsg::Team::Alliance);
    let warsong = super::battlegrounds::wsg_base_flag_entry(bg_wsg::Team::Horde);
    fixture.spawn_gameobject(|object| object.entry = silverwing);
    let warsong_stand = fixture.spawn_gameobject(|object| {
        object.entry = warsong;
        object.go_type = GO_TYPE_FLAGSTAND;
        object.data[1] = HORDE_FLAG_CLICK;
    });
    let alice = fixture.spawn_player(|player| player.race = 1);

    // Act: the map finishes loading.
    fixture
        .map()
        .with_battleground(super::battlegrounds::BgState::setup_warmup_field);

    // Assert: neither flag stands during the countdown.
    assert!(!object_on_field(&mut fixture, silverwing));
    assert!(!object_on_field(&mut fixture, warsong));

    // Act: she clicks the horde flag during the countdown anyway (a stale client object).
    fixture.map().gameobject_use_unchecked(alice, warsong_stand);
    with_wsg(&mut fixture, |wsg, _, _| {
        assert_eq!(
            wsg.game.flag(bg_wsg::Team::Horde),
            bg_wsg::FlagState::OnBase,
            "no pickup before the gates open"
        );
    });

    // Act: the gates open.
    fixture.map().with_battleground(|bg, world| {
        bg.tick(
            world,
            Instant::now() + super::battlegrounds::BG_WARMUP + std::time::Duration::from_secs(1),
        );
    });

    // Assert: both flags come up with the gates.
    assert!(object_on_field(&mut fixture, silverwing));
    assert!(object_on_field(&mut fixture, warsong));
}

/// A level-60 player of `race` at `(x, 0, 0)`.
fn spawn_level_60(fixture: &mut TestMap, race: u8, x: f32) -> ObjectGuid {
    fixture.spawn_player(|player| {
        player.race = race;
        player.level = 60;
        player.position.x = x;
    })
}

/// A player's honor standing.
fn honor_of(fixture: &mut TestMap, who: ObjectGuid) -> crate::honor::HonorState {
    match fixture.map().sim.map.get(who) {
        Some(crate::entities::Entity::Player(player)) => player.honor,
        _ => crate::honor::HonorState::default(),
    }
}

/// The repeat-kill falloff counts only TODAY's kills of the victim: ten kills yesterday leave a
/// kill today paying full honor (and counting as an HK).
///
/// upstream: classic/src/game/Tools/Formulas.h `MaNGOS::Honor::HonorableKillPoints` (:221-231 —
/// `CalculateTotalKills(victim, today, today)`), classic/src/game/Entities/Player.cpp
/// `Player::CalculateTotalKills` (:6596-6624, the `date` window).
#[tokio::test]
async fn the_honor_falloff_forgives_a_victim_at_the_day_boundary() {
    // Arrange: the killer killed this victim ten times yesterday.
    let mut fixture = TestMap::new();
    let killer = spawn_level_60(&mut fixture, 1, 0.0);
    let victim = spawn_level_60(&mut fixture, 2, 1.0);
    let yesterday = super::honor_day_today() - 1;
    for _ in 0..10 {
        victim_kills_of(&mut fixture, killer).record(yesterday, victim.counter());
    }

    // Act
    fixture
        .map()
        .award_honorable_kill(killer, victim, super::HonorShare::Group);

    // Assert
    let honor = honor_of(&mut fixture, killer);
    assert_eq!(
        honor.lifetime_hk, 1,
        "today's first kill of the victim is an HK"
    );
    assert!(honor.this_week_cp > 0.0, "and pays honor");
    assert_eq!(
        victim_kills_of(&mut fixture, killer).count(super::honor_day_today(), victim.counter()),
        1,
        "the count restarts for today"
    );
}

/// The repeat-kill falloff is tallied on the killer, not on the map, so a fresh map instance (the
/// next battleground match, a zone transfer) still remembers today's kills of a victim and pays
/// less for each one.
///
/// upstream: `Player::CalculateTotalKills` reads the killer's own `m_honorCP`, which is not
/// per-map.
#[tokio::test]
async fn the_honor_falloff_follows_the_killer_to_a_new_map() {
    // Arrange: the killer has already killed this victim four times today on another map.
    let mut fixture = TestMap::new();
    let killer = spawn_level_60(&mut fixture, 1, 0.0);
    let victim = spawn_level_60(&mut fixture, 2, 1.0);
    let today = super::honor_day_today();
    for _ in 0..4 {
        victim_kills_of(&mut fixture, killer).record(today, victim.counter());
    }
    let fresh_points = crate::honor::honorable_kill_points(60, 0.0, 60, 0.0, 0, 0, 1);
    let fifth_points = crate::honor::honorable_kill_points(60, 0.0, 60, 0.0, 0, 4, 1);

    // Act
    fixture
        .map()
        .award_honorable_kill(killer, victim, super::HonorShare::KillerOnly);

    // Assert
    let honor = honor_of(&mut fixture, killer);
    assert!(fifth_points < fresh_points);
    assert!(
        (honor.this_week_cp - fifth_points * fixture.map().sim.config.rate.honor).abs() < 0.01,
        "the fifth kill pays the reduced amount, got {}",
        honor.this_week_cp
    );
    assert_eq!(
        victim_kills_of(&mut fixture, killer).count(today, victim.counter()),
        5
    );
}

/// The killer's today-per-victim kill tally.
fn victim_kills_of(fixture: &mut TestMap, who: ObjectGuid) -> &mut crate::honor::TodayVictimKills {
    match fixture.map().sim.map.get_mut(who) {
        Some(crate::entities::Entity::Player(player)) => &mut player.honor_victim_kills,
        _ => panic!("not a player"),
    }
}

/// The victim-rank word of every `SMSG_PVP_CREDIT` sent to `who`.
fn pvp_credit_ranks(fixture: &mut TestMap, who: ObjectGuid) -> Vec<u32> {
    fixture
        .drain_packets(who)
        .into_iter()
        .filter_map(|out| match out {
            super::Outgoing::Packet { opcode, body } if opcode == wire::SMSG_PVP_CREDIT => {
                Some(u32::from_le_bytes(body.get(12..16)?.try_into().ok()?))
            }
            _ => None,
        })
        .collect()
}

/// Killing a racial leader credits honor with the leader's fixed rank 19 in the packet.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::AddHonorCP` (:6712-6716 —
/// `if (((Creature*)victim)->IsRacialLeader()) data << uint32(19);`).
#[tokio::test]
async fn a_racial_leader_kill_credits_victim_rank_19() {
    let mut fixture = TestMap::new();
    let killer = spawn_level_60(&mut fixture, 2, 0.0);
    let leader = fixture.spawn_creature(|unit| {
        unit.racial_leader = true;
        unit.level = 63;
        unit.position.x = 1.0;
    });
    fixture.drain_packets(killer);

    fixture
        .map()
        .award_creature_kill_honor(killer, leader, super::HonorShare::Group);

    assert_eq!(pvp_credit_ranks(&mut fixture, killer), vec![19]);
}

/// The Honor tab's "Today" and "Yesterday" are date buckets: the first award after midnight moves
/// yesterday's honorable kills and contribution into "Yesterday" and starts "Today" over.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::AddHonorCP` (:6725 `UpdateHonor()`)
/// → `Player::UpdateHonor` (:6453-6572 — today/yesterday rebuilt from the dated `m_honorCP` log
/// by `itr->date == today` / `== yesterday`).
#[tokio::test]
async fn the_honor_today_counters_roll_into_yesterday_at_midnight() {
    // Arrange: a killer whose live counters were last touched yesterday.
    let mut fixture = TestMap::new();
    let killer = spawn_level_60(&mut fixture, 1, 0.0);
    let victim = spawn_level_60(&mut fixture, 2, 1.0);
    let today = super::honor_day_today();
    if let Some(crate::entities::Entity::Player(p)) = fixture.map().sim.map.get_mut(killer) {
        p.honor.today_day = today - 1;
        p.honor.today_hk = 5;
        p.honor.today_dk = 2;
        p.honor.today_cp = 100.0;
        p.honor.yesterday_kills = 40;
        p.honor.yesterday_cp = 900.0;
    }

    // Act: the first kill of the new day.
    fixture
        .map()
        .award_honorable_kill(killer, victim, super::HonorShare::Group);

    // Assert
    let honor = honor_of(&mut fixture, killer);
    assert_eq!(honor.yesterday_kills, 5, "yesterday is what was today");
    assert!(
        (honor.yesterday_cp - 100.0).abs() < f32::EPSILON,
        "with its contribution"
    );
    assert_eq!(honor.today_hk, 1, "today starts over with this kill");
    assert_eq!(honor.today_dk, 0);
    assert_eq!(honor.today_day, today);
}

/// Only LIVING groupmates near the kill count toward the honor split and get paid; a member lying
/// dead (not yet released) is neither. The killer counts toward the split while in range, alive or
/// dead, but is paid only alive.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::GetDataForXPAtKill` (:619-646 —
/// `if (!member || !member->IsAlive()) continue;`) and `RewardGroupAtKill_helper` (:1485-1489 —
/// `if (pGroupGuy->IsAlive()) pGroupGuy->RewardHonor(pVictim, count);`).
#[tokio::test]
async fn a_dead_groupmate_neither_shares_nor_receives_kill_honor() {
    // Arrange: the killer and two groupmates beside the victim; one groupmate lies dead.
    let mut fixture = TestMap::new();
    let killer = spawn_level_60(&mut fixture, 1, 0.0);
    let alive_mate = spawn_level_60(&mut fixture, 1, 2.0);
    let dead_mate = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.position.x = 3.0;
        player.health = 0;
    });
    let victim = spawn_level_60(&mut fixture, 2, 1.0);
    let roster = |others: [ObjectGuid; 2]| others.to_vec();
    fixture
        .map()
        .sim
        .group_rosters
        .insert(killer, roster([alive_mate, dead_mate]));

    // Act
    fixture
        .map()
        .award_honorable_kill(killer, victim, super::HonorShare::Group);

    // Assert: a two-way split (killer + the living mate), and nothing for the corpse.
    let two_way = crate::honor::honorable_kill_points(60, 0.0, 60, 0.0, 0, 0, 2);
    assert!(two_way > 0.0, "arrange: the kill is worth honor");
    for who in [killer, alive_mate] {
        let honor = honor_of(&mut fixture, who);
        assert!(
            (honor.this_week_cp - two_way).abs() < f32::EPSILON,
            "each living member gets points/2 ({two_way}), got {}",
            honor.this_week_cp
        );
    }
    let corpse = honor_of(&mut fixture, dead_mate);
    assert!(
        corpse.this_week_cp.abs() < f32::EPSILON,
        "a dead groupmate is not paid"
    );
    assert_eq!(corpse.lifetime_hk, 0, "nor credited the kill");
}

/// A civilian's dishonorable kill is charged to every living groupmate near the kill (each by its
/// own level), not only to the one who landed the blow.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::Kill` (:1088-1097
/// `tapperGroup->RewardGroupAtKill(victim, tapper)`) → classic/src/game/Groups/Group.cpp
/// `RewardGroupAtKill_helper` (`RewardHonor`) → classic/src/game/Entities/Player.cpp
/// `Player::RewardHonor` (:6640-6646 — `if (cVictim->IsCivilianForTarget(this))
/// AddHonorCP(DishonorableKillPoints(GetLevel()), DISHONORABLE, cVictim)`).
#[tokio::test]
async fn a_civilian_kill_dishonors_every_nearby_groupmate() {
    /// The townsfolk's faction template, and the raiders' — mutually hostile.
    const TOWNSFOLK: u32 = 11;
    const RAIDER: u32 = 21;
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_faction_template(TOWNSFOLK, 10, 0b01, 0b01, 0b10);
        dbc.push_faction_template(RAIDER, 20, 0b10, 0b10, 0b01);
        dbc.push_race(2, 0, 0, RAIDER);
    });
    let killer = spawn_level_60(&mut fixture, 2, 0.0);
    let mate = spawn_level_60(&mut fixture, 2, 2.0);
    fixture.map().sim.group_rosters.insert(killer, vec![mate]);
    let civilian = fixture.spawn_creature(|unit| {
        unit.civilian = true;
        unit.faction = TOWNSFOLK;
        unit.level = 5;
        unit.position.x = 1.0;
        // PvP-enabled, as `UpdateEntry` leaves an `ASSIST_PLAYERS` town faction's creature.
        unit.unit_flags |= crate::entities::UNIT_FLAG_PVP;
    });

    // Act
    fixture
        .map()
        .award_creature_kill_honor(killer, civilian, super::HonorShare::Group);

    // Assert
    assert_eq!(
        honor_of(&mut fixture, killer).lifetime_dk,
        1,
        "the killer takes the dishonorable kill"
    );
    assert_eq!(
        honor_of(&mut fixture, mate).lifetime_dk,
        1,
        "so does the groupmate beside them"
    );
}

/// `CMSG_SPIRIT_HEALER_ACTIVATE` is the spirit HEALER's service only: a battleground spirit guide
/// (`UNIT_NPC_FLAG_SPIRITGUIDE`) answers it with nothing — its ghosts wait for the Spirit Heal wave
/// instead of taking the sickness resurrect on the spot.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleSpiritHealerActivateOpcode`
/// (`GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_SPIRITHEALER)`).
#[tokio::test]
async fn the_spirit_healer_activate_opcode_serves_only_a_spirit_healer() {
    /// A faction template friendly to the player.
    const TEMPLATE: u32 = 35;
    /// `UNIT_NPC_FLAG_SPIRITHEALER` / `UNIT_NPC_FLAG_SPIRITGUIDE`.
    const SPIRITHEALER: u32 = 0x20;
    const SPIRITGUIDE: u32 = 0x40;
    /// `CREATURE_TYPE_FLAG_VISIBLE_TO_GHOSTS`.
    const VISIBLE_TO_GHOSTS: u32 = 0x0000_0002;
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_race(1, 49, 50, TEMPLATE);
        dbc.push_faction_template(TEMPLATE, 10, 0b01, 0b01, 0);
        dbc.push_map(0, 0, false);
    });
    let ghost = fixture.spawn_player(|p| {
        p.race = 1;
        p.health = 0;
        p.player_flags |= crate::entities::PLAYER_FLAGS_GHOST;
    });
    let spawn_npc = |fixture: &mut TestMap, flags: u32| {
        fixture.spawn_creature(|c| {
            c.faction = TEMPLATE;
            c.npc_flags = flags;
            c.type_flags = VISIBLE_TO_GHOSTS;
            c.position.x = 1.0;
        })
    };
    let guide = spawn_npc(&mut fixture, SPIRITGUIDE);
    let healer = spawn_npc(&mut fixture, SPIRITHEALER);
    let dead = |fixture: &mut TestMap| {
        matches!(
            fixture.map().sim.map.get(ghost),
            Some(crate::entities::Entity::Player(p)) if p.is_dead()
        )
    };

    // Act / Assert: the guide refuses…
    super::resurrect_ops::spirit_healer_activate(fixture.map(), ghost, guide).await;
    assert!(
        dead(&mut fixture),
        "a spirit guide does not answer the opcode"
    );

    // …the healer serves.
    super::resurrect_ops::spirit_healer_activate(fixture.map(), ghost, healer).await;
    assert!(!dead(&mut fixture), "a spirit healer resurrects the ghost");
}

/// Runs `f` against the fixture's Alterac Valley match.
fn with_av<R>(
    fixture: &mut TestMap,
    f: impl FnOnce(
        &mut super::battlegrounds::BgAv,
        &mut super::battlegrounds::BgShared,
        &mut super::MapState,
    ) -> R,
) -> R {
    fixture
        .map()
        .with_battleground(|bg, world| {
            let BgState { shared, mode } = bg;
            let BgMode::Av(av) = mode else {
                unreachable!("the fixture was built on map 30")
            };
            f(av, shared, world)
        })
        .expect("the fixture was built on a battleground map")
}

/// Once a premature finish has decided Alterac Valley, the match's own timers stop: a tower whose
/// assault timer runs out during the scoreboard linger is not destroyed, costs its owner no
/// reinforcements and pays nothing.
///
/// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp `BattleGroundAV::Update` (:298-299
/// `if (GetStatus() != STATUS_IN_PROGRESS) return;` ahead of the mine and node loops), with
/// classic/src/game/BattleGround/BattleGround.cpp `BattleGround::EndBattleGround` setting
/// `STATUS_WAIT_LEAVE` (:753).
#[tokio::test]
async fn a_decided_av_stops_its_node_timers() {
    // Arrange: an alliance player assaults Iceblood Tower, then the premature finish fires.
    let mut fixture = running_av();
    let stormpike = fixture.spawn_player(|player| player.race = 1);
    seat(&mut fixture, stormpike, bg_wsg::Team::Alliance);
    with_av(&mut fixture, |av, _, _| {
        let events = av
            .game
            .assault_node(crate::bg_av::AvNode::IcebloodTower, bg_wsg::Team::Alliance);
        assert!(!events.is_empty(), "the assault took");
    });
    expire_premature_countdown(&mut fixture);
    let horde_before = av_reinforcements(&mut fixture, bg_wsg::Team::Horde);

    // Act: five minutes of world ticks — longer than the tower's four-minute timer.
    for _ in 0..600 {
        fixture
            .map()
            .with_battleground(|bg, world| bg.tick(world, Instant::now()));
    }

    // Assert: the tower still stands contested and the Horde lost nothing.
    let still_assaulted = with_av(&mut fixture, |av, _, _| {
        av.game.node_assaulted(crate::bg_av::AvNode::IcebloodTower)
    });
    assert!(
        still_assaulted,
        "a decided match no longer runs its node timers"
    );
    assert_eq!(
        av_reinforcements(&mut fixture, bg_wsg::Team::Horde),
        horde_before,
        "no tower-destroyed reinforcement loss after the match ended"
    );
}

/// The quest the AV objective-credit tests hand out: one objective on `credit`.
const AV_CREDIT_QUEST: u32 = 7_081;

/// A running Alterac Valley whose quest store holds [`AV_CREDIT_QUEST`] asking for one `credit`.
fn running_av_with_credit_quest(credit: i32) -> TestMap {
    let mut fixture = running_av();
    let mut quest = crate::quests::QuestTemplate {
        entry: AV_CREDIT_QUEST,
        max_level: 255,
        ..Default::default()
    };
    quest.req_creature_or_go[0] = credit;
    quest.req_creature_count[0] = 1;
    fixture.map().sim.quest_store =
        std::sync::Arc::new(crate::quests::QuestStore::from_templates([quest]));
    fixture
}

/// Puts [`AV_CREDIT_QUEST`] in `who`'s log, incomplete.
fn take_credit_quest(fixture: &mut TestMap, who: ObjectGuid) {
    if let Some(crate::entities::Entity::Player(p)) = fixture.map().sim.map.get_mut(who) {
        p.quest_log.push(crate::entities::QuestSlot {
            quest: AV_CREDIT_QUEST,
            status: crate::quests::status::INCOMPLETE,
            counts: [0; 4],
            explored: false,
            fail_at: 0,
        });
    }
}

/// How far `who` has come on [`AV_CREDIT_QUEST`]'s objective.
fn credit_quest_count(fixture: &mut TestMap, who: ObjectGuid) -> u8 {
    match fixture.map().sim.map.get(who) {
        Some(crate::entities::Entity::Player(p)) => p
            .quest_log
            .iter()
            .find(|slot| slot.quest == AV_CREDIT_QUEST)
            .map_or(0, |slot| slot.counts[0]),
        _ => 0,
    }
}

/// `who` clicks the banner of `node` (a banner object registered for that node on the fly).
fn click_av_banner(fixture: &mut TestMap, who: ObjectGuid, node: crate::bg_av::AvNode) {
    let banner = ObjectGuid::from_high_entry_counter(
        shared::HighGuid::GameObject,
        178_925,
        900_000 + u32::try_from(node.index()).unwrap_or(0),
    );
    with_av(fixture, |av, shared, world| {
        av.banner_node.insert(banner, node);
        assert!(
            av.intercept_go_use(shared, world, who, banner),
            "an AV banner click is consumed"
        );
    });
}

/// An AV assault's objective credit goes to the clicker and to the groupmates within reward
/// distance who have not released — not to a member across the map, nor to a ghost.
///
/// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp
/// `BattleGroundAV::ProcessPlayerAssaultsPoint` (:721 `RewardPlayerAndGroupAtEventCredit`) →
/// classic/src/game/Entities/Player.cpp `Player::RewardPlayerAndGroupAtEventCredit`
/// (:18840 `IsAtGroupRewardDistance`, :18844 the alive-or-not-released gate).
#[tokio::test]
async fn an_av_assault_credits_only_near_unreleased_groupmates() {
    // Arrange: an alliance raid — the clicker, a mate beside him, one across the map, one ghost.
    let mut fixture = running_av_with_credit_quest(super::battlegrounds::AV_NPC_PVP_TOWER_CREDIT);
    let clicker = fixture.spawn_player(|player| player.race = 1);
    let near = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 10.0;
    });
    let far = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 500.0;
    });
    let ghost = spawn_ghost(&mut fixture, 1, 5.0);
    for who in [clicker, near, far, ghost] {
        take_credit_quest(&mut fixture, who);
    }
    fixture
        .map()
        .sim
        .group_rosters
        .insert(clicker, vec![near, far, ghost]);

    // Act: the clicker assaults the Horde's Iceblood Tower.
    click_av_banner(&mut fixture, clicker, crate::bg_av::AvNode::IcebloodTower);

    // Assert
    assert_eq!(credit_quest_count(&mut fixture, clicker), 1, "the clicker");
    assert_eq!(credit_quest_count(&mut fixture, near), 1, "the near mate");
    assert_eq!(
        credit_quest_count(&mut fixture, far),
        0,
        "a mate beyond the group reward distance gets nothing"
    );
    assert_eq!(
        credit_quest_count(&mut fixture, ghost),
        0,
        "a released ghost gets nothing"
    );
}

/// The two Alterac Valley graveyard scoreboard columns of `who`: (assaulted, defended).
fn av_graveyard_score(fixture: &mut TestMap, who: ObjectGuid) -> (u32, u32) {
    with_av(fixture, |_, shared, _| {
        match shared.scores.get(&who).map(|score| score.extra) {
            Some(crate::bg::BgScoreExtra::AlteracValley {
                graveyards_assaulted,
                graveyards_defended,
                ..
            }) => (graveyards_assaulted, graveyards_defended),
            _ => (0, 0),
        }
    })
}

/// Re-contesting a Snowfall that was never owned is an assault, not a defend: the clicker books
/// a graveyard assault and earns the graveyard objective credit.
///
/// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp
/// `BattleGroundAV::ProcessPlayerDefendsPoint` (:640-645, the neutral-Snowfall forward to
/// `ProcessPlayerAssaultsPoint`, which books `SCORE_GRAVEYARDS_ASSAULTED` and the credit).
#[tokio::test]
async fn re_contesting_a_neutral_snowfall_is_booked_as_an_assault() {
    // Arrange: the Alliance has assaulted the neutral Snowfall.
    let mut fixture =
        running_av_with_credit_quest(super::battlegrounds::AV_NPC_PVP_GRAVEYARD_CREDIT);
    let stormpike = fixture.spawn_player(|player| player.race = 1);
    let frostwolf = fixture.spawn_player(|player| player.race = 2);
    take_credit_quest(&mut fixture, frostwolf);
    click_av_banner(&mut fixture, stormpike, crate::bg_av::AvNode::SnowfallGrave);

    // Act: a Horde player clicks the contested banner.
    click_av_banner(&mut fixture, frostwolf, crate::bg_av::AvNode::SnowfallGrave);

    // Assert
    assert_eq!(
        av_graveyard_score(&mut fixture, frostwolf),
        (1, 0),
        "booked as a graveyard assault"
    );
    assert_eq!(
        credit_quest_count(&mut fixture, frostwolf),
        1,
        "with the graveyard-assault credit"
    );
}

/// A banner click the node rejects — here the owner clicking its own controlled tower — books
/// nothing on the scoreboard. upstream: the early `return`s of
/// `BattleGroundAV::ProcessPlayerAssaultsPoint` precede `UpdatePlayerScore`.
#[tokio::test]
async fn a_rejected_av_banner_click_books_nothing() {
    let mut fixture = running_av();
    let stormpike = fixture.spawn_player(|player| player.race = 1);

    click_av_banner(
        &mut fixture,
        stormpike,
        crate::bg_av::AvNode::StormpikeGrave,
    );

    assert_eq!(av_graveyard_score(&mut fixture, stormpike), (0, 0));
}

/// A civilian is a dishonorable kill only while it is PvP-enabled (`UNIT_FLAG_PVP`): a trivial
/// enemy civilian without the flag costs nothing.
///
/// upstream: classic/src/game/Entities/Relations.cpp `Unit::IsCivilianForTarget` (:692-703 —
/// `if (IsPvP() && GetTypeId() == TYPEID_UNIT && IsCivilian()) return IsTrivialForTarget(pov) &&
/// IsEnemy(pov);`)
#[tokio::test]
async fn a_civilian_without_the_pvp_flag_is_no_dishonorable_kill() {
    /// The townsfolk's faction template, and the raiders' — mutually hostile.
    const TOWNSFOLK: u32 = 11;
    const RAIDER: u32 = 21;
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_faction_template(TOWNSFOLK, 10, 0b01, 0b01, 0b10);
        dbc.push_faction_template(RAIDER, 20, 0b10, 0b10, 0b01);
        dbc.push_race(2, 0, 0, RAIDER);
    });
    let killer = spawn_level_60(&mut fixture, 2, 0.0);
    let civilian = fixture.spawn_creature(|unit| {
        unit.civilian = true;
        unit.faction = TOWNSFOLK;
        unit.level = 5;
        unit.position.x = 1.0;
        unit.unit_flags &= !crate::entities::UNIT_FLAG_PVP;
    });

    // Act
    fixture
        .map()
        .award_creature_kill_honor(killer, civilian, super::HonorShare::Group);

    // Assert
    assert_eq!(
        honor_of(&mut fixture, killer).lifetime_dk,
        0,
        "an unflagged civilian is not a dishonorable kill"
    );
}

/// A creature whose faction template carries `FACTION_TEMPLATE_FLAG_ASSIST_PLAYERS` (`0x800`) is
/// PvP-enabled from the moment it spawns, and its entry defaults keep the flag for a respawn.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::UpdateEntry` (:602-606 —
/// `if (factionTemplate->factionFlags & FACTION_TEMPLATE_FLAG_ASSIST_PLAYERS) SetPvP(true);`)
#[tokio::test]
async fn an_assist_players_faction_spawns_its_creature_pvp_flagged() {
    /// A guard faction template flagged `FACTION_TEMPLATE_FLAG_ASSIST_PLAYERS`, and a plain one.
    const GUARDS: u32 = 11;
    const BEASTS: u32 = 12;
    /// upstream: classic/src/game/Server/DBCEnums.h `FACTION_TEMPLATE_FLAG_ASSIST_PLAYERS`.
    const ASSIST_PLAYERS: u16 = 0x0800;
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_faction_template(GUARDS, 10, 0b01, 0b01, 0b10);
        dbc.push_faction_template(BEASTS, 30, 0b100, 0, 0);
        dbc.set_faction_template_flags(GUARDS, ASSIST_PLAYERS);
    });
    let now = Instant::now();
    let place = |fixture: &mut TestMap, faction: u32, counter: u32| {
        let mut creature = crate::entities::Creature::test_dummy();
        creature.guid = ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, 68, counter);
        creature.faction = faction;
        creature.capture_entry_defaults();
        let guid = creature.guid;
        fixture.map().place_creature(creature, now);
        guid
    };
    let guard = place(&mut fixture, GUARDS, 1);
    let beast = place(&mut fixture, BEASTS, 2);

    // `(live flag, entry-default flag)` of `UNIT_FLAG_PVP`.
    let flagged = |fixture: &mut TestMap, guid: ObjectGuid| match fixture.map().sim.map.get(guid) {
        Some(crate::entities::Entity::Creature(c)) => (
            c.unit_flags & crate::entities::UNIT_FLAG_PVP != 0,
            c.entry_defaults.unit_flags & crate::entities::UNIT_FLAG_PVP != 0,
        ),
        _ => (false, false),
    };
    assert_eq!(
        flagged(&mut fixture, guard),
        (true, true),
        "the guard is PvP-flagged, and a respawn's reset_entry keeps it"
    );
    assert_eq!(
        flagged(&mut fixture, beast),
        (false, false),
        "the beast is not"
    );
}

/// Each groupmate's own level decides its share of a player kill: a level-60 killer for whom the
/// level-40 victim is trivial gets nothing, while the level-40 groupmate beside them is paid its
/// half.
///
/// upstream: classic/src/game/Groups/Group.cpp `RewardGroupAtKill_helper` (:1485-1489 —
/// `pGroupGuy->RewardHonor(pVictim, count)` per member) → classic/src/game/Entities/Player.cpp
/// `Player::RewardHonor` (:6656-6667 — `GetTeam() == pVictim->GetTeam()` and
/// `IsTrivialLevelDifference(GetLevel(), pVictim->GetLevel())` against THIS member)
#[tokio::test]
async fn a_player_kill_gates_honor_on_each_groupmates_own_level() {
    // Arrange
    let mut fixture = TestMap::new();
    let killer = spawn_level_60(&mut fixture, 1, 0.0);
    let mate = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 40;
        player.position.x = 2.0;
    });
    let victim = fixture.spawn_player(|player| {
        player.race = 2;
        player.level = 40;
        player.position.x = 1.0;
    });
    fixture.map().sim.group_rosters.insert(killer, vec![mate]);

    // Act
    fixture
        .map()
        .award_honorable_kill(killer, victim, super::HonorShare::Group);

    // Assert
    let half = crate::honor::honorable_kill_points(40, 0.0, 40, 0.0, 0, 0, 2);
    assert!(
        half > 0.0,
        "arrange: the kill is worth honor to the level-40 mate"
    );
    let mate_honor = honor_of(&mut fixture, mate);
    assert!(
        (mate_honor.this_week_cp - half).abs() < f32::EPSILON,
        "the level-40 mate is paid its half ({half}), got {}",
        mate_honor.this_week_cp
    );
    assert_eq!(mate_honor.lifetime_hk, 1);
    let killer_honor = honor_of(&mut fixture, killer);
    assert_eq!(
        killer_honor.lifetime_hk, 0,
        "the victim is trivial to the level-60 killer"
    );
    assert!(killer_honor.this_week_cp.abs() < f32::EPSILON);
}

/// `.honor addkill` is the GM's own `RewardHonor(target, 1)`: every gate a real kill has still
/// holds (a same-team selection pays nothing), and only the GM is paid, never the GM's group.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleHonorAddKillCommand`
/// (:3794-3809) → classic/src/game/Entities/Player.cpp `Player::RewardHonor` (:6627-6671)
#[tokio::test]
async fn a_gm_addkill_is_the_gms_own_gated_reward() {
    use crate::commands::{GmCommand, HonorCommand};
    let mut fixture = TestMap::new();
    let gm = spawn_level_60(&mut fixture, 1, 0.0);
    let mate = spawn_level_60(&mut fixture, 1, 2.0);
    let ally = spawn_level_60(&mut fixture, 1, 3.0);
    let enemy = spawn_level_60(&mut fixture, 2, 1.0);
    fixture.map().sim.group_rosters.insert(gm, vec![mate]);

    fixture.map().sim.selections.insert(gm, ally);
    fixture
        .map()
        .run_gm_command(gm, GmCommand::Honor(HonorCommand::AddKill));
    let after_ally = honor_of(&mut fixture, gm).lifetime_hk;
    fixture.map().sim.selections.insert(gm, enemy);
    fixture
        .map()
        .run_gm_command(gm, GmCommand::Honor(HonorCommand::AddKill));

    assert_eq!(after_ally, 0, "a same-team selection pays nothing");
    assert_eq!(honor_of(&mut fixture, gm).lifetime_hk, 1, "the GM is paid");
    assert_eq!(
        honor_of(&mut fixture, mate).lifetime_hk,
        0,
        "the GM's group is not"
    );
}

/// `SpellRange.dbc` row 13, "Anywhere" (50,000 yd) — the range every Warsong Gulch flag spell uses.
const RANGE_ANYWHERE: u32 = 13;
/// `GAMEOBJECT_TYPE_FLAGSTAND`.
const GO_TYPE_FLAGSTAND: u8 = 24;
/// `GAMEOBJECT_TYPE_FLAGDROP`.
const GO_TYPE_FLAGDROP: u8 = 26;
/// Alliance Flag Click (23383), the Silverwing flag's pickup spell.
const ALLIANCE_FLAG_CLICK: u32 = 23_383;
/// Horde Flag Click (23384), the Warsong flag's pickup spell.
const HORDE_FLAG_CLICK: u32 = 23_384;
/// `WS_EVENT_HORDE_FLAG_DROPPED_PICKUP` — the dropped Warsong flag's `flagdrop.eventID`.
const WS_EVENT_HORDE_FLAG_DROPPED_PICKUP: u32 = 8624;

/// A flag click, transcribed from `spell_template` 23383 / 23384: an instant, anywhere-range
/// `SPELL_EFFECT_DUMMY` on `TARGET_UNIT` (25), `attributes` 0x100, `attributesEx2` 4.
fn flag_click(id: u32) -> crate::spells::SpellTemplate {
    let mut spell = crate::spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.casting_time_index = 1;
    spell.range_index = RANGE_ANYWHERE;
    spell.effect = [3, 0, 0];
    spell.implicit_target_a = [25, 0, 0];
    spell.attributes = 0x0000_0100;
    spell.attributes_ex2 = 0x0000_0004;
    spell
}

/// A flag-carrier aura, transcribed from `spell_template` 23333 / 23335: an instant,
/// anywhere-range `SPELL_AURA_EFFECT_IMMUNITY` (37, misc 85) on `TARGET_UNIT` (25) and a
/// `SPELL_EFFECT_SEND_EVENT` (61) of the flag's pickup event, `attributesEx` `0x0401_8000`,
/// `attributesEx2` 4, `AuraInterruptFlags` `0x003A_0000`. (The infinite `DurationIndex` 21 is left
/// at 0, which the test DBC reads as permanent.)
fn flag_aura(id: u32, event: i32) -> crate::spells::SpellTemplate {
    let mut spell = crate::spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.casting_time_index = 1;
    spell.range_index = RANGE_ANYWHERE;
    spell.effect = [6, 61, 0];
    spell.implicit_target_a = [25, 0, 0];
    spell.apply_aura = [37, 0, 0];
    spell.misc_value = [85, event, 0];
    spell.attributes_ex = 0x0401_8000;
    spell.attributes_ex2 = 0x0000_0004;
    spell.aura_interrupt_flags = 0x003A_0000;
    spell.spell_visual = 6823;
    spell
}

/// A flag drop, transcribed from `spell_template` 23334 / 23336: an instant, anywhere-range
/// `SPELL_EFFECT_SUMMON_OBJECT_WILD` (76) of the dropped-flag object on
/// `TARGET_LOCATION_CASTER_FRONT` (47) and a `SPELL_EFFECT_SEND_EVENT` (61) of the drop event,
/// `attributes` `0x0080_0000` (castable while dead), `attributesEx2` 4, `attributesEx3` `0x1000_0000`.
/// (The infinite `DurationIndex` 21 is left at 0, as [`flag_aura`] leaves it.)
fn flag_drop(id: u32, object: i32, event: i32) -> crate::spells::SpellTemplate {
    let mut spell = crate::spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.casting_time_index = 1;
    spell.range_index = RANGE_ANYWHERE;
    spell.effect = [76, 61, 0];
    spell.implicit_target_a = [47, 0, 0];
    spell.misc_value = [object, event, 0];
    spell.attributes = 0x0080_0000;
    spell.attributes_ex2 = 0x0000_0004;
    spell.attributes_ex3 = 0x1000_0000;
    spell
}

/// A running Warsong Gulch with the six real flag spells (the two clicks, the two carrier auras
/// and the two drops) and the anywhere range they read.
fn running_wsg_with_flag_spells() -> TestMap {
    let mut fixture = TestMap::new()
        .with_spells([
            flag_click(ALLIANCE_FLAG_CLICK),
            flag_click(HORDE_FLAG_CLICK),
            flag_aura(bg_wsg::SPELL_WARSONG_FLAG, 8505),
            flag_aura(bg_wsg::SPELL_SILVERWING_FLAG, 8504),
            flag_drop(bg_wsg::SPELL_WARSONG_FLAG_DROPPED, 179_786, 8507),
            flag_drop(bg_wsg::SPELL_SILVERWING_FLAG_DROPPED, 179_785, 8506),
        ])
        .with_dbc(|dbc| dbc.push_spell_range(RANGE_ANYWHERE, 0.0, 50_000.0))
        .with_map_id(489, 1);
    fixture
        .map()
        .with_battleground(|bg, _| bg.shared.warmup = None);
    fixture
}

/// The Warsong (horde) base flag stand, as `gameobject_template` 179831 has it: FLAGSTAND,
/// faction 210, `flagstand.pickupSpell` (`data1`) 23384.
fn warsong_flag_stand(fixture: &mut TestMap) -> ObjectGuid {
    fixture.spawn_gameobject(|object| {
        object.entry = super::battlegrounds::wsg_base_flag_entry(bg_wsg::Team::Horde);
        object.go_type = GO_TYPE_FLAGSTAND;
        object.faction = 210;
        object.data[1] = HORDE_FLAG_CLICK;
    })
}

/// The packed source guid, spell id and cast flags of every `opcode` cast packet `observer` was
/// sent since the last drain.
fn cast_packets(
    fixture: &mut TestMap,
    observer: ObjectGuid,
    opcode: wire::ServerOpcode,
) -> Vec<(u64, u32, u16)> {
    fn packed(body: &[u8]) -> Option<(u64, &[u8])> {
        let (&mask, mut rest) = body.split_first()?;
        let mut raw = [0_u8; 8];
        for (bit, byte) in raw.iter_mut().enumerate() {
            if mask & (1 << bit) != 0 {
                let (&value, tail) = rest.split_first()?;
                *byte = value;
                rest = tail;
            }
        }
        Some((u64::from_le_bytes(raw), rest))
    }
    fixture
        .drain_packets(observer)
        .into_iter()
        .filter_map(|packet| match packet {
            super::Outgoing::Packet { opcode: sent, body } if sent == opcode => {
                let (source, rest) = packed(&body)?;
                let (_caster, rest) = packed(rest)?;
                let spell = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?);
                let flags = u16::from_le_bytes(rest.get(4..6)?.try_into().ok()?);
                Some((source, spell, flags))
            }
            _ => None,
        })
        .collect()
}

/// Whether `who` holds an aura of `spell`.
fn has_aura(fixture: &mut TestMap, who: ObjectGuid, spell: u32) -> bool {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(who)
        .iter()
        .any(|aura| aura.spell == spell)
}

/// Clicking the enemy base flag is a spell cast, not a direct state change: the stand casts its
/// `pickupSpell` (Horde Flag Click, 23384) at the user untriggered — announced with
/// `SMSG_SPELL_START` from the stand — and that click's script has the user cast the carrier aura
/// (Warsong Flag, 23333) on themselves with the flag as the original caster, hidden from the
/// combat log. The aura's `SEND_EVENT` (8505) then tells the battleground, whose
/// `HandlePlayerClickedOnFlag` makes the user the carrier and takes the flag off its stand.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (FLAGSTAND, :1955-1972) →
/// classic/src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp
/// `FlagClickBg::OnEffectExecute` (`TRIGGERED_IGNORE_GCD | TRIGGERED_HIDE_CAST_IN_COMBAT_LOG |
/// TRIGGERED_IGNORE_CURRENT_CASTED_SPELL`, original caster = the flag) and
/// `FlagAuraBg::OnEffectExecute` (`SetEventTarget(GetAffectiveCasterObject())`) →
/// classic/src/game/BattleGround/BattleGroundWS.cpp `BattleGroundWS::HandleEvent`
/// (`WS_EVENT_HORDE_FLAG_PICKUP`) → `HandlePlayerClickedOnFlag` → `ProcessFlagPickUpFromBase`
#[tokio::test]
async fn a_wsg_flag_stand_pickup_runs_through_the_click_spell() {
    // Arrange: the horde flag on its stand, an alliance player beside it, a horde onlooker.
    let mut fixture = running_wsg_with_flag_spells();
    let stand = warsong_flag_stand(&mut fixture);
    let alice = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 3.0;
    });
    let onlooker = fixture.spawn_player(|player| {
        player.race = 2;
        player.position.x = 6.0;
    });
    let _ = fixture.drain_packets(alice);
    let _ = fixture.drain_packets(onlooker);

    // Act: she uses the stand.
    fixture.map().gameobject_use_unchecked(alice, stand);

    // Assert: the stand's own click cast is announced from the stand.
    let starts = cast_packets(&mut fixture, onlooker, wire::opcodes::SMSG_SPELL_START);
    assert!(
        starts
            .iter()
            .any(|&(source, spell, _)| source == stand.raw() && spell == HORDE_FLAG_CLICK),
        "the stand casts Horde Flag Click at its user, announced from the stand: {starts:?}"
    );
    // Assert: her own carrier-aura cast lands, hidden from the combat log.
    let gos = cast_packets(&mut fixture, alice, wire::opcodes::SMSG_SPELL_GO);
    assert!(
        gos.iter()
            .any(|&(source, spell, flags)| source == alice.raw()
                && spell == bg_wsg::SPELL_WARSONG_FLAG
                && flags & wire::server::spell_cast::CAST_FLAG_HIDDEN_COMBATLOG != 0),
        "the click has her cast Warsong Flag on herself, hidden from the combat log: {gos:?}"
    );
    // Assert: the aura's event made her the carrier and took the flag off its stand.
    assert!(has_aura(&mut fixture, alice, bg_wsg::SPELL_WARSONG_FLAG));
    with_wsg(&mut fixture, |wsg, _, _| {
        assert_eq!(
            wsg.game.flag(bg_wsg::Team::Horde),
            bg_wsg::FlagState::Carried(alice)
        );
    });
    assert!(
        !object_on_field(
            &mut fixture,
            super::battlegrounds::wsg_base_flag_entry(bg_wsg::Team::Horde)
        ),
        "the stand leaves the field with its flag"
    );
}

/// A click on a team's own base flag hands out no carrier aura and takes nothing: upstream's click
/// casts the clicker's own flag aura, and its event lifts the ENEMY flag off its distant stand —
/// `UPSTREAM_BUGS.md` (A Warsong Gulch flag click hands out a carrier aura nobody carries).
///
/// upstream: battlegrounds.cpp `FlagClickBg::OnEffectExecute`; BattleGroundWS.cpp
/// `BattleGroundWS::HandlePlayerClickedOnFlag` (:332-346, `ProcessFlagPickUpFromBase(player,
/// player->GetTeam())` whichever stand was clicked)
#[tokio::test]
async fn a_click_on_the_own_teams_flag_stand_takes_nothing() {
    // Arrange: the horde flag on its stand, a horde player beside it.
    let mut fixture = running_wsg_with_flag_spells();
    let stand = warsong_flag_stand(&mut fixture);
    let bob = fixture.spawn_player(|player| {
        player.race = 2;
        player.position.x = 3.0;
    });

    // Act
    fixture.map().gameobject_use_unchecked(bob, stand);

    // Assert
    assert!(!has_aura(&mut fixture, bob, bg_wsg::SPELL_WARSONG_FLAG));
    with_wsg(&mut fixture, |wsg, _, _| {
        assert_eq!(
            wsg.game.flag(bg_wsg::Team::Horde),
            bg_wsg::FlagState::OnBase
        );
        assert_eq!(
            wsg.game.flag(bg_wsg::Team::Alliance),
            bg_wsg::FlagState::OnBase
        );
    });
}

/// Drops the horde flag `carrier` (alliance) picked up and answers the dropped flag's guid: the
/// carrier's Horde Flag Drop summons it, and it lands the way its off-task template load lands it.
/// The dropped-flag object is `gameobject_template` 179786: FLAGDROP, `flagdrop.eventID` (`data1`)
/// 8624, `flagdrop.pickupSpell` (`data2`) 23384.
fn drop_horde_flag(fixture: &mut TestMap, carrier: ObjectGuid) -> ObjectGuid {
    let drop_entry = super::battlegrounds::wsg_drop_go_entry(bg_wsg::Team::Horde);
    with_wsg(fixture, |wsg, shared, world| {
        let taken = wsg
            .game
            .touch_flag(carrier, bg_wsg::Team::Alliance, bg_wsg::Team::Horde);
        wsg.apply_events(shared, world, carrier, taken);
    });
    let counter = fixture.map().sim.next_summon_counter;
    let guid =
        ObjectGuid::from_high_entry_counter(shared::HighGuid::GameObject, drop_entry, counter);
    with_wsg(fixture, |wsg, shared, world| {
        wsg.player_dropped_flag(shared, world, carrier);
    });
    land_dropped_flag(fixture, guid, carrier);
    guid
}

/// Lands the dropped Warsong flag a drop summoned as `guid` at `carrier`'s feet, as its off-task
/// template load (`MapCommand::TempObjectArrived`) does.
fn land_dropped_flag(fixture: &mut TestMap, guid: ObjectGuid, carrier: ObjectGuid) {
    let position = fixture
        .map()
        .sim
        .map
        .get(carrier)
        .map(super::Entity::position)
        .expect("the carrier is on the map");
    let template = fixture.spawn_gameobject(|object| {
        object.entry = guid.entry();
        object.go_type = GO_TYPE_FLAGDROP;
        object.data[1] = WS_EVENT_HORDE_FLAG_DROPPED_PICKUP;
        object.data[2] = HORDE_FLAG_CLICK;
    });
    let Some(super::Entity::GameObject(mut object)) = fixture.map().sim.map.remove(template) else {
        unreachable!("just spawned")
    };
    object.guid = guid;
    object.position = position;
    fixture.map().finish_temp_object(
        object,
        Some(Instant::now() + std::time::Duration::from_secs(300)),
        None,
    );
}

/// A carrier's drop is a spell: they cast the flag's drop spell (Horde Flag Drop, 23334) on
/// themselves, triggered — dead or alive, it is castable while dead — and that spell's
/// `SUMMON_OBJECT_WILD` puts the dropped flag on the ground. The battleground learns the flag
/// object from its creation, and its drop timer takes that object off the field when it sends the
/// flag home. The port placed a copy of the object itself instead of casting anything. (The drop
/// has no spell visual, so a triggered cast of it sends the clients no `SMSG_SPELL_GO`.)
///
/// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp
/// `BattleGroundWS::HandlePlayerDroppedFlag` (:224-250, `player->CastSpell(player,
/// wsgFlagData[otherTeamIdx][BG_WS_FLAG_ACTION_DROPPED].spellId, TRIGGERED_OLD_TRIGGERED)`),
/// `BattleGroundWS::HandleGameObjectCreate` (:422-434) and `BattleGroundWS::RespawnDroppedFlag`
/// (:124-146); classic/src/game/Entities/GameObject.cpp `GameObject::Create` (:286-288);
/// classic/src/game/Spells/Spell.cpp `Spell::IsNeedSendToClient` (:7096-7103).
#[tokio::test]
async fn a_wsg_carrier_drops_the_flag_by_casting_its_drop_spell() {
    // Arrange: alice (alliance) carries the horde flag, and has just been killed.
    let mut fixture = running_wsg_with_flag_spells();
    let drop_entry = super::battlegrounds::wsg_drop_go_entry(bg_wsg::Team::Horde);
    let alice = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 3.0;
    });
    with_wsg(&mut fixture, |wsg, shared, world| {
        let taken = wsg
            .game
            .touch_flag(alice, bg_wsg::Team::Alliance, bg_wsg::Team::Horde);
        wsg.apply_events(shared, world, alice, taken);
    });
    if let Some(super::Entity::Player(player)) = fixture.map().sim.map.get_mut(alice) {
        player.health = 0;
    }

    // Act: she loses the flag.
    let counter = fixture.map().sim.next_summon_counter;
    let summoned =
        ObjectGuid::from_high_entry_counter(shared::HighGuid::GameObject, drop_entry, counter);
    with_wsg(&mut fixture, |wsg, shared, world| {
        wsg.player_dropped_flag(shared, world, alice);
    });

    // Assert: her drop spell summoned exactly one object.
    assert_eq!(
        fixture.map().sim.next_summon_counter,
        counter + 1,
        "the carrier's Horde Flag Drop summons the dropped flag"
    );

    // Act: the summoned flag lands, and its 10 s ground timer runs out.
    land_dropped_flag(&mut fixture, summoned, alice);
    assert!(
        object_on_field(&mut fixture, drop_entry),
        "the summoned flag lies on the ground"
    );
    with_wsg(&mut fixture, |wsg, shared, world| {
        wsg.expire_dropped_flags(
            shared,
            world,
            Instant::now() + std::time::Duration::from_secs(11),
        );
    });

    // Assert: the flag went home and the summoned object left the field with it.
    with_wsg(&mut fixture, |wsg, _, _| {
        assert_eq!(
            wsg.game.flag(bg_wsg::Team::Horde),
            bg_wsg::FlagState::OnBase
        );
    });
    assert!(
        !object_on_field(&mut fixture, drop_entry),
        "the drop timer takes the summoned flag off the field"
    );
}

/// A dropped flag is used in two steps: the object first raises its `flagdrop.eventID` (the
/// battleground answers only the flag's own team, whose click returns it home), then casts its
/// `pickupSpell` at the user like a stand. The owner's click returns the flag and hands out no
/// carrier aura; the enemy's click is a pickup through the carrier aura's event, exactly as from
/// the stand.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (FLAGDROP, :1987-2008:
/// `StartEvents_Event(GetMap(), info->flagdrop.eventID, this, player, true)` then the
/// `flagdrop.pickupSpell` cast) → classic/src/game/BattleGround/BattleGroundWS.cpp
/// `BattleGroundWS::HandleEvent` (`WS_EVENT_HORDE_FLAG_DROPPED_PICKUP`, `WS_EVENT_HORDE_FLAG_PICKUP`)
/// → `ProcessDroppedFlagActions`; battlegrounds.cpp `FlagClickBg::OnEffectExecute` ("return of own
/// flag already handled")
#[tokio::test]
async fn a_dropped_wsg_flag_is_returned_by_its_event_and_retaken_by_the_click_spell() {
    // Arrange: alice (alliance) dropped the horde flag on the ground.
    let mut fixture = running_wsg_with_flag_spells();
    let drop_entry = super::battlegrounds::wsg_drop_go_entry(bg_wsg::Team::Horde);
    let alice = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 3.0;
    });
    let carol = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 4.0;
    });
    let bob = fixture.spawn_player(|player| {
        player.race = 2;
        player.position.x = 5.0;
    });
    let dropped = drop_horde_flag(&mut fixture, alice);
    let _ = fixture.drain_packets(bob);

    // Act: bob (horde) clicks his own dropped flag.
    fixture.map().gameobject_use_unchecked(bob, dropped);

    // Assert: the dropped flag still casts its click at him, announced from the dropped flag…
    let starts = cast_packets(&mut fixture, bob, wire::opcodes::SMSG_SPELL_START);
    assert!(
        starts
            .iter()
            .any(|&(source, spell, _)| source == dropped.raw() && spell == HORDE_FLAG_CLICK),
        "the dropped flag casts Horde Flag Click at the returner: {starts:?}"
    );
    // …but the flag went home off the ground, and bob carries nothing.
    with_wsg(&mut fixture, |wsg, _, _| {
        assert_eq!(
            wsg.game.flag(bg_wsg::Team::Horde),
            bg_wsg::FlagState::OnBase
        );
    });
    assert!(!object_on_field(&mut fixture, drop_entry));
    assert!(
        !has_aura(&mut fixture, bob, bg_wsg::SPELL_WARSONG_FLAG),
        "a return hands out no carrier aura"
    );

    // Arrange: the flag is dropped again.
    let dropped = drop_horde_flag(&mut fixture, alice);
    let _ = fixture.drain_packets(bob);

    // Act: carol (alliance) clicks the dropped horde flag.
    fixture.map().gameobject_use_unchecked(carol, dropped);

    // Assert: the dropped flag casts its click at her, announced from the dropped flag…
    let starts = cast_packets(&mut fixture, bob, wire::opcodes::SMSG_SPELL_START);
    assert!(
        starts
            .iter()
            .any(|&(source, spell, _)| source == dropped.raw() && spell == HORDE_FLAG_CLICK),
        "the dropped flag casts Horde Flag Click at its user: {starts:?}"
    );
    // …and her carrier aura's event makes her the carrier and takes the flag off the ground.
    assert!(has_aura(&mut fixture, carol, bg_wsg::SPELL_WARSONG_FLAG));
    with_wsg(&mut fixture, |wsg, _, _| {
        assert_eq!(
            wsg.game.flag(bg_wsg::Team::Horde),
            bg_wsg::FlagState::Carried(carol)
        );
    });
    assert!(!object_on_field(&mut fixture, drop_entry));
}
