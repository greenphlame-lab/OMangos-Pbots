//! `SPELL_EFFECT_APPLY_AREA_AURA_PARTY` (35) as a LIVE area aura: the paladin auras, Trueshot
//! Aura, Aspect of the Pack, Leader of the Pack, Moonkin Aura, the totem auras.
//!
//! The caster holds the aura on itself. `AreaAura::Update` runs on that caster copy every aura
//! update and re-collects its party ([`MapState::area_aura_party_targets`]): a member who joins
//! the group or walks into range gets a copy on the next beat, at the rank that member's level
//! admits. Every non-caster copy is policed on the same beat and stripped once the caster is gone
//! or isolated, has lost the aura, is out of range, is (for a player caster) no longer friendly,
//! or no longer shares the holder's subgroup — so a member who leaves the group or runs off loses
//! the buff instead of keeping it until the caster recasts.
//!
//! upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:410-633)

use shared::ObjectGuid;

use super::aura_state;
use super::geometry::horizontal_distance;
use super::{Entity, MapState};
use crate::entities;
use crate::spells;

/// `SPELL_EFFECT_APPLY_AREA_AURA_PARTY`. upstream: SharedDefines.h `SpellEffects`.
const EFFECT_APPLY_AREA_AURA_PARTY: i32 = 35;

/// `SPELL_ATTR_EX3_ONLY_ON_PLAYER` — an area aura that skips non-player targets.
/// upstream: classic/src/game/Spells/SpellDefines.h (:146)
const SPELL_ATTR_EX3_ONLY_ON_PLAYER: u32 = 0x0000_0100;

/// The effect-mask bits of `spell`'s `APPLY_AREA_AURA_PARTY` slots, `0` when it has none.
pub(super) fn party_area_mask(spell: &spells::SpellTemplate) -> u8 {
    spell
        .effect
        .iter()
        .enumerate()
        .filter(|&(_, &kind)| kind == EFFECT_APPLY_AREA_AURA_PARTY)
        .fold(0, |mask, (slot, _)| mask | (1_u8 << slot))
}

/// Records that `holder` now carries `spell` from `caster`: a caster's OWN party-area holder
/// becomes a source the aura beat re-collects from, and anybody else's becomes a copy the beat
/// polices. Called wherever such a holder lands — the cast and the login restore.
pub(super) fn note_party_area_holder(
    world: &mut MapState,
    holder: ObjectGuid,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) {
    if party_area_mask(spell) == 0 {
        return;
    }
    if holder == caster {
        world.sim.aura.party_area_sources.insert((caster, spell.id));
    } else {
        world
            .sim
            .aura
            .party_area_copies
            .entry((holder, caster, spell.id))
            .or_insert(spell.id);
    }
}

impl MapState {
    /// The `AREA_AURA_PARTY` caster arm of `AreaAura::Update` for `caster`'s own copy of `spell`:
    /// every party target in range gets the aura at its own level's rank, unless it already holds
    /// that rank from this caster, or from another caster whose copy it does not stack with.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:415-579)
    pub(super) fn collect_party_area_aura(
        &mut self,
        caster: ObjectGuid,
        spell: &spells::SpellTemplate,
        combo: u8,
    ) {
        let mask = party_area_mask(spell);
        let Some(first_slot) = (0..3).find(|slot| mask & (1 << slot) != 0) else {
            return;
        };
        // `if (!caster->hasUnitState(UNIT_STAT_ISOLATED))`.
        if self.sim.aura.isolated.contains(&caster) || self.sim.map.get(caster).is_none() {
            return;
        }
        let radius = self.effect_radius(
            spell.id,
            spell.radius_index.get(first_slot).copied().unwrap_or(0),
            caster,
            caster,
            first_slot,
        );
        let mut targets: Vec<ObjectGuid> = Vec::new();
        for unit in self.area_aura_party_targets(caster, radius) {
            if unit != caster && !targets.contains(&unit) {
                targets.push(unit);
            }
        }
        let auto_downrank = self.sim.config.server.auto_downrank;
        for target in targets {
            // `SelectAuraRankForLevel(GetSpellProto(), target->GetLevel())`.
            let level = u32::from(self.sim.unit_level(target));
            let Some(actual) =
                self.sim
                    .spell_store
                    .select_aura_rank_for_level(spell, level, auto_downrank)
            else {
                continue;
            };
            let Some(template) = self.sim.spell_store.get(actual).cloned() else {
                continue;
            };
            // The holder walk over the target's `actual` holders: this caster's own copy means
            // there is nothing to add; another caster's means "apply only if the two stack".
            let target_player_controlled = self.sim.map.get(target).is_some_and(|entity| {
                entity.unit_flags() & entities::UNIT_FLAG_PLAYER_CONTROLLED != 0
            });
            let mut apply = true;
            for holder in self
                .sim
                .aura
                .book
                .of(target)
                .iter()
                .filter(|aura| aura.spell == actual)
            {
                apply = holder.caster != caster
                    && spells::stacks_across_casters(&template, target_player_controlled);
                if !apply {
                    break;
                }
            }
            if !apply {
                continue;
            }
            if template.attributes_ex3 & SPELL_ATTR_EX3_ONLY_ON_PLAYER != 0 && !target.is_player() {
                continue;
            }
            aura_state::apply_area_aura_copy(
                self,
                caster,
                target,
                spell.id,
                &template,
                combo,
                party_area_mask(&template),
            );
            if self
                .sim
                .aura
                .book
                .of(target)
                .iter()
                .any(|aura| aura.spell == actual && aura.caster == caster)
            {
                self.sim
                    .aura
                    .party_area_copies
                    .insert((target, caster, actual), spell.id);
            }
        }
    }

    /// One `AreaAura::Update` beat for every `AREA_AURA_PARTY` aura on the map: each non-caster
    /// copy is re-checked (and stripped when its rules lapse), then every caster still holding its
    /// own aura re-collects its party.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:410-633)
    pub(super) fn update_party_area_auras(&mut self) {
        // The "aura at non-caster" arm.
        let copies: Vec<((ObjectGuid, ObjectGuid, u32), u32)> = self
            .sim
            .aura
            .party_area_copies
            .iter()
            .map(|(&key, &original)| (key, original))
            .collect();
        for ((holder, caster, applied), original) in copies {
            let held = self
                .sim
                .aura
                .book
                .of(holder)
                .iter()
                .any(|aura| aura.spell == applied && aura.caster == caster);
            if held && !self.party_area_copy_lapsed(holder, caster, original) {
                continue;
            }
            if held {
                aura_state::remove_caster_aura(self, holder, applied, caster);
            }
            self.sim
                .aura
                .party_area_copies
                .remove(&(holder, caster, applied));
        }
        // The caster arm.
        let mut sources: Vec<(ObjectGuid, u32)> =
            self.sim.aura.party_area_sources.iter().copied().collect();
        sources.sort_unstable_by_key(|&(caster, spell)| (caster.raw(), spell));
        for (caster, spell_id) in sources {
            let own = self
                .sim
                .aura
                .book
                .of(caster)
                .iter()
                .any(|aura| aura.spell == spell_id && aura.caster == caster);
            let template = self.sim.spell_store.get(spell_id).cloned();
            match template {
                Some(template) if own => self.collect_party_area_aura(caster, &template, 0),
                _ => {
                    self.sim.aura.party_area_sources.remove(&(caster, spell_id));
                }
            }
        }
    }

    /// Whether `holder`'s copy cast by `caster` from its `original` rank must go: the caster is
    /// gone or isolated, no longer holds the aura, is out of range, is a player no longer friendly
    /// to the holder — or, for a player-controlled caster whose copy did not land on its own master
    /// or pet, the holder no longer shares its beneficiary player's subgroup (or there is no group).
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:580-622)
    fn party_area_copy_lapsed(
        &mut self,
        holder: ObjectGuid,
        caster: ObjectGuid,
        original: u32,
    ) -> bool {
        let Some(caster_at) = self.sim.map.get(caster).map(Entity::position) else {
            return true;
        };
        let Some(holder_at) = self.sim.map.get(holder).map(Entity::position) else {
            return true;
        };
        // `!caster->HasAura(originalRankSpellId, GetEffIndex())`.
        if self.sim.aura.isolated.contains(&caster)
            || !self
                .sim
                .aura
                .book
                .of(caster)
                .iter()
                .any(|aura| aura.spell == original)
        {
            return true;
        }
        let Some(spell) = self.sim.spell_store.get(original).cloned() else {
            return true;
        };
        let slot = (0..3)
            .find(|slot| party_area_mask(&spell) & (1 << slot) != 0)
            .unwrap_or(0);
        let radius = self.effect_radius(
            spell.id,
            spell.radius_index.get(slot).copied().unwrap_or(0),
            caster,
            holder,
            slot,
        );
        if horizontal_distance(&caster_at, &holder_at) > radius {
            return true;
        }
        // `needHostilityCheck = m_areaAuraType != AREA_AURA_PARTY || caster->IsPlayer()`.
        if caster.is_player() && !self.can_assist_spell(caster, holder) {
            return true;
        }
        // "Do not check group if target == owner or target == pet or if caster is not a player".
        let caster_master = self.party_beneficiary(caster);
        let holder_master = self.party_beneficiary(holder);
        let player_controlled =
            self.sim.map.get(caster).is_some_and(|entity| {
                entity.unit_flags() & entities::UNIT_FLAG_PLAYER_CONTROLLED != 0
            });
        if (caster_master != caster && caster_master == holder)
            || (holder_master != holder && holder_master == caster)
            || !player_controlled
        {
            return false;
        }
        // `caster->GetBeneficiaryPlayer()`'s group, and `SameSubGroup` with the holder's.
        let check = caster_master;
        let Some(roster) = check
            .is_player()
            .then(|| self.sim.group_rosters.get(&check))
            .flatten()
        else {
            return true;
        };
        let same_group = holder_master == check || roster.contains(&holder_master);
        !(holder_master.is_player()
            && same_group
            && self.party_subgroup(holder_master) == self.party_subgroup(check))
    }
}

#[cfg(test)]
mod tests {
    use super::super::harness::TestMap;
    use super::*;

    /// The `SpellRadius.dbc` row the paladin auras carry (30 yd).
    const RADIUS_INDEX: u32 = 10;
    const RADIUS: f32 = 30.0;
    /// `SpellDuration.dbc` row 21: infinite.
    const INFINITE: u32 = 21;

    /// Devotion Aura's shape (10293: effect 35 on the caster, aura 22, an infinite duration).
    fn devotion_aura() -> spells::SpellTemplate {
        /// `SPELL_AURA_MOD_RESISTANCE`.
        const MOD_RESISTANCE: u32 = 22;
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = 10_293;
        spell.effect = [EFFECT_APPLY_AREA_AURA_PARTY, 0, 0];
        spell.apply_aura = [MOD_RESISTANCE, 0, 0];
        spell.implicit_target_a = [spells::TARGET_UNIT_CASTER, 0, 0];
        spell.radius_index = [RADIUS_INDEX, 0, 0];
        spell.duration_index = INFINITE;
        spell.base_points = [734, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.misc_value = [1, 0, 0];
        spell
    }

    /// Mirrors one group onto the map, the way the world service fans a roster out.
    fn group(fixture: &mut TestMap, members: &[ObjectGuid]) {
        for &member in members {
            let others = members.iter().copied().filter(|&m| m != member).collect();
            fixture.map().sim.group_rosters.insert(member, others);
        }
    }

    fn holds(fixture: &mut TestMap, who: ObjectGuid, spell: u32) -> bool {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(who)
            .iter()
            .any(|aura| aura.spell == spell)
    }

    /// A party aura is a LIVE area aura: a player who joins the group (or walks into range) after
    /// the cast gets it on the next aura beat, and a member who runs out of range or leaves the
    /// group loses it — without the paladin recasting. The port collected once at cast, so the
    /// late joiner never got the armor and the deserters kept it for as long as the paladin did.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:410-633)
    #[tokio::test]
    async fn a_party_aura_follows_its_party_after_the_cast() {
        let spell = devotion_aura();
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_spells([spell.clone()])
            .with_dbc(|dbc| {
                dbc.push_spell_radius(RADIUS_INDEX, RADIUS);
                dbc.spell_durations.rows.push(
                    wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                        id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(
                            INFINITE,
                        ),
                        duration: -1,
                        duration_per_level: 0,
                        max_duration: -1,
                    },
                );
            });
        let paladin = fixture.spawn_player(|player| player.position.x = 0.0);
        let stayer = fixture.spawn_player(|player| player.position.x = 3.0);
        let runner = fixture.spawn_player(|player| player.position.x = 4.0);
        let leaver = fixture.spawn_player(|player| player.position.x = 5.0);
        let late = fixture.spawn_player(|player| player.position.x = 6.0);
        group(&mut fixture, &[paladin, stayer, runner, leaver]);
        crate::world::cast_state::execute_cast(
            fixture.map(),
            paladin,
            spell.id,
            paladin,
            0,
            None,
            None,
            true,
        );
        assert!(
            holds(&mut fixture, runner, spell.id),
            "the cast reaches the party"
        );
        assert!(!holds(&mut fixture, late, spell.id), "not yet in the group");

        // The late player joins, the runner runs, the leaver leaves.
        group(&mut fixture, &[paladin, stayer, runner, late]);
        fixture.map().sim.group_rosters.remove(&leaver);
        if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(runner) {
            player.position.x = RADIUS + 50.0;
        }
        fixture.map().update_party_area_auras();

        assert!(holds(&mut fixture, stayer, spell.id), "the stayer keeps it");
        assert!(
            holds(&mut fixture, late, spell.id),
            "the late joiner gets it on the next beat"
        );
        assert!(
            !holds(&mut fixture, runner, spell.id),
            "the runner loses it out of range"
        );
        assert!(
            !holds(&mut fixture, leaver, spell.id),
            "the leaver loses it with the group"
        );
    }

    /// A party member's copy runs on the caster's REMAINING time: a 30 s party aura the caster has
    /// 5 s left on gives a member who joins now a copy that ends with the caster's, not a fresh
    /// 30 s one that outlives it.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update`
    /// (`holder->SetAuraDuration(GetAuraDuration())`)
    #[tokio::test]
    async fn a_party_aura_copy_takes_the_casters_remaining_duration() {
        /// A `SpellDuration.dbc` row of 30 s.
        const THIRTY_SECONDS: u32 = 900;
        let mut spell = devotion_aura();
        spell.duration_index = THIRTY_SECONDS;
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_spells([spell.clone()])
            .with_dbc(|dbc| {
                dbc.push_spell_radius(RADIUS_INDEX, RADIUS);
                dbc.spell_durations.rows.push(
                    wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                        id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(
                            THIRTY_SECONDS,
                        ),
                        duration: 30_000,
                        duration_per_level: 0,
                        max_duration: 30_000,
                    },
                );
            });
        let paladin = fixture.spawn_player(|player| player.position.x = 0.0);
        let late = fixture.spawn_player(|player| player.position.x = 3.0);
        crate::world::cast_state::execute_cast(
            fixture.map(),
            paladin,
            spell.id,
            paladin,
            0,
            None,
            None,
            true,
        );
        let now = std::time::Instant::now();
        fixture.map().sim.aura.book.set_remaining(
            paladin,
            spell.id,
            paladin,
            Some(std::time::Duration::from_secs(5)),
            now,
        );

        group(&mut fixture, &[paladin, late]);
        fixture.map().update_party_area_auras();

        let copy_ends = fixture
            .map()
            .sim
            .aura
            .book
            .of(late)
            .iter()
            .find(|aura| aura.spell == spell.id)
            .and_then(|aura| aura.expires_at)
            .expect("the joiner holds a timed copy");
        assert!(
            copy_ends <= std::time::Instant::now() + std::time::Duration::from_secs(5),
            "the copy ends with the caster's aura, not 30 s out"
        );
    }
}
