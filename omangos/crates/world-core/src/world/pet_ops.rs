//! Pet-command opcode handlers, extracted from [`MapState`](super::MapState).
//!
//! The off-tick pet-control flow a player (or a bot via the bot host) drives through the
//! `CMSG_PET_*` opcodes — react state / attack / follow / stay (`pet_action`), stop-attack, abandon,
//! cancel-aura, name-query, rename, unlearn, autocast toggle, direct cast, and action-bar set — as
//! module free fns over `&mut MapState`. These fire on the player's pet opcodes, never on the 20 Hz
//! tick (Phase-A-risk). The on-tick pet AI (`pet_can_auto_cast`, `pet_rebels`, `pet_command_attack`,
//! …) and the spell-effect pet summons stay on `MapState`. Relocated verbatim (`self` -> `world`
//! rename + rustfmt reflow only).

use super::MapState;
use super::{Entity, Instant, ObjectGuid, PET_UNTRAIN_COST, aura_state, cast_state, pets, spells};

/// Whether any of the spell's `EffectImplicitTargetA` slots gathers an enemy area at a location.
/// A pet is never allowed to fire one off its bar (the client cannot name the ground for it).
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
fn has_enemy_aoe_target(spell: &spells::SpellTemplate) -> bool {
    /// upstream: classic/src/game/Spells/SpellTargetDefines.h
    /// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` / `_DEST_LOC` / `_DYNOBJ_LOC`.
    const ENEMY_AOE_TARGETS: [u32; 3] = [15, 16, 28];
    spell
        .implicit_target_a
        .iter()
        .any(|target| ENEMY_AOE_TARGETS.contains(target))
}

/// Tells a controlled unit's owner that its cast was refused, through the pet opcode.
///
/// The recipient is the controlling player; a unit nobody player-controls reports to no one. A
/// spell carrying `SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE` sends the status-only form, and a
/// passive one hides its reason behind `SPELL_FAILED_DONT_REPORT`, exactly as `SendCastResult`
/// words the player's own result.
///
/// Upstream writes this as an `SMSG_CAST_RESULT` to the master — its `isPetCastResult` argument
/// is accepted and never read — so the owner's client reads a pet's failure as its own. That is
/// fixed here: `UPSTREAM_BUGS.md` (A pet's cast failure is reported as the owner's own cast
/// result).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3813-3841, the
/// `m_petCast` → `GetControllingPlayer()` recipient; :3844-3899, the result body)
pub(crate) fn send_pet_cast_failed(
    world: &MapState,
    pet: ObjectGuid,
    spell_id: u32,
    reason: spells::CastFailure,
) {
    let Some(owner) = world
        .sim
        .controlled
        .owner_of(pet)
        .filter(|owner| owner.is_player())
    else {
        return;
    };
    let template = world.sim.spell_store.get(spell_id);
    let reported = if template.is_some_and(|spell| {
        spell.attributes_ex2 & spells::SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE != 0
    }) {
        None
    } else if template.is_some_and(spells::is_passive) {
        Some(spells::CastFailure::DONT_REPORT.get())
    } else {
        Some(reason.get())
    };
    let (opcode, body) = wire::server::pet::pet_cast_failed(spell_id, reported);
    world.send_raw(owner, opcode, body);
}

/// `Spell(pet, TRIGGERED_PET_CAST).SpellStart(targets)`: the pet's commanded cast, held to
/// `Spell::CheckCast` like any untriggered cast and paid for, timed and announced through the
/// creature cast entry — with every refusal reported to the owner through
/// [`send_pet_cast_failed`]. `unit_target` is the cast's unit target; a spell that needs none
/// resolves on the pet itself.
///
/// The checks run in `CheckCast`'s order where it matters for the reason told: the cooldown and
/// the global cooldown (`SPELL_FAILED_NOT_READY`), a peaceful-only spell in combat
/// (`SPELL_FAILED_AFFECTING_COMBAT`), then the `check targets` loop — a single or chain unit mode
/// with no unit, or one the pet may not attack (harmful) or assist (helpful), is
/// `SPELL_FAILED_BAD_TARGETS` — then the target, range, power and caster-aura gates of
/// [`MapState::start_creature_cast`]. A cast that starts takes the pet's cast bar from whatever
/// was on it and stamps the pet's global cooldown.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:2997-3021) →
/// `Spell::CheckCast` (:4676-4692 the cooldown gates, :4704 `IsNonCombatSpell`, :5045-5085 the
/// `check targets` loop) → `Spell::Prepare` (`AddGCD`)
pub(crate) fn pet_spell_start(
    world: &mut MapState,
    pet: ObjectGuid,
    spell_id: u32,
    unit_target: Option<ObjectGuid>,
    now: Instant,
) -> Result<(), spells::CastFailure> {
    let started = pet_spell_check_and_start(world, pet, spell_id, unit_target, now);
    if let Err(reason) = started {
        send_pet_cast_failed(world, pet, spell_id, reason);
    }
    started
}

/// [`pet_spell_start`] without the report.
fn pet_spell_check_and_start(
    world: &mut MapState,
    pet: ObjectGuid,
    spell_id: u32,
    unit_target: Option<ObjectGuid>,
    now: Instant,
) -> Result<(), spells::CastFailure> {
    use spells::CastFailure as Reason;
    /// `TARGET_UNIT_CASTER_PET`: `CheckCast` gives it its own arm (the caster's pet), so it is not
    /// among the modes the loop demands an explicit unit for.
    const TARGET_UNIT_CASTER_PET: u32 = 5;
    let Some(spell) = world.sim.spell_store.get(spell_id).cloned() else {
        return Err(Reason::NOT_FOUND);
    };
    // "check cooldowns to prevent cheating (ignore passive spells, that client side visual only)"
    if !spells::is_passive(&spell) && !world.spell_ready(pet, &spell, None, now) {
        return Err(Reason::NOT_READY);
    }
    // "check global cooldown"
    if !world.gcd_elapsed(pet, &spell, now) {
        return Err(Reason::NOT_READY);
    }
    if spells::is_non_combat(&spell) && world.sim.unit_in_combat(pet.raw()) {
        return Err(Reason::AFFECTING_COMBAT);
    }
    for &mode in &spell.implicit_target_a {
        if !spells::is_check_cast_target(mode) || mode == TARGET_UNIT_CASTER_PET {
            continue;
        }
        let Some(target) = unit_target else {
            return Err(Reason::BAD_TARGETS);
        };
        if (spells::is_harmful_target(mode) && !world.can_attack_spell(pet, target, false))
            || (spells::is_helpful_target(mode) && !world.can_assist_spell(pet, target))
        {
            return Err(Reason::BAD_TARGETS);
        }
    }
    // `Spell::Prepare` stamps the global cooldown once the cast starts.
    world.start_creature_cast(pet, spell_id, unit_target.unwrap_or(pet), now, false, true)
}

/// The 10% voice line a warlock's summoned demon plays when it fires one of its specials at
/// something other than itself. upstream: the `SUMMON_PET` + `urand(0, 100) < 10` →
/// `Unit::SendPetTalk(PET_TALK_SPECIAL_SPELL)` tail of both pet cast handlers.
fn pet_special_spell_talk(
    world: &MapState,
    player: ObjectGuid,
    pet: ObjectGuid,
    unit_target: Option<ObjectGuid>,
) {
    use rand::Rng as _;
    let is_summon = matches!(
        world.sim.controlled.get(pet).map(|state| &state.aspect),
        Some(pets::Aspect::SummonPet(_))
    );
    // `urand(0, 100) < 10`: ten of the 101 values.
    if is_summon && unit_target != Some(pet) && rand::rng().random_range(0..=100) < 10 {
        let (opcode, body) =
            wire::server::sound::pet_action_sound(pet.raw(), pets::PET_TALK_SPECIAL_SPELL);
        world.send_raw(player, opcode, body);
    }
}

/// `Pet::PlayDismissSound`: the voice line of the demon its summon spell names (`0`, silence, for
/// every other pet), sent from where the pet stands to everyone in sight of it, the owner included.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::PlayDismissSound` (:1401-1423) →
/// classic/src/game/Entities/Unit.cpp `Unit::SendPetDismiss` (:9898-9904,
/// `SendMessageToSet(data, true)`)
fn play_dismiss_sound(world: &MapState, pet: ObjectGuid, created_by_spell: u32) {
    use rand::Rng as _;
    let sound = match created_by_spell {
        // Imp: `urand(0, 1) ? 11 : 371`.
        688 => {
            if rand::rng().random_range(0..=1) == 1 {
                11
            } else {
                371
            }
        }
        // Voidwalker.
        697 => 162,
        // Succubus.
        712 => 37,
        // Doomguard.
        22865 => 68,
        _ => 0,
    };
    let Some(at) = world.sim.map.get(pet).map(Entity::position) else {
        return;
    };
    let (opcode, body) = wire::server::sound::pet_dismiss_sound(sound, at.x, at.y, at.z);
    for observer in world.players_near(pet) {
        world.send_raw(observer, opcode, body.clone());
    }
}

/// `SendPetAIReaction`: the pet's aggro growl, `AI_REACTION_HOSTILE`, to its owner.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendPetAIReaction` (:9886-9896)
fn send_pet_ai_reaction(world: &MapState, player: ObjectGuid, pet: ObjectGuid) {
    let (opcode, body) = wire::server::attack::ai_reaction(pet.raw(), crate::ai::reaction::HOSTILE);
    world.send_raw(player, opcode, body);
}

/// `Unit::CanAttackNow` for a living pet: the target is alive and the pet may attack it. A pet is
/// never mounted, so that arm does not apply.
/// upstream: classic/src/game/Entities/Relations.cpp `Unit::CanAttackNow` (:428-447)
fn pet_can_attack_now(world: &MapState, pet: ObjectGuid, target: ObjectGuid) -> bool {
    world
        .sim
        .map
        .get(target)
        .is_some_and(|unit| unit.health() > 0)
        && world.can_attack(pet, target)
}

/// A spell range in whole yards, as `CharmInfo` stores its opener band: upstream assigns the
/// `SpellRange.dbc` float into a `uint32`, truncating it.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "upstream truncates the float range into CharmInfo's uint32 fields"
)]
fn whole_yards(range: f32) -> u32 {
    range.max(0.0) as u32
}

/// The pet AI's opener: when the pet holds one and has a victim, a victim already inside the
/// opener's minimum clears it, and a victim inside its maximum and in sight is cast at — the opener
/// cleared first, so a refusal does not retry it. Answers whether an opener was cast this beat;
/// the AI then casts nothing from its autocast selection.
///
/// The cast is the pet's own `Spell` with `TRIGGERED_PET_CAST` (the pet is player-controlled), so
/// a refusal reaches the owner; `CheckLearning` runs before the cast starts, as upstream's
/// `PetAI::Cast` does.
///
/// upstream: classic/src/game/AI/BaseAI/PetAI.cpp `PetAI::PickSpellWithTarget` (:269-294) →
/// `PetAI::Cast` (:566-588)
pub(crate) fn pet_cast_opener(
    world: &mut MapState,
    owner: ObjectGuid,
    pet: ObjectGuid,
    victim: ObjectGuid,
    now: Instant,
) -> bool {
    let Some(opener) = world.sim.controlled.spell_opener(pet) else {
        return false;
    };
    // "Clear the spell opener in case target is too close"
    #[expect(
        clippy::cast_precision_loss,
        reason = "a whole-yard range is far inside f32's exact integers"
    )]
    let (min_range, max_range) = (opener.min_range as f32, opener.max_range as f32);
    if opener.min_range != 0 && world.within_dist_in_map(pet, victim, min_range) {
        world.sim.controlled.set_spell_opener(pet, None);
        return false;
    }
    // "do not drop the spell opener in case the condition is not met"
    if !(world.within_dist_in_map(pet, victim, max_range)
        && world.within_los_loaded(pet, victim, true))
    {
        return false;
    }
    world.sim.controlled.set_spell_opener(pet, None);
    // An opener whose spell is gone still spends the beat: `return nonblockingSpells;` (empty).
    if world.sim.spell_store.get(opener.spell).is_none() {
        return true;
    }
    // `if (!m_unit->HasInArc(target)) m_unit->SetFacingToObject(target);` — `HasInArc`'s default
    // arc is a half circle.
    if !world.has_in_arc(pet, victim, std::f32::consts::PI) {
        world.face_unit_toward(pet, victim);
    }
    world.pet_check_learning(owner, pet, opener.spell);
    // The opener goes through the pet path whatever it answers: it is cast once, not retried.
    let _ = pet_spell_start(world, pet, opener.spell, Some(victim), now);
    true
}

/// A pet-bar click: commands (stay/follow/attack/dismiss), reaction states, and manual
/// pet spell casts. A spell button builds the pet's own `Spell` ([`pet_spell_start`]), or — at a
/// target the pet could attack but is out of range or sight of — stores the spell as the pet's
/// opener and sends it in. upstream: `WorldSession::HandlePetAction`.
#[expect(
    clippy::too_many_lines,
    reason = "one arm per pet-bar button, ordered to match HandlePetAction"
)]
pub(crate) fn pet_action(
    world: &mut MapState,
    player: ObjectGuid,
    pet: ObjectGuid,
    data: u32,
    target: ObjectGuid,
) {
    const ACT_COMMAND: u32 = 0x07;
    const ACT_REACTION: u32 = 0x06;
    // "used also for charmed creature/player": any unit this player is master of — its pet, the
    // creature it charms in the pet slot, or one it possesses or holds outside it.
    // upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction` (:82-86,
    // `_player->GetObjectGuid() != petUnit->GetMasterGuid()`)
    if world.sim.controlled.owner_of(pet) != Some(player) {
        return;
    }
    // A greyed-out bar takes nothing: no stance change, no attack order, no spell button. Silent —
    // upstream returns before it can build a `CharmInfo` reply of any kind.
    // upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction` (:114)
    if world
        .sim
        .controlled
        .get(pet)
        .is_some_and(|state| state.is_pet() && state.has_actions_disabled())
    {
        return;
    }
    // A dead pet bounces every command with FEEDBACK_PET_DEAD — without this a corpse-state pet
    // whose registration still exists would run begin_attack/execute_cast.
    // upstream: WorldSession::HandlePetAction's `!petUnit->IsAlive()` → SendPetActionFeedback.
    if world.sim.map.get(pet).is_none_or(|p| p.health() == 0) {
        let (opcode, body) =
            wire::server::pet::pet_action_feedback(wire::server::pet::pet_feedback::PET_DEAD);
        world.send_raw(player, opcode, body);
        return;
    }
    let (kind, action) = (data >> 24, data & 0x00FF_FFFF);
    let now = Instant::now();
    // `UNIT_STAT_POSSESSED`: the unit is driven by its master's own client.
    let possessed = world.sim.controlled.get(pet).is_some_and(
        |state| matches!(&state.aspect, pets::Aspect::Charmed(charm) if charm.possess),
    );
    // A possessed unit that is not a `Pet` takes command buttons only — its spells go out through
    // its possessor's own cast opcodes. A Dismiss frees it, and with no charmer left nothing more
    // is done; any other command falls through to the common switch below, which carries the
    // possess case's stay/follow/attack handling too (upstream runs both, so a refused attack
    // order was reported twice: UPSTREAM_BUGS.md (A possessed unit's refused attack order is
    // reported twice)).
    // upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
    // (:120-169)
    if possessed && !world.sim.controlled.is_possessed_pet(pet) {
        if kind != ACT_COMMAND {
            return;
        }
        if action == 3 {
            world.break_charm_outgoing(player, pet);
            return;
        }
    }
    // A pet whose script is running a combat sequence keeps fighting through a stay/follow/passive
    // order and ignores attack orders and spell buttons. upstream: classic/src/game/Entities/
    // PetHandler.cpp `WorldSession::HandlePetAction` — the `petUnit->AI()->GetCombatScriptStatus()`
    // gates (f8ce5c311).
    let scripted = world.sim.combat_ai.is_scripted(pet);
    match kind {
        ACT_COMMAND => match action {
            // Stay: stop fighting and hold position. The stay point is not taken here: the command
            // resets it, and the pet AI's next idle beat establishes it where the pet then stands
            // (`PetAI::UpdateAI` → `CharmInfo::UpdateStayPosition`).
            // upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::SetCommandState`
            // (:9736-9740 — `SetIsRetreating(); ResetStayPosition(); SetSpellOpener();`)
            0 => {
                if !scripted {
                    world.end_attack(pet);
                }
                world.sim.controlled.set_spell_opener(pet, None);
                world.sim.controlled.set_retreating(pet, false);
                if let Some(state) = world.sim.controlled.get_mut(pet) {
                    state.command = pets::COMMAND_STAY;
                    state.stay_pos = None;
                }
            }
            // Follow: stop fighting and heel; the stay point no longer applies. A pet (not a
            // possessed unit) is called back: it retreats to its owner before it fights again.
            // upstream: `HandlePetAction` COMMAND_FOLLOW (:186-187, `SetIsRetreating(true)`)
            1 => {
                if !possessed {
                    world.sim.controlled.set_retreating(pet, true);
                }
                if !scripted {
                    world.end_attack(pet);
                }
                // `SetCommandState(COMMAND_FOLLOW)` clears it too. upstream: (:9742-9745)
                world.sim.controlled.set_spell_opener(pet, None);
                if let Some(state) = world.sim.controlled.get_mut(pet) {
                    state.command = pets::COMMAND_FOLLOW;
                    state.stay_pos = None;
                    state.next_follow_at = now;
                }
            }
            // Attack: see pet_command_attack.
            // An attack order drops any pending opener. upstream: `charmInfo->SetSpellOpener();`
            // in the COMMAND_ATTACK arm (PetHandler.cpp:201).
            2 if !scripted => {
                // upstream: `charmInfo->SetIsRetreating(); charmInfo->SetSpellOpener();` (:200-201)
                world.sim.controlled.set_retreating(pet, false);
                world.sim.controlled.set_spell_opener(pet, None);
                if possessed {
                    possessed_attack_order(world, player, pet, target, now);
                } else {
                    world.pet_command_attack(player, pet, target, now);
                }
            }
            // Dismiss. A `Pet` — the owner's possessed one (Eyes of the Beast) included — plays its
            // dismiss sound, and only a non-hunter pet goes: "No action for Hunter pets, Hunters
            // must use their Dismiss Pet spell". Anything else is a charm: a charmed *temporary
            // summon* is despawned rather than freed — "dismissing a summoned pet is like killing
            // them (this prevents returning a soulshard...)" — and leaving the world breaks the
            // charm on the way out (`Unit::RemoveFromWorld` → `BreakCharmIncoming`); any other
            // charm is broken. Every arm drops the stay position.
            // upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
            // COMMAND_DISMISS (:259-278)
            3 => {
                let pet_kind = world
                    .sim
                    .controlled
                    .possessed_pet_record(pet)
                    .or_else(|| world.sim.controlled.get(pet).filter(|state| state.is_pet()))
                    .map(|record| {
                        (
                            matches!(record.aspect, pets::Aspect::HunterPet(_)),
                            record.created_by_spell(),
                        )
                    });
                if let Some((hunter, created_by_spell)) = pet_kind {
                    play_dismiss_sound(world, pet, created_by_spell);
                    if !hunter {
                        world.dismiss_pet(player);
                    }
                } else if world.sim.summons.temp.contains_key(&pet) {
                    world.break_charm_outgoing(player, pet);
                    world.remove_temp_summon(pet, now);
                } else {
                    world.break_charm_outgoing(player, pet);
                }
                // `charmInfo->ResetStayPosition();`
                if let Some(state) = world.sim.controlled.get_mut(pet) {
                    state.stay_pos = None;
                }
            }
            _ => {}
        },
        ACT_REACTION => {
            // Switching to Passive mid-fight drops the pet out of combat (the C++ REACT_PASSIVE
            // case calls AttackStop before setting the state); otherwise the pet kept attacking.
            // upstream: WorldSession::HandlePetAction ACT_REACTION REACT_PASSIVE.
            if action == 0 && !scripted {
                world.end_attack(pet);
                // upstream: the REACT_PASSIVE arm's `charmInfo->SetSpellOpener();` (:292)
                world.sim.controlled.set_spell_opener(pet, None);
            }
            if let Some(state) = world.sim.controlled.get_mut(pet) {
                state.react = u8::try_from(action.min(2)).unwrap_or(1);
            }
        }
        // A castable pet spell button: fire it at the target (or the pet's victim). Only the
        // pet's own known spell (its pulse spell) may be cast this way — a crafted CMSG_PET_ACTION
        // naming an arbitrary spell id is refused. upstream: HandlePetAction's
        // `IsPassiveSpell || !HasSpell` gate before building the Spell.
        _ if action != 0 && !scripted => {
            // A new spell order calls off a retreat and replaces any opener still pending from
            // the last one.
            // upstream: `charmInfo->SetIsRetreating(); charmInfo->SetSpellOpener();` at the head
            // of the spell arm (:310-311)
            world.sim.controlled.set_retreating(pet, false);
            world.sim.controlled.set_spell_opener(pet, None);
            // `targetGuid ? _player->GetMap()->GetUnit(targetGuid) : nullptr`
            let mut unit_target = world.sim.map.get(target).is_some().then_some(target);
            if !world
                .sim
                .controlled
                .get(pet)
                .is_some_and(|c| c.knows(action))
            {
                return;
            }
            // An unknown spell id, a passive one, or an enemy-AoE implicit target is refused
            // before the Spell is ever built; so is a spell still on cooldown or locked out.
            // upstream: HandlePetAction — `!spellInfo` / `IsPassiveSpell(spellInfo)` /
            // `!petUnit->IsSpellReady(*spellInfo)` / the `EffectImplicitTargetA` AoE loop.
            let castable = match world.sim.spell_store.get(action) {
                Some(spell) => {
                    !spells::is_passive(spell)
                        && !has_enemy_aoe_target(spell)
                        && world.spell_ready(pet, spell, None, now)
                }
                None => false,
            };
            if !castable {
                return;
            }
            let Some(spell) = world.sim.spell_store.get(action).cloned() else {
                return;
            };
            // "if (!IsSpellRequireTarget(spellInfo)) unit_target = nullptr;"
            if !spells::is_spell_require_target(&spell) {
                unit_target = None;
            }
            // A target out of range or out of sight that the pet could attack is not cast at: the
            // spell becomes the pet's opener and the pet goes after the target, the order
            // acknowledged like an attack command, and its AI casts the opener once in range.
            // upstream: `HandlePetAction` (:345-370)
            let range_min = world.sim.dbc.spell_range_min(spell.range_index);
            let range_max = world.sim.dbc.spell_range_max(spell.range_index);
            if let Some(foe) = unit_target
                && !(world.within_dist_in_map(pet, foe, range_max)
                    && world.within_los_loaded(pet, foe, true))
                && pet_can_attack_now(world, pet, foe)
            {
                world.sim.controlled.set_spell_opener(
                    pet,
                    Some(pets::SpellOpener {
                        spell: action,
                        min_range: whole_yards(range_min),
                        max_range: whole_yards(range_max),
                    }),
                );
                world.end_attack(pet);
                // A possessed pet simply attacks: `petUnit->Attack(unit_target, true)`.
                if possessed {
                    world.begin_attack(pet, foe, now);
                    return;
                }
                // `CheckPathToTarget` failing is `SendNoPathToOwner`: classic's
                // FEEDBACK_CANT_ATT_TARGET (see `pet_command_attack`).
                if !world.pet_has_path_to(pet, foe) {
                    let (opcode, body) = wire::server::pet::pet_action_feedback(
                        wire::server::pet::pet_feedback::CANT_ATTACK_TARGET,
                    );
                    world.send_raw(player, opcode, body);
                    return;
                }
                world.begin_attack(pet, foe, now);
                // The 10% attack voice line, then the growl.
                world.pet_command_acknowledge(player, pet, pets::PET_TALK_ATTACK);
                return;
            }
            let started = pet_spell_start(world, pet, action, unit_target, now);
            world.sim.controlled.set_spell_opener(pet, None);
            if started.is_ok() {
                // Upstream's spell arm never calls `Pet::CheckLearning`, so a hunter could only
                // ever learn a pet's ability from its autocast or CMSG_PET_CAST_SPELL; fixed here:
                // UPSTREAM_BUGS.md (A pet-bar spell click never teaches the hunter).
                world.pet_check_learning(player, pet, action);
                pet_special_spell_talk(world, player, pet, unit_target);
            }
        }
        _ => {}
    }
}

/// A possessed unit's `COMMAND_ATTACK`: no acknowledgement, no path check — its possessor drives
/// it. A missing target, the unit itself or one it may not attack is reported once; otherwise a
/// unit not already on that target drops its fight and attacks it.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction` — the
/// possess case's `COMMAND_ATTACK` (:136-156) and the common `COMMAND_ATTACK`'s
/// `UNIT_STAT_POSSESSED` arm (:218-222)
fn possessed_attack_order(
    world: &mut MapState,
    player: ObjectGuid,
    pet: ObjectGuid,
    target: ObjectGuid,
    now: Instant,
) {
    let feedback = if world.sim.map.get(target).is_none() {
        Some(wire::server::pet::pet_feedback::NOTHING_TO_ATTACK)
    } else if target == pet || !world.pet_can_attack(pet, target) {
        Some(wire::server::pet::pet_feedback::CANT_ATTACK_TARGET)
    } else {
        None
    };
    if let Some(feedback) = feedback {
        let (opcode, body) = wire::server::pet::pet_action_feedback(feedback);
        world.send_raw(player, opcode, body);
        return;
    }
    if world.sim.melee.state.get(&pet).map(|fight| fight.target) != Some(target) {
        world.end_attack(pet);
        world.begin_attack(pet, target, now);
    }
}

/// Stops the owned pet's auto-attack on the owner's "stop attack" command.
/// upstream: `WorldSession::HandlePetStopAttack`.
pub(crate) fn pet_stop_attack(world: &mut MapState, player: ObjectGuid, pet: ObjectGuid) {
    let Some(pet_guid) = world.sim.controlled.active_pet_of(player) else {
        return;
    };
    if pet_guid != pet || world.sim.map.get(pet).is_none_or(|p| p.health() == 0) {
        return;
    }
    world.end_attack(pet);
}

/// Dismisses the player's pet on the "Abandon" command. The hunter `PET_SAVE_AS_DELETED`
/// Abandon permanently deletes the saved pet (`PET_SAVE_AS_DELETED`) — unlike a dismiss, which
/// keeps the row so the pet resummons next login. Without the delete an abandoned hunter beast
/// would reload from `character_pet` on the next session. upstream:
/// `WorldSession::HandlePetAbandon` → `Pet::Unsummon(PET_SAVE_AS_DELETED)`.
pub(crate) fn pet_abandon(world: &mut MapState, player: ObjectGuid, pet: ObjectGuid) {
    let Some(pet_guid) = world.sim.controlled.active_pet_of(player) else {
        return;
    };
    if pet_guid != pet {
        return;
    }
    let number = world
        .sim
        .controlled
        .get(pet)
        .map_or(0, |c| match &c.aspect {
            pets::Aspect::HunterPet(hunter) => hunter.pet_number,
            pets::Aspect::SummonPet(summon) => summon.pet_number,
            pets::Aspect::Charmed(_) => 0,
        });
    if number != 0 {
        // The mirror loses the row at the moment the delete is submitted, so a Call Pet on this very
        // tick already answers "no stored beast". upstream: the row is simply gone from the table.
        world.sim.saved_pets.apply_delete(player.counter(), number);
        let pool = world.sim.pool.clone();
        // Ordered on the owner, like every other `character_pet` write, so the delete lands behind
        // any earlier save of this pet instead of racing it on another persistence shard.
        crate::persist::submit(u64::from(player.counter()), async move {
            if let Err(err) = pets::delete_pet(&pool, number).await {
                tracing::error!(?err, number, "could not delete abandoned pet");
            }
        });
    }
    world.dismiss_pet(player);
}

/// Removes an aura from a unit the player controls on their cancel-aura command.
///
/// The ownership test is `guid != GetPetGuid() && !HasCharm(guid)` — a **charmed** creature
/// (Mind Control, Enslave Demon) is accepted, not just the active pet — and a dead one answers
/// `FEEDBACK_PET_DEAD` rather than nothing at all, so the client knows why the buff stayed put.
/// An unknown spell id is dropped up front.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandlePetCancelAuraOpcode`
/// (:491-527) → `Unit::RemoveAurasDueToSpell`
pub(crate) fn pet_cancel_aura(
    world: &mut MapState,
    player: ObjectGuid,
    pet: ObjectGuid,
    spell: u32,
) {
    // `sSpellTemplate.LookupEntry(spellId)` failing is an error-logged drop.
    if world.sim.spell_store.get(spell).is_none() {
        return;
    }
    // `GetMap()->GetAnyTypeCreature(guid)` finding nothing is likewise a drop.
    let Some(target) = world.sim.map.get(pet) else {
        return;
    };
    let alive = target.health() != 0;
    // `guid != GetPlayer()->GetPetGuid() && !GetPlayer()->HasCharm(guid)`. Upstream's `HasCharm`
    // compares one charm slot; the port lets an owner hold several charms at once, so "charmed by
    // this player" is the record's owner plus a `Charmed` aspect.
    let controlled = world.sim.controlled.active_pet_of(player) == Some(pet)
        || world
            .sim
            .controlled
            .get(pet)
            .is_some_and(|state| state.owner == player && state.is_charmed());
    if !controlled {
        return;
    }
    if !alive {
        let (opcode, body) =
            wire::server::pet::pet_action_feedback(wire::server::pet::pet_feedback::PET_DEAD);
        world.send_raw(player, opcode, body);
        return;
    }
    aura_state::remove_aura(world, pet, spell);
}

/// Answers a pet name query with the pet's live name and the timestamp its client caches it under.
///
/// The timestamp is not decoration: the 1.12 client stores the answer in `WDB/petname.wdb` keyed by
/// pet number, and only asks again when the `UNIT_FIELD_PET_NAME_TIMESTAMP` it sees on the pet is
/// newer than what it filed. Answering `0` — as this did — meant every reply claimed to be older
/// than the cache, which was harmless only while the port put the pet's *guid* in
/// `UNIT_FIELD_PETNUMBER` and so never produced a cache hit at all.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp
/// `WorldSession::HandlePetNameQueryOpcode` (:433-465)
///
/// A guid that resolves to a creature with no controlled state (a warlock's dead imp left behind
/// after its replacement was summoned), or whose pet number disagrees with the one asked for, gets
/// the same negative reply as a guid that resolves to nothing, exactly as upstream does. Answering
/// such a guid with the creature's name and a `0` timestamp filed a stale entry under a pet number
/// a *live* pet also carried, so the client re-queried that number at once — and the 1.12 client
/// crashed (EIP 0, `ECX` = the pet number) running the pending-query callbacks for the second
/// answer (Dec 6 2026, Arathi Basin, two imps both numbered 74).
pub(crate) fn pet_name_query(
    world: &mut MapState,
    player: ObjectGuid,
    pet_number: u32,
    pet: ObjectGuid,
) {
    // upstream: PetHandler.cpp:437 — `!pet || !pet->GetCharmInfo() ||
    // pet->GetCharmInfo()->GetPetNumber() != petnumber` all take the negative branch.
    let found = match (world.sim.map.get(pet), world.sim.controlled.get(pet)) {
        (Some(Entity::Creature(creature)), Some(state))
            if state.aspect.pet_number() == pet_number =>
        {
            Some((creature.name.clone(), state.name_timestamp))
        }
        _ => None,
    };
    let Some((name, pet_name_timestamp)) = found else {
        let (opcode, mut body) = wire::server::pet::pet_name_query_response(pet_number, "", 0);
        // upstream: PetHandler.cpp:444 — a trailing `uint8(0)` the found reply does not carry.
        body.push(0);
        world.send_raw(player, opcode, body);
        return;
    };
    let (opcode, body) =
        wire::server::pet::pet_name_query_response(pet_number, &name, pet_name_timestamp);
    world.send_raw(player, opcode, body);
}

/// `CMSG_PET_RENAME`: renames the owner's hunter pet (a one-time act), persisting the new name and
/// the `renamed` flag. A name that fails any `ObjectMgr::CheckPetName` rule — too short, too long,
/// or not written in a single script the realm admits — is answered with `SMSG_PET_NAME_INVALID`;
/// upstream reports all three verdicts the same way.
///
/// A name that passes `CheckPetName` but is in the `reserved_name` table is answered the same way
/// (`sObjectMgr.IsReservedName`).
///
/// The ownership and already-renamed guards stay silent, matching upstream: `HandlePetRename`
/// returns without a word when the pet is not the player's or carries no `UNIT_FLAG_PET_RENAME`,
/// and only the name verdicts reach `SendPetNameInvalid`.
/// upstream: `WorldSession::HandlePetRename` (PetHandler.cpp:581-618) →
/// `WorldSession::SendPetNameInvalid` (:810-814).
pub(crate) fn pet_rename(world: &mut MapState, player: ObjectGuid, pet: ObjectGuid, name: &str) {
    // Must be the player's own live hunter pet, and not already renamed.
    if world.sim.controlled.active_pet_of(player) != Some(pet) || !world.has_live_hunter_pet(player)
    {
        return;
    }
    if world
        .sim
        .controlled
        .get(pet)
        .and_then(|c| match &c.aspect {
            pets::Aspect::HunterPet(hunter) => Some(hunter.renamed),
            _ => None,
        })
        .unwrap_or(true)
    {
        return; // already renamed (or not a hunter pet)
    }
    // The three `CheckPetName` verdicts, in upstream's order: length bounds, then the character-set
    // rule. The name is measured exactly as it arrived — upstream does not trim, so a leading space
    // counts toward the length and then fails the charset arm, which is the whole point of checking
    // with `numericOrSpace == false`.
    // upstream: `ObjectMgr::CheckPetName` (ObjectMgr.cpp:8242) — `MinPetName` / `MAX_PET_NAME` /
    // `isValidString(wname, StrictPetNames, false)`.
    let len = name.chars().count();
    let server = &world.sim.config.server;
    let named = len >= server.min_pet_name.max(1) as usize
        && len <= pets::MAX_PET_NAME
        && crate::names::is_valid_string(
            name,
            server.strict_pet_names,
            server.realm_zone,
            false,
            false,
        );
    // upstream: `if (sObjectMgr.IsReservedName(name)) { SendPetNameInvalid(); return; }`
    // (PetHandler.cpp:605-609), after `CheckPetName` and with no security exemption.
    if !named || crate::names::is_reserved_name(name) {
        let (opcode, body) = wire::server::pet::pet_name_invalid();
        world.send_raw(player, opcode, body);
        return;
    }
    let name = name.to_owned();
    // `pet->SetUInt32Value(UNIT_FIELD_PET_NAME_TIMESTAMP, uint32(time(nullptr)))` — the rename is
    // pointless without it: every client that already cached the old name under this pet number
    // would go on showing it. upstream: `WorldSession::HandlePetRename` (PetHandler.cpp:623)
    let stamped = u32::try_from(super::now_unix()).unwrap_or(0);
    if let Some(state) = world.sim.controlled.get_mut(pet) {
        state.name_timestamp = stamped;
        if let pets::Aspect::HunterPet(hunter) = &mut state.aspect {
            hunter.name.clone_from(&name);
            hunter.renamed = true;
        }
    }
    if let Some(Entity::Creature(creature)) = world.sim.map.get_mut(pet) {
        creature.name = name;
    }
    world.broadcast_pet_name_timestamp(pet, stamped);
    // Persist the rename (snapshot the live pet and save it).
    if let Some(row) = world.snapshot_pet(player) {
        world.spawn_pet_save(player, row);
    }
}

/// `CMSG_PET_UNLEARN`: untrains the active pet — charges the reset cost, drops every trained
/// spell back to the entry's initial set, and resets a hunter pet's training points to
/// `level × (loyalty − 1)`. upstream: `WorldSession::HandlePetUnlearnOpcode`.
pub(crate) fn pet_unlearn(world: &mut MapState, player: ObjectGuid, pet: ObjectGuid) {
    if world.sim.controlled.active_pet_of(player) != Some(pet) {
        return;
    }
    let entry = match world.sim.map.get(pet) {
        Some(Entity::Creature(creature)) => creature.entry,
        _ => return,
    };
    let money = match world.sim.map.get(player) {
        Some(Entity::Player(player)) => player.money,
        _ => return,
    };
    if money < PET_UNTRAIN_COST {
        return;
    }
    world.charge_money(player, PET_UNTRAIN_COST);
    let (initial, teach) = world.resolve_pet_spells(&world.sim.npc_store.pet_create_spells(entry));
    let pet_level = world.unit_level(pet);
    if let Some(state) = world.sim.controlled.get_mut(pet) {
        state.spells.clone_from(&initial);
        state.autocast.clone_from(&initial);
        state.teach = teach;
        if let pets::Aspect::HunterPet(hunter) = &mut state.aspect {
            hunter.training_points =
                i32::from(pet_level) * i32::from(hunter.loyalty_level.saturating_sub(1));
        }
    }
    // Every spell button is emptied, and the spells the pet keeps are put back.
    // upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetUnlearnOpcode`
    // (:701-704)
    world.edit_pet_action_bar(pet, |_, bar| bar.cleanup(|_| false));
    for spell in initial {
        world.add_spell_to_pet_action_bar(pet, spell);
    }
    world.broadcast_pet_training_points(pet);
    world.send_pet_bar(player);
    if let Some(row) = world.snapshot_pet(player) {
        world.spawn_pet_save(player, row);
    }
}

/// `SPELL_ATTR_EX_NO_AUTOCAST_AI`: a spell the AI never autocasts. upstream:
/// classic/src/game/Spells/SpellDefines.h.
const SPELL_ATTR_EX_NO_AUTOCAST_AI: u32 = 0x0002_0000;

/// Whether `spell` may be put on autocast at all: it exists, and is neither passive nor marked
/// `SPELL_ATTR_EX_NO_AUTOCAST_AI`.
/// upstream: classic/src/game/Spells/SpellMgr.h `IsAutocastable(uint32)` (:359-370)
pub(super) fn is_autocastable(world: &MapState, spell: u32) -> bool {
    world.sim.spell_store.get(spell).is_some_and(|template| {
        !spells::is_passive(template) && template.attributes_ex & SPELL_ATTR_EX_NO_AUTOCAST_AI == 0
    })
}

/// Whether `unit` is `player`'s pet or a unit `player` charms — the `guid != GetPetGuid() &&
/// !HasCharm(guid)` refusal both pet-spell opcodes open with. Upstream's `HasCharm` compares one
/// charm slot; the port lets an owner hold several charms at once, so "charmed by this player" is
/// the record's owner plus a `Charmed` aspect.
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetSpellAutocastOpcode`
/// (:726) / `WorldSession::HandlePetCastSpellOpcode` (:767)
fn is_pet_or_charm_of(world: &MapState, player: ObjectGuid, unit: ObjectGuid) -> bool {
    world.sim.controlled.active_pet_of(player) == Some(unit)
        || world
            .sim
            .controlled
            .get(unit)
            .is_some_and(|state| state.owner == player && state.is_charmed())
}

/// `hasUnitState(UNIT_STAT_LOST_CONTROL)`: the unit is confused, fleeing, or possessed (a
/// possessed creature, or an owner's own pet he possesses).
/// upstream: classic/src/game/Entities/Unit.h `UNIT_STAT_LOST_CONTROL` (:389)
pub(super) fn has_lost_control(world: &MapState, unit: ObjectGuid) -> bool {
    world
        .sim
        .aura
        .book
        .has_kind(unit, crate::auras::AURA_MOD_CONFUSE)
        || world.sim.aura.is_fleeing(unit)
        || world.sim.controlled.is_possessed_pet(unit)
        || world.sim.controlled.get(unit).is_some_and(
            |state| matches!(&state.aspect, pets::Aspect::Charmed(charmed) if charmed.possess),
        )
}

/// `hasUnitState(UNIT_STAT_CAN_NOT_REACT_OR_LOST_CONTROL)`: [`has_lost_control`], or stunned or
/// feigning death. The logout-timer bit is never set on a creature, and no pet runs a
/// `RetreatMovementGenerator`.
/// upstream: classic/src/game/Entities/Unit.h `UNIT_STAT_CAN_NOT_REACT` (:385-386) /
/// `UNIT_STAT_CAN_NOT_REACT_OR_LOST_CONTROL` (:392)
pub(super) fn can_not_react_or_lost_control(world: &MapState, unit: ObjectGuid) -> bool {
    world
        .sim
        .aura
        .book
        .has_kind(unit, crate::auras::AURA_MOD_STUN)
        || world.sim.threat_state.feigning.contains(&unit)
        || has_lost_control(world, unit)
}

/// `hasUnitState(UNIT_STAT_NO_FREE_MOVE)` for a pet: stunned, feigning death, confused or
/// fleeing, or rooted — by an aura or by its AI (`UNIT_STAT_ROOT | UNIT_STAT_AI_ROOT`). Of the
/// mask's other bits, the logout timer is never set on a creature, no creature boards a taxi
/// (`UNIT_STAT_TAXI_FLIGHT`), and the one move that sets `UNIT_STAT_PROPELLED` is a charge
/// (`MotionMaster::MoveCharge`'s `EffectMovementGenerator`), which a pet only makes in combat.
/// upstream: classic/src/game/Entities/Unit.h `UNIT_STAT_NO_FREE_MOVE` (:380-382)
pub(super) fn has_no_free_move(world: &MapState, unit: ObjectGuid) -> bool {
    let book = &world.sim.aura.book;
    book.has_kind(unit, crate::auras::AURA_MOD_STUN)
        || world.sim.threat_state.feigning.contains(&unit)
        || book.has_kind(unit, crate::auras::AURA_MOD_CONFUSE)
        || world.sim.aura.is_fleeing(unit)
        || world.is_movement_rooted(unit)
}

/// Turns a known spell's autocast on or off on a controlled unit. The spell list is the unit's
/// own: the charm's `m_charmspells` (`CharmInfo::ToggleCreatureAutocast`, which skips a passive
/// spell) or the pet's `m_autospells` (`Pet::ToggleAutocast`, which skips anything
/// `IsAutocastable` refuses). Nothing is sent: the client already flipped the button it clicked.
///
/// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::ToggleCreatureAutocast` (:9711-9719)
/// and classic/src/game/Entities/Pet.cpp `Pet::ToggleAutocast` (:2061-2105)
fn toggle_autocast(world: &mut MapState, pet: ObjectGuid, spell: u32, enabled: bool) {
    let charmed = world
        .sim
        .controlled
        .get(pet)
        .is_some_and(pets::Controlled::is_charmed);
    let allowed = if charmed {
        world
            .sim
            .spell_store
            .get(spell)
            .is_some_and(|template| !spells::is_passive(template))
    } else {
        is_autocastable(world, spell)
    };
    if !allowed {
        return;
    }
    let Some(state) = world.sim.controlled.get_mut(pet) else {
        return;
    };
    if !state.spells.contains(&spell) {
        return;
    }
    if enabled {
        if !state.autocast.contains(&spell) {
            // Keep the autocast order aligned with the spell book.
            state.autocast.push(spell);
            state.autocast.sort_by_key(|s| {
                state
                    .spells
                    .iter()
                    .position(|x| x == s)
                    .unwrap_or(usize::MAX)
            });
        }
    } else {
        state.autocast.retain(|&s| s != spell);
    }
}

/// `CMSG_PET_SPELL_AUTOCAST`: turns a known pet spell's autocast on or off on the player's pet or
/// a unit the player charms. A spell the unit does not know, or one `IsAutocastable` refuses, is
/// dropped. Nothing is sent back — the client already shows the toggle it asked for.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetSpellAutocastOpcode`
/// (:716-753) → `CharmInfo::ToggleCreatureAutocast` / `Pet::ToggleAutocast` +
/// `CharmInfo::SetSpellAutocast`
pub(crate) fn pet_spell_autocast(
    world: &mut MapState,
    player: ObjectGuid,
    pet: ObjectGuid,
    spell: u32,
    enabled: bool,
) {
    // `!petUnit || (guid != _player->GetPetGuid() && !_player->HasCharm(guid))`
    if world.sim.map.get(pet).is_none() || !is_pet_or_charm_of(world, player, pet) {
        return;
    }
    // "do not add not learned spells/ passive spells"
    let knows = world
        .sim
        .controlled
        .get(pet)
        .is_some_and(|state| state.knows(spell));
    if !knows || !is_autocastable(world, spell) {
        return;
    }
    toggle_autocast(world, pet, spell, enabled);
    // `charmInfo->SetSpellAutocast(spellid, state != 0);`
    world.edit_pet_action_bar(pet, |_, bar| bar.set_spell_autocast(spell, enabled));
}

/// `CMSG_PET_CAST_SPELL`: commands the pet to cast a known spell at a target (or its current
/// victim).
///
/// The validation ladder is upstream's, in upstream's order: ownership, then
/// `sSpellTemplate.LookupEntry` (an unknown id is dropped), then `IsSpellReady` — the per-spell
/// cooldown, the shared category cooldown, and a silence-preventable spell's school lockout — and
/// only then `HasSpell && !IsPassiveSpell`. Without the middle rung this opcode bypassed the pet's
/// cooldowns entirely, since `execute_cast` writes them but nothing on this path read them.
/// The alive gate is the port's own conservative addition (upstream has none here).
///
/// The cast itself is the pet's own `Spell` with `TRIGGERED_PET_CAST` ([`pet_spell_start`]): held
/// to `CheckCast`, its refusal told to the owner by `SMSG_PET_CAST_FAILED`, and only a cast that
/// started runs `Pet::CheckLearning`, `SendPetAIReaction` and the 10% voice line.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetCastSpellOpcode`
pub(crate) fn pet_cast_spell(
    world: &mut MapState,
    player: ObjectGuid,
    pet: ObjectGuid,
    spell: u32,
    target: ObjectGuid,
) {
    // `guid != _player->GetPetGuid() && !_player->HasCharm(guid)`: the pet, or a unit this player
    // charms — in the pet slot or not (a possessed creature is held outside it).
    // upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetCastSpellOpcode`
    // (:767)
    if !is_pet_or_charm_of(world, player, pet)
        || world.sim.map.get(pet).is_none_or(|p| p.health() == 0)
    {
        return;
    }
    // `!spellInfo` → error-logged drop; `!petUnit->IsSpellReady(*spellInfo)` → silent return.
    let Some(template) = world.sim.spell_store.get(spell) else {
        return;
    };
    if !world.spell_ready(pet, template, None, Instant::now()) {
        return;
    }
    // `!petUnit->HasSpell(spellid) || IsPassiveSpell(spellInfo)`.
    let passive = spells::is_passive(template);
    if passive
        || !world
            .sim
            .controlled
            .get(pet)
            .is_some_and(|c| c.knows(spell))
    {
        return;
    }
    // The client's unit target — none for a `TARGET_FLAG_SELF` cast — and, for one of the spells
    // whose unit slot the client leaves empty, the pet's own target.
    // upstream: `recvPacket >> targets.ReadForCaster(petUnit)` then `if
    // (HasMissingTargetFromClient(spellInfo)) targets.setUnitTarget(petUnit->GetTarget());`
    let mut unit_target = world.sim.map.get(target).is_some().then_some(target);
    if cast_state::has_missing_target_from_client(template) {
        unit_target = world.sim.melee.state.get(&pet).map(|fight| fight.target);
    }
    // `Spell(petUnit, spellInfo, TRIGGERED_PET_CAST)`; only `SPELL_CAST_OK` is acknowledged.
    if pet_spell_start(world, pet, spell, unit_target, Instant::now()).is_ok() {
        world.pet_check_learning(player, pet, spell);
        send_pet_ai_reaction(world, player, pet);
        pet_special_spell_talk(world, player, pet, unit_target);
    }
}

/// `CMSG_PET_SET_ACTION`: the client moved, set or cleared buttons on the pet bar of the player's
/// pet or charm — one `(position, data)` entry for a plain set, two for a move (`data` is each
/// entry's packed `(state << 24) | action`, in packet order). Each entry is written into the bar
/// (`CharmInfo::SetActionBar`) and stays there: the next `SMSG_PET_SPELLS` shows it, and a pet's
/// save carries it. It is a bar edit and nothing more: a command or reaction button is only ever
/// moved, so the pet's command and react states are untouched (those change on a click, through
/// `CMSG_PET_ACTION`).
///
/// The whole packet is dropped for a position past the bar, for a lone command/reaction entry (an
/// attempt to remove one), and for a move whose command/reaction half does not name the button
/// already in the slot the other half writes. A spell entry the unit does not know is skipped; a
/// known one carries its autocast sign — `ACT_ENABLED` turns autocast on, `ACT_DISABLED` off.
/// Nothing is sent back.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetSetAction`
/// (:466-579)
pub(crate) fn pet_set_action(
    world: &mut MapState,
    player: ObjectGuid,
    pet: ObjectGuid,
    slots: &[(u32, u32)],
) {
    use pets::act;
    // `!petUnit || (petUnit != _player->GetPet() && petUnit != _player->GetCharm())`
    if world.sim.map.get(pet).is_none()
        || (world.sim.controlled.active_pet_of(player) != Some(pet)
            && world.sim.controlled.advertised_charm_of(player) != Some(pet))
    {
        return;
    }
    // "pet can have action bar disabled" — the client is free to send its bar edits while the owner
    // rides; none of them stick.
    // upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetSetAction` (:486)
    if world
        .sim
        .controlled
        .get(pet)
        .is_some_and(|state| state.is_pet() && state.has_actions_disabled())
    {
        return;
    }
    let mut move_command = false;
    for &(position, data) in slots {
        // "ignore invalid position"
        if usize::try_from(position).map_or(true, |index| index >= pets::ACTION_BAR_SLOTS) {
            return;
        }
        // "ignore attempt to remove command|reaction buttons (not possible at normal case)": a
        // command or reaction entry is legal only as half of a move.
        if matches!(pets::button_type(data), act::COMMAND | act::REACTION) {
            if slots.len() == 1 {
                return;
            }
            move_command = true;
        }
    }
    // "check swap (at command->spell swap client remove spell first in another packet, so check
    // only command move correctness)": a command/reaction entry must name the button that sits in
    // the slot the other entry writes — the one it was dragged from.
    if move_command {
        let bar = world.pet_action_bar(pet);
        let names_its_origin = |entry: usize, other: usize| {
            let (Some(&(_, data)), Some(&(origin, _))) = (slots.get(entry), slots.get(other))
            else {
                return false;
            };
            !matches!(pets::button_type(data), act::COMMAND | act::REACTION)
                || usize::try_from(origin)
                    .ok()
                    .and_then(|index| bar.entry(index))
                    .is_some_and(|there| {
                        pets::button_action(there) == pets::button_action(data)
                            && pets::button_type(there) == pets::button_type(data)
                    })
        };
        if !names_its_origin(0, 1) || !names_its_origin(1, 0) {
            return;
        }
    }
    for &(position, data) in slots {
        let (state, spell) = (pets::button_type(data), pets::button_action(data));
        // "if it's act for spell (en/disable/cast) and there is a spell given (0 = remove spell)
        // which pet doesn't know, don't add"
        let unknown_spell = matches!(state, act::ENABLED | act::DISABLED | act::PASSIVE)
            && spell != 0
            && !world
                .sim
                .controlled
                .get(pet)
                .is_some_and(|record| record.knows(spell));
        if unknown_spell {
            continue;
        }
        // "sign for autocast" / "sign for no/turn off autocast"
        match state {
            act::ENABLED if spell != 0 => toggle_autocast(world, pet, spell, true),
            act::DISABLED if spell != 0 => toggle_autocast(world, pet, spell, false),
            _ => {}
        }
        let index = usize::try_from(position).unwrap_or(pets::ACTION_BAR_SLOTS);
        world.edit_pet_action_bar(pet, |_, bar| bar.set(index, spell, state));
    }
}

#[cfg(test)]
mod tests {
    use shared::ObjectGuid;
    use tokio::time::Instant;

    use super::{
        has_enemy_aoe_target, pet_action, pet_cancel_aura, pet_name_query, pet_set_action, pets,
        spells,
    };
    use crate::world::harness::TestMap;

    /// `HandlePetCancelAuraOpcode`'s ownership test is `guid != GetPetGuid() && !HasCharm(guid)`, so
    /// a **charmed** unit's buff is cancellable too — and a dead controlled unit answers
    /// `FEEDBACK_PET_DEAD` instead of nothing at all. The port accepted only the active pet and
    /// returned in silence for a corpse, so a Mind Controlled target could not be de-buffed and a
    /// dead pet gave the client no reason.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandlePetCancelAuraOpcode` (:491-527)
    #[tokio::test]
    async fn pet_cancel_aura_reaches_a_charm_and_tells_a_corpse_it_is_dead() {
        /// A plain buff the controlled unit is carrying.
        const BUFF: u32 = 1126;

        let mut buff = spells::SpellTemplate::test_zeroed();
        buff.id = BUFF;
        // `AuraBook::apply_passive` skips a spell with no `SPELL_AURA_*` slot at all, so the fixture
        // carries a real (inert) one: `SPELL_AURA_DUMMY`.
        buff.apply_aura = [crate::auras::AURA_DUMMY, 0, 0];
        // A charm record owned by `owner`, driven like a pet.
        let charm_record = |owner: ObjectGuid| {
            let now = Instant::now();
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
                aspect: pets::Aspect::Charmed(pets::Charmed {
                    original_faction: 35,
                    possess: false,
                    advertised: true,
                    start_position: None,
                }),
            }
        };
        let arrange = |health: u32| {
            let mut fixture = TestMap::new().with_spells([buff.clone()]);
            let owner = fixture.spawn_player(|player| player.level = 40);
            let thrall = fixture.spawn_creature(|creature| {
                creature.level = 40;
                creature.health = health;
            });
            // A CHARM, not a pet: `Registry::insert` deliberately keeps it out of `active_pet`.
            fixture
                .map()
                .sim
                .controlled
                .insert(thrall, charm_record(owner));
            fixture.map().sim.aura.book.apply_passive(
                thrall,
                &buff,
                [(0, 0); 3],
                Instant::now().into(),
                None,
                None,
            );
            let _ = fixture.drain_packets(owner);
            (fixture, owner, thrall)
        };
        let holds_buff = |fixture: &mut TestMap, unit: ObjectGuid| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(unit)
                .iter()
                .any(|aura| aura.spell == BUFF)
        };

        // A live charm: the cancel lands even though the unit is not the owner's active pet.
        let (mut fixture, owner, thrall) = arrange(100);
        assert!(fixture.map().sim.controlled.active_pet_of(owner).is_none());
        pet_cancel_aura(fixture.map(), owner, thrall, BUFF);
        assert!(
            !holds_buff(&mut fixture, thrall),
            "HasCharm(guid) admits the cancel"
        );

        // A dead one: the buff stays and the owner is told why.
        let (mut fixture, owner, thrall) = arrange(0);
        pet_cancel_aura(fixture.map(), owner, thrall, BUFF);
        assert!(holds_buff(&mut fixture, thrall), "a corpse cancels nothing");
        assert!(
            fixture.drain_packets(owner).iter().any(|packet| matches!(
                packet,
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::SMSG_PET_ACTION_FEEDBACK
                        && body == &[wire::server::pet::pet_feedback::PET_DEAD]
            )),
            "FEEDBACK_PET_DEAD tells the client why nothing happened"
        );

        // Someone else's charm is still refused outright, and in silence.
        let (mut fixture, _, thrall) = arrange(100);
        let stranger = fixture.spawn_player(|player| player.name = "Stranger".to_owned());
        let _ = fixture.drain_packets(stranger);
        pet_cancel_aura(fixture.map(), stranger, thrall, BUFF);
        assert!(holds_buff(&mut fixture, thrall));
        assert!(fixture.drain_packets(stranger).is_empty());

        // An unknown spell id is dropped before anything else runs.
        let (mut fixture, owner, thrall) = arrange(100);
        pet_cancel_aura(fixture.map(), owner, thrall, 999_999);
        assert!(holds_buff(&mut fixture, thrall));
    }

    /// A pet bar button whose spell gathers an enemy area at a location never fires — upstream
    /// returns before the `Spell` is built. The three ids are
    /// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` (15), `_DEST_LOC` (16) and `_DYNOBJ_LOC` (28).
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
    #[test]
    fn an_enemy_area_target_is_refused_on_the_pet_bar() {
        for aoe in [15, 16, 28] {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.implicit_target_a = [6, aoe, 0];
            assert!(
                has_enemy_aoe_target(&spell),
                "implicit target A {aoe} is an enemy area"
            );
        }
    }

    /// `CMSG_PET_CAST_SPELL` runs the same ladder the action bar does: `LookupEntry`, then
    /// `IsSpellReady` (per-spell cooldown, category cooldown, silence lockout), then
    /// `HasSpell && !IsPassiveSpell`. The port checked only `HasSpell`, so a client (or the bot
    /// host, which routes `bot_pet_cast_spell` through here) could fire a pet spell at its cast
    /// rate rather than its cooldown, and could cast a known passive outright.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp
    /// `WorldSession::HandlePetCastSpellOpcode` (:752-805) →
    /// classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady`
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "one arrange plus a case per rung of the ladder"
    )]
    async fn pet_cast_spell_runs_the_ready_and_passive_ladder() {
        use std::time::Duration;

        use super::pet_cast_spell;
        use crate::entities::Entity;

        /// `SPELL_EFFECT_SCHOOL_DAMAGE`.
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        /// Imp Firebolt's shape: an instant single-target nuke with a cooldown.
        const FIREBOLT: u32 = 3110;
        /// A known-but-passive pet spell (`SPELL_ATTR_PASSIVE`).
        const PASSIVE: u32 = 3111;
        /// The shared cooldown category the ready test also consults.
        const CATEGORY: u32 = 76;

        let mut firebolt = spells::SpellTemplate::test_zeroed();
        firebolt.id = FIREBOLT;
        firebolt.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        firebolt.base_points = [40, 0, 0];
        firebolt.implicit_target_a = [6, 0, 0]; // TARGET_UNIT_ENEMY
        firebolt.category = CATEGORY;
        let mut passive = firebolt.clone();
        passive.id = PASSIVE;
        passive.category = 0;
        // `SPELL_ATTR_PASSIVE` (0x40).
        passive.attributes = 0x40;

        let arrange = |spell: u32| {
            let mut fixture = TestMap::new().with_spells([firebolt.clone(), passive.clone()]);
            let owner = fixture.spawn_player(|player| player.level = 40);
            let pet = fixture.spawn_creature(|creature| {
                creature.level = 40;
                creature.health = 500;
                creature.max_health = 500;
            });
            let victim = fixture.spawn_creature(|creature| {
                creature.level = 40;
                creature.health = 5000;
                creature.max_health = 5000;
                creature.faction = 14;
            });
            let now = Instant::now();
            fixture.map().sim.controlled.insert_active_pet(
                pet,
                pets::Controlled {
                    owner,
                    command: pets::COMMAND_FOLLOW,
                    react: pets::REACT_DEFENSIVE,
                    spells: vec![FIREBOLT, PASSIVE],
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
                    aspect: pets::Aspect::SummonPet(pets::SummonPet {
                        pet_number: 1,
                        name: "Imp".to_owned(),
                        level: 40,
                        created_by_spell: spell,
                    }),
                },
            );
            (fixture, owner, pet, victim)
        };
        let health = |fixture: &mut TestMap, unit: ObjectGuid| {
            fixture.map().sim.map.get(unit).map_or(0, Entity::health)
        };

        // Baseline: a ready, known, active spell lands — the ladder must not close the path.
        let (mut fixture, owner, pet, victim) = arrange(FIREBOLT);
        pet_cast_spell(fixture.map(), owner, pet, FIREBOLT, victim);
        assert!(
            health(&mut fixture, victim) < 5000,
            "a ready pet spell still fires"
        );

        // A per-spell cooldown blocks it: `IsSpellReady`'s first arm.
        let (mut fixture, owner, pet, victim) = arrange(FIREBOLT);
        let ready_at = Instant::now() + Duration::from_secs(10);
        fixture
            .map()
            .sim
            .cooldown_state
            .spell
            .insert((pet, FIREBOLT), ready_at);
        pet_cast_spell(fixture.map(), owner, pet, FIREBOLT, victim);
        assert_eq!(
            health(&mut fixture, victim),
            5000,
            "a pet spell on cooldown does not fire off CMSG_PET_CAST_SPELL"
        );

        // The shared category cooldown blocks it too: `IsSpellReady`'s second arm.
        let (mut fixture, owner, pet, victim) = arrange(FIREBOLT);
        let ready_at = Instant::now() + Duration::from_secs(10);
        fixture
            .map()
            .sim
            .cooldown_state
            .category
            .insert((pet, CATEGORY), ready_at);
        pet_cast_spell(fixture.map(), owner, pet, FIREBOLT, victim);
        assert_eq!(
            health(&mut fixture, victim),
            5000,
            "the category cooldown gates the pet-cast opcode"
        );

        // A known passive is refused outright: `IsPassiveSpell(spellInfo)`.
        let (mut fixture, owner, pet, victim) = arrange(PASSIVE);
        pet_cast_spell(fixture.map(), owner, pet, PASSIVE, victim);
        assert_eq!(
            health(&mut fixture, victim),
            5000,
            "a passive pet spell is never cast"
        );

        // An id with no `SpellEntry` is dropped before anything is built: `LookupEntry`.
        let (mut fixture, owner, pet, victim) = arrange(FIREBOLT);
        if let Some(state) = fixture.map().sim.controlled.get_mut(pet) {
            state.spells.push(999_999);
        }
        pet_cast_spell(fixture.map(), owner, pet, 999_999, victim);
        assert_eq!(
            health(&mut fixture, victim),
            5000,
            "an unknown spell id never reaches execute_cast"
        );
    }

    /// `HandlePetAbandon` and `HandlePetAction`'s `COMMAND_DISMISS` both split on "is this a `Pet`
    /// at all": a real pet is unsummoned/despawned, anything else goes to
    /// `Player::BreakCharmOutgoing`. The port routes both through `dismiss_pet`, and because a
    /// player's plain charm of a creature takes the owner's pet slot (`take_charm_of`'s
    /// `acts_as_pet`), Dismiss deleted a live world creature — leaving the charmer's
    /// `UNIT_FIELD_CHARM` pointing at a destroyed guid.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAbandon`
    /// (:623-654) and `WorldSession::HandlePetAction` `COMMAND_DISMISS` (:249-266) →
    /// classic/src/game/Entities/Unit.cpp `Unit::BreakCharmOutgoing`
    #[tokio::test]
    async fn dismissing_a_charm_breaks_it_instead_of_deleting_the_creature() {
        use super::{pet_abandon, pet_action};
        use crate::auras;
        use crate::entities::Entity;

        /// Mind Control.
        const MIND_CONTROL: u32 = 605;
        /// The mob's own faction, restored when the charm breaks.
        const MOB_FACTION: u32 = 14;
        /// `ACT_COMMAND` in the high byte, `COMMAND_DISMISS` (3) in the action.
        const DISMISS: u32 = (0x07 << 24) | 3;

        let mut charm = spells::SpellTemplate::test_zeroed();
        charm.id = MIND_CONTROL;
        charm.apply_aura = [auras::AURA_MOD_CHARM, 0, 0];

        let arrange = || {
            let mut fixture = TestMap::new().with_spells([charm.clone()]);
            let owner = fixture.spawn_player(|player| player.level = 60);
            let mob = fixture.spawn_creature(|creature| {
                creature.level = 50;
                creature.health = 3000;
                creature.max_health = 3000;
                creature.faction = MOB_FACTION;
            });
            fixture.map().sim.aura.book.apply(
                &auras::Application {
                    effect_mask: crate::spells::ALL_EFFECTS,
                    target: mob,
                    caster: owner,
                    spell: &charm,
                    positive: false,
                    duration_ms: 60_000,
                    rolled: [(auras::AURA_MOD_CHARM, 0), (0, 0), (0, 0)],
                    caster_level: 60,
                    stacks_across_casters: false,
                    cast_item: None,
                    triggered_by: None,
                    diminish_group: crate::spells::DiminishingGroup::None,
                },
                Instant::now().into(),
            );
            fixture.map().take_charm_of(owner, mob, false, &[]);
            // The charm really does take the owner's pet slot — that is what made Dismiss reach it.
            assert_eq!(
                fixture.map().sim.controlled.active_pet_of(owner),
                Some(mob),
                "a player's plain charm of a creature acts as its pet"
            );
            let _ = fixture.drain_packets(owner);
            (fixture, owner, mob)
        };
        let assert_freed = |fixture: &mut TestMap, mob: ObjectGuid, what: &str| {
            let faction = match fixture.map().sim.map.get(mob) {
                Some(Entity::Creature(creature)) => creature.faction,
                _ => panic!("{what} destroyed the charmed creature"),
            };
            assert_eq!(faction, MOB_FACTION, "{what} restores the mob's faction");
            assert!(
                fixture.map().sim.controlled.get(mob).is_none(),
                "{what} ends the control record"
            );
            assert!(
                fixture
                    .map()
                    .sim
                    .aura
                    .book
                    .of(mob)
                    .iter()
                    .all(|aura| aura.spell != MIND_CONTROL),
                "{what} strips the charm aura the master placed"
            );
        };

        // CMSG_PET_ABANDON on a charmed creature.
        let (mut fixture, owner, mob) = arrange();
        pet_abandon(fixture.map(), owner, mob);
        assert_freed(&mut fixture, mob, "PET_ABANDON");

        // The pet bar's Dismiss button on the same charm.
        let (mut fixture, owner, mob) = arrange();
        pet_action(fixture.map(), owner, mob, DISMISS, ObjectGuid::from_raw(0));
        assert_freed(&mut fixture, mob, "COMMAND_DISMISS");
    }

    /// A real pet is still unsummoned by Dismiss — the charm branch must not swallow the pet case.
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAbandon`
    #[tokio::test]
    async fn dismissing_an_owned_pet_still_removes_it() {
        use super::pet_abandon;

        let mut fixture = TestMap::new();
        let owner = fixture.spawn_player(|player| player.level = 40);
        let pet = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.health = 500;
            creature.max_health = 500;
        });
        let now = Instant::now();
        fixture.map().sim.controlled.insert_active_pet(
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
                aspect: pets::Aspect::SummonPet(pets::SummonPet {
                    pet_number: 0,
                    name: "Imp".to_owned(),
                    level: 40,
                    created_by_spell: 688,
                }),
            },
        );
        pet_abandon(fixture.map(), owner, pet);
        assert!(
            fixture.map().sim.map.get(pet).is_none(),
            "an owned pet is still removed from the world"
        );
        assert!(fixture.map().sim.controlled.get(pet).is_none());
    }

    /// Reads one field out of a hand-serialized values-update body, or `None` if the update does not
    /// carry it. Mirrors [`crate::raw::values_update`]'s layout: header, packed guid, block count,
    /// the mask words, then one value per set bit in ascending index order.
    fn field_in_update(body: &[u8], field: u16) -> Option<u32> {
        let mask_byte = *body.get(6)?;
        let guid_bytes = usize::try_from(mask_byte.count_ones()).ok()?;
        let mut at = 7 + guid_bytes;
        let blocks = usize::from(*body.get(at)?);
        at += 1;
        let mut indices = Vec::new();
        for block in 0..blocks {
            let start = at + block * 4;
            let word = u32::from_le_bytes(body.get(start..start + 4)?.try_into().ok()?);
            for bit in 0..32u16 {
                if word & (1 << bit) != 0 {
                    indices.push(u16::try_from(block).ok()? * 32 + bit);
                }
            }
        }
        at += blocks * 4;
        let slot = indices.iter().position(|&index| index == field)?;
        let start = at + slot * 4;
        Some(u32::from_le_bytes(
            body.get(start..start + 4)?.try_into().ok()?,
        ))
    }

    /// `UNIT_FIELD_PETNUMBER` carried the pet's **guid counter**, not its pet number — and
    /// `UNIT_FIELD_PET_NAME_TIMESTAMP` was never written at all.
    ///
    /// The pair is load-bearing together: the 1.12 client files the answer to `CMSG_PET_NAME_QUERY`
    /// in `WDB/petname.wdb` keyed by the pet NUMBER and re-asks only when the timestamp it sees is
    /// newer than the one it filed. Sending the guid counter meant every summon minted a fresh key,
    /// so the cache was never hit and the missing timestamp cost nothing; sending the real number
    /// without the timestamp would have made a warlock's resummoned imp show the *previous*
    /// session's cached name forever, and a hunter's rename never take on any client that had
    /// already asked. So this asserts both fields, and that a rename bumps the stamp.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::SetPetNumber` (:9721) +
    /// classic/src/game/Entities/Pet.cpp `Pet::LoadPetFromDB` (:263/:303) +
    /// classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetRename` (:623)
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "one test covers arrival, the field-index scan and the name-query reply"
    )]
    async fn a_pet_is_identified_on_the_wire_by_its_number_not_its_guid() {
        use crate::entities::Creature;
        use crate::entities::Entity;

        /// `UNIT_FIELD_PETNUMBER` / `UNIT_FIELD_PET_NAME_TIMESTAMP`. upstream: UpdateFields.h.
        const UNIT_FIELD_PETNUMBER: u16 = 139;
        const UNIT_FIELD_PET_NAME_TIMESTAMP: u16 = 140;
        /// The pet number on the saved row — deliberately unlike any guid counter the fixture mints.
        const PET_NUMBER: u32 = 0x00BE_EF01;

        let mut fixture = TestMap::new();
        let owner = fixture.spawn_player(|player| player.level = 40);
        let mut row = pets::PetRow {
            pet_number: PET_NUMBER,
            owner: owner.counter(),
            entry: 416,
            model_id: 4449,
            created_by_spell: 688,
            pet_type: pets::PetType::Summon,
            level: 40,
            experience: 0,
            react_state: pets::REACT_DEFENSIVE,
            command_state: pets::COMMAND_FOLLOW,
            loyalty_points: 0,
            loyalty_level: pets::LOYALTY_MIN,
            xp_for_next_loyalty: 0,
            training_points: 0,
            name: "Kiguron".to_owned(),
            renamed: false,
            slot: pets::slot::NOT_IN_SLOT,
            cur_health: 500,
            cur_mana: 100,
            cur_happiness: 0,
            save_time: 0,
            reset_talents_cost: 0,
            reset_talents_time: 0,
            action_bar: String::new(),
            teach_spells: String::new(),
            spells: Vec::new(),
        };
        let mut creature = Creature::test_dummy();
        creature.entry = 416;
        creature.level = 40;
        creature.health = 500;
        creature.max_health = 500;
        creature.name = "Imp".to_owned();
        creature.position.map = 0;
        let pet = creature.guid;
        let _ = fixture.drain_packets(owner);
        fixture
            .map()
            .finish_pet_arrival(creature, owner, false, Some(row.clone()));

        assert_eq!(
            match fixture.map().sim.map.get(pet) {
                Some(Entity::Creature(creature)) => Some(creature.name.clone()),
                _ => None,
            },
            Some("Kiguron".to_owned()),
            "a restored minion keeps the name on its row — the whole reason \
             `Spell::EffectSummonPet` loads from `character_pet` at all"
        );
        let packets = fixture.drain_packets(owner);
        let number = packets.iter().rev().find_map(|packet| match packet {
            crate::world::Outgoing::Packet { opcode, body }
                if *opcode == crate::raw::SMSG_UPDATE_OBJECT =>
            {
                field_in_update(body, UNIT_FIELD_PETNUMBER)
            }
            _ => None,
        });
        assert_eq!(
            number,
            Some(PET_NUMBER),
            "UNIT_FIELD_PETNUMBER carries the pet number, not `guid.counter()` ({})",
            pet.counter()
        );
        let stamped = packets.iter().rev().find_map(|packet| match packet {
            crate::world::Outgoing::Packet { opcode, body }
                if *opcode == crate::raw::SMSG_UPDATE_OBJECT =>
            {
                field_in_update(body, UNIT_FIELD_PET_NAME_TIMESTAMP)
            }
            _ => None,
        });
        assert!(
            stamped.is_some_and(|stamped| stamped != 0),
            "the arrival stamps UNIT_FIELD_PET_NAME_TIMESTAMP, or no client ever re-queries"
        );

        // The name query echoes the same stamp, so the client can file the answer under it.
        row.pet_number = PET_NUMBER;
        pet_name_query(fixture.map(), owner, PET_NUMBER, pet);
        let answered = fixture
            .drain_packets(owner)
            .iter()
            .rev()
            .find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_PET_NAME_QUERY_RESPONSE =>
                {
                    let mut cursor = &body[..];
                    let _pet_number = wire::primitives::read_u32_le(&mut cursor).ok()?;
                    let name = wire::primitives::read_cstring(&mut cursor).ok()?;
                    let timestamp = wire::primitives::read_u32_le(&mut cursor).ok()?;
                    Some((name, timestamp))
                }
                _ => None,
            });
        assert_eq!(answered, Some(("Kiguron".to_owned(), stamped.unwrap_or(0))));

        // A number the live pet does not carry, and then a creature whose controlled state is gone
        // (the dead imp left behind when its replacement is summoned), both get upstream's
        // ten-byte negative reply, never the name under a `0` stamp.
        let negative = |fixture: &mut TestMap| {
            fixture
                .drain_packets(owner)
                .into_iter()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if opcode == wire::opcodes::SMSG_PET_NAME_QUERY_RESPONSE =>
                    {
                        Some(body)
                    }
                    _ => None,
                })
        };
        pet_name_query(fixture.map(), owner, PET_NUMBER + 1, pet);
        assert_eq!(negative(&mut fixture).map(|body| body.len()), Some(10));
        let _ = fixture.map().sim.controlled.remove(pet);
        pet_name_query(fixture.map(), owner, PET_NUMBER, pet);
        assert_eq!(negative(&mut fixture).map(|body| body.len()), Some(10));
    }

    /// A guid that resolves to nothing still answers — an empty name and a zero timestamp,
    /// exactly `HandlePetNameQueryOpcode`'s `!pet` branch — rather than leaving the client's
    /// request unanswered.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::SendPetNameQuery`
    /// (:437-446).
    #[tokio::test]
    async fn an_unresolvable_guid_still_answers_with_an_empty_name() {
        let mut fixture = TestMap::new();
        let owner = fixture.spawn_player(|player| player.level = 40);
        let _ = fixture.drain_packets(owner);

        pet_name_query(fixture.map(), owner, 7, ObjectGuid::from_raw(0xDEAD_BEEF));

        let answered = fixture
            .drain_packets(owner)
            .iter()
            .rev()
            .find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_PET_NAME_QUERY_RESPONSE =>
                {
                    let mut cursor = &body[..];
                    let pet_number = wire::primitives::read_u32_le(&mut cursor).ok()?;
                    let name = wire::primitives::read_cstring(&mut cursor).ok()?;
                    let timestamp = wire::primitives::read_u32_le(&mut cursor).ok()?;
                    Some((pet_number, name, timestamp))
                }
                _ => None,
            });
        assert_eq!(answered, Some((7, String::new(), 0)));
    }

    /// s2-03: the exact bytes of the not-found reply.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp:440-445 —
    /// `data << uint32(petnumber); data << uint8(0); data << uint32(0); data << uint8(0);`
    /// Derivation for petnumber 7: 07 00 00 00 | 00 | 00 00 00 00 | 00 — ten bytes.
    #[tokio::test]
    async fn s2_03_the_not_found_reply_is_upstreams_ten_bytes() {
        let mut fixture = TestMap::new();
        let owner = fixture.spawn_player(|player| player.level = 40);
        let _ = fixture.drain_packets(owner);

        pet_name_query(fixture.map(), owner, 7, ObjectGuid::from_raw(0xDEAD_BEEF));

        let body = fixture
            .drain_packets(owner)
            .into_iter()
            .find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_PET_NAME_QUERY_RESPONSE =>
                {
                    Some(body)
                }
                _ => None,
            })
            .expect("the query is answered");
        assert_eq!(
            body,
            vec![0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]
        );
    }

    /// A `Controlled` pet record shaped for the mode-flag tests.
    fn pet_record(owner: ObjectGuid, aspect: pets::Aspect) -> pets::Controlled {
        let now = Instant::now();
        pets::Controlled {
            owner,
            command: pets::COMMAND_FOLLOW,
            react: pets::REACT_AGGRESSIVE,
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
            aspect,
        }
    }

    /// `PET_MODE_DISABLE_ACTIONS` and everything that hangs off it. Before this the whole
    /// `PetModeFlags` word was absent from the port: `SMSG_PET_MODE` was never sent, nothing read
    /// `Pet::HasActionsDisabled`, and a mounted owner's pet went on taking orders and starting
    /// fights while its bar was — as far as the client was concerned — still lit.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::Mount` (:1826) / `Player::Unmount`
    /// (:1844) → classic/src/game/Entities/Pet.cpp `Pet::SetModeFlags` (:2220) →
    /// classic/src/game/Entities/PetHandler.cpp (:114/:486)
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "one arrange, then one act per gate the disable bit closes"
    )]
    async fn a_mounted_owners_pet_loses_its_action_bar_and_gets_it_back() {
        /// `ACT_COMMAND` in the high byte, `COMMAND_STAY` (0) in the action.
        const STAY: u32 = 0x07 << 24;
        /// `ACT_REACTION` in the high byte, `REACT_PASSIVE` (0) in the action.
        const PASSIVE: u32 = 0x06 << 24;

        let mut fixture = TestMap::new().with_config(|config| {
            // The `else` arm is the one that greys the bar; with the key on, the pet is stored
            // instead and there is no bar to grey.
            config.server.pet_unsummon_at_mount = false;
        });
        let owner = fixture.spawn_player(|player| player.level = 40);
        let pet = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.health = 500;
            creature.max_health = 500;
        });
        fixture.map().sim.controlled.insert_active_pet(
            pet,
            pet_record(
                owner,
                pets::Aspect::SummonPet(pets::SummonPet {
                    pet_number: 1,
                    name: "Imp".to_owned(),
                    level: 40,
                    created_by_spell: 688,
                }),
            ),
        );
        let _ = fixture.drain_packets(owner);

        // Mounting greys the bar and says so on the wire.
        fixture.map().apply_aura_mount_to_pet(owner);
        let mode = fixture
            .drain_packets(owner)
            .iter()
            .rev()
            .find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_PET_MODE =>
                {
                    Some((
                        u64::from_le_bytes(body.get(0..8)?.try_into().ok()?),
                        u32::from_le_bytes(body.get(8..12)?.try_into().ok()?),
                    ))
                }
                _ => None,
            });
        assert_eq!(
            mode,
            Some((pet.raw(), pets::mode::DISABLE_ACTIONS)),
            "SMSG_PET_MODE carries the pet guid then PET_MODE_DISABLE_ACTIONS"
        );
        assert!(
            fixture
                .map()
                .sim
                .controlled
                .get(pet)
                .is_some_and(pets::Controlled::has_actions_disabled)
        );

        // Every bar command is now refused, in silence.
        pet_action(fixture.map(), owner, pet, STAY, ObjectGuid::from_raw(0));
        assert_eq!(
            fixture
                .map()
                .sim
                .controlled
                .get(pet)
                .map(|state| state.command),
            Some(pets::COMMAND_FOLLOW),
            "HandlePetAction returns before the stance changes"
        );
        assert!(
            fixture.drain_packets(owner).is_empty(),
            "and answers nothing at all"
        );
        // Passive (slot 9) dragged onto Aggressive (slot 7): a well-formed move.
        pet_set_action(fixture.map(), owner, pet, &[(7, PASSIVE), (9, PASSIVE | 2)]);
        assert_eq!(
            fixture.map().pet_action_bar(pet),
            pets::PetActionBar::new_pet(),
            "HandlePetSetAction's bar edits do not stick either"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .controlled
                .get(pet)
                .map(|state| state.react),
            Some(pets::REACT_AGGRESSIVE)
        );

        // Dismounting hands the bar back in the stance the pet is actually in — aggressive and
        // following, which is `react | command * 0x100`.
        let _ = fixture.drain_packets(owner);
        fixture.map().restore_pet_mode_flags(owner);
        assert_eq!(
            fixture
                .map()
                .sim
                .controlled
                .get(pet)
                .map(|state| state.mode_flags),
            Some(pets::mode_flags(
                pets::REACT_AGGRESSIVE,
                pets::COMMAND_FOLLOW
            ))
        );
        pet_action(fixture.map(), owner, pet, STAY, ObjectGuid::from_raw(0));
        assert_eq!(
            fixture
                .map()
                .sim
                .controlled
                .get(pet)
                .map(|state| state.command),
            Some(pets::COMMAND_STAY),
            "and the very same command is obeyed once the bar is back"
        );
    }

    /// Single-target and self-cast pet spells are unaffected: only 15/16/28 gate.
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
    #[test]
    fn an_ordinary_pet_spell_still_fires() {
        let mut spell = spells::SpellTemplate::test_zeroed();
        // TARGET_UNIT_ENEMY (6) with a caster-area B slot — Growl / Bite / Firebolt shapes.
        spell.implicit_target_a = [6, 0, 0];
        spell.implicit_target_b = [15, 0, 0];
        assert!(
            !has_enemy_aoe_target(&spell),
            "only EffectImplicitTargetA is consulted"
        );
    }

    /// A pet whose script is running a combat sequence keeps its fight through a stay order and
    /// ignores an attack order; the stance itself still changes.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction` — the
    /// `petUnit->AI()->GetCombatScriptStatus()` gates on STAY / FOLLOW / ATTACK / PASSIVE and the
    /// spell buttons (f8ce5c311)
    #[tokio::test]
    async fn a_scripted_pet_keeps_its_fight_through_bar_orders() {
        /// `ACT_COMMAND` in the high byte, `COMMAND_STAY` (0) in the action.
        const STAY: u32 = 0x07 << 24;
        /// `ACT_COMMAND` in the high byte, `COMMAND_ATTACK` (2) in the action.
        const ATTACK: u32 = (0x07 << 24) | 2;
        /// `ACT_REACTION` in the high byte, `REACT_PASSIVE` (0) in the action.
        const PASSIVE: u32 = 0x06 << 24;

        let mut fixture = TestMap::new();
        let owner = fixture.spawn_player(|player| player.level = 40);
        let pet = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.health = 500;
            creature.max_health = 500;
        });
        let mob = fixture.spawn_creature(|creature| {
            creature.faction = 21;
            creature.position.x = 1.0;
        });
        let other = fixture.spawn_creature(|creature| {
            creature.faction = 21;
            creature.position.x = 2.0;
        });
        fixture.map().sim.controlled.insert_active_pet(
            pet,
            pet_record(
                owner,
                pets::Aspect::SummonPet(pets::SummonPet {
                    pet_number: 1,
                    name: "Imp".to_owned(),
                    level: 40,
                    created_by_spell: 688,
                }),
            ),
        );
        fixture.map().begin_attack(pet, mob, Instant::now());
        fixture.map().sim.combat_ai.set_scripted(pet, true);
        let victim = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&pet)
                .map(|fight| fight.target)
        };
        assert_eq!(victim(&mut fixture), Some(mob));

        pet_action(fixture.map(), owner, pet, STAY, ObjectGuid::from_raw(0));
        assert_eq!(
            victim(&mut fixture),
            Some(mob),
            "STAY does not stop a scripted fight"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .controlled
                .get(pet)
                .map(|state| state.command),
            Some(pets::COMMAND_STAY),
            "the stance still changes"
        );
        pet_action(fixture.map(), owner, pet, PASSIVE, ObjectGuid::from_raw(0));
        assert_eq!(
            victim(&mut fixture),
            Some(mob),
            "PASSIVE does not stop a scripted fight"
        );
        pet_action(fixture.map(), owner, pet, ATTACK, other);
        assert_eq!(
            victim(&mut fixture),
            Some(mob),
            "an attack order is ignored"
        );

        fixture.map().sim.combat_ai.set_scripted(pet, false);
        pet_action(fixture.map(), owner, pet, STAY, ObjectGuid::from_raw(0));
        assert_eq!(victim(&mut fixture), None, "released, STAY stops the fight");
    }

    /// Imp Firebolt for the pet-cast pipeline tests: an instant single-target nuke at an enemy
    /// (`TARGET_UNIT_ENEMY`) on a 0..30 yard `SpellRange.dbc` row.
    const PIPE_FIREBOLT: u32 = 3110;
    /// The `SpellRange.dbc` row the Firebolt fixture names.
    const PIPE_RANGE_INDEX: u32 = 6;
    /// The victim's health, untouched until a Firebolt lands.
    const PIPE_VICTIM_HEALTH: u32 = 5000;

    /// An owner, its Imp knowing [`PIPE_FIREBOLT`], and a hostile victim `distance` yards away on
    /// the x axis, every packet so far drained.
    fn imp_and_victim(distance: f32) -> (TestMap, ObjectGuid, ObjectGuid, ObjectGuid) {
        imp_and_victim_with(distance, |_| {})
    }

    /// The `SpellCastTimes.dbc` row a test may give the Firebolt fixture: a two-second bar.
    const PIPE_CAST_2S: u32 = 4;

    /// [`imp_and_victim`], with `shape` reshaping the Firebolt first (its cast-time row
    /// [`PIPE_CAST_2S`] is on file).
    fn imp_and_victim_with(
        distance: f32,
        shape: impl FnOnce(&mut spells::SpellTemplate),
    ) -> (TestMap, ObjectGuid, ObjectGuid, ObjectGuid) {
        /// `SPELL_EFFECT_SCHOOL_DAMAGE`.
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        let mut firebolt = spells::SpellTemplate::test_zeroed();
        firebolt.id = PIPE_FIREBOLT;
        firebolt.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        firebolt.base_points = [40, 0, 0];
        firebolt.implicit_target_a = [6, 0, 0];
        firebolt.range_index = PIPE_RANGE_INDEX;
        shape(&mut firebolt);
        let mut fixture = TestMap::new().with_spells([firebolt]).with_dbc(|dbc| {
            dbc.push_spell_range(PIPE_RANGE_INDEX, 0.0, 30.0);
            dbc.push_spell_cast_time(PIPE_CAST_2S, 2_000);
        });
        let owner = fixture.spawn_player(|player| player.level = 40);
        let pet = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.health = 500;
            creature.max_health = 500;
        });
        let victim = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.health = PIPE_VICTIM_HEALTH;
            creature.max_health = PIPE_VICTIM_HEALTH;
            creature.faction = 14;
            creature.position.x = distance;
        });
        let mut record = pet_record(
            owner,
            pets::Aspect::SummonPet(pets::SummonPet {
                pet_number: 1,
                name: "Imp".to_owned(),
                level: 40,
                created_by_spell: 688,
            }),
        );
        record.spells = vec![PIPE_FIREBOLT];
        fixture.map().sim.controlled.insert_active_pet(pet, record);
        let _ = fixture.drain_packets(owner);
        (fixture, owner, pet, victim)
    }

    /// The bodies of every `SMSG_PET_CAST_FAILED` sent to `owner` since the last drain.
    fn pet_cast_failures(packets: &[crate::world::Outgoing]) -> Vec<Vec<u8>> {
        packets
            .iter()
            .filter_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_PET_CAST_FAILED =>
                {
                    Some(body.clone())
                }
                _ => None,
            })
            .collect()
    }

    /// Whether `packets` hold an `SMSG_AI_REACTION`.
    fn has_ai_reaction(packets: &[crate::world::Outgoing]) -> bool {
        packets.iter().any(|packet| {
            matches!(packet, crate::world::Outgoing::Packet { opcode, .. }
                if *opcode == wire::opcodes::SMSG_AI_REACTION)
        })
    }

    /// `SMSG_PET_CAST_FAILED`'s body for a refusal: spell, fail status, reason.
    fn refusal(reason: spells::CastFailure) -> Vec<u8> {
        let mut body = PIPE_FIREBOLT.to_le_bytes().to_vec();
        body.extend_from_slice(&[2, reason.get()]);
        body
    }

    fn victim_health(fixture: &mut TestMap, victim: ObjectGuid) -> u32 {
        fixture
            .map()
            .sim
            .map
            .get(victim)
            .map_or(0, crate::entities::Entity::health)
    }

    /// A pet's commanded cast is a real `Spell(pet, TRIGGERED_PET_CAST)`: it runs `CheckCast`, and
    /// a refusal is reported to the owner through the pet opcode instead of vanishing. The port
    /// landed the spell through `execute_cast` with no checks at all — a 50-yard Firebolt still
    /// hit — and a button press with nothing to aim at fell back on the pet's melee victim or
    /// returned in silence.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetCastSpellOpcode`
    /// (:798) and `WorldSession::HandlePetAction` (:379) → classic/src/game/Spells/Spell.cpp
    /// `Spell::SpellStart` (:3011-3016) → `Spell::SendCastResult` (:3813-3841, the `m_petCast`
    /// recipient)
    #[tokio::test]
    async fn a_refused_pet_cast_tells_the_owner_why() {
        // Out of range: `CheckRange` answers SPELL_FAILED_OUT_OF_RANGE.
        let (mut fixture, owner, pet, victim) = imp_and_victim(50.0);
        super::pet_cast_spell(fixture.map(), owner, pet, PIPE_FIREBOLT, victim);
        let packets = fixture.drain_packets(owner);
        assert_eq!(
            victim_health(&mut fixture, victim),
            PIPE_VICTIM_HEALTH,
            "a 50-yard Firebolt on a 30-yard row does not land"
        );
        assert_eq!(
            pet_cast_failures(&packets),
            vec![refusal(spells::CastFailure::OUT_OF_RANGE)],
            "the owner is told why"
        );
        assert!(
            !has_ai_reaction(&packets),
            "no acknowledgement for a refusal"
        );

        // No unit target for a spell that needs one: the `check targets` loop's
        // SPELL_FAILED_BAD_TARGETS. The pet's melee victim is not borrowed.
        let (mut fixture, owner, pet, victim) = imp_and_victim(10.0);
        fixture.map().begin_attack(pet, victim, Instant::now());
        let _ = fixture.drain_packets(owner);
        pet_action(
            fixture.map(),
            owner,
            pet,
            (0xC1 << 24) | PIPE_FIREBOLT,
            ObjectGuid::from_raw(0),
        );
        let packets = fixture.drain_packets(owner);
        assert_eq!(
            pet_cast_failures(&packets),
            vec![refusal(spells::CastFailure::BAD_TARGETS)],
            "a targetless button press is refused out loud"
        );
        assert_eq!(victim_health(&mut fixture, victim), PIPE_VICTIM_HEALTH);
    }

    /// Only a cast that started is acknowledged, and the two opcodes acknowledge differently:
    /// `CMSG_PET_CAST_SPELL` answers `SPELL_CAST_OK` with `SendPetAIReaction` (and the 10% voice
    /// line), while a pet-bar button's cast sends no AI reaction at all — only the voice line.
    /// The port sent nothing for the first and an unconditional AI reaction for the second.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetCastSpellOpcode`
    /// (:799-807) and `WorldSession::HandlePetAction` (:380-386)
    #[tokio::test]
    async fn a_landed_pet_cast_is_acknowledged_the_way_its_opcode_does() {
        let (mut fixture, owner, pet, victim) = imp_and_victim(10.0);
        super::pet_cast_spell(fixture.map(), owner, pet, PIPE_FIREBOLT, victim);
        let packets = fixture.drain_packets(owner);
        assert!(
            victim_health(&mut fixture, victim) < PIPE_VICTIM_HEALTH,
            "it lands"
        );
        assert!(pet_cast_failures(&packets).is_empty());
        assert!(
            has_ai_reaction(&packets),
            "CMSG_PET_CAST_SPELL acknowledges SPELL_CAST_OK with SMSG_AI_REACTION"
        );

        let (mut fixture, owner, pet, victim) = imp_and_victim(10.0);
        pet_action(
            fixture.map(),
            owner,
            pet,
            (0xC1 << 24) | PIPE_FIREBOLT,
            victim,
        );
        let packets = fixture.drain_packets(owner);
        assert!(
            victim_health(&mut fixture, victim) < PIPE_VICTIM_HEALTH,
            "it lands"
        );
        assert!(
            !has_ai_reaction(&packets),
            "a pet-bar spell sends no AI reaction"
        );
    }

    /// A pet-bar spell aimed at an enemy out of range (or out of sight) is not refused: the pet
    /// stores it as its opener, drops what it was doing and goes after the target — acknowledged
    /// as an attack order — and its AI casts the opener the moment the target is in range and in
    /// sight. The port cast it on the spot from any distance.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
    /// (:347-370, `SetSpellOpener(spellid, minRange, maxRange)`) →
    /// classic/src/game/AI/BaseAI/PetAI.cpp `PetAI::PickSpellWithTarget` (:269-294) /
    /// `PetAI::Cast` (:566-588)
    #[tokio::test]
    async fn an_out_of_range_spell_button_sends_the_pet_in_with_an_opener() {
        let (mut fixture, owner, pet, victim) = imp_and_victim(50.0);
        pet_action(
            fixture.map(),
            owner,
            pet,
            (0xC1 << 24) | PIPE_FIREBOLT,
            victim,
        );
        let packets = fixture.drain_packets(owner);
        assert_eq!(
            victim_health(&mut fixture, victim),
            PIPE_VICTIM_HEALTH,
            "nothing is cast from 50 yards"
        );
        assert!(
            pet_cast_failures(&packets).is_empty(),
            "an opener is not a refusal"
        );
        assert!(has_ai_reaction(&packets), "acknowledged as an attack order");
        assert_eq!(
            fixture.map().sim.controlled.spell_opener(pet),
            Some(pets::SpellOpener {
                spell: PIPE_FIREBOLT,
                min_range: 0,
                max_range: 30,
            })
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&pet)
                .map(|fight| fight.target),
            Some(victim),
            "the pet goes after the target"
        );

        // Still out of range: the opener waits.
        let now = Instant::now();
        fixture.map().tick_pets(now);
        assert_eq!(victim_health(&mut fixture, victim), PIPE_VICTIM_HEALTH);
        assert!(fixture.map().sim.controlled.spell_opener(pet).is_some());

        // In range: the AI casts it and clears it.
        let mut closer = fixture
            .map()
            .sim
            .map
            .get(pet)
            .map(crate::entities::Entity::position)
            .expect("the imp is on the map");
        closer.x = 40.0;
        fixture.map().sim.map.update_position(pet, closer);
        fixture.map().tick_pets(now);
        assert!(
            victim_health(&mut fixture, victim) < PIPE_VICTIM_HEALTH,
            "the opener lands once the victim is in range"
        );
        assert_eq!(fixture.map().sim.controlled.spell_opener(pet), None);
    }

    /// Sets `unit`'s creature type.
    fn set_creature_type(fixture: &mut TestMap, unit: ObjectGuid, creature_type: u8) {
        if let Some(crate::entities::Entity::Creature(creature)) =
            fixture.map().sim.map.get_mut(unit)
        {
            creature.creature_type = creature_type;
        }
    }

    /// A pet's commanded cast that fails its target map as it goes off — an all-or-nothing spell
    /// one of whose unit lists came out empty — reports `SPELL_FAILED_BAD_TARGETS` to the owner
    /// through the pet opcode, as every refusal of an `m_petCast` spell is, both for an instant
    /// cast and for a timed one whose bar has run out. The port sent `SMSG_CAST_RESULT` to the
    /// pet's own guid, which reaches no one.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:767-776) →
    /// `Spell::cast` (:3260-3266, `SendCastResult(SPELL_FAILED_BAD_TARGETS)`) →
    /// `Spell::SendCastResult` (:3813-3841, the `m_petCast` → `GetControllingPlayer()` recipient)
    #[tokio::test]
    async fn a_pet_cast_failing_its_target_map_tells_the_owner() {
        /// `CreatureType` 6 (undead) and 7 (humanoid).
        const UNDEAD: u8 = 6;
        const HUMANOID: u8 = 7;
        /// Undead as a `TargetCreatureType` mask bit.
        const UNDEAD_MASK: u32 = 1 << 5;
        /// `SPELL_EFFECT_APPLY_AURA` / `SPELL_AURA_DUMMY` / `TARGET_UNIT_FRIEND`.
        const EFFECT_APPLY_AURA: i32 = 6;
        const AURA_DUMMY: u32 = 4;
        const TARGET_UNIT_FRIEND: u32 = 21;

        // Instant: a buff at the owner, whom `CheckTarget` strikes off its list for being a
        // GM-invisible player — a gate the cast-start checks do not hold.
        let (mut fixture, owner, pet, _victim) = imp_and_victim_with(10.0, |spell| {
            spell.effect = [EFFECT_APPLY_AURA, 0, 0];
            spell.apply_aura = [AURA_DUMMY, 0, 0];
            spell.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
            spell.attributes_ex |= spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS;
        });
        fixture.map().sim.gm.invisible.insert(owner);
        let started = super::pet_spell_start(
            fixture.map(),
            pet,
            PIPE_FIREBOLT,
            Some(owner),
            Instant::now(),
        );
        assert_eq!(started, Ok(()), "the cast starts");
        assert_eq!(
            pet_cast_failures(&fixture.drain_packets(owner)),
            vec![refusal(spells::CastFailure::BAD_TARGETS)],
            "the instant cast's empty target map is reported to the owner"
        );

        // Timed: an undead-only Firebolt at an undead victim that is no longer undead when the
        // bar runs out.
        let (mut fixture, owner, pet, victim) = imp_and_victim_with(10.0, |spell| {
            spell.casting_time_index = PIPE_CAST_2S;
            spell.target_creature_type = UNDEAD_MASK;
            spell.attributes_ex |= spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS;
        });
        set_creature_type(&mut fixture, victim, UNDEAD);
        let now = Instant::now();
        let started = super::pet_spell_start(fixture.map(), pet, PIPE_FIREBOLT, Some(victim), now);
        assert_eq!(started, Ok(()), "the bar starts");
        assert!(fixture.map().sim.cast.pending.contains_key(&pet));
        let _ = fixture.drain_packets(owner);
        set_creature_type(&mut fixture, victim, HUMANOID);
        super::cast_state::finish_casts(fixture.map(), now + std::time::Duration::from_secs(3));
        assert_eq!(
            pet_cast_failures(&fixture.drain_packets(owner)),
            vec![refusal(spells::CastFailure::BAD_TARGETS)],
            "the timed cast's empty target map is reported to the owner"
        );
        assert_eq!(victim_health(&mut fixture, victim), PIPE_VICTIM_HEALTH);

        // Timed, refused by `CheckCast(false)` as the bar runs out: the victim has walked out of
        // range.
        let (mut fixture, owner, pet, victim) = imp_and_victim_with(10.0, |spell| {
            spell.casting_time_index = PIPE_CAST_2S;
        });
        let now = Instant::now();
        let started = super::pet_spell_start(fixture.map(), pet, PIPE_FIREBOLT, Some(victim), now);
        assert_eq!(started, Ok(()), "the bar starts");
        let _ = fixture.drain_packets(owner);
        let mut away = fixture
            .map()
            .sim
            .map
            .get(victim)
            .map(crate::entities::Entity::position)
            .expect("the victim is on the map");
        away.x = 60.0;
        fixture.map().sim.map.update_position(victim, away);
        super::cast_state::finish_casts(fixture.map(), now + std::time::Duration::from_secs(3));
        assert_eq!(
            pet_cast_failures(&fixture.drain_packets(owner)),
            vec![refusal(spells::CastFailure::OUT_OF_RANGE)],
            "the end-of-bar refusal is reported to the owner"
        );
        assert_eq!(victim_health(&mut fixture, victim), PIPE_VICTIM_HEALTH);
    }

    /// `CMSG_PET_ACTION` answers any unit the player is master of (`GetMasterGuid`), and
    /// `CMSG_PET_CAST_SPELL` the pet or any unit the player `HasCharm`s. A creature the player
    /// possesses (Mind Control) is held outside the pet slot, yet its possess bar's Attack button
    /// and a targeted spell order reach it; a possessed non-pet takes only command buttons on the
    /// action opcode. The port answered only the active pet, so every such order was dropped.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
    /// (:82-86 `GetMasterGuid`, :120-169 the possess case) and
    /// `WorldSession::HandlePetCastSpellOpcode` (:767, `!_player->HasCharm(guid)`)
    #[tokio::test]
    async fn a_possessed_creature_takes_its_possessors_orders() {
        /// `ACT_COMMAND` in the high byte, `COMMAND_ATTACK` (2) in the action.
        const ATTACK: u32 = (0x07 << 24) | 2;
        let (mut fixture, owner, pet, victim) = imp_and_victim_with(10.0, |spell| {
            spell.casting_time_index = PIPE_CAST_2S;
        });
        // Free the slot first, so the possess is the owner's only controlled unit.
        fixture.map().sim.controlled.remove(pet);
        let thrall = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.health = 500;
            creature.max_health = 500;
            creature.faction = 35;
            creature.position.x = 2.0;
        });
        fixture
            .map()
            .take_charm_of(owner, thrall, true, &[PIPE_FIREBOLT, 2]);
        assert_eq!(
            fixture.map().sim.controlled.active_pet_of(owner),
            None,
            "a possessed creature is not the owner's pet"
        );
        let stranger = fixture.spawn_player(|player| player.name = "Stranger".to_owned());
        let fighting = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&thrall)
                .map(|fight| fight.target)
        };
        let casting = |fixture: &mut TestMap| fixture.map().sim.cast.pending.contains_key(&thrall);

        // Someone else's orders are dropped.
        pet_action(fixture.map(), stranger, thrall, ATTACK, victim);
        super::pet_cast_spell(fixture.map(), stranger, thrall, PIPE_FIREBOLT, victim);
        assert_eq!(fighting(&mut fixture), None);
        assert!(!casting(&mut fixture));

        // A spell button on the action opcode is not a possess order.
        pet_action(
            fixture.map(),
            owner,
            thrall,
            (0xC1 << 24) | PIPE_FIREBOLT,
            victim,
        );
        assert!(
            !casting(&mut fixture),
            "a possessed unit takes only commands"
        );

        // An Attack with nothing to attack is reported once (upstream reports it from the possess
        // case and again from the common switch).
        let _ = fixture.drain_packets(owner);
        pet_action(
            fixture.map(),
            owner,
            thrall,
            ATTACK,
            ObjectGuid::from_raw(0),
        );
        let feedback = fixture
            .drain_packets(owner)
            .into_iter()
            .filter(|packet| {
                matches!(packet, crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::SMSG_PET_ACTION_FEEDBACK
                        && body == &[wire::server::pet::pet_feedback::NOTHING_TO_ATTACK])
            })
            .count();
        assert_eq!(feedback, 1, "FEEDBACK_NOTHING_TO_ATT, once");

        // The possess bar's Attack button.
        pet_action(fixture.map(), owner, thrall, ATTACK, victim);
        assert_eq!(
            fighting(&mut fixture),
            Some(victim),
            "the possessed creature attacks on its possessor's order"
        );

        // A targeted spell order.
        super::pet_cast_spell(fixture.map(), owner, thrall, PIPE_FIREBOLT, victim);
        assert!(
            casting(&mut fixture),
            "HasCharm(guid) admits the possessed creature's cast"
        );
    }

    /// A pet called back with Follow retreats: it neither answers an attacker nor picks a fight
    /// until it is back within `2 × PET_FOLLOW_DIST` of its owner, and only then fights again. A
    /// fresh charm starts out retreating too. The port had no retreat flag, so a pet called off a
    /// fight turned straight back on whatever was still hitting it.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
    /// (:184-193, `SetIsRetreating(true)`) → classic/src/game/AI/BaseAI/PetAI.cpp
    /// `PetAI::UpdateAI` (:189-199) / `PetAI::AttackedBy` (:622) → classic/src/game/Entities/
    /// Unit.cpp `Unit::TakeCharmOf` (:11430)
    #[tokio::test]
    async fn a_pet_called_back_does_not_turn_on_its_attacker_until_it_is_home() {
        /// `ACT_COMMAND` in the high byte, `COMMAND_FOLLOW` (1) in the action.
        const FOLLOW: u32 = (0x07 << 24) | 1;
        let (mut fixture, owner, pet, victim) = imp_and_victim(10.0);
        let place = |fixture: &mut TestMap, x: f32| {
            let mut at = fixture
                .map()
                .sim
                .map
                .get(pet)
                .map(crate::entities::Entity::position)
                .expect("the imp is on the map");
            at.x = x;
            fixture.map().sim.map.update_position(pet, at);
        };
        let fighting = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&pet)
                .map(|fight| fight.target)
        };
        place(&mut fixture, 9.0);
        let now = Instant::now();
        fixture.map().begin_attack(victim, pet, now);

        pet_action(fixture.map(), owner, pet, FOLLOW, ObjectGuid::from_raw(0));
        assert!(fixture.map().sim.controlled.is_retreating(pet));
        fixture.map().tick_pets(now);
        assert_eq!(
            fighting(&mut fixture),
            None,
            "a retreating pet far from its owner does not fight back"
        );
        assert!(fixture.map().sim.controlled.is_retreating(pet));

        // Home: the flag drops and the pet answers the attacker again.
        place(&mut fixture, 0.5);
        fixture.map().tick_pets(now);
        assert!(!fixture.map().sim.controlled.is_retreating(pet));
        assert_eq!(fighting(&mut fixture), Some(victim), "back home, it fights");

        // An attack order calls the retreat off at once.
        pet_action(fixture.map(), owner, pet, FOLLOW, ObjectGuid::from_raw(0));
        assert!(fixture.map().sim.controlled.is_retreating(pet));
        pet_action(fixture.map(), owner, pet, (0x07 << 24) | 2, victim);
        assert!(!fixture.map().sim.controlled.is_retreating(pet));

        // A fresh charm starts out retreating.
        fixture.map().sim.controlled.remove(pet);
        let thrall = fixture.spawn_creature(|creature| {
            creature.health = 500;
            creature.max_health = 500;
        });
        fixture.map().take_charm_of(owner, thrall, false, &[]);
        assert!(fixture.map().sim.controlled.is_retreating(thrall));
    }

    /// A thrall `owner` possesses (the possess is its advertised charm), knowing the Firebolt.
    fn possessed_thrall(fixture: &mut TestMap, owner: ObjectGuid, pet: ObjectGuid) -> ObjectGuid {
        // Free the slot first, so the possess is the owner's only controlled unit.
        fixture.map().sim.controlled.remove(pet);
        let thrall = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.health = 500;
            creature.max_health = 500;
            creature.faction = 35;
            creature.position.x = 2.0;
        });
        fixture
            .map()
            .take_charm_of(owner, thrall, true, &[PIPE_FIREBOLT]);
        let _ = fixture.drain_packets(owner);
        thrall
    }

    /// Whether `unit` has `spell` on autocast.
    fn autocasting(fixture: &mut TestMap, unit: ObjectGuid, spell: u32) -> bool {
        fixture
            .map()
            .sim
            .controlled
            .get(unit)
            .is_some_and(|state| state.autocast.contains(&spell))
    }

    /// `CMSG_PET_SET_ACTION` is a bar edit: the client moving a command or reaction button sends
    /// the pair it swapped, and upstream only rewrites the bar slots (`SetActionBar`) — it never
    /// calls `SetCommandState` or `SetReactState`. The port read every command entry as a stance
    /// order (`stay`, `follow`) and every reaction entry as a react order, so dragging Stay over
    /// Attack put the pet on Stay. It answered only the active pet, where upstream also takes the
    /// player's charm (`GetCharm()`), and sent the whole bar back, where upstream sends nothing.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetSetAction`
    /// (:466-564)
    #[tokio::test]
    async fn a_bar_edit_moves_buttons_and_never_changes_the_pets_stance() {
        /// `ACT_COMMAND`/`ACT_REACTION`/`ACT_ENABLED` in the high byte.
        const COMMAND: u32 = 0x07 << 24;
        const REACTION: u32 = 0x06 << 24;
        const ENABLED: u32 = 0xC1 << 24;
        let (mut fixture, owner, pet, _) = imp_and_victim(10.0);
        let stance = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .controlled
                .get(pet)
                .map(|state| (state.command, state.react))
        };
        assert_eq!(
            stance(&mut fixture),
            Some((pets::COMMAND_FOLLOW, pets::REACT_AGGRESSIVE))
        );

        // Attack (2, slot 0) dragged onto Stay (0, slot 2), and Aggressive (2, slot 7) onto
        // Passive (0, slot 9).
        pet_set_action(fixture.map(), owner, pet, &[(2, COMMAND | 2), (0, COMMAND)]);
        pet_set_action(
            fixture.map(),
            owner,
            pet,
            &[(9, REACTION | 2), (7, REACTION)],
        );
        // A lone reaction entry — an attempt to remove the button — is dropped outright.
        pet_set_action(fixture.map(), owner, pet, &[(8, REACTION | 1)]);
        assert_eq!(
            stance(&mut fixture),
            Some((pets::COMMAND_FOLLOW, pets::REACT_AGGRESSIVE)),
            "moving a button is not a stance order"
        );

        // A spell button's autocast sign still sticks, and nothing is sent back.
        pet_set_action(fixture.map(), owner, pet, &[(3, ENABLED | PIPE_FIREBOLT)]);
        assert!(autocasting(&mut fixture, pet, PIPE_FIREBOLT));
        assert!(
            fixture.drain_packets(owner).is_empty(),
            "HandlePetSetAction answers nothing"
        );

        // The player's charm's bar is edited the same way.
        let thrall = possessed_thrall(&mut fixture, owner, pet);
        pet_set_action(
            fixture.map(),
            owner,
            thrall,
            &[(0, ENABLED | PIPE_FIREBOLT)],
        );
        assert!(
            autocasting(&mut fixture, thrall, PIPE_FIREBOLT),
            "GetCharm() is admitted"
        );
    }

    /// The ten action-bar words of the last `SMSG_PET_SPELLS` in `packets`: they follow the guid,
    /// the zero word and the react/command/zero word.
    fn sent_action_bar(packets: &[crate::world::Outgoing]) -> Option<[u32; 10]> {
        let body = packets.iter().rev().find_map(|packet| match packet {
            crate::world::Outgoing::Packet { opcode, body }
                if *opcode == wire::opcodes::SMSG_PET_SPELLS =>
            {
                Some(body)
            }
            _ => None,
        })?;
        let mut bar = [0_u32; 10];
        for (index, word) in bar.iter_mut().enumerate() {
            let at = 16 + index * 4;
            *word = u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?);
        }
        Some(bar)
    }

    /// The pet bar is the pet's own `CharmInfo::PetActionBar`, not a layout rebuilt per send: a
    /// button the owner moves stays where it was put — on the next `SMSG_PET_SPELLS`, and through
    /// the pet's save and reload (`abdata`). The port rebuilt attack/follow/stay, the spells and
    /// the reactions on every send, and dropped each entry's position before the map saw it, so
    /// no move ever stuck and none of `HandlePetSetAction`'s position checks could run: a position
    /// past the bar, and a move whose command half does not name the button in the slot it comes
    /// from, each drop the whole packet.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetSetAction`
    /// (:496-579) → classic/src/game/Entities/Unit.h `CharmInfo::SetActionBar` (:904-907);
    /// classic/src/game/Entities/Player.cpp `Player::PetSpellInitialize` (:16664,
    /// `BuildActionBar`); classic/src/game/Entities/Pet.cpp `Pet::SavePetToDB` (:499-503) /
    /// `Pet::LoadPetFromDB` (:313)
    #[tokio::test]
    async fn a_moved_pet_bar_button_stays_where_it_was_put() {
        use pets::{act, action_button};
        let (mut fixture, owner, pet, _) = imp_and_victim(10.0);
        let bar_sent = |fixture: &mut TestMap| {
            fixture.map().send_pet_bar(owner);
            sent_action_bar(&fixture.drain_packets(owner)).expect("the bar is sent")
        };
        let mut want = pets::PetActionBar::new_pet().slots;
        // Firebolt is the imp's one spell, in the first spell slot; its autocast is off.
        want[3] = action_button(PIPE_FIREBOLT, act::DISABLED);
        assert_eq!(bar_sent(&mut fixture), want);

        // Attack (slot 0) dragged onto Stay (slot 2): the client sends the pair it swapped.
        pet_set_action(
            fixture.map(),
            owner,
            pet,
            &[
                (2, action_button(2, act::COMMAND)),
                (0, action_button(0, act::COMMAND)),
            ],
        );
        want[0] = action_button(0, act::COMMAND);
        want[2] = action_button(2, act::COMMAND);
        // Firebolt moved to the last spell slot, turning its autocast on.
        pet_set_action(
            fixture.map(),
            owner,
            pet,
            &[
                (6, action_button(PIPE_FIREBOLT, act::ENABLED)),
                (3, action_button(0, act::DISABLED)),
            ],
        );
        want[3] = action_button(0, act::DISABLED);
        want[6] = action_button(PIPE_FIREBOLT, act::ENABLED);
        assert_eq!(bar_sent(&mut fixture), want, "both moves stuck");
        assert!(autocasting(&mut fixture, pet, PIPE_FIREBOLT));

        // A move claiming Attack came from slot 0, which now holds Stay, is refused whole; so is
        // a position past the bar, autocast sign and all.
        pet_set_action(
            fixture.map(),
            owner,
            pet,
            &[
                (1, action_button(2, act::COMMAND)),
                (0, action_button(1, act::COMMAND)),
            ],
        );
        pet_set_action(
            fixture.map(),
            owner,
            pet,
            &[(10, action_button(PIPE_FIREBOLT, act::DISABLED))],
        );
        assert_eq!(bar_sent(&mut fixture), want, "neither refused edit landed");
        assert!(autocasting(&mut fixture, pet, PIPE_FIREBOLT));

        // The save carries the bar, and the reload puts every button back where it was.
        let row = fixture.map().snapshot_pet(owner).expect("the imp saves");
        assert_eq!(
            row.action_bar,
            pets::PetActionBar { slots: want }.serialize()
        );
        let record = fixture
            .map()
            .sim
            .controlled
            .get(pet)
            .cloned()
            .expect("the imp is controlled");
        fixture.map().sim.controlled.insert_active_pet(pet, record);
        fixture.map().load_pet_action_bar(pet, &row.action_bar);
        assert_eq!(bar_sent(&mut fixture), want, "the reloaded bar");
    }

    /// `PetSpellInitialize`'s spell list writes each spell's `active`: a known spell that cannot
    /// autocast is `ACT_PASSIVE` (what `addSpell`'s `ACT_DECIDE` made it), not `ACT_DISABLED`; and
    /// the command byte is the raw `CommandStates`.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::PetSpellInitialize` (:16661,
    /// :16671-16681), classic/src/game/Entities/Pet.cpp `Pet::addSpell` (:1828-1834)
    #[tokio::test]
    async fn a_pet_spell_that_cannot_autocast_is_listed_passive() {
        /// `SPELL_ATTR_EX_NO_AUTOCAST_AI`.
        const NO_AUTOCAST_AI: u32 = 0x0002_0000;
        /// The spell-count byte follows the guid, the zero word, react/command/zero and the bar.
        const LIST_AT: usize = 16 + 40;
        let (mut fixture, owner, _, _) = imp_and_victim_with(10.0, |firebolt| {
            firebolt.attributes_ex |= NO_AUTOCAST_AI;
        });
        fixture.map().send_pet_bar(owner);
        let packets = fixture.drain_packets(owner);
        let body = packets
            .iter()
            .rev()
            .find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_PET_SPELLS =>
                {
                    Some(body.clone())
                }
                _ => None,
            })
            .expect("the bar is sent");
        assert_eq!(body.get(13), Some(&pets::COMMAND_FOLLOW), "the raw command");
        assert_eq!(body.get(LIST_AT), Some(&1));
        let listed = body
            .get(LIST_AT + 1..LIST_AT + 5)
            .and_then(|word| word.try_into().ok())
            .map(u32::from_le_bytes);
        assert_eq!(
            listed,
            Some(pets::action_button(PIPE_FIREBOLT, pets::act::PASSIVE))
        );
    }

    /// A pet learning a higher rank forgets the lower one: `addSpell` hands the new rank the old
    /// rank's `active` (turning the old one's autocast off), `unlearnSpell`s the old rank, and
    /// `AddSpellToActionBar` puts the new rank on the old rank's button. A lower rank than one the
    /// pet knows is not learned at all.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::addSpell` (:1837-1876),
    /// `Pet::learnSpell` (:1880-1893), `Pet::removeSpell` (:1901-1935)
    #[tokio::test]
    async fn a_pet_learning_a_higher_rank_forgets_the_lower() {
        const FIREBOLT_2: u32 = 7_799;
        let (mut fixture, owner, pet, _) = imp_and_victim(10.0);
        let rank1 = fixture
            .map()
            .sim
            .spell_store
            .get(PIPE_FIREBOLT)
            .cloned()
            .expect("the fixture's Firebolt");
        let mut rank2 = rank1.clone();
        rank2.id = FIREBOLT_2;
        let mut store = spells::SpellStore::from_templates([rank1, rank2]);
        store.augment_chains([(PIPE_FIREBOLT, FIREBOLT_2)].into_iter());
        fixture.map().sim.spell_store = std::sync::Arc::new(store);
        let book = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .controlled
                .get(pet)
                .map(|state| state.spells.clone())
        };
        // Rank 1 sits in the first spell slot with its autocast off.
        let mut want = pets::PetActionBar::new_pet().slots;
        want[3] = pets::action_button(PIPE_FIREBOLT, pets::act::DISABLED);
        assert_eq!(fixture.map().pet_action_bar(pet).slots, want);

        fixture.map().pet_learn_spell(owner, FIREBOLT_2);
        assert_eq!(book(&mut fixture), Some(vec![FIREBOLT_2]), "rank 1 is gone");
        assert!(
            !autocasting(&mut fixture, pet, FIREBOLT_2),
            "the new rank keeps rank 1's autocast-off"
        );
        want[3] = pets::action_button(FIREBOLT_2, pets::act::DISABLED);
        assert_eq!(fixture.map().pet_action_bar(pet).slots, want);

        // Rank 1 again: a lesser rank is ignored.
        fixture.map().pet_learn_spell(owner, PIPE_FIREBOLT);
        assert_eq!(book(&mut fixture), Some(vec![FIREBOLT_2]));
    }

    /// Each pet spell's autocast is saved with it (`pet_spell.active`) and restored from it by
    /// `_LoadSpells`' `addSpell(spell, active)`, whatever the bar holds. The port kept no state per
    /// spell and read the autocast back off the saved bar, so a spell missing from the bar came
    /// back autocasting.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::_SaveSpells` (:1554-1593, `active`),
    /// `Pet::_LoadSpells` (:1538-1552), `Pet::addSpell` (:1821-1876)
    #[tokio::test]
    async fn a_restored_pet_spell_keeps_its_saved_autocast_off_the_bar() {
        use crate::entities::Creature;
        let (mut fixture, owner, pet, _) = imp_and_victim(10.0);
        assert!(!autocasting(&mut fixture, pet, PIPE_FIREBOLT));
        let restore = |fixture: &mut TestMap, row: pets::PetRow| {
            fixture.map().sim.controlled.remove(pet);
            let mut creature = Creature::test_dummy();
            creature.entry = 416;
            creature.level = 40;
            creature.health = 500;
            creature.max_health = 500;
            let guid = creature.guid;
            fixture
                .map()
                .finish_pet_arrival(creature, owner, false, Some(row));
            guid
        };

        // Autocast off, and the saved bar does not carry the spell (an unreadable blob keeps the
        // default layout).
        let mut row = fixture.map().snapshot_pet(owner).expect("the imp saves");
        row.action_bar = String::new();
        let back = restore(&mut fixture, row);
        assert!(
            !autocasting(&mut fixture, back, PIPE_FIREBOLT),
            "pet_spell.active brings the autocast back off"
        );

        // Autocast on comes back on.
        super::pet_spell_autocast(fixture.map(), owner, back, PIPE_FIREBOLT, true);
        let mut row = fixture.map().snapshot_pet(owner).expect("the imp saves");
        row.action_bar = String::new();
        let again = restore(&mut fixture, row);
        assert!(autocasting(&mut fixture, again, PIPE_FIREBOLT));
    }

    /// `CMSG_PET_SPELL_AUTOCAST` admits the player's pet **or** a unit it charms
    /// (`guid != GetPetGuid() && !HasCharm(guid)`), and sends nothing back. The port admitted the
    /// active pet only and answered every toggle with the whole pet bar.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp
    /// `WorldSession::HandlePetSpellAutocastOpcode` (:716-753)
    #[tokio::test]
    async fn an_autocast_toggle_reaches_a_charm_and_is_not_answered() {
        let (mut fixture, owner, pet, _) = imp_and_victim(10.0);
        super::pet_spell_autocast(fixture.map(), owner, pet, PIPE_FIREBOLT, true);
        assert!(autocasting(&mut fixture, pet, PIPE_FIREBOLT));
        assert!(
            fixture.drain_packets(owner).is_empty(),
            "the toggle is not answered with the bar"
        );
        super::pet_spell_autocast(fixture.map(), owner, pet, PIPE_FIREBOLT, false);
        assert!(!autocasting(&mut fixture, pet, PIPE_FIREBOLT));

        let thrall = possessed_thrall(&mut fixture, owner, pet);
        super::pet_spell_autocast(fixture.map(), owner, thrall, PIPE_FIREBOLT, true);
        assert!(
            autocasting(&mut fixture, thrall, PIPE_FIREBOLT),
            "HasCharm(guid) is admitted"
        );
    }

    /// An attack order's acknowledgement — the 10% voice line and the `SMSG_AI_REACTION` growl —
    /// comes from a `Pet` only (`if (pet)`). A creature the player merely charms takes the order in
    /// silence; the port growled for it too.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
    /// `COMMAND_ATTACK` (:218-226)
    #[tokio::test]
    async fn only_a_pet_growls_at_an_attack_order() {
        /// `ACT_COMMAND` in the high byte, `COMMAND_ATTACK` (2) in the action.
        const ATTACK: u32 = (0x07 << 24) | 2;
        let (mut fixture, owner, pet, victim) = imp_and_victim(10.0);
        pet_action(fixture.map(), owner, pet, ATTACK, victim);
        assert!(
            has_ai_reaction(&fixture.drain_packets(owner)),
            "the imp acknowledges the order"
        );

        fixture.map().sim.controlled.remove(pet);
        let thrall = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.health = 500;
            creature.max_health = 500;
            creature.faction = 35;
        });
        fixture.map().take_charm_of(owner, thrall, false, &[]);
        let _ = fixture.drain_packets(owner);
        pet_action(fixture.map(), owner, thrall, ATTACK, victim);
        assert_eq!(
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&thrall)
                .map(|fight| fight.target),
            Some(victim),
            "the charm obeys"
        );
        assert!(
            !has_ai_reaction(&fixture.drain_packets(owner)),
            "a charmed creature does not growl"
        );
    }

    /// The whole acknowledge-and-engage block of an attack order sits inside `if
    /// (petUnit->GetVictim() != targetUnit)`: re-issuing Attack on the pet's current victim does
    /// nothing at all. Inside it, after the growl, two more silent refusals come before the path
    /// check — a victim standing somewhere the pet cannot follow (`isInAccessablePlaceFor`) and a
    /// victim running home from an evade (`IsEvadingHome`). The port gated only the timestamp, so
    /// a repeated order growled again, and it had neither refusal, so the pet engaged anyway.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
    /// `COMMAND_ATTACK` (:212-249)
    #[tokio::test]
    async fn an_attack_order_on_the_current_victim_or_an_unreachable_one_is_not_engaged() {
        /// `ACT_COMMAND` in the high byte, `COMMAND_ATTACK` (2) in the action.
        const ATTACK: u32 = (0x07 << 24) | 2;
        let fight_target = |fixture: &mut TestMap, pet: ObjectGuid| {
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&pet)
                .map(|fight| fight.target)
        };

        // Re-issued on the victim the pet already fights: no second growl.
        let (mut fixture, owner, pet, victim) = imp_and_victim(10.0);
        pet_action(fixture.map(), owner, pet, ATTACK, victim);
        assert_eq!(fight_target(&mut fixture, pet), Some(victim));
        assert!(has_ai_reaction(&fixture.drain_packets(owner)));
        pet_action(fixture.map(), owner, pet, ATTACK, victim);
        assert!(
            !has_ai_reaction(&fixture.drain_packets(owner)),
            "GetVictim() == targetUnit skips the acknowledgement"
        );

        // A victim running home from an evade: acknowledged, then ignored.
        let (mut fixture, owner, pet, victim) = imp_and_victim(10.0);
        fixture.map().sim.motion_state.arrivals.insert(
            victim,
            (
                crate::scripts::HOME_MOTION_TYPE,
                0,
                Instant::now() + std::time::Duration::from_secs(10),
            ),
        );
        pet_action(fixture.map(), owner, pet, ATTACK, victim);
        assert!(
            has_ai_reaction(&fixture.drain_packets(owner)),
            "the growl comes before the evade check"
        );
        assert_eq!(
            fight_target(&mut fixture, pet),
            None,
            "a victim evading home is not engaged"
        );

        // A victim on dry land, for a pet that can only swim: acknowledged, then ignored.
        let (mut fixture, owner, pet, _) = imp_and_victim(10.0);
        let mut types = std::collections::HashMap::new();
        types.insert(pet.entry(), crate::entities::INHABIT_WATER);
        // The harness gives every spawned creature one entry: restamp the victim's so the
        // water-only mask lands on the pet alone.
        let land_victim = fixture.spawn_creature(|creature| {
            creature.entry = pet.entry() + 1;
            creature.guid = ObjectGuid::from_high_entry_counter(
                shared::HighGuid::Unit,
                creature.entry,
                creature.guid.counter(),
            );
            creature.level = 40;
            creature.health = PIPE_VICTIM_HEALTH;
            creature.max_health = PIPE_VICTIM_HEALTH;
            creature.faction = 14;
            creature.position.x = 10.0;
        });
        fixture.map().sim.inhabit_types = std::sync::Arc::new(types);
        pet_action(fixture.map(), owner, pet, ATTACK, land_victim);
        assert!(has_ai_reaction(&fixture.drain_packets(owner)));
        assert_eq!(
            fight_target(&mut fixture, pet),
            None,
            "a target the pet cannot reach is not engaged"
        );
    }

    /// Dismiss on a hunter's beast only plays the dismiss sound — "No action for Hunter pets,
    /// Hunters must use their Dismiss Pet spell" — and the owner's own possessed beast (Eyes of the
    /// Beast) is still a `Pet`, so Dismiss leaves the possess alone too. The port dismissed the
    /// beast outright and broke the possess. A warlock's demon still goes, with its voice line.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction`
    /// `COMMAND_DISMISS` (:259-278) → classic/src/game/Entities/Pet.cpp `Pet::PlayDismissSound`
    /// (:1401-1423)
    #[tokio::test]
    async fn dismiss_leaves_a_hunters_beast_where_it_is() {
        /// `ACT_COMMAND` in the high byte, `COMMAND_DISMISS` (3) in the action.
        const DISMISS: u32 = (0x07 << 24) | 3;
        let dismiss_sounds = |packets: &[crate::world::Outgoing]| -> Vec<u32> {
            packets
                .iter()
                .filter_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == wire::opcodes::SMSG_PET_DISMISS_SOUND =>
                    {
                        Some(u32::from_le_bytes(body.get(..4)?.try_into().ok()?))
                    }
                    _ => None,
                })
                .collect()
        };

        // The imp goes, and says so.
        let (mut fixture, owner, imp, _) = imp_and_victim(10.0);
        pet_action(fixture.map(), owner, imp, DISMISS, ObjectGuid::from_raw(0));
        let sounds = dismiss_sounds(&fixture.drain_packets(owner));
        assert!(
            matches!(sounds.as_slice(), [11 | 371]),
            "the imp's dismiss line, got {sounds:?}"
        );
        assert!(fixture.map().sim.map.get(imp).is_none(), "the imp is gone");

        // The beast stays.
        let beast = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.health = 500;
            creature.max_health = 500;
        });
        let record = pet_record(
            owner,
            pets::Aspect::HunterPet(pets::HunterPet {
                pet_number: 2,
                name: "Wolf".to_owned(),
                level: 40,
                experience: 0,
                loyalty_level: 1,
                loyalty_points: 0,
                xp_for_next_loyalty: 0,
                training_points: 0,
                happiness: 500_000,
                created_by_spell: 1515,
                renamed: false,
                focus: 100,
            }),
        );
        fixture
            .map()
            .sim
            .controlled
            .insert_active_pet(beast, record);
        let _ = fixture.drain_packets(owner);
        pet_action(
            fixture.map(),
            owner,
            beast,
            DISMISS,
            ObjectGuid::from_raw(0),
        );
        assert_eq!(
            dismiss_sounds(&fixture.drain_packets(owner)),
            vec![0],
            "a beast's dismiss sound is silence"
        );
        assert!(fixture.map().sim.map.get(beast).is_some());
        assert_eq!(
            fixture.map().sim.controlled.active_pet_of(owner),
            Some(beast),
            "the hunter keeps the beast"
        );

        // Eyes of the Beast: the possessed beast is still a Pet.
        fixture.map().take_charm_of(owner, beast, true, &[]);
        assert!(fixture.map().sim.controlled.is_possessed_pet(beast));
        pet_action(
            fixture.map(),
            owner,
            beast,
            DISMISS,
            ObjectGuid::from_raw(0),
        );
        assert!(
            fixture.map().sim.controlled.is_possessed_pet(beast),
            "Dismiss does not break the possess"
        );
        assert!(fixture.map().sim.map.get(beast).is_some());
    }

    /// STAY resets the stay point (`CharmInfo::SetCommandState` → `ResetStayPosition`); the pet AI's
    /// next idle beat takes it where the pet then stands (`UpdateStayPosition`). The port recorded
    /// the spot at the moment of the order, so a pet still moving when told to stay walked back to
    /// where the order caught it.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::SetCommandState` (:9736-9740) →
    /// classic/src/game/AI/BaseAI/PetAI.cpp `PetAI::UpdateAI` (:249-256)
    #[tokio::test]
    async fn a_stay_order_takes_its_stay_point_on_the_ais_next_beat() {
        /// `ACT_COMMAND` in the high byte, `COMMAND_STAY` (0) in the action.
        const STAY: u32 = 0x07 << 24;
        let (mut fixture, owner, pet, _) = imp_and_victim(300.0);
        let stay_pos = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .controlled
                .get(pet)
                .and_then(|state| state.stay_pos)
        };
        pet_action(fixture.map(), owner, pet, STAY, ObjectGuid::from_raw(0));
        assert_eq!(stay_pos(&mut fixture), None, "the order resets the point");

        let mut at = fixture
            .map()
            .sim
            .map
            .get(pet)
            .map(crate::entities::Entity::position)
            .expect("the imp is on the map");
        at.x = 6.0;
        at.y = -3.0;
        fixture.map().sim.map.update_position(pet, at);
        fixture.map().tick_pets(Instant::now());
        assert_eq!(
            stay_pos(&mut fixture),
            Some((6.0, -3.0, at.z, at.orientation)),
            "the AI's beat takes the spot the pet stands on"
        );
    }

    /// A pet that cannot react or has lost control does no non-combat movement: `PetAI::UpdateAI`
    /// runs its assist/heel/stay block only `!hasUnitState(UNIT_STAT_CAN_NOT_REACT_OR_LOST_CONTROL)`
    /// — not while stunned, confused, fleeing or possessed — and `MoveStay` itself returns at once
    /// for a unit that has lost control. The port heeled and stayed it regardless; a possessed own
    /// pet (Eyes of the Beast) was walked back to its owner every beat.
    ///
    /// upstream: classic/src/game/AI/BaseAI/PetAI.cpp `PetAI::UpdateAI` (:236-262),
    /// classic/src/game/MotionGenerators/MotionMaster.cpp `MotionMaster::MoveStay` (:389-391)
    #[tokio::test]
    async fn a_pet_that_cannot_react_neither_heels_nor_stays() {
        use crate::motion::motion_master::GeneratorKind;
        /// `ACT_COMMAND` in the high byte, `COMMAND_STAY` (0) in the action.
        const STAY: u32 = 0x07 << 24;
        /// `SPELL_EFFECT_APPLY_AURA`.
        const APPLY_AURA: i32 = 6;
        let aura = |id: u32, kind: u32| {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [APPLY_AURA, 0, 0];
            spell.apply_aura = [kind, 0, 0];
            spell
        };
        let motion = |fixture: &mut TestMap, pet: ObjectGuid| {
            fixture.map().sim.motion_state.masters.get(&pet).map(|mm| {
                (
                    mm.holds(GeneratorKind::Follow),
                    mm.holds(GeneratorKind::Stay),
                )
            })
        };
        let afflict = |fixture: &mut TestMap, pet: ObjectGuid, spell: &spells::SpellTemplate| {
            fixture.map().sim.aura.book.apply_passive(
                pet,
                spell,
                [(0, 0); 3],
                Instant::now().into_std(),
                None,
                None,
            );
        };

        // A stunned pet on FOLLOW far from its owner does not heel.
        let (mut fixture, _, pet, _) = imp_and_victim(300.0);
        afflict(
            &mut fixture,
            pet,
            &aura(90_001, crate::auras::AURA_MOD_STUN),
        );
        fixture.map().tick_pets(Instant::now());
        assert!(
            !motion(&mut fixture, pet).is_some_and(|(follow, _)| follow),
            "a stunned pet does not heel"
        );

        // A feared pet told to stay takes no stay generator.
        let (mut fixture, owner, pet, _) = imp_and_victim(300.0);
        pet_action(fixture.map(), owner, pet, STAY, ObjectGuid::from_raw(0));
        afflict(
            &mut fixture,
            pet,
            &aura(90_002, crate::auras::AURA_MOD_FEAR),
        );
        fixture.map().tick_pets(Instant::now());
        assert!(
            !motion(&mut fixture, pet).is_some_and(|(_, stay)| stay),
            "a fleeing pet does not stay"
        );

        // The owner's own pet, possessed, is not walked back to the owner.
        let (mut fixture, owner, pet, _) = imp_and_victim(300.0);
        let mut at = fixture
            .map()
            .sim
            .map
            .get(pet)
            .map(crate::entities::Entity::position)
            .expect("the imp is on the map");
        at.x = 40.0;
        fixture.map().sim.map.update_position(pet, at);
        fixture.map().take_charm_of(owner, pet, true, &[]);
        assert!(fixture.map().sim.controlled.is_possessed_pet(pet));
        fixture.map().tick_pets(Instant::now());
        assert!(
            !motion(&mut fixture, pet).is_some_and(|(follow, _)| follow),
            "a possessed pet does not heel"
        );
    }

    /// A pet that cannot move freely is not handed a heel or a stay: rooted by an aura, or held in
    /// place by its AI (`SetAIImmobilizedState`), it keeps whatever it has until it can move again.
    /// The port gated the movement on the can-not-react states and the chase only, so a rooted pet
    /// got `MoveFollow` / `MoveStay` every beat.
    ///
    /// upstream: classic/src/game/AI/BaseAI/PetAI.cpp `PetAI::UpdateAI` (:248 — `if (!m_inCombat
    /// && !m_unit->hasUnitState(UNIT_STAT_NO_FREE_MOVE | UNIT_STAT_CHASE))`) over
    /// classic/src/game/Entities/Unit.h `UNIT_STAT_NO_FREE_MOVE` (:380-382)
    #[tokio::test]
    async fn a_rooted_pet_neither_heels_nor_stays() {
        use crate::motion::motion_master::GeneratorKind;
        /// `ACT_COMMAND` in the high byte, `COMMAND_STAY` (0) in the action.
        const STAY: u32 = 0x07 << 24;
        let mut root = spells::SpellTemplate::test_zeroed();
        root.id = 90_011;
        root.effect = [6, 0, 0];
        root.apply_aura = [crate::auras::AURA_MOD_ROOT, 0, 0];
        let moves = |fixture: &mut TestMap, pet: ObjectGuid, kind: GeneratorKind| {
            fixture
                .map()
                .sim
                .motion_state
                .masters
                .get(&pet)
                .is_some_and(|mm| mm.holds(kind))
        };

        // Rooted on FOLLOW, far from its owner: no heel.
        let (mut fixture, _, pet, _) = imp_and_victim(300.0);
        fixture.map().sim.aura.book.apply_passive(
            pet,
            &root,
            [(0, 0); 3],
            Instant::now().into_std(),
            None,
            None,
        );
        fixture.map().tick_pets(Instant::now());
        assert!(
            !moves(&mut fixture, pet, GeneratorKind::Follow),
            "a rooted pet does not heel"
        );

        // Held by its AI and told to stay: no stay generator.
        let (mut fixture, owner, pet, _) = imp_and_victim(300.0);
        pet_action(fixture.map(), owner, pet, STAY, ObjectGuid::from_raw(0));
        fixture.map().sim.ai_rooted.insert(pet);
        fixture.map().tick_pets(Instant::now());
        assert!(
            !moves(&mut fixture, pet, GeneratorKind::Stay),
            "an AI-rooted pet does not stay"
        );

        // Free again, it heels.
        let (mut fixture, _, pet, _) = imp_and_victim(300.0);
        fixture.map().tick_pets(Instant::now());
        assert!(
            moves(&mut fixture, pet, GeneratorKind::Follow),
            "arrange: a free pet on FOLLOW heels"
        );
    }

    /// An aggressive pet that has lost control of itself — confused or fleeing — does not charge
    /// what it sees: the grid visit that feeds `MoveInLineOfSight` skips a unit in
    /// `UNIT_STAT_LOST_CONTROL`. Free again, it charges.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiersImpl.h `CreatureVisitCreatureWorker` (:90-101
    /// — `if (!c1->hasUnitState(UNIT_STAT_LOST_CONTROL)) { ... c1->AI()->MoveInLineOfSight(c2);
    /// }`) → classic/src/game/AI/BaseAI/PetAI.cpp `PetAI::MoveInLineOfSight` (:68-100)
    #[tokio::test]
    async fn a_confused_aggressive_pet_does_not_charge_on_sight() {
        const PET_TEMPLATE: u32 = 900;
        const FOE_TEMPLATE: u32 = 901;
        let mut confuse = spells::SpellTemplate::test_zeroed();
        confuse.id = 90_012;
        confuse.effect = [6, 0, 0];
        confuse.apply_aura = [crate::auras::AURA_MOD_CONFUSE, 0, 0];
        let mut fixture = TestMap::new()
            .with_spells([confuse.clone()])
            .with_dbc(|dbc| {
                dbc.push_faction_template(PET_TEMPLATE, 10, 0b01, 0b01, 0b10);
                dbc.push_faction_template(FOE_TEMPLATE, 20, 0b10, 0b10, 0b01);
            });
        let owner = fixture.spawn_player(|player| player.level = 40);
        let pet = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.faction = PET_TEMPLATE;
        });
        let foe = fixture.spawn_creature(|creature| {
            creature.level = 40;
            creature.faction = FOE_TEMPLATE;
            creature.position.x = 5.0;
        });
        let record = pet_record(
            owner,
            pets::Aspect::SummonPet(pets::SummonPet {
                pet_number: 1,
                name: "Imp".to_owned(),
                level: 40,
                created_by_spell: 688,
            }),
        );
        fixture.map().sim.controlled.insert_active_pet(pet, record);
        fixture.map().sim.aura.book.apply_passive(
            pet,
            &confuse,
            [(0, 0); 3],
            Instant::now().into_std(),
            None,
            None,
        );

        fixture.map().tick_pets(Instant::now());
        assert!(
            !fixture.map().sim.melee.state.contains_key(&pet),
            "a confused pet does not charge on sight"
        );

        super::aura_state::remove_all_auras_of_spell(fixture.map(), pet, confuse.id);
        fixture.map().tick_pets(Instant::now());
        assert_eq!(
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&pet)
                .map(|fight| fight.target),
            Some(foe),
            "free again, it charges"
        );
    }

    /// A staying pet holds a `StayGenerator` (`UNIT_STAT_STAY`): `MoveStay` replaces the heel it
    /// was on, the generator stays under the chase of every fight, and when the fight ends and the
    /// chase pops it runs the pet back to its stay point — without the AI re-taking the point. The
    /// port kept no stay mode at all: each beat it threw the pet's whole motion master away (the
    /// chase of a fight included, and a heel leg the client went on walking), then walked it back
    /// with a plain point move once it had drifted more than two yards.
    ///
    /// upstream: classic/src/game/AI/BaseAI/PetAI.cpp `PetAI::UpdateAI` (:249-258) →
    /// classic/src/game/MotionGenerators/MotionMaster.cpp `MotionMaster::MoveStay` (:389-402) and
    /// classic/src/game/MotionGenerators/PointMovementGenerator.cpp `StayMovementGenerator`
    /// (:188-215)
    #[tokio::test]
    async fn a_staying_pet_holds_a_stay_generator_through_a_fight() {
        use crate::motion::motion_master::GeneratorKind;
        /// `ACT_COMMAND` in the high byte, `COMMAND_STAY` (0) in the action.
        const STAY: u32 = 0x07 << 24;
        let (mut fixture, owner, pet, victim) = imp_and_victim(300.0);
        let motion = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .motion_state
                .masters
                .get(&pet)
                .map(|mm| (mm.top_kind(), mm.holds(GeneratorKind::Stay)))
        };
        let place = |fixture: &mut TestMap, x: f32, y: f32| {
            let mut at = fixture
                .map()
                .sim
                .map
                .get(pet)
                .map(crate::entities::Entity::position)
                .expect("the imp is on the map");
            at.x = x;
            at.y = y;
            fixture.map().sim.map.update_position(pet, at);
        };
        fixture.map().tick_pets(Instant::now());
        assert_eq!(motion(&mut fixture), Some((GeneratorKind::Follow, false)));

        pet_action(fixture.map(), owner, pet, STAY, ObjectGuid::from_raw(0));
        place(&mut fixture, 6.0, -3.0);
        fixture.map().tick_pets(Instant::now());
        assert_eq!(
            motion(&mut fixture),
            Some((GeneratorKind::Stay, true)),
            "MoveStay replaces the heel"
        );

        // A fight pushes its chase over the stay, and the stay is still there underneath.
        fixture.map().begin_attack(pet, victim, Instant::now());
        fixture.map().tick_pets(Instant::now());
        assert_eq!(motion(&mut fixture), Some((GeneratorKind::Chase, true)));

        // The fight ends forty yards on: the chase pops, the stay resumes and runs the pet back.
        place(&mut fixture, 40.0, 0.0);
        fixture.map().end_attack(pet);
        fixture.map().tick_pets(Instant::now());
        assert_eq!(motion(&mut fixture), Some((GeneratorKind::Stay, true)));
        // Both movement passes: the one for movers a player can see, and the one for the rest.
        let now = Instant::now();
        super::super::motion_state::update_motion(fixture.map(), now, true);
        super::super::motion_state::update_motion(fixture.map(), now, false);
        let heading = fixture
            .map()
            .sim
            .motion_state
            .masters
            .get(&pet)
            .and_then(crate::motion::motion_master::MotionMaster::spline_final);
        assert!(
            heading.is_some_and(|end| (end.x - 6.0).abs() < 0.5 && (end.y + 3.0).abs() < 0.5),
            "the stay leg runs back to the stay point, got {heading:?}"
        );
    }
}
