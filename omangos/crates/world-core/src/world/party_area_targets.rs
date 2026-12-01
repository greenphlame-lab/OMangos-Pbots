//! The party spell-target modes: "gather my own party, wherever they happen to be standing".
//!
//! Three implicit-target values in `Spell.dbc` name a *roster* rather than an area —
//! `TARGET_ENUM_UNITS_PARTY_WITHIN_CASTER_RANGE` (20),
//! `TARGET_ENUM_UNITS_PARTY_AOE_AT_SRC_LOC` (33) and `TARGET_ENUM_UNITS_PARTY_AOE_AT_DEST_LOC`
//! (34). All three share ONE `case` label in the reference's `Spell::SetTargetMap`, and it does not
//! call `FillAreaTargets` at all: it calls [`Spell::FillRaidOrPartyTargets`], which walks the
//! caster's group and range-checks each member instead of sweeping the grid and faction-checking
//! what it finds.
//!
//! **That difference is the whole module.** A grid sweep gathers every assistable unit in the
//! radius; this gathers only groupmates — Prayer of Healing heals the party and not the friendly
//! stranger standing next to it, Battle Shout buffs the party and not the guard it was cast beside.
//! Reusing [`MapState::spell_area_targets`](super::MapState)'s sweep for these modes would be
//! wrong in exactly that direction: too many targets, never too few.
//!
//! **Whose party.** The roster is the *beneficiary's* — `GetBeneficiaryPlayer()`, the master a
//! pet/guardian/totem answers to. This is what makes a Windfury Totem buff its shaman's party
//! rather than nothing at all: the totem casts, the shaman owns the group. The **distance**, by
//! contrast, is measured from the caster — the totem — so walking away from your own totem walks
//! out of its aura.
//!
//! **The caster is always in.** `withcaster` is `true` at the party call site, and it is not a
//! range check: the caster joins the set unconditionally, so a Prayer of Healing cast while
//! standing apart from the party still heals the priest.
//!
//! **Ungrouped is not empty.** With no group the reference falls back to `ownerOrSelf` (+ its pet),
//! so a solo priest's Prayer of Healing heals exactly himself and a solo warrior's Battle Shout
//! buffs exactly himself. That is the same set the port produced before this module existed, by
//! accident (no area arm matched, so the cast landed on its single resolved target) — but only for
//! a *self-cast*. A creature casting Battle Shout at a victim used to buff the VICTIM.
//!
//! **The raid mode.** `TARGET_ENUM_UNITS_RAID_WITHIN_CASTER_RANGE` (56) has a `case` label of its
//! own but calls the same walker with two arguments flipped: `raid = true`, so every subgroup of
//! the roster is in, and `withcaster = IsPositiveSpell(id)`, so only a positive spell includes its
//! caster. Its two 1.12 users, the Plague Effects (19594 / 26557), read positive through
//! `IsPositiveEffectTargetMode`'s unhandled-target fallthrough, so a plague carrier takes his own
//! pulse too.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2385-2396) over
//! `Spell::FillRaidOrPartyTargets` (:7326-7368)

use shared::ObjectGuid;

use super::geometry::distance_3d_sq;
use super::{Entity, MapState, area_gather_ignores_los};
use crate::entities::Position;
use crate::spells::{self, SpellTemplate};

/// `TARGET_ENUM_UNITS_PARTY_WITHIN_CASTER_RANGE` — the mode Prayer of Healing, Battle Shout, the
/// Windfury/Flametongue totem auras, Furious Howl and Holy Nova's heal half all carry. 79 slots in
/// the 1.12 data, and by far the most consequential of the three.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget` (:44)
const TARGET_ENUM_UNITS_PARTY_WITHIN_CASTER_RANGE: u32 = 20;
/// `TARGET_ENUM_UNITS_PARTY_AOE_AT_SRC_LOC` — Tremor Totem, the two Cleansing Totems, Volatile
/// Infection. 14 slots.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget` (:57)
const TARGET_ENUM_UNITS_PARTY_AOE_AT_SRC_LOC: u32 = 33;
/// `TARGET_ENUM_UNITS_PARTY_AOE_AT_DEST_LOC`. **Dead in 1.12 data**: the single slot naming it
/// belongs to 966 `zzOLDGroup Astral Recall`, a disabled spell. Ported because it shares its `case`
/// label with the other two — leaving it out would mean transcribing two thirds of one `case`.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget` (:58)
const TARGET_ENUM_UNITS_PARTY_AOE_AT_DEST_LOC: u32 = 34;
/// `TARGET_ENUM_UNITS_RAID_WITHIN_CASTER_RANGE` — the raid-wide sibling: its own `case` label,
/// but the same `FillRaidOrPartyTargets` call with `raid = true` (every subgroup) and
/// `withcaster = IsPositiveSpell`. Two 1.12 slots, both a Plague Effect (19594 / 26557) that a
/// plagued raider pulses onto the raidmates standing next to him.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget` (:80)
const TARGET_ENUM_UNITS_RAID_WITHIN_CASTER_RANGE: u32 = 56;

/// `SPELL_ATTR_PASSIVE` — bit 6.
/// upstream: classic/src/game/Server/SharedDefines.h `SpellAttributes` (:36)
const SPELL_ATTR_PASSIVE: u32 = 0x0000_0040;
/// `SPELL_ATTR_ALLOW_CAST_WHILE_DEAD` — bit 23.
/// upstream: classic/src/game/Server/SharedDefines.h `SpellAttributes`
const SPELL_ATTR_ALLOW_CAST_WHILE_DEAD: u32 = 0x0080_0000;
/// `SPELL_ATTR_EX2_ALLOW_DEAD_TARGET` — bit 0.
/// upstream: classic/src/game/Server/SharedDefines.h `SpellAttributesEx2` (:102)
const SPELL_ATTR_EX2_ALLOW_DEAD_TARGET: u32 = 0x0000_0001;
/// `TARGET_FLAG_CORPSE_ENEMY | TARGET_FLAG_UNIT_DEAD | TARGET_FLAG_CORPSE_ALLY` — the three
/// `Targets` bits that also say "this spell may name something dead".
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellCastTargetFlags` (:104-110)
const TARGET_FLAGS_DEAD: u32 = 0x0000_0200 | 0x0000_0400 | 0x0000_8000;

/// Whether `spell` is allowed to name a dead unit at all.
///
/// The gate every area gather needs and none of them had: without it a cast that exists *because*
/// its targets are dead — Corpse Explosion (17616), the battleground Spirit Heal (22012), Prayer of
/// Elune (25841) — gathers nothing. Nine of the enemy/friend-area spells and one party-area spell
/// in the 1.12 data carry one of these flags.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsAllowingDeadTarget` (:260-263)
pub(crate) fn allows_dead_target(spell: &SpellTemplate) -> bool {
    spell.attributes_ex2 & SPELL_ATTR_EX2_ALLOW_DEAD_TARGET != 0
        || spell.attributes & SPELL_ATTR_PASSIVE != 0
        || spell.targets & TARGET_FLAGS_DEAD != 0
}

/// The first effect slot whose implicit target A or B names one of the three party modes or the raid
/// mode, with the mode it named — or `None` when `spell` names none of them.
///
/// A slot whose effect is `SPELL_EFFECT_NONE` is skipped, matching `Spell::FillTargetMap`'s
/// `if (m_spellInfo->Effect[i] == SPELL_EFFECT_NONE) continue;`: several rows park a leftover
/// target value in an empty slot and it must never reach `SetTargetMap`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:542-591)
#[cfg(test)]
pub(crate) fn party_area_slot(spell: &SpellTemplate) -> Option<(usize, u32)> {
    (0..spells::MAX_EFFECT_INDEX)
        .find_map(|slot| party_area_mode_at(spell, slot).map(|mode| (slot, mode)))
}

/// The party or raid mode effect `slot` of `spell` names in its A or B mode (A first), or `None`
/// when it names neither — or the slot's effect is `SPELL_EFFECT_NONE`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:542-591)
pub(crate) fn party_area_mode_at(spell: &SpellTemplate, slot: usize) -> Option<u32> {
    if spell.effect.get(slot).copied().unwrap_or(0) == 0 {
        return None;
    }
    [
        spell.implicit_target_a.get(slot).copied().unwrap_or(0),
        spell.implicit_target_b.get(slot).copied().unwrap_or(0),
    ]
    .into_iter()
    .find(|mode| {
        matches!(
            *mode,
            TARGET_ENUM_UNITS_PARTY_WITHIN_CASTER_RANGE
                | TARGET_ENUM_UNITS_PARTY_AOE_AT_SRC_LOC
                | TARGET_ENUM_UNITS_PARTY_AOE_AT_DEST_LOC
                | TARGET_ENUM_UNITS_RAID_WITHIN_CASTER_RANGE
        )
    })
}

/// The `FillRaidOrPartyTargets` arguments each roster candidate is measured against.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillRaidOrPartyTargets` (`radius`,
/// `withcaster`, and `m_caster` as the point `IsWithinDistInMap` measures from)
struct RosterReach {
    /// The caster's position — every distance is measured from it.
    from: Position,
    /// The gather radius.
    radius: f32,
    /// `withcaster`: whether the caster joins its own set (no range check applies to it).
    with_caster: bool,
}

impl MapState {
    /// The party target set for a cast that names one of the three party modes (or the raid mode),
    /// or `None` when it names none of them (so the caller falls through to the area/chain/single
    /// arms).
    ///
    /// The two `case` labels differ in two arguments only. The party modes pass `raid = false,
    /// withcaster = true`; the raid mode passes `raid = true` — every subgroup of the roster — and
    /// `withcaster = IsPositiveSpell(m_spellInfo->Id)`, so a harmful raid pulse spares its caster.
    ///
    /// `Some(vec![])` and `None` are different answers and the distinction matters: a party cast
    /// whose every member is out of range legitimately resolves to the empty set, and must not be
    /// silently retried as a single-target cast on whatever the client aimed at.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2385-2396) →
    /// `Spell::FillRaidOrPartyTargets` (:7326-7368), then `Spell::CheckTarget` (:7017-7060) over
    /// the gathered list
    #[cfg(test)]
    pub(crate) fn party_area_targets(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
    ) -> Option<Vec<ObjectGuid>> {
        let (slot, mode) = party_area_slot(spell)?;
        self.party_area_targets_at(caster, spell, slot, mode)
    }

    /// [`Self::party_area_targets`] for effect `slot`, which names the party or raid `mode`: the
    /// list that one effect gathers.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2385-2396), run once per
    /// effect index by `Spell::FillTargetMap`
    pub(crate) fn party_area_targets_at(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        slot: usize,
        mode: u32,
    ) -> Option<Vec<ObjectGuid>> {
        // The raid mode's two arguments; the party modes' are `false` / `true`.
        let raid = mode == TARGET_ENUM_UNITS_RAID_WITHIN_CASTER_RANGE;
        let with_caster = !raid || spells::is_positive_spell(spell);
        let caster_at = self.sim.map.get(caster).map(Entity::position)?;
        let indexed = self
            .sim
            .dbc
            .spell_radius(spell.radius_index.get(slot).copied().unwrap_or(0));
        let radius = self.spell_gather_radius(caster, spell, indexed);
        // `Player* pMember = member->GetBeneficiaryPlayer()` — a totem's shaman, a pet's hunter, or
        // the caster itself when it answers to nobody. `None` when that resolves to a creature: an
        // NPC has no group, so upstream's `pGroup` is null and the fallback arm runs.
        let beneficiary = self.party_beneficiary(caster);
        let reach = RosterReach {
            from: caster_at,
            radius,
            with_caster,
        };
        let mut found = Vec::new();
        let roster = beneficiary
            .is_player()
            .then(|| self.sim.group_rosters.get(&beneficiary))
            .flatten();
        // `if (pGroup)`: walk the roster, keeping this member's own subgroup unless `raid` (a party
        // mode in a raid gathers one subgroup, the raid mode gathers them all).
        if let Some(mates) = roster {
            let subgroup = self.party_subgroup(beneficiary);
            for member in std::iter::once(beneficiary).chain(mates.iter().copied()) {
                if !raid && self.party_subgroup(member) != subgroup {
                    continue;
                }
                // `m_caster->CanAssistSpell(Target, m_spellInfo)` — the duel/charm gate, which is
                // why a duelling groupmate drops out of his own party's raid buff.
                if !self.can_assist_spell(caster, member) {
                    continue;
                }
                self.push_party_target(caster, spell, member, &reach, &mut found);
                // `if (withPets) if (Pet* pet = Target->GetPet())` — each kept member's pet is a
                // separate candidate with its own range check.
                if let Some(pet) = self.sim.controlled.active_pet_of(member) {
                    self.push_party_target(caster, spell, pet, &reach, &mut found);
                }
            }
        } else {
            // The `else` arm: no group at all. Note it runs NO `CanAssistSpell` check — upstream
            // does not gate the ungrouped fallback, and a self-buff must not be able to fail it.
            self.push_party_target(caster, spell, beneficiary, &reach, &mut found);
            if let Some(pet) = self.sim.controlled.active_pet_of(beneficiary) {
                self.push_party_target(caster, spell, pet, &reach, &mut found);
            }
        }
        self.filter_party_line_of_sight(caster, spell, slot, mode, &caster_at, &mut found);
        // `FilterTargetMap`'s `SCHEME_RANDOM`: an over-cap list loses RANDOM members, not the
        // farthest ones. No 1.12 party-mode spell sets `MaxAffectedTargets`, so this never fires on
        // shipped data — it is here because the filter runs on every enumerator's list, not because
        // a consumer exists. upstream: `Spell::FilterTargetMap` (:7614-7627)
        let cap = spell.max_affected_targets as usize;
        if cap > 0 && found.len() > cap {
            use rand::seq::SliceRandom;
            found.shuffle(&mut rand::rng());
            found.truncate(cap);
        }
        Some(found)
    }

    /// One `FillRaidOrPartyTargets` candidate: the caster joins without a range check when
    /// `withcaster` (always for the party modes) and not at all otherwise, while anyone else must
    /// be within `radius` of the CASTER — a 3D reach padded by both units' combat reach, which is
    /// what `IsWithinDistInMap` measures.
    ///
    /// The dead-target gate is `Spell::CheckTarget`'s, hoisted here so a corpse never reaches the
    /// list. Its shape is not the obvious one: a **player** caster drops dead members outright, but
    /// a **creature** caster keeps them, because the second arm only fires for `TARGET_HELPFUL` and
    /// these modes are tabled `TARGET_PARTY` (the raid mode `TARGET_GROUP`). That asymmetry is
    /// transcribed, not cleaned up — the creature arm is how an NPC-owned Tremor Totem still ticks
    /// over a dead party member.
    ///
    /// The `found.contains` guard is not a divergence from the reference's duplicate-tolerant
    /// `UnitList`: upstream dedupes one step later, in `Spell::AddUnitTarget`, which walks
    /// `m_UniqueTargetInfo` for a matching guid before pushing. Doing it here rather than there
    /// keeps `MaxAffectedTargets` counting distinct units, which is what upstream's cap sees.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillRaidOrPartyTargets` (:7337-7350),
    /// `Spell::CheckTarget`'s `IsAllowingDeadTarget` block (:7047-7060), and `Spell::AddUnitTarget`
    fn push_party_target(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        unit: ObjectGuid,
        reach: &RosterReach,
        found: &mut Vec<ObjectGuid>,
    ) {
        let Some(entity) = self.sim.map.get(unit) else {
            return;
        };
        if found.contains(&unit) {
            return;
        }
        // `((Target == m_caster) && withcaster) || ((Target != m_caster) && IsWithinDistInMap)`.
        if unit == caster && !reach.with_caster {
            return;
        }
        if unit != caster {
            let within = reach.radius + self.combined_combat_reach(caster, unit);
            if distance_3d_sq(&reach.from, &entity.position()) >= within * within {
                return;
            }
        }
        if !allows_dead_target(spell) && entity.health() == 0 {
            // `if (m_trueCaster->IsPlayer()) if (target != m_trueCaster || !ALLOW_CAST_WHILE_DEAD)`
            let dead_caster_may_target_itself =
                unit == caster && spell.attributes & SPELL_ATTR_ALLOW_CAST_WHILE_DEAD != 0;
            if caster.is_player() && !dead_caster_may_target_itself {
                return;
            }
            // The `TARGET_HELPFUL` arm below it does NOT fire for `TARGET_PARTY`, so a creature
            // caster keeps the dead member. Deliberate: see the doc comment.
        }
        found.push(unit);
    }

    /// Drops every gathered member the cast cannot see, from the point the mode's `SpellTargetInfo`
    /// row names — the caster for modes 20 and 56 (`TARGET_LOS_CASTER`, the table default), the
    /// cast's source for 33 (`TARGET_LOS_SRC`) and its destination for 34 (`TARGET_LOS_DEST`).
    ///
    /// Source and caster coincide for every shipped consumer: all 14 mode-33 slots pair with
    /// `TARGET_LOCATION_CASTER_SRC` (22) in the other target column, which sets the source to the
    /// casting object's own spot. Only mode 34 can differ, and only via a supplied destination.
    ///
    /// The caster itself is never tested — upstream's `target != m_trueCaster` guard — which is why
    /// `withcaster` cannot be undone by a bad raycast.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget`'s `info.los` switch
    /// (:7017-7042) over classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable`
    /// (:53, 66-67, 89)
    fn filter_party_line_of_sight(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        slot: usize,
        mode: u32,
        caster_at: &Position,
        found: &mut Vec<ObjectGuid>,
    ) {
        if area_gather_ignores_los(spell, slot) {
            return;
        }
        let mut origin = *caster_at;
        if mode == TARGET_ENUM_UNITS_PARTY_AOE_AT_DEST_LOC
            && let Some(&(x, y, z)) = self.sim.cast.dests.get(&caster)
        {
            origin = Position { x, y, z, ..origin };
        }
        // Each end's `GetCollisionHeight()`: from a point (`TARGET_LOS_SRC` / `TARGET_LOS_DEST`)
        // both ends take the member's, from the caster (`IsWithinLOSInMap(caster)`) the caster's
        // end takes the caster's own.
        let caster_lift = matches!(
            mode,
            TARGET_ENUM_UNITS_PARTY_WITHIN_CASTER_RANGE
                | TARGET_ENUM_UNITS_RAID_WITHIN_CASTER_RANGE
        )
        .then(|| self.sim.object_collision_height(caster));
        found.retain(|&unit| {
            unit == caster
                || self.sim.map.get(unit).is_some_and(|entity| {
                    let lift = self.sim.object_collision_height(unit);
                    self.point_within_los(
                        &origin,
                        caster_lift.unwrap_or(lift),
                        &entity.position(),
                        lift,
                    )
                })
        });
    }

    /// `Unit::GetBeneficiary` — the master a cast's roster is looked up under: a charmer or pet
    /// owner, the summoner of a guardian, the shaman a totem was planted by, else the unit itself.
    ///
    /// The `is_player` short-circuit is not an optimisation the reference lacks: a player is
    /// nobody's pet, guardian or totem, so all three tables are guaranteed to miss for one.
    ///
    /// The three arms are the same three [`MapState::controlling_player`] walks, and the totem one
    /// reads the totem-owner table directly rather than scanning the slot table — the slot table
    /// misses a `TOTEM_SLOT_NONE` totem entirely, and Windfury on the party is the case this whole
    /// function exists for.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetBeneficiary` (:6482-6486) over
    /// `Unit::GetMaster` (:6714-6718)
    pub(super) fn party_beneficiary(&self, unit: ObjectGuid) -> ObjectGuid {
        if unit.is_player() {
            return unit;
        }
        self.sim
            .controlled
            .owner_of(unit)
            .or_else(|| self.sim.guardian_owner.get(&unit).copied())
            .or_else(|| self.sim.totem_owner.get(&unit).copied())
            .unwrap_or(unit)
    }

    /// The units a `SPELL_EFFECT_APPLY_AREA_AURA_PARTY` aura cast by `caster` reaches, besides the
    /// caster itself. The roster anchor is the caster's MASTER — the shaman behind a totem, the
    /// warlock behind an imp — else the caster.
    ///
    /// - A grouped player anchor: every live member of the anchor's SUBGROUP the caster may assist
    ///   (`CanAssistSpell`), when in `radius` of the caster, and each such member's live pet in
    ///   range. That is the whole set — upstream `break`s out before the two additions below.
    /// - An ungrouped player anchor: nobody from a roster.
    /// - A creature anchor: NPCs have no groups, so every other live creature within `radius` of
    ///   the anchor that shares its faction counts as its party.
    ///
    /// Then (not for a grouped player) the anchor itself when it is not the caster and is in range
    /// ("add owner"), and the caster's own pet in range ("add caster's pet").
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:419-478, the
    /// `AREA_AURA_PARTY` arm)
    pub(super) fn area_aura_party_targets(
        &self,
        caster: ObjectGuid,
        radius: f32,
    ) -> Vec<ObjectGuid> {
        let Some(caster_at) = self.sim.map.get(caster).map(Entity::position) else {
            return Vec::new();
        };
        let owner = self.party_beneficiary(caster);
        let alive = |unit: ObjectGuid| {
            self.sim
                .map
                .get(unit)
                .is_some_and(|entity| entity.health() > 0)
        };
        let within = |from: &Position, unit: ObjectGuid| {
            self.sim
                .map
                .get(unit)
                .map(Entity::position)
                .is_some_and(|pos| super::horizontal_distance(from, &pos) <= radius)
        };
        let mut targets: Vec<ObjectGuid> = Vec::new();
        if owner.is_player() {
            if let Some(roster) = self.sim.group_rosters.get(&owner) {
                let subgroup = self.party_subgroup(owner);
                // The roster mirror lists the OTHER members; the group walk includes the anchor.
                for member in std::iter::once(owner).chain(roster.iter().copied()) {
                    if !alive(member)
                        || self.party_subgroup(member) != subgroup
                        || !self.can_assist_spell(caster, member)
                    {
                        continue;
                    }
                    if within(&caster_at, member) {
                        targets.push(member);
                    }
                    if let Some(pet) = self.sim.controlled.active_pet_of(member)
                        && alive(pet)
                        && within(&caster_at, pet)
                    {
                        targets.push(pet);
                    }
                }
                return targets;
            }
        } else if let Some(owner_at) = self.sim.map.get(owner).map(Entity::position)
            && let Some(Entity::Creature(owner_creature)) = self.sim.map.get(owner)
        {
            // "Due to the lack of support for NPC groups or formations, are considered of the
            // same party NPCs with same faction than caster".
            let faction = owner_creature.faction;
            for entity in self.sim.map.entities_near(&owner_at) {
                let Entity::Creature(creature) = entity else {
                    continue;
                };
                if creature.guid != owner
                    && creature.health > 0
                    && creature.faction == faction
                    && super::horizontal_distance(&owner_at, &creature.position) <= radius
                {
                    targets.push(creature.guid);
                }
            }
        }
        // "add owner".
        if owner != caster && within(&caster_at, owner) {
            targets.push(owner);
        }
        // "add caster's pet".
        if let Some(pet) = self.sim.controlled.active_pet_of(caster)
            && within(&caster_at, pet)
        {
            targets.push(pet);
        }
        targets
    }

    /// `Player::GetSubGroup` for a grouped member, mirrored onto this map beside the loot rules.
    /// A party member is always subgroup 0; only a raid spreads members over 0..=7, and only there
    /// does the `raid == false` argument of `FillRaidOrPartyTargets` narrow the walk.
    /// upstream: classic/src/game/Groups/Group.h `Group::GetMemberGroup` via `Player::GetSubGroup`
    pub(super) fn party_subgroup(&self, player: ObjectGuid) -> u8 {
        self.sim
            .loot_state
            .group
            .get(&player)
            .map_or(0, |cfg| cfg.subgroup)
    }
}

#[cfg(test)]
mod tests {
    use super::super::harness::TestMap;
    use super::*;

    /// `SPELL_EFFECT_APPLY_AURA`.
    const EFFECT_APPLY_AURA: i32 = 6;
    /// `SPELL_EFFECT_HEAL`.
    const EFFECT_HEAL: i32 = 10;
    /// A `SpellRadius.dbc` row this fixture pushes at 30 yards — Prayer of Healing's index 10.
    const RADIUS_INDEX: u32 = 10;
    /// The radius that index carries.
    const RADIUS: f32 = 30.0;

    /// Prayer of Healing's shape: one heal effect whose `EffectImplicitTargetA` is mode 20.
    fn party_spell(mode: u32, effect: i32) -> spells::SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = 596;
        spell.effect = [effect, 0, 0];
        spell.implicit_target_a = [mode, 0, 0];
        spell.radius_index = [RADIUS_INDEX, 0, 0];
        spell
    }

    /// Puts every named player in one party: each member's roster is everyone else.
    fn group(fixture: &mut TestMap, members: &[ObjectGuid]) {
        for &member in members {
            let others = members.iter().copied().filter(|&m| m != member).collect();
            fixture.map().sim.group_rosters.insert(member, others);
        }
    }

    /// A real pet record owned by `owner` — `Registry::insert` puts an `is_pet()` aspect into
    /// `active_pet`, which is the `GetPet()` this gather reads.
    fn pet_record(owner: ObjectGuid) -> crate::pets::Controlled {
        use tokio::time::Instant;

        use crate::pets;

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
            aspect: pets::Aspect::SummonPet(pets::SummonPet {
                pet_number: 1,
                name: "Imp".to_owned(),
                level: 20,
                created_by_spell: 688,
            }),
        }
    }

    /// The mode scan: only 20/33/34 and the raid mode 56 claim a cast, and only from a live effect
    /// slot.
    #[test]
    fn only_the_party_and_raid_modes_claim_a_cast() {
        for mode in [20, 33, 34, 56] {
            assert_eq!(
                party_area_slot(&party_spell(mode, EFFECT_HEAL)),
                Some((0, mode)),
                "mode {mode} is a party enumerator"
            );
        }
        // The friendly-area siblings (30/31) and the enemy ones (15/16) belong to the grid sweep,
        // not here; 35 (`TARGET_UNIT_PARTY`) is a single-target mode that shares the word "party".
        for mode in [1, 6, 15, 16, 21, 30, 31, 35, 37, 57] {
            assert_eq!(
                party_area_slot(&party_spell(mode, EFFECT_HEAL)),
                None,
                "mode {mode} is not a party enumerator"
            );
        }
        // An empty effect slot is skipped even when it parks a party mode.
        assert_eq!(
            party_area_slot(&party_spell(20, 0)),
            None,
            "SPELL_EFFECT_NONE slots never reach SetTargetMap"
        );
    }

    /// The heart of the module: a party cast gathers PARTY MEMBERS, and only the ones in range.
    ///
    /// The fixture deliberately carries all four populations the gather must tell apart — a mate
    /// just inside the radius, a mate just outside it, a **friendly non-party player** who must not
    /// be hit however close he stands, and the caster himself.
    #[tokio::test]
    async fn a_party_cast_reaches_groupmates_in_range_and_nobody_else() {
        let spell = party_spell(20, EFFECT_HEAL);
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
        let priest = fixture.spawn_player(|player| player.position.x = 0.0);
        let near = fixture.spawn_player(|player| player.position.x = RADIUS - 5.0);
        let far = fixture.spawn_player(|player| player.position.x = RADIUS + 5.0);
        // Standing between the two mates, and in the party of nobody.
        let stranger = fixture.spawn_player(|player| player.position.x = 2.0);
        group(&mut fixture, &[priest, near, far]);

        let targets = fixture
            .map()
            .party_area_targets(priest, &spell)
            .expect("mode 20 is a party enumerator");

        assert!(
            targets.contains(&priest),
            "withcaster: the caster is always in the set, got {targets:?}"
        );
        assert!(
            targets.contains(&near),
            "a groupmate {RADIUS_MINUS} yd out is inside a {RADIUS} yd party cast, got {targets:?}",
            RADIUS_MINUS = RADIUS - 5.0
        );
        assert!(
            !targets.contains(&far),
            "a groupmate beyond the radius is out, got {targets:?}"
        );
        assert!(
            !targets.contains(&stranger),
            "a FRIENDLY NON-PARTY player must never be gathered by a party mode, got {targets:?}"
        );
    }

    /// The ungrouped fallback: a solo caster's party is himself, not everyone nearby.
    #[tokio::test]
    async fn a_solo_caster_gathers_only_himself() {
        let spell = party_spell(20, EFFECT_HEAL);
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
        let priest = fixture.spawn_player(|player| player.position.x = 0.0);
        let _bystander = fixture.spawn_player(|player| player.position.x = 3.0);

        assert_eq!(
            fixture.map().party_area_targets(priest, &spell),
            Some(vec![priest]),
            "no group means ownerOrSelf, not the neighbourhood"
        );
    }

    /// A raid narrows to the caster's own SUBGROUP — `FillRaidOrPartyTargets(.., raid = false, ..)`.
    /// Both mates stand well inside the radius, so only the subgroup split can separate them.
    #[tokio::test]
    async fn a_raid_cast_reaches_only_the_casters_subgroup() {
        let spell = party_spell(20, EFFECT_HEAL);
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
        let priest = fixture.spawn_player(|player| player.position.x = 0.0);
        let same = fixture.spawn_player(|player| player.position.x = 3.0);
        let other = fixture.spawn_player(|player| player.position.x = 4.0);
        group(&mut fixture, &[priest, same, other]);
        for (member, subgroup) in [(priest, 0), (same, 0), (other, 1)] {
            let cfg = crate::world::loot_state::GroupLootCfg {
                subgroup,
                ..Default::default()
            };
            fixture.map().sim.loot_state.group.insert(member, cfg);
        }

        let targets = fixture
            .map()
            .party_area_targets(priest, &spell)
            .expect("mode 20 is a party enumerator");

        assert!(
            targets.contains(&priest) && targets.contains(&same),
            "the caster's own subgroup is gathered, got {targets:?}"
        );
        assert!(
            !targets.contains(&other),
            "a raider in another subgroup is not a party member, got {targets:?}"
        );
    }

    /// A totem's party is its OWNER's party, and its range is measured from the TOTEM. This is the
    /// pair that makes Windfury Totem work: the shaman may stand anywhere, but the group must stand
    /// by the totem.
    ///
    /// It also pins the limit of `withcaster`, which is easy to over-read: the flag admits a caster
    /// that is ALREADY on the roster being walked, and a totem never is. So the totem does not buff
    /// itself, however close it stands to its own centre.
    #[tokio::test]
    async fn a_totem_gathers_its_owners_party_measured_from_itself() {
        /// The one faction template this fixture uses — the players' (via their race) and the
        /// totem's alike, so `CanAssistSpell` sees an ally rather than an empty DBC.
        const TEMPLATE: u32 = 1;

        let spell = party_spell(20, EFFECT_APPLY_AURA);
        let mut fixture = TestMap::new().with_los_occluders(&[]).with_dbc(|dbc| {
            dbc.push_spell_radius(RADIUS_INDEX, RADIUS);
            dbc.push_race(1, 49, 50, TEMPLATE);
            dbc.push_faction_template(TEMPLATE, 10, 0b01, 0b01, 0);
        });
        let shaman = fixture.spawn_player(|player| {
            player.race = 1;
            player.position.x = -100.0;
        });
        let mate = fixture.spawn_player(|player| {
            player.race = 1;
            player.position.x = 5.0;
        });
        let distant_mate = fixture.spawn_player(|player| {
            player.race = 1;
            player.position.x = -100.0;
        });
        group(&mut fixture, &[shaman, mate, distant_mate]);
        // `combat_reach` 0 so the boundary is the radius and nothing else.
        let totem = fixture.spawn_creature(|creature| {
            creature.health = 100;
            creature.faction = TEMPLATE;
            creature.position.x = 0.0;
            creature.combat_reach = 0.0;
        });
        // Both halves of what `EffectSummonTotem` writes: the slot the totem occupies, and the
        // owner guid the beneficiary walk reads back.
        fixture.map().sim.totem_slots.insert((shaman, 0), totem);
        fixture.map().sim.totem_owner.insert(totem, shaman);

        let targets = fixture
            .map()
            .party_area_targets(totem, &spell)
            .expect("mode 20 is a party enumerator");

        assert!(
            targets.contains(&mate),
            "the totem's set is its OWNER's party, got {targets:?}"
        );
        assert!(
            !targets.contains(&shaman) && !targets.contains(&distant_mate),
            "distance is measured from the TOTEM, so a shaman 100 yd away is out, got {targets:?}"
        );
        assert!(
            !targets.contains(&totem),
            "withcaster admits a caster already ON the roster; a totem is not, got {targets:?}"
        );
    }

    /// The shaman's talents reach the aura his TOTEM casts, because the spellmod owner is the
    /// totem's master and not the totem.
    ///
    /// This is the live 1.12 shape, not a constructed one. Windfury Totem Effect (8514) is the
    /// spell the totem itself casts: `SPELL_EFFECT_ENCHANT_HELD_ITEM` on implicit target 20, over
    /// `SpellRadius.dbc` row 9 — twenty yards. Totemic Mastery (16189, talent 582 rank 1, the only
    /// `SPELLMOD_RADIUS` talent a shaman can actually learn in 1.12) is a flat +10 whose
    /// `spell_affect` mask `0x0403_E000` covers 8514's `0x0400_0000` family flag. Fifty-one 1.12
    /// spells sit under that mask and **every one of them is a totem's aura**, cast by the totem —
    /// so if the mod owner were the caster rather than its master, the talent would widen nothing
    /// at all and there would be no reason for it to exist.
    ///
    /// The groupmate stands at 25 yards: outside the DBC row, inside the talented radius. Both
    /// halves are asserted, because a test that only shows the mate arriving cannot tell a working
    /// spellmod from a radius that was always big enough.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetSpellRangeAndRadius` (:7563) —
    /// `realCaster->GetSpellModOwner()->ApplySpellMod(SPELLMOD_RADIUS, radius)`
    #[tokio::test]
    async fn a_shamans_totemic_mastery_widens_the_aura_his_totem_casts() {
        /// The one faction template this fixture uses, players and totem alike.
        const TEMPLATE: u32 = 1;
        /// `SPELL_EFFECT_ENCHANT_HELD_ITEM` — what Windfury Totem Effect does to each party member.
        /// upstream: classic/src/game/Spells/SpellEffectDefines.h (:118)
        const EFFECT_ENCHANT_HELD_ITEM: i32 = 92;
        /// `SPELLFAMILY_SHAMAN`.
        const FAMILY_SHAMAN: u32 = 11;
        /// Windfury Totem Effect's `SpellFamilyFlags`.
        const WINDFURY_FAMILY_FLAG: u64 = 0x0400_0000;
        /// Totemic Mastery's `spell_affect` mask, which covers the flag above.
        const TOTEMIC_MASTERY_MASK: u32 = 0x0403_E000;
        /// `SpellRadius.dbc` row 9 — the twenty yards every buff totem's aura carries.
        const TOTEM_RADIUS_INDEX: u32 = 9;
        /// Totemic Mastery's `EffectBasePoints + 1`, in yards.
        const TOTEMIC_MASTERY_YARDS: u32 = 10;
        /// Far enough out to miss the bare row, near enough to be caught by the widened one.
        const MATE_DISTANCE: f32 = 25.0;

        let mut windfury = spells::SpellTemplate::test_zeroed();
        windfury.id = 8514;
        windfury.effect = [EFFECT_ENCHANT_HELD_ITEM, 0, 0];
        windfury.implicit_target_a = [20, 0, 0];
        windfury.radius_index = [TOTEM_RADIUS_INDEX, 0, 0];
        windfury.family_name = FAMILY_SHAMAN;
        windfury.family_flags = WINDFURY_FAMILY_FLAG;
        let mut totemic_mastery = spells::SpellTemplate::test_zeroed();
        totemic_mastery.id = 16189;
        totemic_mastery.family_name = FAMILY_SHAMAN;
        totemic_mastery.apply_aura = [crate::auras::AURA_ADD_FLAT_MODIFIER, 0, 0];
        totemic_mastery.misc_value = [
            i32::try_from(spells::SPELLMOD_RADIUS).expect("SPELLMOD_RADIUS is 6"),
            0,
            0,
        ];
        // The family mask a 107/108 aura carries in its own `EffectItemType` column, which is where
        // `SpellMgr::GetSpellAffectMask` looks when no `spell_affect` row overrides it.
        totemic_mastery.item_type = [TOTEMIC_MASTERY_MASK, 0, 0];

        let arrange = |talented: bool| {
            let mut fixture = TestMap::new()
                .with_los_occluders(&[])
                .with_spells([windfury.clone(), totemic_mastery.clone()])
                .with_dbc(|dbc| {
                    dbc.push_spell_radius(TOTEM_RADIUS_INDEX, 20.0);
                    dbc.push_race(1, 49, 50, TEMPLATE);
                    dbc.push_faction_template(TEMPLATE, 10, 0b01, 0b01, 0);
                });
            let shaman = fixture.spawn_player(|player| {
                player.race = 1;
                player.position.x = -100.0;
            });
            let mate = fixture.spawn_player(|player| {
                player.race = 1;
                player.position.x = MATE_DISTANCE;
            });
            group(&mut fixture, &[shaman, mate]);
            let totem = fixture.spawn_creature(|creature| {
                creature.health = 100;
                creature.faction = TEMPLATE;
                creature.position.x = 0.0;
                creature.combat_reach = 0.0;
            });
            fixture.map().sim.totem_slots.insert((shaman, 0), totem);
            fixture.map().sim.totem_owner.insert(totem, shaman);
            if talented {
                fixture.map().sim.aura.book.apply_passive(
                    shaman,
                    &totemic_mastery,
                    [(0, TOTEMIC_MASTERY_YARDS), (0, 0), (0, 0)],
                    std::time::Instant::now(),
                    None,
                    None,
                );
            }
            (fixture, mate, totem)
        };

        let (mut bare, bare_mate, bare_totem) = arrange(false);
        let bare_targets = bare
            .map()
            .party_area_targets(bare_totem, &windfury)
            .expect("mode 20 is a party enumerator");
        assert!(
            !bare_targets.contains(&bare_mate),
            "without the talent the aura is the bare 20 yd row, so a mate at 25 yd is out, got {bare_targets:?}"
        );

        let (mut talented, talented_mate, talented_totem) = arrange(true);
        let talented_targets = talented
            .map()
            .party_area_targets(talented_totem, &windfury)
            .expect("mode 20 is a party enumerator");
        assert!(
            talented_targets.contains(&talented_mate),
            "the SHAMAN's Totemic Mastery widens his TOTEM's aura to 30 yd, got {talented_targets:?}"
        );
    }

    /// `withPets`: each kept member's pet is gathered too, on its own range check.
    #[tokio::test]
    async fn a_party_cast_reaches_the_members_pets() {
        let spell = party_spell(20, EFFECT_APPLY_AURA);
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
        let warrior = fixture.spawn_player(|player| player.position.x = 0.0);
        let hunter = fixture.spawn_player(|player| player.position.x = 3.0);
        group(&mut fixture, &[warrior, hunter]);
        let pet = fixture.spawn_creature(|creature| {
            creature.health = 100;
            creature.position.x = 4.0;
            creature.combat_reach = 0.0;
        });
        let stray = fixture.spawn_creature(|creature| {
            creature.health = 100;
            creature.position.x = RADIUS + 10.0;
            creature.combat_reach = 0.0;
        });
        fixture.map().sim.controlled.insert(pet, pet_record(hunter));
        fixture
            .map()
            .sim
            .controlled
            .insert(stray, pet_record(warrior));

        let targets = fixture
            .map()
            .party_area_targets(warrior, &spell)
            .expect("mode 20 is a party enumerator");

        assert!(
            targets.contains(&pet),
            "withPets gathers a groupmate's pet, got {targets:?}"
        );
        assert!(
            !targets.contains(&stray),
            "a pet outside the radius is still range-checked, got {targets:?}"
        );
    }

    /// The dead-target gate, both arms. A player caster drops a dead groupmate; a **creature**
    /// caster keeps him, because only `CheckTarget`'s `TARGET_HELPFUL` arm fires for a non-player
    /// caster and these three modes are tabled `TARGET_PARTY`.
    ///
    /// The creature is a hunter's pet casting Furious Howl (3149), which is the real 1.12 shape of
    /// a mode-20 cast by a creature — and a second assertion rides along: the pet IS on the roster
    /// it walks (`Target->GetPet()`), so `withcaster` admits it unconditionally.
    #[tokio::test]
    async fn a_dead_groupmate_is_dropped_by_a_player_caster_and_kept_by_a_pet() {
        let spell = party_spell(20, EFFECT_APPLY_AURA);
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
        let hunter = fixture.spawn_player(|player| player.position.x = 0.0);
        let corpse = fixture.spawn_player(|player| {
            player.position.x = 3.0;
            player.health = 0;
        });
        group(&mut fixture, &[hunter, corpse]);
        let pet = fixture.spawn_creature(|creature| {
            creature.health = 100;
            creature.position.x = 0.0;
            creature.combat_reach = 0.0;
        });
        fixture.map().sim.controlled.insert(pet, pet_record(hunter));

        let by_player = fixture
            .map()
            .party_area_targets(hunter, &spell)
            .expect("mode 20 is a party enumerator");
        assert!(
            !by_player.contains(&corpse),
            "a PLAYER caster drops a dead groupmate, got {by_player:?}"
        );
        assert!(
            by_player.contains(&hunter),
            "and keeps himself, got {by_player:?}"
        );

        let by_pet = fixture
            .map()
            .party_area_targets(pet, &spell)
            .expect("mode 20 is a party enumerator");
        assert!(
            by_pet.contains(&corpse),
            "a CREATURE caster keeps him — TARGET_PARTY is not TARGET_HELPFUL, got {by_pet:?}"
        );
        assert!(
            by_pet.contains(&pet),
            "the pet is on the roster it walks, so withcaster admits it, got {by_pet:?}"
        );
    }

    /// `IsAllowingDeadTarget`: a spell flagged `SPELL_ATTR_EX2_ALLOW_DEAD_TARGET` keeps its dead
    /// members even for a player caster. Without it the battleground Spirit Heal — whose entire job
    /// is to resurrect corpses — would gather nobody.
    #[tokio::test]
    async fn a_dead_target_spell_keeps_its_corpses() {
        let mut spell = party_spell(20, EFFECT_HEAL);
        spell.attributes_ex2 |= SPELL_ATTR_EX2_ALLOW_DEAD_TARGET;
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
        let healer = fixture.spawn_player(|player| player.position.x = 0.0);
        let corpse = fixture.spawn_player(|player| {
            player.position.x = 3.0;
            player.health = 0;
        });
        group(&mut fixture, &[healer, corpse]);

        let targets = fixture
            .map()
            .party_area_targets(healer, &spell)
            .expect("mode 20 is a party enumerator");
        assert!(
            targets.contains(&corpse),
            "ALLOW_DEAD_TARGET keeps the corpse in the set, got {targets:?}"
        );
    }

    /// The three flags `IsAllowingDeadTarget` reads, one at a time.
    #[test]
    fn the_dead_target_gate_reads_three_independent_flags() {
        let plain = party_spell(20, EFFECT_HEAL);
        assert!(
            !allows_dead_target(&plain),
            "a plain spell names the living"
        );

        let mut ex2 = plain.clone();
        ex2.attributes_ex2 |= SPELL_ATTR_EX2_ALLOW_DEAD_TARGET;
        assert!(allows_dead_target(&ex2), "ALLOW_DEAD_TARGET");

        let mut passive = plain.clone();
        passive.attributes |= SPELL_ATTR_PASSIVE;
        assert!(allows_dead_target(&passive), "a passive spell");

        for flag in [0x0000_0200_u32, 0x0000_0400, 0x0000_8000] {
            let mut flagged = plain.clone();
            flagged.targets |= flag;
            assert!(
                allows_dead_target(&flagged),
                "target flag {flag:#x} names something dead"
            );
        }
        // A neighbouring `Targets` bit must NOT open the gate.
        let mut unrelated = plain.clone();
        unrelated.targets |= 0x0000_0100;
        assert!(
            !allows_dead_target(&unrelated),
            "only the three corpse/dead flags count"
        );
    }

    /// Line of sight: a groupmate behind a wall is dropped from a `TARGET_ENUM_UNITS_PARTY_AOE_AT_
    /// SRC_LOC` (33) gather, the caster never is. A `TARGET_ENUM_UNITS_PARTY_WITHIN_CASTER_RANGE`
    /// (20) gather keeps him: its effects ignore line of sight outright.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget` (:7017-7042, the `info.los`
    /// switch behind `!IsIgnoreLosSpellEffect`), classic/src/game/Spells/SpellMgr.h
    /// `IsIgnoreLosSpellEffect` (:1424-1429, `TARGET_ENUM_UNITS_PARTY_WITHIN_CASTER_RANGE: return
    /// true`)
    #[tokio::test]
    async fn a_sheltered_groupmate_is_dropped_but_the_caster_is_not() {
        // A wall in the x = 3 plane, between the caster at the origin and the mate at x = 6.
        const WALL: [[(f32, f32, f32); 3]; 2] = [
            [(3.0, -5.0, -5.0), (3.0, 5.0, -5.0), (3.0, 5.0, 10.0)],
            [(3.0, -5.0, -5.0), (3.0, 5.0, 10.0), (3.0, -5.0, 10.0)],
        ];
        let spell = party_spell(33, EFFECT_HEAL);
        let arrange = |occluders: &[[(f32, f32, f32); 3]]| {
            let mut fixture = TestMap::new()
                .with_los_occluders(occluders)
                .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
            let priest = fixture.spawn_player(|player| player.position.x = 0.0);
            let mate = fixture.spawn_player(|player| player.position.x = 6.0);
            group(&mut fixture, &[priest, mate]);
            (fixture, priest, mate)
        };

        let (mut open, priest, mate) = arrange(&[]);
        let seen = open
            .map()
            .party_area_targets(priest, &spell)
            .expect("mode 20 is a party enumerator");
        assert!(
            seen.contains(&mate) && seen.contains(&priest),
            "with nothing in the way both are in, got {seen:?}"
        );

        let (mut walled, priest, mate) = arrange(&WALL);
        let sheltered = walled
            .map()
            .party_area_targets(priest, &spell)
            .expect("mode 33 is a party enumerator");
        assert!(
            !sheltered.contains(&mate),
            "a groupmate behind a wall is dropped, got {sheltered:?}"
        );
        assert!(
            sheltered.contains(&priest),
            "the caster is never line-of-sight tested against himself, got {sheltered:?}"
        );

        let within_range = party_spell(20, EFFECT_HEAL);
        let through_wall = walled
            .map()
            .party_area_targets(priest, &within_range)
            .expect("mode 20 is a party enumerator");
        assert!(
            through_wall.contains(&mate) && through_wall.contains(&priest),
            "a mode-20 gather ignores line of sight, got {through_wall:?}"
        );
    }

    /// Strength of Earth Totem's aura (8076's shape: effect 35, implicit target 1, aura 29, radius
    /// row 9) cast by the totem on itself, which is what a buff totem does when it is planted.
    fn strength_of_earth() -> spells::SpellTemplate {
        /// `SPELL_AURA_MOD_STAT`.
        const AURA_MOD_STAT: u32 = 29;
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = 8076;
        spell.effect = [spells::EFFECT_APPLY_AREA_AURA_PARTY, 0, 0];
        spell.apply_aura = [AURA_MOD_STAT, 0, 0];
        spell.implicit_target_a = [spells::TARGET_UNIT_CASTER, 0, 0];
        spell.radius_index = [RADIUS_INDEX, 0, 0];
        spell.base_points = [9, 0, 0];
        spell
    }

    /// A party area aura cast by a TOTEM reaches its owner and the owner's party in range of the
    /// totem — the owner is the roster anchor (`caster->GetMaster()`), and the owner is added
    /// outright ("add owner"). A non-party player beside the totem, and a groupmate out of range,
    /// get nothing.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:424-469)
    #[tokio::test]
    async fn a_totems_party_aura_reaches_its_owner_and_the_owners_party() {
        let spell = strength_of_earth();
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_spells([spell.clone()])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
        let shaman = fixture.spawn_player(|player| player.position.x = 10.0);
        let mate = fixture.spawn_player(|player| player.position.x = -10.0);
        let distant_mate = fixture.spawn_player(|player| player.position.x = RADIUS + 20.0);
        let stranger = fixture.spawn_player(|player| player.position.x = 2.0);
        group(&mut fixture, &[shaman, mate, distant_mate]);
        let totem = fixture.spawn_creature(|creature| {
            creature.health = 5;
            creature.position.x = 0.0;
            creature.combat_reach = 0.0;
        });
        fixture.map().sim.totem_slots.insert((shaman, 0), totem);
        fixture.map().sim.totem_owner.insert(totem, shaman);

        crate::world::cast_state::execute_cast(
            fixture.map(),
            totem,
            spell.id,
            totem,
            0,
            None,
            None,
            true,
        );

        let has = |fixture: &mut TestMap, who: ObjectGuid| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(who)
                .iter()
                .any(|aura| aura.spell == spell.id)
        };
        assert!(has(&mut fixture, shaman), "the totem's owner gets the aura");
        assert!(
            has(&mut fixture, mate),
            "the owner's groupmate in range gets the aura"
        );
        assert!(
            !has(&mut fixture, distant_mate),
            "a groupmate beyond the radius (from the totem) gets nothing"
        );
        assert!(
            !has(&mut fixture, stranger),
            "a non-party player beside the totem gets nothing"
        );
    }

    /// Blood Pact: a pet's party aura reaches its OWNER (and the owner's party), not only the pet.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:424-469)
    #[tokio::test]
    async fn a_pets_party_aura_reaches_its_owner_and_the_owners_party() {
        let mut spell = strength_of_earth();
        spell.id = 6307; // Blood Pact rank 1
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_spells([spell.clone()])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
        let warlock = fixture.spawn_player(|player| player.position.x = 5.0);
        let mate = fixture.spawn_player(|player| player.position.x = -5.0);
        group(&mut fixture, &[warlock, mate]);
        let imp = fixture.spawn_creature(|creature| {
            creature.health = 100;
            creature.position.x = 0.0;
            creature.combat_reach = 0.0;
        });
        fixture
            .map()
            .sim
            .controlled
            .insert(imp, pet_record(warlock));

        crate::world::cast_state::execute_cast(
            fixture.map(),
            imp,
            spell.id,
            imp,
            0,
            None,
            None,
            true,
        );

        let has = |fixture: &mut TestMap, who: ObjectGuid| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(who)
                .iter()
                .any(|aura| aura.spell == spell.id)
        };
        assert!(has(&mut fixture, imp), "the imp has its own aura");
        assert!(
            has(&mut fixture, warlock),
            "the imp's owner gets Blood Pact"
        );
        assert!(
            has(&mut fixture, mate),
            "the owner's groupmate gets Blood Pact"
        );
    }

    /// An NPC's party area aura reaches the live creatures of its own faction around it — NPCs
    /// have no groups, so same faction stands in for "party" — and not a creature of another
    /// faction, a dead one, or one beyond the radius.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:453-467, "handle aura
    /// party for creatures")
    #[tokio::test]
    async fn an_npcs_party_aura_reaches_its_same_faction_neighbours() {
        let spell = strength_of_earth();
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_spells([spell.clone()])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
        let spawn = |fixture: &mut TestMap, x: f32, faction: u32, health: u32| {
            fixture.spawn_creature(|creature| {
                creature.position.x = x;
                creature.faction = faction;
                creature.health = health;
                creature.max_health = 100;
            })
        };
        let shaman = spawn(&mut fixture, 0.0, 21, 100);
        let ally = spawn(&mut fixture, 5.0, 21, 100);
        let stranger = spawn(&mut fixture, 5.0, 22, 100);
        let corpse = spawn(&mut fixture, 5.0, 21, 0);
        let distant = spawn(&mut fixture, RADIUS + 20.0, 21, 100);

        crate::world::cast_state::execute_cast(
            fixture.map(),
            shaman,
            spell.id,
            shaman,
            0,
            None,
            None,
            true,
        );

        let has = |fixture: &mut TestMap, who: ObjectGuid| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(who)
                .iter()
                .any(|aura| aura.spell == spell.id)
        };
        assert!(has(&mut fixture, shaman), "the caster holds its own aura");
        assert!(
            has(&mut fixture, ally),
            "a same-faction neighbour is its party"
        );
        assert!(!has(&mut fixture, stranger), "another faction is not");
        assert!(!has(&mut fixture, corpse), "a dead neighbour is not");
        assert!(
            !has(&mut fixture, distant),
            "a neighbour beyond the radius is not"
        );
    }

    /// A player's party aura reaches only the members of the anchor's own SUBGROUP that the caster
    /// may assist: a raid member in another subgroup, and an uninteractible groupmate, get nothing.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:437-449 —
    /// `Target->GetSubGroup() == subgroup && caster->CanAssistSpell(Target, GetSpellProto())`)
    #[tokio::test]
    async fn a_party_aura_skips_other_subgroups_and_unassistable_members() {
        /// `UNIT_FLAG_UNINTERACTIBLE`.
        const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
        let spell = strength_of_earth();
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_spells([spell.clone()])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, RADIUS));
        let shaman = fixture.spawn_player(|player| player.position.x = 0.0);
        let mate = fixture.spawn_player(|player| player.position.x = 3.0);
        let other_party = fixture.spawn_player(|player| player.position.x = 4.0);
        let sealed = fixture.spawn_player(|player| {
            player.position.x = 5.0;
            player.unit_flags |= UNIT_FLAG_UNINTERACTIBLE;
        });
        group(&mut fixture, &[shaman, mate, other_party, sealed]);
        for (member, subgroup) in [(shaman, 0), (mate, 0), (other_party, 1), (sealed, 0)] {
            fixture.map().sim.loot_state.group.insert(
                member,
                crate::world::loot_state::GroupLootCfg {
                    is_raid: true,
                    subgroup,
                    ..Default::default()
                },
            );
        }

        crate::world::cast_state::execute_cast(
            fixture.map(),
            shaman,
            spell.id,
            shaman,
            0,
            None,
            None,
            true,
        );

        let has = |fixture: &mut TestMap, who: ObjectGuid| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(who)
                .iter()
                .any(|aura| aura.spell == spell.id)
        };
        assert!(
            has(&mut fixture, mate),
            "a same-subgroup member gets the aura"
        );
        assert!(
            !has(&mut fixture, other_party),
            "a raid member in another subgroup does not"
        );
        assert!(
            !has(&mut fixture, sealed),
            "a member the caster cannot assist does not"
        );
    }

    /// `TARGET_ENUM_UNITS_RAID_WITHIN_CASTER_RANGE` (56), pinned on the Plague Effect the Anubisath
    /// Defender's Plague (26556) pulses off its victim every 3 s (26557; 19594 is the 22997 twin).
    /// It is `FillRaidOrPartyTargets(.., raid = true, withPets = true,
    /// withcaster = IsPositiveSpell)`, which differs from the party modes in exactly two arguments:
    ///
    /// * `raid = true` — the WHOLE raid in range is hit, every subgroup, not the caster's own five;
    /// * `withcaster = IsPositiveSpell(id)` — read STATICALLY. Mode 56 is tabled `TARGET_GROUP`,
    ///   which `IsPositiveEffectTargetMode` handles in none of its arms, so it falls to the closing
    ///   "unhandled target" `return true`: Plague Effect counts as positive and its carrier takes
    ///   his own pulse along with everyone next to him. Only a spell made negative by ANOTHER
    ///   effect's harmful target spares its caster.
    ///
    /// Before mode 56 was enumerated the cast fell through to its single resolved target, so the
    /// plague hit at most one unit and never the raiders standing next to its carrier.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap`
    /// (`case TARGET_ENUM_UNITS_RAID_WITHIN_CASTER_RANGE`, :2392-2396) over
    /// classic/src/game/Spells/SpellMgr.h `IsPositiveEffectTargetMode` (:1109-1152)
    #[tokio::test]
    async fn a_raid_mode_cast_reaches_every_subgroup_and_withcaster_follows_polarity() {
        /// `SPELL_EFFECT_SCHOOL_DAMAGE`.
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        /// `SPELL_EFFECT_DUMMY`.
        const EFFECT_DUMMY: i32 = 3;
        /// `TARGET_UNIT_ENEMY` — a harmful target, which makes its effect (and spell) negative.
        const UNIT_ENEMY: u32 = 6;
        /// `TARGET_ENUM_UNITS_RAID_WITHIN_CASTER_RANGE`.
        const RAID_WITHIN_CASTER_RANGE: u32 = 56;
        /// Plague Effect's `EffectRadiusIndex` — `SpellRadius.dbc` row 8, 5 yards.
        const PLAGUE_RADIUS_INDEX: u32 = 8;
        /// The radius that row carries.
        const PLAGUE_RADIUS: f32 = 5.0;
        let mut plague = spells::SpellTemplate::test_zeroed();
        plague.id = 26_557;
        plague.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        plague.implicit_target_a = [RAID_WITHIN_CASTER_RANGE, 0, 0];
        plague.radius_index = [PLAGUE_RADIUS_INDEX, 0, 0];
        assert_eq!(
            party_area_slot(&plague),
            Some((0, RAID_WITHIN_CASTER_RANGE)),
            "mode 56 is a raid enumerator"
        );
        assert!(
            spells::is_positive_spell(&plague),
            "TARGET_GROUP is an unhandled target to IsPositiveEffectTargetMode, so it reads positive"
        );
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_dbc(|dbc| dbc.push_spell_radius(PLAGUE_RADIUS_INDEX, PLAGUE_RADIUS));
        let carrier = fixture.spawn_player(|player| player.position.x = 0.0);
        let same = fixture.spawn_player(|player| player.position.x = 2.0);
        let other = fixture.spawn_player(|player| player.position.x = 3.0);
        let far = fixture.spawn_player(|player| player.position.x = PLAGUE_RADIUS + 5.0);
        let stranger = fixture.spawn_player(|player| player.position.x = 1.0);
        group(&mut fixture, &[carrier, same, other, far]);
        for (member, subgroup) in [(carrier, 0), (same, 0), (other, 1), (far, 1)] {
            fixture.map().sim.loot_state.group.insert(
                member,
                crate::world::loot_state::GroupLootCfg {
                    is_raid: true,
                    subgroup,
                    ..Default::default()
                },
            );
        }

        let mut targets = fixture
            .map()
            .party_area_targets(carrier, &plague)
            .expect("mode 56 is a raid enumerator");
        targets.sort();
        let mut expected = vec![carrier, same, other];
        expected.sort();
        assert_eq!(
            targets, expected,
            "the carrier and every in-range raider of EVERY subgroup — never the out-of-range \
             raider or the non-raid stranger {stranger:?}"
        );

        // `withcaster = false` once another effect's harmful target makes the spell negative.
        let mut negative = plague.clone();
        negative.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_DUMMY, 0];
        negative.implicit_target_a = [RAID_WITHIN_CASTER_RANGE, UNIT_ENEMY, 0];
        let mut spared = fixture
            .map()
            .party_area_targets(carrier, &negative)
            .expect("mode 56 is a raid enumerator");
        spared.sort();
        let mut expected = vec![same, other];
        expected.sort();
        assert_eq!(
            spared, expected,
            "a negative raid-mode cast spares its caster"
        );
    }
}
