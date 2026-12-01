//! A gameobject as a spell's caster: `GameObject::CastSpell` and the `Spell::SpellStart` →
//! `Spell::Prepare` → `Spell::cast` pipeline it opens with the object as the TRUE caster and no
//! unit caster at all (`m_caster == nullptr`).
//!
//! An object casts either way upstream:
//!
//! * `TRIGGERED_OLD_TRIGGERED` — every scripted object cast (`m_go->CastSpell(…,
//!   TRIGGERED_OLD_TRIGGERED)`: the Dire Maul ritual objects, the Blackwing Lair Suppression
//!   Devices, the fissures and distillers). It lands at once, unannounced and hidden from the combat
//!   log: [`MapState::gameobject_cast_triggered`].
//! * `TRIGGERED_NONE` — a full untriggered cast, which `CheckCast` vets with the object as the
//!   caster, `SMSG_SPELL_START` announces, and the cast time delays: [`MapState::begin_gameobject_cast`].
//!   `GameObject::Use`'s flag-stand / flag-drop pickups are the cast that reaches it upstream (the
//!   object casts its `pickupSpell` at the user with `triggeredFlags = 0`).
//!
//! What sets an object's cast apart from a unit's: no current-spell slot and no global cooldown
//! (`Prepare` skips both `if (m_trueCaster->IsGameObject())`), no power, items or caster auras
//! (`CheckPower` answers OK for `!m_caster`, `CheckItems` and `CheckCasterAuras` for a non-player /
//! non-unit caster), no level (the cast time reads rank 0), and an EMPTY caster guid in its
//! `SMSG_SPELL_START` / `SMSG_SPELL_GO` (`update::spell_start` / `update::spell_go_multi`).
//!
//! upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CastSpell` (:2623-2668),
//! classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:2997), `Spell::Prepare` (:3023),
//! `Spell::CheckCast` (:4676)

use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use super::cast_state::{self, PendingCast};
use super::spell_math::aura_immune_to_spell;
use super::{Entity, MapState, select_attacking};
use crate::auras;
use crate::spells::{self, CastFailure as Reason, SpellTemplate};
use crate::update;

/// `SPELL_ATTR_ALLOW_WHILE_MOUNTED`. upstream: classic/src/game/Spells/SpellDefines.h (:54)
const SPELL_ATTR_ALLOW_WHILE_MOUNTED: u32 = 0x0100_0000;
/// `SPELL_ATTR_EX_TRACK_TARGET_IN_CHANNEL`. upstream: classic/src/game/Spells/SpellDefines.h (:80)
const SPELL_ATTR_EX_TRACK_TARGET_IN_CHANNEL: u32 = 0x0000_4000;
/// `SPELL_ATTR_EX3_ONLY_ON_PLAYER`. upstream: classic/src/game/Spells/SpellDefines.h (:146)
const SPELL_ATTR_EX3_ONLY_ON_PLAYER: u32 = 0x0000_0100;
/// `SPELL_ATTR_EX3_ONLY_ON_GHOSTS`. upstream: classic/src/game/Spells/SpellDefines.h (:150)
const SPELL_ATTR_EX3_ONLY_ON_GHOSTS: u32 = 0x0000_1000;
/// `SPELL_ATTR_EX3_ALLOW_AURA_WHILE_DEAD`. upstream: classic/src/game/Spells/SpellDefines.h (:158)
const SPELL_ATTR_EX3_ALLOW_AURA_WHILE_DEAD: u32 = 0x0010_0000;
/// `SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS`.
/// upstream: classic/src/game/Spells/SpellDefines.h (:166)
const SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS: u32 = 0x1000_0000;
/// `UNIT_FLAG_UNTARGETABLE`. upstream: classic/src/game/Entities/Unit.h (:482)
const UNIT_FLAG_UNTARGETABLE: u32 = 0x0001_0000;
/// `TARGET_UNIT_SCRIPT_NEAR_CASTER`: a unit target filled for the client and never checked.
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellWithScriptUnitTarget`
const TARGET_UNIT_SCRIPT_NEAR_CASTER: u32 = 38;
/// `TARGET_UNIT_CASTER_PET`. upstream: classic/src/game/Spells/SpellTargetDefines.h
const TARGET_UNIT_CASTER_PET: u32 = 5;
/// The `TARGET_PARTY` / `TARGET_GROUP` single and chain unit modes `CheckCast` holds to the
/// caster's group: `TARGET_UNIT_PARTY` (35), `TARGET_UNIT_FRIEND_AND_PARTY` (37),
/// `TARGET_UNIT_RAID` (57), `TARGET_UNIT_RAID_NEAR_CASTER` (58), `TARGET_UNIT_RAID_AND_CLASS` (61).
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable`
const GROUP_CHECK_TARGETS: [u32; 5] = [35, 37, 57, 58, 61];
/// Ritual of Summoning Effect, the one spell that still reaches a taxi rider.
const RITUAL_OF_SUMMONING_EFFECT: u32 = 7720;
/// The one death-only spell `IsDeathOnlySpell` names by id.
const DEATH_ONLY_SPELL: u32 = 2584;
/// `MAX_SPELL_RANGE_TOLERANCE`: "10% but no more than" this many yards.
const MAX_SPELL_RANGE_TOLERANCE: f32 = 3.0;

impl MapState {
    /// `GameObject::CastSpell(nullptr, target, spell, TRIGGERED_OLD_TRIGGERED)`: the object's
    /// triggered cast lands at once — no `SMSG_SPELL_START`, no cast time, its `SMSG_SPELL_GO` hidden
    /// from the combat log. Refused only for a spell that does not exist or that channels ("GOs
    /// cannot cast channeled spells"). Answers whether the cast went off.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CastSpell` (:2628-2668)
    pub(crate) fn gameobject_cast_triggered(
        &mut self,
        object: ObjectGuid,
        spell_id: u32,
        target: ObjectGuid,
    ) -> bool {
        if !self.gameobject_may_cast(object, spell_id) {
            return false;
        }
        // `Victim` is a `Unit*`: a cast "at" the object itself is its `CastSpell(nullptr, nullptr, …)`.
        if target == object {
            cast_state::mark_next_cast_untargeted(self);
        } else if target.is_unit() {
            cast_state::mark_next_cast_at_unit(self);
        }
        cast_state::execute_cast_reporting(self, object, spell_id, target, 0, None, None, true)
    }

    /// `GameObject::CastSpell(temporaryCaster, nullptr, spell, TRIGGERED_OLD_TRIGGERED)`: the
    /// object's triggered cast with `temporary_caster` set as its fake unit caster and no explicit
    /// victim. The unit's level, bonuses, friend-or-foe judgement, threat and combat ride the cast
    /// (`Spell::m_caster`), while the object stays its true caster (`m_trueCaster`): its
    /// `SMSG_SPELL_GO` still leads with the object, and a source-location sweep is centred on the
    /// object (`targets.setSource(GetCastingObject())`). Like every object cast it lands at once,
    /// hidden from the combat log, and is refused for a spell that does not exist or channels.
    /// The auras it applies are held as the stand-in unit's, as a trap spell's are — see
    /// `UPSTREAM_BUGS.md` (A trap spell's auras have no caster). Answers whether the cast went off.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CastSpell` (:2628-2668 —
    /// `new Spell(this, …)`, `spell->SetFakeCaster(temporaryCaster)`, `setUnitTarget(Victim)` with a
    /// null victim, `setSource(GetCastingObject())` for `TARGET_FLAG_SOURCE_LOCATION`)
    pub(crate) fn gameobject_cast_triggered_as(
        &mut self,
        object: ObjectGuid,
        spell_id: u32,
        temporary_caster: ObjectGuid,
    ) -> bool {
        if !self.gameobject_may_cast(object, spell_id) {
            return false;
        }
        if !matches!(
            self.sim.map.get(temporary_caster),
            Some(Entity::Player(_) | Entity::Creature(_))
        ) {
            return false;
        }
        // No victim, so no destination is set: the stand-in's own pending destination must not
        // leak into this cast. Scoped to it and restored after, like every nested cast's.
        let restore_dest = self.sim.cast.dests.remove(&temporary_caster);
        let scope = Some(cast_state::CastingObject {
            caster: temporary_caster,
            spell: spell_id,
            object,
            true_caster: true,
        });
        let outer = std::mem::replace(&mut self.sim.cast.casting_object, scope);
        // A null `Victim`: a unit-target slot of the spell resolves on the (fake) caster.
        // `Victim` is `nullptr`: the cast names no unit.
        cast_state::mark_next_cast_untargeted(self);
        let cast = cast_state::execute_cast_reporting(
            self,
            temporary_caster,
            spell_id,
            temporary_caster,
            0,
            None,
            None,
            true,
        );
        self.sim.cast.casting_object = outer;
        if let Some(point) = restore_dest {
            self.sim.cast.dests.insert(temporary_caster, point);
        }
        cast
    }

    /// `GameObject::CastSpell(nullptr, target, spell, TRIGGERED_NONE)`: the object's untriggered
    /// cast. `Spell::CheckCast(true)` vets it with the object as the true caster
    /// ([`Self::gameobject_cast_refusal`]) — a refusal reports nothing, since `SendCastResult`
    /// answers only a player or a pet's master. `Spell::Prepare` then announces it to everyone near
    /// the object with `SMSG_SPELL_START` (its zero timer included), takes no cast slot and no
    /// global cooldown, and casts an instant at once; a timed cast waits out its bar
    /// (rank 0: a gameobject has no level) and is checked again when it completes.
    ///
    /// Answers whether the cast started (an instant one has landed by then).
    ///
    /// An object has no current-spell slot, so a timed cast joins whatever bars it already runs
    /// ([`super::cast_state::CastState::object_pending`]) rather than waiting for or replacing
    /// them.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CastSpell` (:2628-2668) →
    /// classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:2997-3021), `Spell::Prepare`
    /// (:3023-3092), `Spell::SendSpellStart` (:3902), `Spell::update` (:3550-3570)
    pub(crate) fn begin_gameobject_cast(
        &mut self,
        object: ObjectGuid,
        spell_id: u32,
        target: ObjectGuid,
        now: Instant,
    ) -> bool {
        if !self.gameobject_may_cast(object, spell_id) {
            return false;
        }
        let Some(spell) = self.sim.spell_store.get(spell_id).cloned() else {
            return false;
        };
        if self
            .gameobject_cast_refusal(object, &spell, target, true)
            .is_some()
        {
            // `SendCastResult`: "if (!m_trueCaster->IsPlayer())" and no pet cast → no recipient.
            return false;
        }
        // `GetSpellCastTime(m_spellInfo, m_trueCaster, this, true)`: `GetSpellRank` is a unit's —
        // an object reads rank 0 — and neither a spellmod owner nor a unit's cast speed applies.
        // upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:104-172)
        let cast_ms = if spell.id == 19968 {
            // "[workaround] holy light need script effect, but 19968 spell for it have 2.5 cast
            // time sec it should be instant instead".
            0
        } else {
            self.sim.dbc.spell_cast_ms_at(
                spell.casting_time_index,
                spells::cast_time_rank_level(&spell, 0),
                i32::try_from(spell.base_level).unwrap_or(i32::MAX),
            ) + spells::ranged_slot_cast_bonus_ms(&self.sim.dbc, &spell)
        };
        // "will show cast bar": a non-triggered cast is always announced
        // (`IsNeedSendToClient` is true for it), the object's guid leading and the caster slot
        // empty.
        let (opcode, body) = update::spell_start(
            object,
            target,
            spell_id,
            cast_ms,
            None,
            None,
            spells::hides_cast_in_combat_log(&spell, false),
        );
        if let Some(pos) = self.sim.map.get(object).map(Entity::position) {
            for observer in self.players_near_pos(&pos) {
                self.send_raw(observer, opcode, body.clone());
            }
        }
        if cast_ms == 0 {
            // "Execute instant spells immediate": `Spell::cast` re-runs `CheckCast(false)`, which
            // for an instant is the strict pass less its strict-only arms (`CheckRange` skips an
            // instant outright when not strict) — except its last arm, `OnCheckCast(false)`, the
            // pass a script prices or marks the cast in. Its refusal is `Spell::StopCast`.
            // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3197-3206, :6002)
            if let Some(reason) = self.on_check_cast_refusal(object, &spell, target, false) {
                cast_state::stop_cast(
                    self,
                    object,
                    spell_id,
                    cast_state::ItemsRefusal::Reason(reason, 0),
                );
                return true;
            }
            cast_state::execute_cast(self, object, spell_id, target, 0, None, None, false);
            return true;
        }
        self.sim.cast.object_pending.push((
            object,
            PendingCast {
                spell: spell_id,
                target,
                cost: 0,
                complete_at: now + Duration::from_millis(u64::from(cast_ms)),
                item: None,
                item_target: None,
                pushbacks: 0,
                cast_ms,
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
        ));
        true
    }

    /// Runs the gameobjects' timed casts on: a bar whose unit target has died (and may not name a
    /// corpse) or left the map is cancelled — its failure broadcast and any ground object of the
    /// spell removed — and a bar that has run out is checked again (`CheckCast(false)`) and cast. A
    /// bar whose object has left the map went with it.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3550-3570), `Spell::cancel`
    /// (:3100-3157), `Spell::cast` (:3166-3206)
    pub(super) fn finish_gameobject_casts(&mut self, now: Instant) {
        let casts = std::mem::take(&mut self.sim.cast.object_pending);
        for (object, cast) in casts {
            if self.sim.map.get(object).is_none() {
                continue;
            }
            let target_lost = cast.target != object
                && cast.target.is_unit()
                && self
                    .sim
                    .map
                    .get(cast.target)
                    .is_none_or(|unit| unit.health() == 0)
                && !self
                    .sim
                    .spell_store
                    .get(cast.spell)
                    .is_some_and(super::party_area_targets::allows_dead_target);
            if target_lost {
                self.broadcast_spell_failure(object, cast.spell);
                self.remove_dyn_objects(object, cast.spell);
                continue;
            }
            if now < cast.complete_at {
                self.sim.cast.object_pending.push((object, cast));
                continue;
            }
            if let Some(refusal) = cast_state::completion_refusal(self, object, &cast, now) {
                cast_state::stop_cast(self, object, cast.spell, refusal);
                continue;
            }
            cast_state::execute_cast(self, object, cast.spell, cast.target, 0, None, None, false);
        }
    }

    /// `GameObject::CastSpell`'s own gate, before any `Spell` is built: the caster must be an
    /// object on this map, the spell must exist (`SPELL_NOT_FOUND`), and it must not channel ("GOs
    /// cannot cast channeled spells", `SPELL_FAILED_ERROR` with an error logged).
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CastSpell` (:2630-2643)
    fn gameobject_may_cast(&self, object: ObjectGuid, spell_id: u32) -> bool {
        let Some(Entity::GameObject(go)) = self.sim.map.get(object) else {
            return false;
        };
        let Some(spell) = self.sim.spell_store.get(spell_id) else {
            tracing::error!(object = ?object, spell_id, "CastSpell: unknown spell by caster");
            return false;
        };
        if spells::is_channeled(spell) {
            tracing::error!(
                entry = go.entry,
                spell_id,
                "CastSpell: GO entry attempted casting a channeled spell"
            );
            return false;
        }
        true
    }

    /// `Spell::CheckCast(strict)` for an untriggered cast whose true caster is the gameobject
    /// `object` and whose unit caster is absent: the arms that read the true caster or the target,
    /// in the reference's order. `None` lets the cast go on.
    ///
    /// * the spell and category cooldowns the object's own earlier casts started (`NOT_READY`);
    /// * the unit target's block: a death-only spell needs a dead target, a channel that tracks
    ///   its target is refused on a totem, a taxi rider is never a target, the target must be in
    ///   the object's line of sight, an only-on-player spell takes a player (strict), an
    ///   untargetable unit is refused, the spell's creature-type mask must admit it, a positive
    ///   spell must not bounce off an immunity, the facing pair (Shred/Backstab, Gouge) must
    ///   hold, a peaceful-targets spell refuses a unit in combat, Spirit of Redemption refuses
    ///   everything not death-persistent, a higher rank already on the target bounces the cast,
    ///   a lone dispel needs something of its type to dispel, and `MaxTargetLevel` caps it;
    /// * each `IsCheckCastTarget` effect mode: a harmful mode needs a unit the object may attack,
    ///   a helpful one a unit it may assist, a party or raid mode a unit in the caster's group;
    /// * the location rows (`spell_area` and the battleground-only spells), measured where the
    ///   object stands;
    /// * the spell focus near the object;
    /// * `CheckRange(strict)` against the target;
    /// * the spell's own script.
    ///
    /// Not here, because they are not the object's: the unit caster's block (dead, standing,
    /// shapeshift, stealth, indoors), the player-only arms (moving, low-level rank, tapped,
    /// mounted), the global cooldown (an object never has one), `CheckItems`, `CheckPower` and
    /// `CheckCasterAuras`. The effect switch's arms are written for a unit caster and read
    /// `m_caster` unguarded; no object casts a spell that reaches them.
    ///
    /// Two arms upstream dereference the absent unit caster and crash: `TARGET_UNIT_CASTER_PET`
    /// (`m_caster->GetPet()`) and the party/raid modes (`m_caster->IsInGroup`). An object has no
    /// pet and belongs to no group, so here they refuse — `UPSTREAM_BUGS.md` (A gameobject's
    /// untriggered cast checks a pet or group target through its absent unit caster).
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4676-6002),
    /// `Spell::CheckRange` (:6216-6250)
    pub(super) fn gameobject_cast_refusal(
        &mut self,
        object: ObjectGuid,
        spell: &SpellTemplate,
        target: ObjectGuid,
        strict: bool,
    ) -> Option<Reason> {
        // The cooldowns. upstream: `m_trueCaster->IsSpellReady` (:4679-4686)
        if !spells::is_passive(spell) && !self.spell_ready(object, spell, None, Instant::now()) {
            return Some(Reason::NOT_READY);
        }
        // `m_targets.setUnitTarget(Victim)`: the target block runs for a unit on the map only.
        let unit_target = target.is_unit() && self.sim.map.get(target).is_some();
        if unit_target
            && let Some(reason) = self.gameobject_cast_target_refusal(object, spell, target, strict)
        {
            return Some(reason);
        }
        // "check targets" (:5046-5094).
        for (&effect, &mode) in spell.effect.iter().zip(&spell.implicit_target_a) {
            if effect == 0 {
                continue;
            }
            if mode == TARGET_UNIT_CASTER_PET {
                return Some(Reason::NO_PET);
            }
            if !spells::is_check_cast_target(mode) {
                continue;
            }
            if !unit_target {
                return Some(Reason::BAD_TARGETS);
            }
            if GROUP_CHECK_TARGETS.contains(&mode) {
                return Some(Reason::BAD_TARGETS);
            }
            if spells::is_harmful_target(mode) && !self.can_attack_spell(object, target, false) {
                return Some(Reason::BAD_TARGETS);
            }
            if spells::is_helpful_target(mode) && !self.can_assist_spell(object, target) {
                return Some(Reason::BAD_TARGETS);
            }
        }
        // The location gate, where the object stands. upstream: :5096-5107 over
        // `SpellMgr::GetSpellAllowedInLocationError`, with no beneficiary player.
        let at = self.sim.map.get(object).map(Entity::position)?;
        let area = if self.sim.spell_store.spell_areas(spell.id).is_empty() {
            0
        } else {
            super::area_at_parts(
                self.nav.as_mut(),
                &mut self.sim.height,
                &self.sim.dbc,
                self.sim.map_id,
                at.x,
                at.y,
                at.z,
            )
            .unwrap_or(0)
        };
        if let Some(reason) = self.spell_allowed_in_location_error(spell.id, at.zone, area, None) {
            return Some(reason);
        }
        // The spell focus near the object. upstream: :5126-5137
        if spell.requires_spell_focus != 0
            && !self.spell_focus_near(object, spell.requires_spell_focus)
        {
            return Some(Reason::REQUIRES_SPELL_FOCUS);
        }
        // `CheckRange(strict)` — an untriggered cast not triggered by an aura. upstream: :5139-5148
        if unit_target && let Some(to) = self.sim.map.get(target).map(Entity::position) {
            let dist = super::distance_3d(&at, &to);
            let (min_range, mut max_range) = self.spell_min_max_range(object, spell, Some(target));
            if !strict && !self.sim.dbc.spell_range_is_melee(spell.range_index) {
                max_range += MAX_SPELL_RANGE_TOLERANCE.min(max_range * 0.1);
            }
            if dist > max_range {
                return Some(Reason::OUT_OF_RANGE);
            }
            if min_range > 0.0 && dist < min_range {
                return Some(Reason::TOO_CLOSE);
            }
        }
        // The core's per-spell arms and the spell's own script.
        // upstream: `Spell::OnCheckCast` (:6002, :7914-7944)
        self.on_check_cast_refusal(object, spell, target, strict)
    }

    /// The unit-target block of [`Self::gameobject_cast_refusal`].
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4818-5031)
    #[expect(
        clippy::too_many_lines,
        reason = "CheckCast's unit-target block for an object caster, its arms in the reference's order"
    )]
    fn gameobject_cast_target_refusal(
        &mut self,
        object: ObjectGuid,
        spell: &SpellTemplate,
        target: ObjectGuid,
        strict: bool,
    ) -> Option<Reason> {
        let unit = self.sim.map.get(target)?;
        // `IsSpellWithScriptUnitTarget`: the slot is filled for the client and not checked.
        if spell
            .effect
            .iter()
            .zip(&spell.implicit_target_a)
            .any(|(&effect, &mode)| effect != 0 && mode == TARGET_UNIT_SCRIPT_NEAR_CASTER)
        {
            return None;
        }
        let ignore_restrictions =
            spell.attributes_ex3 & SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS != 0;
        let death_only = spell.attributes_ex3 & SPELL_ATTR_EX3_ONLY_ON_GHOSTS != 0
            || spell.id == DEATH_ONLY_SPELL;
        if death_only && unit.health() > 0 {
            return Some(Reason::TARGET_NOT_DEAD);
        }
        if spell.attributes_ex & SPELL_ATTR_EX_TRACK_TARGET_IN_CHANNEL != 0 && self.is_totem(target)
        {
            return Some(Reason::IMMUNE);
        }
        // The target is never the object itself, so it is a non-caster target unless the spell
        // only ever targets from the caster's own position.
        if !spells::is_spell_with_caster_source_targets_only(spell) {
            if !ignore_restrictions
                && spell.attributes & SPELL_ATTR_ALLOW_WHILE_MOUNTED == 0
                && spell.id != RITUAL_OF_SUMMONING_EFFECT
                && self.on_taxi_flight(target)
            {
                return Some(Reason::BAD_TARGETS);
            }
            if !select_attacking::is_ignore_los_spell(spell)
                && !self.within_los_loaded(object, target, true)
            {
                return Some(Reason::LINE_OF_SIGHT);
            }
            if strict
                && spell.attributes_ex3 & SPELL_ATTR_EX3_ONLY_ON_PLAYER != 0
                && !target.is_player()
                && !spells::is_area_of_effect_spell(spell)
            {
                return Some(Reason::BAD_TARGETS);
            }
        }
        if !ignore_restrictions && unit.unit_flags() & UNIT_FLAG_UNTARGETABLE != 0 {
            return Some(Reason::BAD_TARGETS);
        }
        if !spells::is_spell_with_caster_source_targets_only(spell)
            && !self.check_target_creature_type(target, spell)
        {
            return Some(if target.is_player() {
                Reason::TARGET_IS_PLAYER
            } else {
                Reason::BAD_TARGETS
            });
        }
        if !ignore_restrictions
            && spells::is_positive_spell(spell)
            && aura_immune_to_spell(spell, self.sim.aura.book.of(target), true, &|id| {
                self.sim.spell_store.get(id)
            })
        {
            return Some(Reason::TARGET_AURASTATE);
        }
        if spells::requires_facing_targets_back(spell)
            && !self.is_facing_targets_back(object, target)
        {
            return Some(Reason::NOT_BEHIND);
        }
        if spell.attributes == cast_state::FACING_FRONT_ATTRIBUTES
            && !self.is_facing_targets_front(object, target)
        {
            return Some(Reason::NOT_INFRONT);
        }
        if !spells::is_spell_with_caster_source_targets_only(spell)
            && spell.attributes_ex & spells::SPELL_ATTR_EX_ONLY_PEACEFUL_TARGETS != 0
            && self.sim.unit_in_combat(target.raw())
        {
            return Some(Reason::TARGET_AFFECTING_COMBAT);
        }
        if self
            .sim
            .aura
            .book
            .has_kind(target, auras::AURA_SPIRIT_OF_REDEMPTION)
            && spell.attributes_ex3 & SPELL_ATTR_EX3_ALLOW_AURA_WHILE_DEAD == 0
        {
            return Some(Reason::BAD_TARGETS);
        }
        // "Check if more powerful spell applied on target": with no unit caster only a higher rank
        // already on the target bounces the cast.
        if self.aura_bounced(
            object,
            None,
            spell,
            target,
            super::check_cast_target::check_cast_effect_mask(spell),
            None,
        ) {
            return Some(Reason::AURA_BOUNCED);
        }
        // "Classic only … Only check effect 0": a lone dispel needs an aura of its dispel type.
        if self.nothing_to_dispel(spell, target) {
            return Some(Reason::NOTHING_TO_DISPEL);
        }
        if spell.max_target_level != 0
            && u32::from(self.sim.unit_level(target)) > spell.max_target_level
        {
            return Some(Reason::HIGHLEVEL);
        }
        None
    }
}
