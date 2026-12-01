//! `EventAI` behaviour pinned against `CreatureEventAI`: how `ACTION_T_CAST` picks its target and
//! honours its cast flags, how `EFLAG_COMBAT_ACTION` holds an event back, how a creature's cast is
//! held to `Spell::CheckCast`, and which `EVENT_T_RECEIVE_AI_EVENT` rows answer an AI event.

use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use super::harness::TestMap;
use super::melee_state::CombatState;
use crate::entities::Position;
use crate::{ai, auras, pets, spells};

/// The creature entry every rig runs its rows on.
const ENTRY: u32 = 7001;
/// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
const APPLY_AURA: i32 = 6;
/// `SPELL_AURA_DUMMY`: a marker aura, so "did the spell land, and on whom" is a book lookup.
const AURA_DUMMY: u32 = 4;
/// `TARGET_UNIT` (25, `TARGET_UNIT_TARGET_ANY`) — the cast's own named unit, friend or foe.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h
const TARGET_UNIT: u32 = 25;
/// `TARGET_UNIT_CASTER`.
const TARGET_UNIT_CASTER: u32 = 1;
/// `SpellRange.dbc` row 13, "anywhere" — no range or line-of-sight filter on selection.
const RANGE_ANYWHERE: u32 = 13;
/// `SpellRange.dbc` row 1, "Self Only" (0 yd).
const RANGE_SELF: u32 = 1;
/// `SpellRange.dbc` row 4, 0..30 yd.
const RANGE_30: u32 = 4;
/// `SpellCastTimes.dbc` row 5, a 2 s cast.
const CAST_TWO_SECONDS: u32 = 5;
/// `SpellRadius.dbc` row 13, 10 yd.
const RADIUS_10: u32 = 13;
/// `EFLAG_REPEATABLE`.
const REPEATABLE: u32 = 0x01;
/// `EFLAG_COMBAT_ACTION`. upstream: CreatureEventAI.h (:212).
const COMBAT_ACTION: u32 = 0x400;
/// `CastFlags`. upstream: classic/src/game/AI/BaseAI/UnitAI.h (:64-79).
const CAST_INTERRUPT_PREVIOUS: u32 = 0x01;
const CAST_TRIGGERED: u32 = 0x02;
const CAST_FORCE_TARGET_SELF: u32 = 0x10;
const CAST_AURA_NOT_PRESENT: u32 = 0x20;
const CAST_PLAYER_ONLY: u32 = 0x200;
/// `TARGET_T_*`. upstream: CreatureEventAI.h (:162-198).
const TARGET_T_SELF: i32 = 0;
const TARGET_T_HOSTILE: i32 = 1;
const TARGET_T_HOSTILE_RANDOM: i32 = 4;
const TARGET_T_HOSTILE_RANDOM_NOT_TOP: i32 = 5;
const TARGET_T_ACTION_INVOKER: i32 = 6;
const TARGET_T_EVENT_SENDER: i32 = 10;
const TARGET_T_NEAREST_AOE_TARGET: i32 = 17;

/// A marker spell that lands an aura on the unit it is cast at.
fn marker(id: u32) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.effect = [APPLY_AURA, 0, 0];
    spell.apply_aura = [AURA_DUMMY, 0, 0];
    spell.implicit_target_a = [TARGET_UNIT, 0, 0];
    spell.range_index = RANGE_ANYWHERE;
    spell
}

fn cast(spell: u32, target: i32, flags: u32) -> ai::AiAction {
    ai::AiAction {
        kind: ai::action::CAST,
        params: [
            i32::try_from(spell).unwrap_or(0),
            target,
            i32::try_from(flags).unwrap_or(0),
        ],
    }
}

/// An in-combat timer row that is due at once and repeats every 10 s.
fn timer(flags: u32, actions: [ai::AiAction; 3]) -> ai::AiEvent {
    ai::AiEvent {
        event_type: ai::event::TIMER_IN_COMBAT,
        inverse_phase_mask: 0,
        chance: 100,
        flags,
        params: [0, 0, 10_000, 10_000, 0, 0],
        actions,
    }
}

fn one(action: ai::AiAction) -> [ai::AiAction; 3] {
    [action, ai::AiAction::default(), ai::AiAction::default()]
}

/// The rig: a creature of [`ENTRY`] running `events`, fighting `attackers[0]` with every attacker
/// on its threat list (threat falling in list order), its in-combat timers armed.
struct Rig {
    fixture: TestMap,
    creature: ObjectGuid,
}

impl Rig {
    fn new(spells: Vec<spells::SpellTemplate>, events: Vec<ai::AiEvent>) -> Self {
        Self::on(TestMap::new(), spells, events)
    }

    /// [`Rig::new`] on the map `base` builds, the creature standing at its origin.
    fn on(base: TestMap, spells: Vec<spells::SpellTemplate>, events: Vec<ai::AiEvent>) -> Self {
        let mut fixture = base.with_spells(spells).with_dbc(|dbc| {
            dbc.push_spell_range(RANGE_SELF, 0.0, 0.0);
            dbc.push_spell_range(RANGE_ANYWHERE, 0.0, 50_000.0);
            dbc.push_spell_range(RANGE_30, 0.0, 30.0);
            dbc.push_spell_cast_time(CAST_TWO_SECONDS, 2000);
            dbc.push_spell_radius(RADIUS_10, 10.0);
        });
        fixture.map().sim.ai_store = std::sync::Arc::new(ai::AiStore::for_test(ENTRY, events));
        let creature = fixture.spawn_creature(|creature| {
            creature.entry = ENTRY;
            creature.max_health = 1000;
            creature.health = 1000;
        });
        let events = fixture.map().sim.ai_store.events(ENTRY).to_vec();
        let now = Instant::now();
        let mut state = ai::AiState::new(&events, now.into_std(), &mut rand::rng());
        state.arm(
            &events,
            ai::AiTrigger::Aggro,
            now.into_std(),
            &mut rand::rng(),
        );
        fixture.map().sim.ai.insert(creature, state);
        Self { fixture, creature }
    }

    /// A player standing `distance` yards east of the creature.
    fn player_at(&mut self, distance: f32) -> ObjectGuid {
        self.fixture.spawn_player(|player| {
            player.position = Position {
                x: distance,
                ..player.position
            };
        })
    }

    /// Puts `who` on the threat list at `threat`, and makes the first one the victim.
    fn engage(&mut self, who: ObjectGuid, threat: f32) {
        let now = Instant::now();
        let creature = self.creature;
        let map = self.fixture.map();
        map.sim
            .threat_state
            .table
            .entry(creature)
            .or_default()
            .insert(who, threat);
        map.sim.melee.state.entry(creature).or_insert(CombatState {
            target: who,
            next_swing_at: now,
            leash: None,
            fleeing_until: None,
            flee_help: None,
            hold_range: None,
            next_offhand_at: None,
            entered_at: now,
        });
    }

    fn tick(&mut self) {
        self.fixture.map().ai_tick(Instant::now());
    }

    fn has_aura(&mut self, unit: ObjectGuid, spell: u32) -> bool {
        self.fixture
            .map()
            .sim
            .aura
            .book
            .of(unit)
            .iter()
            .any(|aura| aura.spell == spell)
    }

    fn pending(&mut self, caster: ObjectGuid) -> Option<(u32, ObjectGuid)> {
        self.fixture
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .map(|cast| (cast.spell, cast.target))
    }

    fn spent(&mut self, index: usize) -> bool {
        let creature = self.creature;
        self.fixture
            .map()
            .sim
            .ai
            .get(&creature)
            .and_then(|state| state.timers.get(index))
            .is_some_and(|timer| timer.spent)
    }

    fn phase(&mut self) -> u32 {
        let creature = self.creature;
        self.fixture
            .map()
            .sim
            .ai
            .get(&creature)
            .map_or(0, |state| state.phase)
    }

    fn hold(&mut self, holder: ObjectGuid, spell: &spells::SpellTemplate) {
        self.fixture.map().sim.aura.book.apply_passive(
            holder,
            spell,
            [(0, 0); 3],
            Instant::now().into(),
            None,
            None,
        );
    }
}

/// Syndicate Wizard 2319's Polymorph row (231903) aims at `TARGET_T_HOSTILE_RANDOM_NOT_TOP`:
/// `SelectAttackingTarget(RANDOM, 1)` needs a SECOND unit on the threat list. A solo player is
/// never polymorphed; the port used to fall back to the victim and sheep the tank every repeat.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `GetTargetByType` (:1742-1746) and
/// `ProcessAction` `ACTION_T_CAST` (`if (failedTargetSelection) return false`, :800-802)
#[tokio::test]
async fn a_random_not_top_cast_waits_for_a_second_attacker() {
    const POLYMORPH: u32 = 12_824;
    let mut rig = Rig::new(
        vec![marker(POLYMORPH)],
        // Row 231903's own flags: 1025 = REPEATABLE | COMBAT_ACTION.
        vec![timer(
            REPEATABLE | COMBAT_ACTION,
            one(cast(POLYMORPH, TARGET_T_HOSTILE_RANDOM_NOT_TOP, 0)),
        )],
    );
    let tank = rig.player_at(0.0);
    rig.engage(tank, 100.0);

    rig.tick();
    assert!(
        !rig.has_aura(tank, POLYMORPH),
        "the lone tank is position 0; position 1 is nobody, so nothing is cast"
    );

    // A second attacker joins; the selector now has someone below the top.
    let healer = rig.player_at(0.0);
    rig.engage(healer, 10.0);
    rig.tick();
    assert!(
        rig.has_aura(healer, POLYMORPH),
        "the non-top attacker is sheeped"
    );
    assert!(!rig.has_aura(tank, POLYMORPH), "the tank never is");
}

/// Boulderfist Magus 256705 casts Frost Nova at `TARGET_T_NEAREST_AOE_TARGET`: the selector only
/// asks whether someone on the threat list stands inside the spell's effect radius. Nobody in
/// the radius, no nova.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `GetTargetByType` (:1762-1766) over
/// classic/src/game/Entities/Unit.cpp `MeetsSelectAttackingRequirement`
/// (`SELECT_FLAG_USE_EFFECT_RADIUS`, :12176-12185)
#[tokio::test]
async fn a_nearest_aoe_cast_waits_for_someone_inside_its_radius() {
    const FROST_NOVA: u32 = 122;
    let mut nova = marker(FROST_NOVA);
    nova.radius_index = [RADIUS_10, 0, 0];
    // Frost Nova's own range row, "Self Only" — the radius, not a range, is what is checked.
    nova.range_index = RANGE_SELF;
    // Aimed at its caster, as an area spell's caster-centred effect is: the cast names no unit
    // (`CastSpell(nullptr, …)`), so a single-unit mode would be refused by `CheckCast`'s "check
    // targets" loop.
    nova.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut rig = Rig::new(
        vec![nova],
        vec![timer(
            REPEATABLE | COMBAT_ACTION,
            one(cast(FROST_NOVA, TARGET_T_NEAREST_AOE_TARGET, 0)),
        )],
    );
    let far = rig.player_at(30.0);
    rig.engage(far, 100.0);
    let creature = rig.creature;

    rig.tick();
    assert!(
        !rig.has_aura(creature, FROST_NOVA) && !rig.has_aura(far, FROST_NOVA),
        "a player 30 yd out is outside the 10 yd nova; the cast does not go off"
    );

    // A combat-action row whose cast failed is not reset, so it is due again on the next beat.
    let near = rig.player_at(2.0);
    rig.engage(near, 50.0);
    rig.tick();
    assert!(
        rig.has_aura(creature, FROST_NOVA),
        "with someone inside the radius the nova goes off, centred on (aimed at) the caster"
    );
}

/// Old Murk-eye 391's Volatile Infection row (39102) carries `CAST_AURA_NOT_PRESENT`: while the
/// victim still carries the disease there is no recast.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `DoCastSpellIfCan` (`CAST_AURA_NOT_PRESENT` →
/// `CAST_FAIL_TARGET_AURA`, :183-192)
#[tokio::test]
async fn an_aura_not_present_cast_skips_a_target_that_still_carries_it() {
    const VOLATILE_INFECTION: u32 = 3584;
    let infection = marker(VOLATILE_INFECTION);
    let mut rig = Rig::new(
        vec![infection.clone()],
        vec![timer(
            REPEATABLE,
            one(cast(
                VOLATILE_INFECTION,
                TARGET_T_HOSTILE,
                CAST_AURA_NOT_PRESENT,
            )),
        )],
    );
    let tank = rig.player_at(0.0);
    rig.engage(tank, 100.0);
    rig.hold(tank, &infection);
    let creature = rig.creature;

    rig.tick();
    assert_eq!(
        rig.fixture.map().sim.aura.book.of(tank).len(),
        1,
        "the disease is still up: nothing new is applied"
    );
    assert!(rig.pending(creature).is_none());
}

/// `CAST_TRIGGERED` makes the cast cost-free and barless, and lets it go off while another cast is
/// in flight; a plain cast with a cast time holds the bar instead. The triggered cast is
/// `TRIGGERED_OLD_TRIGGERED` alone, not `TRIGGERED_INSTANT_CAST`, so it keeps its spell's cast
/// time: it lands once that has run, on no bar.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `DoCastSpellIfCan` (the
/// `!IsNonMeleeSpellCasted(false) || (castFlags & (CAST_TRIGGERED | CAST_INTERRUPT_PREVIOUS))` gate
/// and `TRIGGERED_OLD_TRIGGERED`, :178-215); classic/src/game/Spells/Spell.cpp `Spell::Prepare`
/// (:3088-3097)
#[tokio::test]
async fn a_triggered_cast_goes_off_mid_cast_and_lands_after_its_cast_time() {
    const SLOW: u32 = 9001;
    const TRIGGERED: u32 = 9002;
    let mut slow = marker(SLOW);
    slow.casting_time_index = CAST_TWO_SECONDS;
    let mut triggered = marker(TRIGGERED);
    triggered.casting_time_index = CAST_TWO_SECONDS;
    let mut rig = Rig::new(
        vec![slow, triggered],
        vec![
            timer(REPEATABLE, one(cast(SLOW, TARGET_T_HOSTILE, 0))),
            timer(
                REPEATABLE,
                one(cast(TRIGGERED, TARGET_T_HOSTILE, CAST_TRIGGERED)),
            ),
        ],
    );
    let tank = rig.player_at(0.0);
    rig.engage(tank, 100.0);
    let creature = rig.creature;

    rig.tick();
    assert_eq!(
        rig.pending(creature),
        Some((SLOW, tank)),
        "the plain cast holds the bar"
    );
    assert!(
        !rig.has_aura(tank, TRIGGERED),
        "the triggered cast went off through the cast in flight, but keeps its cast time"
    );
    super::cast_state::land_delayed_triggered_casts(
        rig.fixture.map(),
        Instant::now() + Duration::from_secs(3),
    );
    assert!(
        rig.has_aura(tank, TRIGGERED),
        "it lands once its two seconds have run, with no bar"
    );
}

/// `CAST_INTERRUPT_PREVIOUS` interrupts the cast in flight and starts its own instead of being
/// refused by it.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `DoCastSpellIfCan` (`InterruptNonMeleeSpells`,
/// :201-203)
#[tokio::test]
async fn an_interrupt_previous_cast_replaces_the_cast_in_flight() {
    const FIRST: u32 = 9011;
    const URGENT: u32 = 9012;
    let mut first = marker(FIRST);
    first.casting_time_index = CAST_TWO_SECONDS;
    let mut urgent = marker(URGENT);
    urgent.casting_time_index = CAST_TWO_SECONDS;
    let mut rig = Rig::new(
        vec![first, urgent],
        vec![
            timer(REPEATABLE, one(cast(FIRST, TARGET_T_HOSTILE, 0))),
            timer(
                REPEATABLE,
                one(cast(URGENT, TARGET_T_HOSTILE, CAST_INTERRUPT_PREVIOUS)),
            ),
        ],
    );
    let tank = rig.player_at(0.0);
    rig.engage(tank, 100.0);
    let creature = rig.creature;

    rig.tick();
    assert_eq!(rig.pending(creature), Some((URGENT, tank)));
}

/// `CAST_FORCE_TARGET_SELF` hands the cast to the target, which casts it on itself.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `DoCastSpellIfCan` (`caster = target`, :167-168)
#[tokio::test]
async fn a_force_target_self_cast_is_cast_by_the_target_on_itself() {
    const SELF_BUFF: u32 = 9021;
    let mut rig = Rig::new(
        vec![marker(SELF_BUFF)],
        vec![timer(
            REPEATABLE,
            one(cast(SELF_BUFF, TARGET_T_HOSTILE, CAST_FORCE_TARGET_SELF)),
        )],
    );
    let tank = rig.player_at(0.0);
    rig.engage(tank, 100.0);

    rig.tick();
    let caster = rig
        .fixture
        .map()
        .sim
        .aura
        .book
        .of(tank)
        .iter()
        .find(|aura| aura.spell == SELF_BUFF)
        .map(|aura| aura.caster);
    assert_eq!(caster, Some(tank), "the target cast the spell on itself");
}

/// `CAST_PLAYER_ONLY` narrows a random pick to players: a threat list holding only a creature
/// yields nobody, so nothing is cast.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `ACTION_T_CAST`
/// (`CAST_PLAYER_ONLY` → `SELECT_FLAG_PLAYER`, :792-793)
#[tokio::test]
async fn a_player_only_cast_ignores_a_creature_attacker() {
    const CHARGE: u32 = 9031;
    let mut rig = Rig::new(
        vec![marker(CHARGE)],
        vec![timer(
            REPEATABLE | COMBAT_ACTION,
            one(cast(CHARGE, TARGET_T_HOSTILE_RANDOM, CAST_PLAYER_ONLY)),
        )],
    );
    let guard = rig.fixture.spawn_creature(|creature| {
        creature.max_health = 100;
        creature.health = 100;
    });
    rig.engage(guard, 100.0);

    rig.tick();
    assert!(!rig.has_aura(guard, CHARGE), "a creature is not a player");

    let player = rig.player_at(0.0);
    rig.engage(player, 10.0);
    rig.tick();
    assert!(rig.has_aura(player, CHARGE));
}

/// An `EFLAG_COMBAT_ACTION` one-shot that comes due while the creature is mid-cast is not spent:
/// `CheckEvent` skips it while `CanExecuteCombatAction()` is false, and it fires the moment the
/// cast is over. The port spent it on the refused cast, so the heal at 50% never came.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CheckEvent` (:260-261) over
/// classic/src/game/AI/BaseAI/UnitAI.cpp `CanExecuteCombatAction` (:778-781)
#[tokio::test]
async fn a_combat_action_event_waits_out_a_cast_instead_of_spending_itself() {
    const HEAL: u32 = 9041;
    const BOLT: u32 = 9042;
    let mut rig = Rig::new(
        vec![marker(HEAL), marker(BOLT)],
        vec![timer(COMBAT_ACTION, one(cast(HEAL, TARGET_T_SELF, 0)))],
    );
    let tank = rig.player_at(0.0);
    rig.engage(tank, 100.0);
    let creature = rig.creature;
    // Mid-Lightning-Bolt.
    rig.fixture.map().sim.cast.pending.insert(
        creature,
        super::PendingCast {
            spell: BOLT,
            target: tank,
            cost: 0,
            complete_at: Instant::now() + std::time::Duration::from_secs(60),
            item_target: None,
            pushbacks: 0,
            cast_ms: 2000,
            item: None,
            dest: None,
            source: None,
            target_mask: 0,
            channel_only: false,
            pet_cast: false,
            do_not_proc: false,
            hide_in_combat_log: false,
            ignore_hit: false,
            ignore_costs: false,
            ignore_cooldowns: false,
            triggered_by: None,
        },
    );

    rig.tick();
    assert!(!rig.has_aura(creature, HEAL));
    assert!(
        !rig.spent(0),
        "the one-shot is not spent while the creature cannot act"
    );

    rig.fixture.map().sim.cast.pending.remove(&creature);
    rig.tick();
    assert!(
        rig.has_aura(creature, HEAL),
        "the event fires once the cast is over"
    );
    assert!(rig.spent(0));
}

/// When an `EFLAG_COMBAT_ACTION` event's FIRST action fails, its second and third do not run and
/// the event is not reset — it is due again on the next beat rather than a whole repeat window
/// later.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `ProcessEvent` (:620-624 and
/// :656-657)
#[tokio::test]
async fn a_combat_action_event_whose_first_action_fails_is_not_consumed() {
    const SHEEP: u32 = 9051;
    let mut rig = Rig::new(
        vec![marker(SHEEP)],
        vec![timer(
            COMBAT_ACTION,
            [
                cast(SHEEP, TARGET_T_HOSTILE_RANDOM_NOT_TOP, 0),
                ai::AiAction {
                    kind: ai::action::SET_PHASE,
                    params: [1, 0, 0],
                },
                ai::AiAction::default(),
            ],
        )],
    );
    let tank = rig.player_at(0.0);
    rig.engage(tank, 100.0);

    rig.tick();
    assert_eq!(
        rig.phase(),
        0,
        "action 2 is skipped behind a failed action 1"
    );
    assert!(!rig.spent(0), "the failed one-shot is still due");

    let second = rig.player_at(0.0);
    rig.engage(second, 10.0);
    rig.tick();
    assert!(rig.has_aura(second, SHEEP));
    assert_eq!(rig.phase(), 1, "with action 1 through, action 2 runs too");
    assert!(rig.spent(0));
}

/// A stunned creature does not cast: `Spell::CheckCast` → `CheckCasterAuras` refuses a stunned
/// caster (`SPELL_FAILED_STUNNED`). The port's creature cast path skipped `CheckCast` entirely.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCasterAuras` (:6085)
#[tokio::test]
async fn a_stunned_creature_does_not_cast() {
    const FIREBALL: u32 = 9061;
    const KIDNEY_SHOT: u32 = 408;
    let mut stun = spells::SpellTemplate::test_zeroed();
    stun.id = KIDNEY_SHOT;
    stun.apply_aura = [auras::AURA_MOD_STUN, 0, 0];
    let mut rig = Rig::new(
        vec![marker(FIREBALL), stun.clone()],
        vec![timer(REPEATABLE, one(cast(FIREBALL, TARGET_T_HOSTILE, 0)))],
    );
    let tank = rig.player_at(0.0);
    rig.engage(tank, 100.0);
    let creature = rig.creature;
    rig.hold(creature, &stun);

    rig.tick();
    assert!(
        !rig.has_aura(tank, FIREBALL),
        "a stunned creature casts nothing"
    );
}

/// A creature's cast is range-checked: a 30 yd spell is not thrown at a target 50 yd away.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckRange` (`SPELL_FAILED_OUT_OF_RANGE`,
/// :6236-6237)
#[tokio::test]
async fn a_creature_cast_is_held_to_the_spells_range() {
    const SHOOT: u32 = 9071;
    let mut shoot = marker(SHOOT);
    shoot.range_index = RANGE_30;
    let mut rig = Rig::new(vec![shoot], Vec::new());
    let far = rig.player_at(50.0);
    let near = rig.player_at(10.0);
    let creature = rig.creature;
    let now = Instant::now();

    assert!(
        !rig.fixture
            .map()
            .begin_creature_cast(creature, SHOOT, far, now)
    );
    assert!(!rig.has_aura(far, SHOOT), "50 yd is past the 30 yd band");
    assert!(
        rig.fixture
            .map()
            .begin_creature_cast(creature, SHOOT, near, now)
    );
    assert!(rig.has_aura(near, SHOOT));
}

/// Dana 804 has row 80401 "stop following on AI event A (5)" and row 80402 "start following on
/// AI event B (6)": an event A runs only the A row. The port ran EVERY receive row of the
/// receiver, so either event ran both. The answering row also sees its sender as
/// `TARGET_T_EVENT_SENDER`.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::ReceiveAIEvent`
/// (:1563-1575)
#[tokio::test]
async fn an_ai_event_runs_only_the_rows_that_listen_for_it() {
    const ON_A: u32 = 9081;
    const ON_B: u32 = 9082;
    const AI_EVENT_A: i32 = 5;
    const AI_EVENT_B: i32 = 6;
    let receive = |event_type: i32, spell: u32| ai::AiEvent {
        event_type: ai::event::RECEIVE_AI_EVENT,
        inverse_phase_mask: 0,
        chance: 100,
        flags: REPEATABLE,
        params: [event_type, 0, 0, 0, 0, 0],
        actions: one(cast(spell, TARGET_T_EVENT_SENDER, 0)),
    };
    let mut rig = Rig::new(
        vec![marker(ON_A), marker(ON_B)],
        vec![receive(AI_EVENT_A, ON_A), receive(AI_EVENT_B, ON_B)],
    );
    let receiver = rig.creature;
    let sender = rig.fixture.spawn_creature(|creature| {
        creature.entry = 7002;
        creature.position = Position {
            x: 3.0,
            ..creature.position
        };
    });

    rig.fixture.map().throw_ai_event(
        sender,
        AI_EVENT_A.unsigned_abs(),
        10.0,
        None,
        Instant::now(),
    );

    assert!(rig.has_aura(sender, ON_A), "the A row ran, at its sender");
    assert!(!rig.has_aura(sender, ON_B), "the B row did not");
    assert!(
        !rig.has_aura(receiver, ON_A),
        "the cast went to the sender, not the receiver"
    );
}

/// A warlock's Fear on a Defias Bandit that is meleeing him sends the bandit running from the
/// warlock for as long as the aura holds — and nothing else. The port ran the `EventAI`
/// `ACTION_T_FLEE_FOR_ASSIST` path instead: an "attempts to run away in fear!" emote, a fixed
/// 10 s `CreatureFamilyFleeDelay` window, a run toward the nearest idle friend, and an assistance
/// call at the end that pulled the whole camp.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetFleeing` (:9973-10014) →
/// classic/src/game/MotionGenerators/MotionMaster.cpp `MoveFleeing` (:453-464)
#[tokio::test]
async fn a_feared_creature_in_combat_runs_from_its_fear_without_seeking_help() {
    const FEAR: u32 = 5782;
    let mut fear = spells::SpellTemplate::test_zeroed();
    fear.id = FEAR;
    fear.effect = [APPLY_AURA, 0, 0];
    fear.apply_aura = [auras::AURA_MOD_FEAR, 0, 0];
    fear.implicit_target_a = [spells::TARGET_UNIT_ENEMY, 0, 0];
    fear.range_index = RANGE_ANYWHERE;
    let mut rig = Rig::new(vec![fear], Vec::new());
    let warlock = rig.player_at(3.0);
    rig.engage(warlock, 100.0);
    let bandit = rig.creature;
    // An idle camp-mate the old path would have run to and pulled.
    let _friend = rig.fixture.spawn_creature(|creature| {
        creature.position = Position {
            x: -8.0,
            ..creature.position
        };
    });

    super::cast_state::execute_cast(
        rig.fixture.map(),
        warlock,
        FEAR,
        bandit,
        0,
        None,
        None,
        true,
    );

    let map = rig.fixture.map();
    let state = map.sim.melee.state.get(&bandit).copied();
    assert!(
        state.is_some_and(|state| state.fleeing_until.is_none()),
        "no flee-for-assistance window"
    );
    assert_eq!(
        map.sim
            .motion_state
            .masters
            .get(&bandit)
            .map(super::MotionMaster::top_kind),
        Some(super::GeneratorKind::Fleeing),
        "the fear drives a plain fleeing generator"
    );
}

/// An `EVENT_T_SPELLHIT` row's `TARGET_T_ACTION_INVOKER` is the unit that cast at the creature:
/// `SpellHit(Unit* unit, …)` readies the row with that caster as its invoker. The port fired
/// spell-hit rows with no invoker, which the faithful target resolver turns into a failed action.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::SpellHit`
/// (:1667-1678)
#[tokio::test]
async fn a_spell_hit_row_answers_the_caster() {
    const STING: u32 = 9201;
    const RETORT: u32 = 9202;
    /// `SPELL_EFFECT_SCHOOL_DAMAGE`.
    const SCHOOL_DAMAGE: i32 = 2;
    let spell_hit = ai::AiEvent {
        event_type: ai::event::SPELLHIT,
        inverse_phase_mask: 0,
        chance: 100,
        flags: REPEATABLE,
        // Any spell id, any school.
        params: [0, -1, 0, 0, 0, 0],
        actions: one(cast(RETORT, TARGET_T_ACTION_INVOKER, 0)),
    };
    let mut sting = spells::SpellTemplate::test_zeroed();
    sting.id = STING;
    sting.effect = [SCHOOL_DAMAGE, 0, 0];
    sting.base_points = [9, 0, 0];
    sting.implicit_target_a = [spells::TARGET_UNIT_ENEMY, 0, 0];
    sting.range_index = RANGE_ANYWHERE;
    let mut rig = Rig::new(vec![sting, marker(RETORT)], vec![spell_hit]);
    let hunter = rig.player_at(5.0);
    let creature = rig.creature;

    super::cast_state::execute_cast(
        rig.fixture.map(),
        hunter,
        STING,
        creature,
        0,
        None,
        None,
        true,
    );

    assert!(
        rig.has_aura(hunter, RETORT),
        "the creature answered the caster"
    );
}

/// `EVENT_T_SPELLHIT` hears EVERY spell that lands on the creature, not only the damaging ones: an
/// aura-only spell (a debuff, a dummy marker) and a heal ready the row too. The port fired it only
/// from its damage, power-burn and avoided-cast paths.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1344-1345,
/// `unit->AI()->SpellHit(m_caster, m_spellInfo)` for every target) → classic/src/game/AI/EventAI/
/// CreatureEventAI.cpp `CreatureEventAI::SpellHit`
#[tokio::test]
async fn a_spell_hit_row_hears_an_aura_only_spell() {
    const MARK: u32 = 9211;
    const RETORT: u32 = 9212;
    let spell_hit = ai::AiEvent {
        event_type: ai::event::SPELLHIT,
        inverse_phase_mask: 0,
        chance: 100,
        flags: REPEATABLE,
        // Any spell id, any school.
        params: [0, -1, 0, 0, 0, 0],
        actions: one(cast(RETORT, TARGET_T_ACTION_INVOKER, 0)),
    };
    let mut rig = Rig::new(vec![marker(MARK), marker(RETORT)], vec![spell_hit]);
    let hunter = rig.player_at(5.0);
    let creature = rig.creature;

    super::cast_state::execute_cast(
        rig.fixture.map(),
        hunter,
        MARK,
        creature,
        0,
        None,
        None,
        true,
    );

    assert!(rig.has_aura(creature, MARK), "the marker landed");
    assert!(
        rig.has_aura(hunter, RETORT),
        "the creature's SPELLHIT row answered an aura-only spell"
    );
}

/// A creature of `entry` and `faction` at `x`, with a live `EventAI` state for its rows.
fn listener(fixture: &mut TestMap, entry: u32, faction: u32, x: f32) -> ObjectGuid {
    let guid = fixture.spawn_creature(|creature| {
        creature.entry = entry;
        creature.faction = faction;
        creature.position = Position {
            x,
            ..creature.position
        };
    });
    let events = fixture.map().sim.ai_store.events(entry).to_vec();
    let state = ai::AiState::new(&events, Instant::now().into_std(), &mut rand::rng());
    fixture.map().sim.ai.insert(guid, state);
    guid
}

/// The phase of `creature`'s `EventAI`.
fn phase_of(fixture: &mut TestMap, creature: ObjectGuid) -> u32 {
    fixture
        .map()
        .sim
        .ai
        .get(&creature)
        .map_or(0, |state| state.phase)
}

/// A non-custom AI event (`AI_EVENT_JUST_DIED`, 0) thrown around goes only to the creatures that
/// could join the sender's fight against the invoker — `AnyAssistCreatureInRangeCheck` — not to
/// every listener in range: a hostile neighbour with a listening row ignores it. Custom events
/// (`AI_EVENT_CUSTOM_EVENTAI_A..F`) still reach every living creature in range.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::SendAIEventAround` (:615-654) —
/// `AnyUnitInObjectRangeCheck` for the custom types, `AnyAssistCreatureInRangeCheck(m_unit,
/// invoker, radius)` otherwise
#[tokio::test]
async fn a_non_custom_ai_event_reaches_only_creatures_that_can_assist() {
    const CAMP: u32 = 1;
    const FOE: u32 = 2;
    const LISTENER: u32 = 7101;
    const AI_EVENT_JUST_DIED: u32 = 0;
    const AI_EVENT_CUSTOM_A: u32 = 5;
    let set_phase = |event_type: u32, phase: i32| ai::AiEvent {
        event_type: ai::event::RECEIVE_AI_EVENT,
        inverse_phase_mask: 0,
        chance: 100,
        flags: REPEATABLE,
        params: [i32::try_from(event_type).unwrap_or(0), 0, 0, 0, 0, 0],
        actions: one(ai::AiAction {
            kind: ai::action::SET_PHASE,
            params: [phase, 0, 0],
        }),
    };
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_faction_template(CAMP, 0, 1, 1, 2);
        dbc.push_faction_template(FOE, 0, 2, 2, 1);
    });
    fixture.map().sim.ai_store = std::sync::Arc::new(ai::AiStore::for_test(
        LISTENER,
        vec![
            set_phase(AI_EVENT_JUST_DIED, 3),
            set_phase(AI_EVENT_CUSTOM_A, 4),
        ],
    ));
    let sender = listener(&mut fixture, 7100, CAMP, 0.0);
    let friend = listener(&mut fixture, LISTENER, CAMP, 3.0);
    let stranger = listener(&mut fixture, LISTENER, FOE, 4.0);
    let invoker = fixture.spawn_creature(|creature| {
        creature.faction = FOE;
        creature.position = Position {
            x: 6.0,
            ..creature.position
        };
    });

    fixture.map().throw_ai_event(
        sender,
        AI_EVENT_JUST_DIED,
        10.0,
        Some(invoker),
        Instant::now(),
    );

    assert_eq!(phase_of(&mut fixture, friend), 3, "an ally can assist");
    assert_eq!(
        phase_of(&mut fixture, stranger),
        0,
        "a creature that cannot assist the sender never hears a non-custom event"
    );

    fixture.map().throw_ai_event(
        sender,
        AI_EVENT_CUSTOM_A,
        10.0,
        Some(invoker),
        Instant::now(),
    );

    assert_eq!(
        phase_of(&mut fixture, stranger),
        4,
        "a custom event reaches every living unit in range"
    );
}

/// `Spell::CheckCast`'s target refusals apply to a creature's cast too: a spell with
/// `SPELL_ATTR_EX_EXCLUDE_CASTER` is not cast at the caster itself (`BAD_TARGETS`), a death-only
/// spell (`SPELL_ATTR_EX3_ONLY_ON_GHOSTS`) is not cast at a living target (`TARGET_NOT_DEAD`), and
/// nothing is cast at a player riding a taxi (`BAD_TARGETS`).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4824-4825, :4838-4847,
/// :4902-4908)
#[tokio::test]
async fn a_creature_cast_honours_checkcasts_target_refusals() {
    const SPARK: u32 = 9301;
    const RAISE: u32 = 9302;
    const BOLT: u32 = 9303;
    /// `SPELL_ATTR_EX3_ONLY_ON_GHOSTS`. upstream: SpellDefines.h (:150).
    const ONLY_ON_GHOSTS: u32 = 0x0000_1000;
    let mut spark = marker(SPARK);
    spark.attributes_ex = spells::SPELL_ATTR_EX_EXCLUDE_CASTER;
    let mut raise = marker(RAISE);
    raise.attributes_ex3 = ONLY_ON_GHOSTS;
    let mut rig = Rig::new(vec![spark, raise, marker(BOLT)], Vec::new());
    let creature = rig.creature;
    let rider = rig.player_at(5.0);
    let now = Instant::now();

    assert!(
        !rig.fixture
            .map()
            .begin_creature_cast(creature, SPARK, creature, now),
        "an exclude-caster spell is never cast at the caster"
    );
    assert!(
        !rig.fixture
            .map()
            .begin_creature_cast(creature, RAISE, rider, now),
        "a death-only spell needs a dead target"
    );

    rig.fixture.map().sim.transport.taxi_flights.insert(
        rider,
        super::taxi_state::TaxiFlight {
            routes: Vec::new(),
            spline: Vec::new(),
            arrivals: Vec::new(),
            location_index: 0,
            launched: now,
        },
    );
    assert!(
        !rig.fixture
            .map()
            .begin_creature_cast(creature, BOLT, rider, now),
        "a player on a taxi is not a target"
    );
    rig.fixture.map().sim.transport.taxi_flights.remove(&rider);
    assert!(
        rig.fixture
            .map()
            .begin_creature_cast(creature, BOLT, rider, now),
        "the same cast goes off once they land"
    );
}

/// A creature's cast is priced and gated against the pool the spell's `powerType` names, not its one
/// stored pool whatever that is: a warrior-class creature (rage, `power_type` 1) cannot pay a mana
/// cost out of its rage, while a rage cost is gated on and paid from that rage.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckPower` (`GetPower(Powers(
/// m_spellInfo->powerType)) < m_powerCost` → `SPELL_FAILED_NO_POWER`) and `Spell::TakePower`
#[tokio::test]
async fn a_creature_cast_is_paid_from_the_pool_the_spell_names() {
    const MANA_BOLT: u32 = 9311;
    const RAGE_STRIKE: u32 = 9312;
    /// `POWER_RAGE`.
    const RAGE: u8 = 1;
    let mut bolt = marker(MANA_BOLT);
    bolt.power_type = 0;
    bolt.mana_cost = 50;
    let mut strike = marker(RAGE_STRIKE);
    strike.power_type = u32::from(RAGE);
    strike.mana_cost = 100;
    let mut rig = Rig::new(vec![bolt, strike], Vec::new());
    let creature = rig.creature;
    if let Some(crate::entities::Entity::Creature(warrior)) =
        rig.fixture.map().sim.map.get_mut(creature)
    {
        warrior.power_type = RAGE;
        warrior.max_mana = 1000;
        warrior.mana = 500;
    }
    let tank = rig.player_at(5.0);
    let now = Instant::now();

    assert!(
        !rig.fixture
            .map()
            .begin_creature_cast(creature, MANA_BOLT, tank, now),
        "a rage creature has no mana to pay a mana cost with"
    );
    assert!(
        rig.fixture
            .map()
            .begin_creature_cast(creature, RAGE_STRIKE, tank, now),
        "a rage cost is paid from the rage pool"
    );
    let rage = match rig.fixture.map().sim.map.get(creature) {
        Some(crate::entities::Entity::Creature(warrior)) => warrior.mana,
        _ => 0,
    };
    assert_eq!(rage, 400);
}

/// A spell-list `ATTACK` row resolves through `SelectAttackingTarget` with its kind, position,
/// spell and select flags: the Venomtail Scorpid's Venom Sting (spell list 312701: TOPAGGRO,
/// `SELECT_FLAG_NOT_AURA`) goes to the highest-threat unit that does NOT already carry the sting,
/// and an interrupt row with `SELECT_FLAG_PLAYER | SELECT_FLAG_CASTING` picks only a casting
/// player. The port resolved every non-random kind to nothing and ignored those flags.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::ChooseTarget` (:1337-1342) →
/// classic/src/game/Entities/Unit.cpp `Unit::SelectAttackingTarget` / `MeetsSelectAttackingRequirement`
#[tokio::test]
async fn a_spell_list_attack_row_honours_its_kind_and_select_flags() {
    const STING: u32 = 9321;
    const KICK: u32 = 9322;
    /// `ATTACKING_TARGET_RANDOM` / `ATTACKING_TARGET_TOPAGGRO`.
    const RANDOM: u32 = 0;
    const TOPAGGRO: u32 = 1;
    /// `SELECT_FLAG_PLAYER | SELECT_FLAG_CASTING`, `SELECT_FLAG_NOT_AURA`.
    const PLAYER_CASTING: u32 = 0x8002;
    const NOT_AURA: u32 = 0x0200;
    let targeting = |param1: u32, param3: u32| crate::spell_list::SpellListTargeting {
        id: 1,
        kind: crate::spell_list::targeting_type::ATTACK,
        param1,
        param2: 0,
        param3,
        unit_condition: -1,
    };
    let sting = marker(STING);
    let mut rig = Rig::new(vec![sting.clone(), marker(KICK)], Vec::new());
    let tank = rig.player_at(2.0);
    let healer = rig.player_at(4.0);
    rig.engage(tank, 300.0);
    rig.engage(healer, 100.0);
    let creature = rig.creature;

    assert_eq!(
        rig.fixture
            .map()
            .resolve_attack_target(creature, STING, &targeting(TOPAGGRO, NOT_AURA)),
        Some(Some(tank)),
        "the top of the threat list"
    );
    rig.hold(tank, &sting);
    assert_eq!(
        rig.fixture
            .map()
            .resolve_attack_target(creature, STING, &targeting(TOPAGGRO, NOT_AURA)),
        Some(Some(healer)),
        "the tank already carries the sting: the next one down"
    );

    assert_eq!(
        rig.fixture
            .map()
            .resolve_attack_target(creature, KICK, &targeting(RANDOM, PLAYER_CASTING)),
        None,
        "nobody is casting"
    );
    rig.fixture.map().sim.cast.pending.insert(
        healer,
        super::cast_state::PendingCast {
            spell: STING,
            target: creature,
            cost: 0,
            complete_at: Instant::now() + std::time::Duration::from_secs(2),
            item: None,
            item_target: None,
            pushbacks: 0,
            cast_ms: 2000,
            dest: None,
            source: None,
            target_mask: 0,
            channel_only: false,
            pet_cast: false,
            do_not_proc: false,
            hide_in_combat_log: false,
            ignore_hit: false,
            ignore_costs: false,
            ignore_cooldowns: false,
            triggered_by: None,
        },
    );
    assert_eq!(
        rig.fixture
            .map()
            .resolve_attack_target(creature, KICK, &targeting(RANDOM, PLAYER_CASTING)),
        Some(Some(healer)),
        "only the casting player"
    );
}

/// A spell-list `ATTACK` row's unit condition gates its candidates even though the pick is for a
/// spell: upstream tests `unitConditionId` only after a spell block whose every arm returns, so
/// its "random player with a dispellable magic debuff" row (targeting 123, condition 150) picks any
/// player. A condition nobody meets (here: one the store does not hold, which fails closed) leaves
/// the row without a target. See `UPSTREAM_BUGS.md` U56.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeetsSelectAttackingRequirement`
/// (:12197-12198)
#[tokio::test]
async fn a_spell_list_attack_rows_unit_condition_gates_its_candidates() {
    const DISPEL: u32 = 9331;
    let mut rig = Rig::new(vec![marker(DISPEL)], Vec::new());
    let tank = rig.player_at(2.0);
    rig.engage(tank, 300.0);
    let creature = rig.creature;
    let row = |unit_condition: i32| crate::spell_list::SpellListTargeting {
        id: 123,
        kind: crate::spell_list::targeting_type::ATTACK,
        param1: 0,
        param2: 0,
        // `SELECT_FLAG_PLAYER`.
        param3: 0x0002,
        unit_condition,
    };

    assert_eq!(
        rig.fixture
            .map()
            .resolve_attack_target(creature, DISPEL, &row(-1)),
        Some(Some(tank))
    );
    assert_eq!(
        rig.fixture
            .map()
            .resolve_attack_target(creature, DISPEL, &row(150)),
        None,
        "the unit condition is read"
    );
}

/// A spell-list `ATTACK` row with `SELECT_FLAG_USE_EFFECT_RADIUS` only checks that someone stands
/// inside the spell's radius: the pick is not passed to the cast, which names no unit (`nullptr`),
/// rather than being aimed at the caster. Nobody inside the radius fails the row.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::ChooseTarget` (:1337-1342, "these
/// select flags only check if target exists but doesnt pass it to cast")
#[tokio::test]
async fn a_spell_list_effect_radius_row_hands_its_cast_no_unit() {
    const NOVA: u32 = 9332;
    let mut nova = marker(NOVA);
    nova.radius_index = [RADIUS_10, 0, 0];
    nova.range_index = RANGE_SELF;
    let mut rig = Rig::new(vec![nova], Vec::new());
    let far = rig.player_at(30.0);
    rig.engage(far, 100.0);
    let creature = rig.creature;
    let row = crate::spell_list::SpellListTargeting {
        id: 0,
        kind: crate::spell_list::targeting_type::ATTACK,
        // `ATTACKING_TARGET_NEAREST_BY`.
        param1: 3,
        param2: 0,
        // `SELECT_FLAG_USE_EFFECT_RADIUS`.
        param3: 0x2000,
        unit_condition: -1,
    };

    assert_eq!(
        rig.fixture
            .map()
            .resolve_attack_target(creature, NOVA, &row),
        None,
        "nobody inside the radius: the row fails"
    );
    let near = rig.player_at(2.0);
    rig.engage(near, 50.0);
    assert_eq!(
        rig.fixture
            .map()
            .resolve_attack_target(creature, NOVA, &row),
        Some(None),
        "someone inside the radius: the row succeeds with no unit for its cast"
    );
}

/// `EFLAG_RANGED_MODE_ONLY` (0x100) and `EFLAG_MELEE_MODE_ONLY` (0x200) gate an event on the
/// creature's live stance: Drywhisker Surveyor 2573 has one Frostbolt row for ranged mode
/// (257305) and one for melee mode (257306), and only the one matching its stance may fire.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CheckEvent` (:270-279)
#[tokio::test]
async fn ranged_and_melee_mode_only_rows_follow_the_creatures_stance() {
    const RANGED_ONLY: u32 = 0x100;
    const MELEE_ONLY: u32 = 0x200;
    const RANGED_BOLT: u32 = 9061;
    const MELEE_BOLT: u32 = 9062;
    const EVADE_RANGED: u32 = 9063;
    let mut evade = timer(
        RANGED_ONLY,
        one(cast(EVADE_RANGED, TARGET_T_SELF, CAST_TRIGGERED)),
    );
    evade.event_type = ai::event::EVADE;
    let mut rig = Rig::new(
        vec![
            marker(RANGED_BOLT),
            marker(MELEE_BOLT),
            marker(EVADE_RANGED),
        ],
        vec![
            timer(
                RANGED_ONLY | REPEATABLE,
                one(cast(RANGED_BOLT, TARGET_T_SELF, CAST_TRIGGERED)),
            ),
            timer(
                MELEE_ONLY | REPEATABLE,
                one(cast(MELEE_BOLT, TARGET_T_SELF, CAST_TRIGGERED)),
            ),
            evade,
        ],
    );
    let tank = rig.player_at(0.0);
    rig.engage(tank, 100.0);
    let creature = rig.creature;

    // Melee stance (the default).
    rig.tick();
    rig.fixture
        .map()
        .fire_ai_event(creature, ai::event::EVADE, None, Instant::now());
    assert!(
        rig.has_aura(creature, MELEE_BOLT),
        "the melee row fires in melee mode"
    );
    assert!(
        !rig.has_aura(creature, RANGED_BOLT),
        "the ranged row waits in melee mode"
    );
    assert!(
        !rig.has_aura(creature, EVADE_RANGED),
        "a ranged-only hook row waits in melee mode too"
    );
    assert!(!rig.spent(2), "a gated hook row is not consumed");

    // Ranged stance.
    super::ranged_mode::set_current_ranged_mode(rig.fixture.map(), creature, true, Instant::now());
    for timer in &mut rig
        .fixture
        .map()
        .sim
        .ai
        .get_mut(&creature)
        .expect("ai state")
        .timers
    {
        timer.next_at = Some(Instant::now().into_std());
    }
    super::aura_state::clear_unit_auras(rig.fixture.map(), creature);
    rig.tick();
    rig.fixture
        .map()
        .fire_ai_event(creature, ai::event::EVADE, None, Instant::now());
    assert!(
        rig.has_aura(creature, RANGED_BOLT),
        "the ranged row fires in ranged mode"
    );
    assert!(
        !rig.has_aura(creature, MELEE_BOLT),
        "the melee row waits in ranged mode"
    );
    assert!(rig.has_aura(creature, EVADE_RANGED));
}

/// A `creature_ai_scripts` row with a negative `creature_id` belongs to the one DB spawn whose guid
/// it names, on top of that spawn's entry rows: General Rajaxx (guid 155940) runs row 1534108;
/// another spawn of the same entry does not, and neither does a summon.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::InitAI` (:150-161)
#[tokio::test]
async fn a_guid_keyed_row_runs_on_its_own_spawn_only() {
    let set_phase = |phase| ai::AiEvent {
        event_type: ai::event::EVADE,
        inverse_phase_mask: 0,
        chance: 100,
        flags: 0,
        params: [0; 6],
        actions: one(ai::AiAction {
            kind: ai::action::SET_PHASE,
            params: [phase, 0, 0],
        }),
    };
    let mut fixture = TestMap::new();
    let keyed = fixture.spawn_creature(|creature| creature.entry = ENTRY);
    let other = fixture.spawn_creature(|creature| creature.entry = ENTRY);
    let key = i32::try_from(keyed.counter()).expect("small counter");
    fixture.map().sim.ai_store = std::sync::Arc::new(ai::AiStore::from_rows(vec![
        (i32::try_from(ENTRY).expect("entry"), set_phase(1)),
        (-key, set_phase(2)),
    ]));
    let now = Instant::now();
    for guid in [keyed, other] {
        fixture
            .map()
            .sim
            .spawns
            .creature_guids
            .insert(guid.counter(), guid);
        fixture.map().init_creature_ai(guid, ENTRY, now);
        fixture
            .map()
            .fire_ai_event(guid, ai::event::EVADE, None, now);
    }

    assert_eq!(
        phase_of(&mut fixture, keyed),
        2,
        "the spawn runs its entry row, then its own guid row"
    );
    assert_eq!(
        phase_of(&mut fixture, other),
        1,
        "another spawn of the entry runs only the entry row"
    );
}

/// A creature's `EventAI` resets when it gets HOME, not when the evade starts: `EnterEvadeMode`
/// runs only the `EVADE` rows, `JustReachedHome` runs the `REACHED_HOME` rows and then `Reset()`,
/// and `EVENT_T_TIMER_OOC` waits while the creature is in evade mode. So an out-of-combat buff or
/// say does not go off during the leash run.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `EnterEvadeMode` (:1475-1490),
/// `JustReachedHome` (:1462-1473), `CheckEvent` `EVENT_T_TIMER_OOC` (:289-292)
#[tokio::test]
async fn out_of_combat_timers_wait_for_the_run_home_to_finish() {
    const FROST_ARMOR: u32 = 9071;
    let ooc = ai::AiEvent {
        event_type: ai::event::TIMER_OOC,
        inverse_phase_mask: 0,
        chance: 100,
        flags: REPEATABLE,
        params: [0, 0, 600_000, 600_000, 0, 0],
        actions: one(cast(FROST_ARMOR, TARGET_T_SELF, CAST_TRIGGERED)),
    };
    let mut rig = Rig::new(vec![marker(FROST_ARMOR)], vec![ooc]);
    let creature = rig.creature;
    // The OOC row already fired before the pull and is cooling down.
    rig.fixture
        .map()
        .sim
        .ai
        .get_mut(&creature)
        .and_then(|state| state.timers.first_mut())
        .expect("timer")
        .next_at = Some((Instant::now() + std::time::Duration::from_secs(600)).into_std());
    let tank = rig.player_at(5.0);
    rig.engage(tank, 100.0);
    let home = Position {
        x: 40.0,
        ..rig
            .fixture
            .map()
            .sim
            .map
            .get(creature)
            .expect("creature")
            .position()
    };

    rig.fixture.map().evade(creature, home);
    rig.tick();
    assert!(
        !rig.has_aura(creature, FROST_ARMOR),
        "no out-of-combat action while running home"
    );

    // Home: the run-home generator pops and the arrival funnel runs.
    if let Some(mm) = rig
        .fixture
        .map()
        .sim
        .motion_state
        .masters
        .get_mut(&creature)
    {
        mm.pop();
    }
    rig.fixture.map().fire_reached_home(creature);
    rig.tick();
    assert!(
        rig.has_aura(creature, FROST_ARMOR),
        "Reset at home re-arms the OOC timer on its initial window"
    );
}

/// `EVENT_T_TARGET_CASTING` asks `IsNonMeleeSpellCasted(false, false, true)`: `skipChanneled` is
/// false, so a victim channelling Drain Life or Arcane Missiles counts as casting and the Scarlet
/// Vanguard's 'Shield Bash when Player Casts a Spell' row (154004) kicks it.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CheckEvent` (:376-378)
#[tokio::test]
async fn target_casting_counts_a_channelled_spell() {
    const KICK: u32 = 9081;
    const DRAIN_LIFE: u32 = 9082;
    let row = ai::AiEvent {
        event_type: ai::event::TARGET_CASTING,
        inverse_phase_mask: 0,
        chance: 100,
        flags: REPEATABLE,
        params: [10_000, 10_000, 0, 0, 0, 0],
        actions: one(cast(KICK, TARGET_T_HOSTILE, CAST_TRIGGERED)),
    };
    let mut rig = Rig::new(vec![marker(KICK)], vec![row]);
    let warlock = rig.player_at(3.0);
    rig.engage(warlock, 100.0);
    rig.fixture.map().sim.cast.channels.insert(
        warlock,
        super::cast_state::SpellChannel {
            spell: DRAIN_LIFE,
            target: rig.creature,
            ends_at: Instant::now() + std::time::Duration::from_secs(5),
            interrupt_flags: 0,
            pushback: false,
            pushbacks: 0,
            triggered: false,
            struck: Vec::new(),
            quest_targets: Vec::new(),
            finish: None,
        },
    );

    rig.tick();

    assert!(
        rig.has_aura(warlock, KICK),
        "a channelling victim is interrupted"
    );
}

/// A triggered channel is no cast to `IsNonMeleeSpellCasted`, which skips it: a victim who channels
/// only that is not kicked for it.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsNonMeleeSpellCasted` (:4372)
#[tokio::test]
async fn target_casting_leaves_out_a_triggered_channel() {
    const KICK: u32 = 9083;
    const SHREDDER: u32 = 9084;
    let row = ai::AiEvent {
        event_type: ai::event::TARGET_CASTING,
        inverse_phase_mask: 0,
        chance: 100,
        flags: REPEATABLE,
        params: [10_000, 10_000, 0, 0, 0, 0],
        actions: one(cast(KICK, TARGET_T_HOSTILE, CAST_TRIGGERED)),
    };
    let mut rig = Rig::new(vec![marker(KICK)], vec![row]);
    let driver = rig.player_at(3.0);
    rig.engage(driver, 100.0);
    rig.fixture.map().sim.cast.channels.insert(
        driver,
        super::cast_state::SpellChannel {
            spell: SHREDDER,
            target: driver,
            ends_at: Instant::now() + std::time::Duration::from_secs(5),
            interrupt_flags: 0,
            pushback: false,
            pushbacks: 0,
            triggered: true,
            struck: Vec::new(),
            quest_targets: Vec::new(),
            finish: None,
        },
    );

    rig.tick();

    assert!(!rig.has_aura(driver, KICK), "nothing is cast to interrupt");
}

/// `EVENT_T_FACING_TARGET` holds the creature to 5 yd of its victim, measured as
/// `GetDistance(…, DIST_CALC_COMBAT_REACH)`, as well as to the arc: Syndicate Footpad 2240's
/// 'Cast Backstab on Facing Target Back' row (224001) does not fire from 15 yd behind a player.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CheckEvent` (:525-536,
/// `isInBackInMap(m_creature, 5.0f)` / `isInFrontInMap(m_creature, 5.0f)`),
/// classic/src/game/Entities/Object.cpp `WorldObject::isInBack` / `isInFront` (:1572-1580)
#[tokio::test]
async fn facing_target_needs_the_creature_within_five_yards() {
    const BACKSTAB: u32 = 9091;
    const FRONT: u32 = 9092;
    let row = |back_or_front, spell| ai::AiEvent {
        event_type: ai::event::FACING_TARGET,
        inverse_phase_mask: 0,
        chance: 100,
        flags: REPEATABLE,
        params: [back_or_front, 0, 10_000, 10_000, 0, 0],
        actions: one(cast(spell, TARGET_T_HOSTILE, CAST_TRIGGERED)),
    };
    let mut rig = Rig::new(
        vec![marker(BACKSTAB), marker(FRONT)],
        vec![row(0, BACKSTAB), row(1, FRONT)],
    );
    // The player stands 15 yd east of the creature, back turned (facing east, away from it).
    let player = rig.player_at(15.0);
    rig.engage(player, 100.0);
    rig.tick();
    assert!(
        !rig.has_aura(player, BACKSTAB),
        "no backstab from 15 yd behind"
    );

    // Step in to 3 yd, still behind.
    let at = rig
        .fixture
        .map()
        .sim
        .map
        .get(player)
        .expect("player")
        .position();
    rig.fixture
        .map()
        .sim
        .map
        .update_position(player, Position { x: 3.0, ..at });
    rig.tick();
    assert!(
        rig.has_aura(player, BACKSTAB),
        "backstab within 5 yd behind"
    );
    assert!(
        !rig.has_aura(player, FRONT),
        "the front row needs the front arc"
    );
}

/// `EVENT_T_TARGET_NOT_REACHABLE` asks the creature's CURRENT motion generator, and only a chase
/// answers anything but the base `MovementGenerator::IsReachable`'s `true`: a creature fighting a
/// victim on a ledge it has no way up to, with no chase on its motion stack, does not fire the row.
/// The port routed a path to the victim itself and fired.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CheckEvent` (:547-550,
/// `GetMotionMaster()->GetCurrent()->IsReachable()`), classic/src/game/MotionGenerators/MovementGenerator.h
/// `MovementGenerator::IsReachable`
#[tokio::test]
async fn target_not_reachable_asks_the_current_motion_generator() {
    const UNREACHABLE: u32 = 9101;
    let row = ai::AiEvent {
        event_type: ai::event::TARGET_NOT_REACHABLE,
        inverse_phase_mask: 0,
        chance: 100,
        flags: REPEATABLE,
        params: [10_000, 10_000, 0, 0, 0, 0],
        actions: one(cast(UNREACHABLE, TARGET_T_HOSTILE, CAST_TRIGGERED)),
    };
    let base = TestMap::new().with_terrain_navmesh(&[super::harness::terrain::plain_and_hill()]);
    let mut rig = Rig::on(base, vec![marker(UNREACHABLE)], vec![row]);
    let creature = rig.creature;
    let (x, y, z) = super::harness::terrain::PLAIN;
    let at = rig
        .fixture
        .map()
        .sim
        .map
        .get(creature)
        .expect("creature")
        .position();
    rig.fixture
        .map()
        .sim
        .map
        .update_position(creature, Position { x, y, z, ..at });
    let (lx, ly, lz) = super::harness::terrain::LEDGE;
    let victim = rig.fixture.spawn_player(|player| {
        player.position = Position {
            x: lx,
            y: ly,
            z: lz,
            ..player.position
        };
    });
    rig.engage(victim, 100.0);

    rig.tick();

    assert!(
        !rig.has_aura(victim, UNREACHABLE),
        "with no chase on its motion stack the victim reads as reachable"
    );
}

/// `EVENT_T_TARGET_NOT_REACHABLE`'s `IsCombatMovement()` is the `UNIT_STAT_NO_COMBAT_MOVEMENT` test
/// alone, and a chase's `IsReachable` is the `m_reachable` / `i_targetReached` it last stored: a
/// root freezes the chase (its `Update` returns at `HandleMovementFailure`) without touching
/// either. So a chaser rooted after its relaunch across the trench was refused still fires the
/// row, while one rooted beside its victim does not fire however far the victim then walks. The
/// port never fired for a rooted creature, and derived reachability from where the units stand.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CheckEvent` (:547-550),
/// classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::IsCombatMovement`,
/// classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `TargetedMovementGeneratorMedium::Update` (:82-86), `ChaseMovementGenerator::IsReachable`
#[tokio::test]
async fn target_not_reachable_reads_a_rooted_chasers_stored_reachability() {
    use super::harness::terrain;
    const UNREACHABLE: u32 = 9102;
    for (victim_at, walks_to, fires, case) in [
        (
            terrain::TRENCH_EAST,
            None,
            true,
            "rooted after the relaunch across the trench was refused",
        ),
        (
            (-68.0, -23.0, 0.0),
            Some((-110.0, -23.0, 0.0)),
            false,
            "rooted beside the victim, which then walks off",
        ),
    ] {
        let row = ai::AiEvent {
            event_type: ai::event::TARGET_NOT_REACHABLE,
            inverse_phase_mask: 0,
            chance: 100,
            flags: REPEATABLE,
            params: [10_000, 10_000, 0, 0, 0, 0],
            actions: one(cast(UNREACHABLE, TARGET_T_HOSTILE, CAST_TRIGGERED)),
        };
        let base = TestMap::new().with_terrain_navmesh(&[terrain::trench()]);
        let mut rig = Rig::on(base, vec![marker(UNREACHABLE)], vec![row]);
        let creature = rig.creature;
        let (x, y, z) = terrain::TRENCH_WEST;
        let map = rig.fixture.map();
        let at = map.sim.map.get(creature).expect("creature").position();
        map.sim
            .map
            .update_position(creature, Position { x, y, z, ..at });
        let (vx, vy, vz) = victim_at;
        let victim = rig.fixture.spawn_player(|player| {
            player.position = Position {
                x: vx,
                y: vy,
                z: vz,
                ..player.position
            };
        });
        let map = rig.fixture.map();
        let now = Instant::now();
        map.begin_attack(creature, victim, now);
        super::threat_state::add_threat(map, creature, victim, 50.0, now);
        // The first relaunch, the next frame's arrival, and the relaunch after the 250 ms recheck.
        for ms in [0, 1, 300] {
            let at = now + std::time::Duration::from_millis(ms);
            super::motion_state::update_motion(map, at, true);
            super::motion_state::update_motion(map, at, false);
        }

        map.sim.ai_rooted.insert(creature);
        if let Some((wx, wy, wz)) = walks_to {
            let at = map.sim.map.get(victim).expect("victim").position();
            map.sim.map.update_position(
                victim,
                Position {
                    x: wx,
                    y: wy,
                    z: wz,
                    ..at
                },
            );
        }
        let later = now + std::time::Duration::from_millis(700);
        super::motion_state::update_motion(map, later, true);
        super::motion_state::update_motion(map, later, false);
        rig.tick();

        assert_eq!(rig.has_aura(victim, UNREACHABLE), fires, "{case}");
    }
}

/// `EVENT_T_KILL` fires on every kill the creature makes; only a row whose `playerOnly` (param 3)
/// is 1 passes over a victim that is not a player. upstream: classic/src/game/AI/EventAI/
/// CreatureEventAI.cpp `CreatureEventAI::KilledUnit` (every victim) and `CheckEvent`'s
/// `EVENT_T_KILL` arm (`if (event.kill.playerOnly == 1 && actionInvoker->GetTypeId() !=
/// TYPEID_PLAYER) return false;`).
#[tokio::test]
async fn a_kill_row_answers_every_victim_unless_it_is_player_only() {
    const ANY_VICTIM: u32 = 990_001;
    const PLAYER_VICTIM: u32 = 990_002;
    let kill_row = |player_only: i32, spell: u32| ai::AiEvent {
        event_type: ai::event::KILL,
        inverse_phase_mask: 0,
        chance: 100,
        flags: REPEATABLE,
        params: [0, 0, player_only, 0, 0, 0],
        actions: one(cast(spell, TARGET_T_SELF, CAST_TRIGGERED)),
    };
    for (victim_is_player, any_fires, player_only_fires) in
        [(false, true, false), (true, true, true)]
    {
        // Arrange
        let mut rig = Rig::new(
            vec![marker(ANY_VICTIM), marker(PLAYER_VICTIM)],
            vec![kill_row(0, ANY_VICTIM), kill_row(1, PLAYER_VICTIM)],
        );
        let creature = rig.creature;
        let victim = if victim_is_player {
            rig.player_at(5.0)
        } else {
            rig.fixture.spawn_creature(|c| {
                c.entry = ENTRY + 1;
                c.max_health = 100;
                c.health = 0;
                c.position.x = 5.0;
            })
        };

        // Act
        rig.fixture.map().handle_lethal_blow(
            victim,
            creature,
            victim_is_player,
            super::DurabilityLoss::No,
            Instant::now(),
        );

        // Assert
        assert_eq!(
            rig.has_aura(creature, ANY_VICTIM),
            any_fires,
            "player victim: {victim_is_player}: a plain kill row"
        );
        assert_eq!(
            rig.has_aura(creature, PLAYER_VICTIM),
            player_only_fires,
            "player victim: {victim_is_player}: a player-only kill row"
        );
    }
}

/// `ACTION_T_ATTACK_START` on a creature already fighting switches its victim: the action calls
/// the AI's `AttackStart`, whose `Unit::Attack` re-points a unit "in fighting already" at the new
/// target. The second-on-threat player becomes the victim.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `ProcessAction`
/// (`ACTION_T_ATTACK_START`, :1273-1284) over classic/src/game/AI/BaseAI/CreatureAI.cpp
/// `CreatureAI::AttackStart` (:87-98) and classic/src/game/Entities/Unit.cpp `Unit::Attack`
#[tokio::test]
async fn an_attack_start_row_switches_the_victim_of_a_fighting_creature() {
    const TARGET_T_HOSTILE_SECOND_AGGRO: i32 = 2;
    let mut rig = Rig::new(
        Vec::new(),
        vec![timer(
            0,
            one(ai::AiAction {
                kind: ai::action::ATTACK_START,
                params: [TARGET_T_HOSTILE_SECOND_AGGRO, 0, 0],
            }),
        )],
    );
    let tank = rig.player_at(1.0);
    let healer = rig.player_at(2.0);
    rig.engage(tank, 100.0);
    rig.engage(healer, 10.0);

    rig.tick();

    let creature = rig.creature;
    assert_eq!(
        rig.fixture
            .map()
            .sim
            .melee
            .state
            .get(&creature)
            .map(|state| state.target),
        Some(healer),
        "AttackStart on a fighting creature switches its victim to the action's target"
    );
}

/// An `EVENT_T_AGGRO` row: runs `actions` when the creature enters combat.
fn aggro_row(actions: [ai::AiAction; 3]) -> ai::AiEvent {
    ai::AiEvent {
        event_type: ai::event::AGGRO,
        inverse_phase_mask: 0,
        chance: 100,
        flags: 0,
        params: [0; 6],
        actions,
    }
}

impl Rig {
    /// The creature's melee victim, if it has one (`GetVictim()`).
    fn victim(&mut self) -> Option<ObjectGuid> {
        let creature = self.creature;
        self.fixture
            .map()
            .sim
            .melee
            .state
            .get(&creature)
            .map(|state| state.target)
    }

    /// Whether the creature carries `UNIT_FLAG_IN_COMBAT` (`Unit::IsInCombat`).
    fn flagged_in_combat(&mut self) -> bool {
        let creature = self.creature;
        matches!(
            self.fixture.map().sim.map.get(creature),
            Some(crate::entities::Entity::Creature(c)) if c.unit_flags & super::UNIT_FLAG_IN_COMBAT != 0
        )
    }
}

/// A `REACT_PASSIVE` creature a hostile spell lands on takes no victim, yet it enters combat all
/// the same: `CasterHitTargetWithSpell` runs `SetInCombatWithAggressor` whatever `AttackedBy`
/// did, and the creature's first `SetInCombatState` raises `EnterCombat`, so its aggro row runs,
/// its in-combat timers run, and the caster is on its threat list. Once that list is empty and
/// nobody is attacking it, `SelectHostileTarget` sends it out of combat.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CasterHitTargetWithSpell` (:6035-6040),
/// `Unit::SetInCombatState` (:7955-8025, `creatureNotInCombat` → `AI()->EnterCombat`) and
/// `Unit::SelectHostileTarget` (no-target tail → `EnterEvadeMode`)
#[tokio::test]
async fn a_passive_creature_hit_by_a_spell_enters_combat_without_a_victim() {
    const AGGRO_MARK: u32 = 990_001;
    const TIMER_MARK: u32 = 990_002;
    let mut rig = Rig::new(
        vec![marker(AGGRO_MARK), marker(TIMER_MARK)],
        vec![
            aggro_row(one(cast(AGGRO_MARK, TARGET_T_SELF, 0))),
            timer(0, one(cast(TIMER_MARK, TARGET_T_SELF, 0))),
        ],
    );
    let creature = rig.creature;
    rig.fixture
        .map()
        .sim
        .react_states
        .insert(creature, pets::REACT_PASSIVE);
    let caster = rig.player_at(10.0);
    let now = Instant::now();

    rig.fixture
        .map()
        .engage_on_hostile_spell(caster, creature, now);

    assert_eq!(rig.victim(), None, "a passive creature takes no victim");
    assert!(
        rig.flagged_in_combat(),
        "SetInCombatWithAggressor puts it in combat without a swing"
    );
    assert!(
        rig.has_aura(creature, AGGRO_MARK),
        "entering combat raises EnterCombat: the aggro row ran"
    );
    assert!(
        rig.fixture
            .map()
            .sim
            .threat_state
            .table
            .get(&creature)
            .is_some_and(|list| list.contains_key(&caster)),
        "target->AddThreat(realCaster): the caster is on its threat list"
    );
    rig.tick();
    assert!(
        rig.has_aura(creature, TIMER_MARK),
        "EVENT_T_TIMER_IN_COMBAT reads IsInCombat: the in-combat timer ran"
    );

    // A second hit is no second entry into combat.
    rig.fixture
        .map()
        .sim
        .aura
        .book
        .remove_spell(creature, AGGRO_MARK);
    rig.fixture
        .map()
        .engage_on_hostile_spell(caster, creature, now);
    assert!(
        !rig.has_aura(creature, AGGRO_MARK),
        "EnterCombat runs once per combat"
    );

    // The caster leaves every threat list: nothing holds the creature in combat any more.
    super::threat_state::clear_threat_for(rig.fixture.map(), caster);
    rig.fixture.map().resolve_combat(now);
    assert!(
        !rig.flagged_in_combat(),
        "an empty threat list and no attacker: the creature leaves combat"
    );
}

/// `UnitAI::AttackedBy` starts a fight only for a creature that is neither in combat nor holding
/// a victim. A creature already in combat without a victim is not handed its next attacker,
/// whether a spell or a swing reached it; its next `SelectHostileTarget` takes the top of its
/// threat list instead.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::AttackedBy` (:137-141, `if
/// (!m_unit->IsInCombat() && !m_unit->GetVictim()) AttackStart(attacker);`) and
/// classic/src/game/Entities/Unit.cpp `Unit::SelectHostileTarget` (`getHostileTarget` →
/// `AttackStart`)
#[tokio::test]
async fn a_creature_in_combat_without_a_victim_is_not_handed_its_next_attacker() {
    for by_swing in [false, true] {
        let mut rig = Rig::new(Vec::new(), Vec::new());
        let creature = rig.creature;
        rig.fixture
            .map()
            .sim
            .react_states
            .insert(creature, pets::REACT_PASSIVE);
        let first = rig.player_at(1.0);
        let now = Instant::now();
        rig.fixture
            .map()
            .engage_on_hostile_spell(first, creature, now);
        // The creature is in combat without a victim; it may now fight back, and the first
        // hitter tops its threat list.
        rig.fixture
            .map()
            .sim
            .react_states
            .insert(creature, pets::REACT_AGGRESSIVE);
        rig.fixture
            .map()
            .sim
            .threat_state
            .table
            .entry(creature)
            .or_default()
            .insert(first, 100.0);

        let second = rig.player_at(1.0);
        if by_swing {
            let pos = rig
                .fixture
                .map()
                .sim
                .map
                .get(second)
                .map(crate::entities::Entity::position)
                .expect("the second player is on the map");
            rig.fixture.map().swing(second, creature, &pos, now, false);
        } else {
            rig.fixture
                .map()
                .engage_on_hostile_spell(second, creature, now);
        }
        assert_eq!(
            rig.victim(),
            None,
            "by swing: {by_swing}: AttackedBy does not AttackStart a creature in combat"
        );

        rig.fixture.map().resolve_combat(now);
        assert_eq!(
            rig.victim(),
            Some(first),
            "by swing: {by_swing}: SelectHostileTarget takes the top of the threat list"
        );
    }
}

/// `CreatureStaticFlags2::ACTION_TRIGGERS_WHILE_CHARMED`. upstream: CreatureDefines.h (:77).
const ACTION_TRIGGERS_WHILE_CHARMED: u32 = 0x0000_0400;

/// Writes the AI hooks a native script hears into a shared log.
struct HookProbe(std::sync::Arc<parking_lot::Mutex<Vec<&'static str>>>);

impl crate::scripts::CreatureScript for HookProbe {
    fn update(&mut self, _ctx: &mut crate::world::ScriptCtx<'_>, _diff: u32) {
        self.0.lock().push("update");
    }

    fn spell_hit(&mut self, _ctx: &mut crate::world::ScriptCtx<'_>, _: ObjectGuid, _: u32) {
        self.0.lock().push("spell hit");
    }

    fn aggro(&mut self, _ctx: &mut crate::world::ScriptCtx<'_>, _: ObjectGuid) {
        self.0.lock().push("aggro");
    }
}

/// While a charm AI stands in for a creature's own, its own AI does not run: an in-combat `EventAI`
/// timer stays due and unfired through a plain charm and through a possess, by a player or by a
/// creature, and goes off once the charm is over.
///
/// upstream: classic/src/game/Entities/Creature.h `Creature::AI` (:679-683, the `CharmInfo`'s AI
/// first) and classic/src/game/Entities/Unit.cpp `Unit::Update` (:528, `AI()->UpdateAI(diff)`)
#[tokio::test]
async fn a_charm_ai_holds_the_creatures_own_eventai_back() {
    const MARK: u32 = 990_010;
    for possess in [false, true] {
        for by_creature in [false, true] {
            let mut rig = Rig::new(
                vec![marker(MARK)],
                vec![timer(REPEATABLE, one(cast(MARK, TARGET_T_SELF, 0)))],
            );
            let creature = rig.creature;
            let tank = rig.player_at(1.0);
            let master = if by_creature {
                rig.fixture.spawn_creature(|c| c.position.x = 2.0)
            } else {
                rig.player_at(2.0)
            };
            rig.fixture
                .map()
                .take_charm_of(master, creature, possess, &[]);
            rig.engage(tank, 100.0);

            rig.tick();
            assert!(!rig.has_aura(creature, MARK), "the charm AI holds it back");

            rig.fixture.map().uncharm(creature);
            rig.engage(tank, 100.0);
            rig.tick();
            assert!(rig.has_aura(creature, MARK), "its own AI runs again");
        }
    }
}

/// A plain charm of a creature whose template keeps its own AI leaves that AI running.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::TakeCharmOf` (:11413-11414,
/// `SetCharmState(changeAI ? "PetAI" : "", changeAI)`)
#[tokio::test]
async fn a_charm_of_a_creature_that_keeps_its_ai_holds_nothing_back() {
    const MARK: u32 = 990_011;
    let mut rig = Rig::new(
        vec![marker(MARK)],
        vec![timer(REPEATABLE, one(cast(MARK, TARGET_T_SELF, 0)))],
    );
    let creature = rig.creature;
    if let Some(crate::entities::Entity::Creature(c)) = rig.fixture.map().sim.map.get_mut(creature)
    {
        c.static_flags[1] |= ACTION_TRIGGERS_WHILE_CHARMED;
    }
    let tank = rig.player_at(1.0);
    let master = rig.fixture.spawn_creature(|c| c.position.x = 2.0);
    rig.fixture
        .map()
        .take_charm_of(master, creature, false, &[]);
    rig.engage(tank, 100.0);

    rig.tick();
    assert!(rig.has_aura(creature, MARK));
}

/// A charm stops a creature's `EventAI` clocks, which only `UpdateAI(diff)` ever advances: a timer
/// with ten seconds left has ten seconds left when the charm ends, however long the charm held.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::UpdateAI` and
/// classic/src/game/Entities/Unit.cpp `Unit::Update` (:528)
#[tokio::test(start_paused = true)]
async fn a_charm_stops_the_creatures_own_ai_clocks() {
    const MARK: u32 = 990_012;
    let mut rig = Rig::new(
        vec![marker(MARK)],
        vec![timer(REPEATABLE, one(cast(MARK, TARGET_T_SELF, 0)))],
    );
    let creature = rig.creature;
    let left = Duration::from_secs(10);
    let timers = rig.fixture.map().sim.ai.get_mut(&creature);
    if let Some(timer) = timers.and_then(|state| state.timers.first_mut()) {
        timer.next_at = Some((Instant::now() + left).into_std());
    }
    let master = rig.player_at(2.0);
    rig.fixture
        .map()
        .take_charm_of(master, creature, false, &[]);

    tokio::time::advance(Duration::from_mins(1)).await;
    rig.fixture.map().uncharm(creature);

    let next_at = rig
        .fixture
        .map()
        .sim
        .ai
        .get(&creature)
        .and_then(|state| state.timers.first())
        .and_then(|timer| timer.next_at);
    assert_eq!(
        next_at,
        Some((Instant::now() + left).into_std()),
        "the minute under the charm did not count"
    );
}

/// A charm AI stands in for the native script too: `UpdateAI` and every reaction it would hear,
/// while the script hears them again once the charm is over.
///
/// upstream: classic/src/game/Entities/Creature.h `Creature::AI` (:679-683)
#[tokio::test]
async fn a_charm_ai_holds_the_creatures_native_script_back() {
    let mut rig = Rig::new(Vec::new(), Vec::new());
    let creature = rig.creature;
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    rig.fixture
        .map()
        .sim
        .scripts
        .creatures
        .insert(creature, Box::new(HookProbe(std::sync::Arc::clone(&heard))));
    let master = rig.player_at(2.0);
    rig.fixture
        .map()
        .take_charm_of(master, creature, false, &[]);

    rig.tick();
    rig.fixture.map().script_spell_hit(creature, master, 1);
    rig.fixture
        .map()
        .ai_trigger(creature, ai::AiTrigger::Aggro, Some(master), Instant::now());
    assert_eq!(*heard.lock(), Vec::<&str>::new());

    rig.fixture.map().uncharm(creature);
    rig.tick();
    rig.fixture.map().script_spell_hit(creature, master, 1);
    assert_eq!(*heard.lock(), vec!["update", "spell hit"]);
}

/// A flee is a combat script, and only `EFLAG_COMBAT_ACTION` rows stop for one: a plain row keeps
/// its timer and fires while the creature runs.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CheckEvent` (:260) over
/// classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::CanExecuteCombatAction` (:778-781)
#[tokio::test]
async fn a_flee_holds_back_combat_action_rows_only() {
    // Arrange: the same phase change on a plain row and on a combat action row.
    let set_phase = |flags| {
        timer(
            flags,
            one(ai::AiAction {
                kind: ai::action::SET_PHASE,
                params: [1, 0, 0],
            }),
        )
    };
    for (flags, fires) in [(0, true), (COMBAT_ACTION, false)] {
        let mut rig = Rig::new(Vec::new(), vec![set_phase(flags)]);
        let player = rig.player_at(3.0);
        rig.engage(player, 100.0);
        let creature = rig.creature;
        rig.fixture.map().flee(creature, Instant::now());

        // Act
        rig.tick();

        // Assert
        let phase = rig.fixture.map().sim.ai.get(&creature).map(|ai| ai.phase);
        assert_eq!(phase == Some(1), fires, "flags {flags:#x}");
    }
}

/// `ProcessAction` fails on a refused flee, so an `EFLAG_COMBAT_ACTION` row skips its text and
/// stays due. 457 live flee rows carry the flag.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `ACTION_T_FLEE_FOR_ASSIST`
/// (:950-953), `ProcessEvent` (:617-656)
#[tokio::test]
async fn a_refused_flee_fails_its_combat_action_row() {
    // Arrange
    let flee = ai::AiAction {
        kind: ai::action::FLEE_FOR_ASSIST,
        params: [0, 0, 0],
    };
    let set_phase = ai::AiAction {
        kind: ai::action::SET_PHASE,
        params: [1, 0, 0],
    };
    let mut rig = Rig::new(
        vec![prevents_fleeing()],
        vec![timer(
            COMBAT_ACTION,
            [flee, set_phase, ai::AiAction::default()],
        )],
    );
    let player = rig.player_at(3.0);
    rig.engage(player, 100.0);
    let creature = rig.creature;
    super::cast_state::execute_cast(
        rig.fixture.map(),
        creature,
        PREVENTS_FLEEING,
        creature,
        0,
        None,
        None,
        true,
    );
    assert!(rig.has_aura(creature, PREVENTS_FLEEING));

    // Act
    rig.tick();

    // Assert
    let map = rig.fixture.map();
    assert!(
        !map.sim.combat_ai.is_scripted(creature),
        "SetInPanic failed, so no order and no status"
    );
    let phase = map.sim.ai.get(&creature).map(|ai| ai.phase);
    assert_eq!(phase, Some(0), "the second action never ran");
}

/// A marker spell id for [`prevents_fleeing`].
const PREVENTS_FLEEING: u32 = 7911;

/// A self-cast `SPELL_AURA_PREVENTS_FLEEING`.
fn prevents_fleeing() -> spells::SpellTemplate {
    let mut spell = marker(PREVENTS_FLEEING);
    spell.apply_aura = [auras::AURA_PREVENTS_FLEEING, 0, 0];
    spell
}
