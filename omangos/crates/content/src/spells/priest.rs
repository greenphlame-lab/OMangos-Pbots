//! Priest class-spell `SpellScript`/`AuraScript` ports.
//!
//! upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Priest.cpp

use shared::ObjectGuid;
use world_core::scripts::{AuraScript, CastDenied, ProcInfo, ScriptRegistry, SpellScript};
use world_core::spells::partial_trigger_flag;
use world_core::world::ScriptCtx;

// ───────────────────────────── Power Infusion ─────────────────────────────

/// Arcane Power — the buff Power Infusion refuses to stack with. upstream: `12042`.
const SPELL_ARCANE_POWER: u32 = 12_042;

/// upstream: `PowerInfusion::OnCheckCast` (spell 10060) — Patch 1.10.2: Power Infusion no longer stacks
/// with Arcane Power; a target already carrying Arcane Power (12042) bounces the cast.
pub struct PowerInfusion;

impl SpellScript for PowerInfusion {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        // `ctx.me()` is the unit target. upstream: `if (target->GetAuraCount(12042))
        // return SPELL_FAILED_AURA_BOUNCED;`.
        let target = ctx.me();
        if !target.is_empty() && ctx.unit_has_aura(target, SPELL_ARCANE_POWER) {
            return Err(CastDenied::AuraBounced);
        }
        Ok(())
    }
}

// ───────────────────────────── Spirit of Redemption ─────────────────────────────

/// 27827 - Spirit of Redemption (heal). While in the spirit form a priest's heals are fixed to the
/// caster's maximum health rather than the spell's rolled value. upstream:
/// `SpiritOfRedemptionHeal::OnEffectExecute` (`SetDamage(GetCaster()->GetMaxHealth())` on
/// `EFFECT_INDEX_0`).
pub struct SpiritOfRedemptionHeal;

impl SpellScript for SpiritOfRedemptionHeal {
    fn calc_amount(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _school_damage: &mut u32,
        heal: &mut u32,
    ) {
        // The heal lands for the caster's full max health (effect 0 is this spell's only heal).
        *heal = ctx.unit_max_health(caster);
    }
}

// ───────────────────────────── Shadowguard ─────────────────────────────

/// 28376 - Shadowguard (the triggered script-effect). Mapped by the firing Shadowguard-rank aura to
/// the rank-matched retaliation spell (28377-28382). upstream: `Shadowguard::OnEffectExecute`
/// (`switch (GetTriggeredByAuraSpellInfo()->Id)`).
pub struct Shadowguard;

/// The `(Shadowguard rank aura → retaliation spell)` table. upstream: the `case` arms
/// (18137→28377, 19308→28378, …, 19312→28382).
const SHADOWGUARD_RANKS: &[(u32, u32)] = &[
    (18137, 28377),
    (19308, 28378),
    (19309, 28379),
    (19310, 28380),
    (19311, 28381),
    (19312, 28382),
];

impl Shadowguard {
    /// The retaliation spell the firing Shadowguard rank unleashes. upstream's `default` arm folds an
    /// unknown rank onto rank 1 (28377); a non-triggered cast (`0`) yields nothing. upstream: the
    /// `switch` with a rank-1 `default`.
    fn trigger_for(rank: u32) -> u32 {
        if rank == 0 {
            return 0;
        }
        SHADOWGUARD_RANKS
            .iter()
            .find_map(|&(r, trigger)| (r == rank).then_some(trigger))
            // upstream `default: case 18137` — an unrecognised rank falls back to rank 1.
            .unwrap_or(28377)
    }
}

impl SpellScript for Shadowguard {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: OnEffectExecute — bail unless an aura triggered this cast.
        let rank = ctx.triggered_by_aura_spell();
        if rank == 0 {
            return;
        }
        let trigger = Self::trigger_for(rank);
        // upstream: `GetCaster()->CastSpell(GetUnitTarget(), spellId, TRIGGERED_IGNORE_GCD |
        // TRIGGERED_IGNORE_CURRENT_CASTED_SPELL)` — the priest strikes back at the attacker (the
        // spell's unit target) with an untriggered cast
        // (classic/src/game/Spells/Scripts/Scripting/ClassScripts/Priest.cpp :76).
        let victim = ctx.me();
        ctx.cast_with_partial_trigger_flags(
            caster,
            Some(victim),
            trigger,
            partial_trigger_flag::IGNORE_GCD | partial_trigger_flag::IGNORE_CURRENT_CASTED_SPELL,
        );
    }
}

// ───────────────────────────── Blackout ─────────────────────────────

/// upstream: `Blackout::OnCheckProc` (aura 15326) — Blackout never procs from a heal, nor from a
/// no-damage hit by a spell that is not itself a periodic-damage spell.
pub struct Blackout;

/// Whether a proc may fire Blackout. upstream: the negation of
/// `isHeal || (!damage && spellInfo && !IsSpellHaveAura(SPELL_AURA_PERIODIC_DAMAGE))`.
fn blackout_proc_allowed(
    is_heal: bool,
    dealt_damage: bool,
    trigger_has_periodic_damage: bool,
) -> bool {
    if is_heal {
        return false;
    }
    // A no-damage hit only procs when the triggering spell is a DoT (its periodic ticks are the
    // "damage" the talent stuns on).
    dealt_damage || trigger_has_periodic_damage
}

impl AuraScript for Blackout {
    fn check_proc(&self, _ctx: &ScriptCtx<'_>, _other: ObjectGuid, info: ProcInfo) -> bool {
        blackout_proc_allowed(
            info.is_heal,
            info.dealt_damage,
            info.trigger_has_periodic_damage,
        )
    }
}

// ───────────────────────────── Holy Nova ─────────────────────────────

/// 15237 + ranks - Holy Nova. The damage cast fires its paired heal pulse ONCE, from the caster; the
/// heal spell (23455 & ranks, `TARGET_ALL_PARTY_AROUND_CASTER`) resolves its own party targets. One
/// instance is bound per rank, carrying that rank's heal spell. upstream: the single
/// `AddTriggeredSpell` in `Spell::cast` (15237→23455, …) — one triggered cast, not one-per-enemy —
/// cast by `Spell::CastTriggerSpells` from `Spell::finish`, once the nova's effects have landed.
pub struct HolyNova {
    /// This rank's paired heal spell. upstream: the rank's `AddTriggeredSpell(...)` argument.
    heal: u32,
}

impl SpellScript for HolyNova {
    fn on_successful_finish(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // Fire the heal ONCE from the caster. The damage spell (15237) carries no heal effect; the
        // heal is entirely the triggered 23455, whose `TARGET_ALL_PARTY_AROUND_CASTER` targeting
        // re-resolves the party. Casting it per damage-target healed the party N times (once per
        // enemy swept) and — fatally — not at all when no enemy was in range, breaking Holy Nova's
        // defensive/no-enemy use.
        // `Spell::finish(true)` runs `CastTriggerSpells` right after `OnSuccessfulFinish` (only a
        // player's combo-point clear sits between), after every effect of the nova has landed —
        // not from `Spell::cast`, where the list is only collected. Every rank is an instant
        // (`CastingTimeIndex` 1), so it never reaches the bar-finish path, which collects nothing.
        // `CastTriggerSpells` starts the heal on the original cast's targets
        // (`SpellStart(&m_targets)`): the client's caster-centred nova names no unit, a cast that
        // named one hands it on.
        // upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3789-3790),
        // `Spell::CastTriggerSpells` (:4652-4658)
        ctx.cast_trigger_spell_on_cast_targets(caster, self.heal);
    }
}

// ───────────────────────────── Power Word: Shield ─────────────────────────────

/// 6788 - Weakened Soul. The debuff Power Word: Shield leaves on its target, blocking a re-shield
/// until it fades. upstream: `AddPrecastSpell(6788)`.
const SPELL_WEAKENED_SOUL: u32 = 6788;

/// 17 + ranks - Power Word: Shield. Applies Weakened Soul (6788) to the shielded target. In the
/// reference this is an engine pre-cast (`AddPrecastSpell(6788)` gated on the
/// `SPELLFAMILY_PRIEST | 0x1` family flag); the vanilla `spell_template` carries no trigger for it,
/// so it is applied here on cast. upstream: the `AddPrecastSpell(6788)` arm of `Spell::cast`.
pub struct PowerWordShield;

impl SpellScript for PowerWordShield {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // `ctx.me()` is the shielded unit. The Weakened Soul debuff is the caster's. upstream: the
        // pre-cast lands 6788 on the shield's target.
        let target = ctx.me();
        if target.is_empty() {
            return;
        }
        // `CastPreCastSpells(target)` → `m_caster->CastSpell(target, …)`: a self-shield names the
        // priest himself.
        if target == caster {
            ctx.creature_cast_triggered_at_self(caster, SPELL_WEAKENED_SOUL);
        } else {
            ctx.creature_cast_triggered(caster, target, SPELL_WEAKENED_SOUL);
        }
    }
}

/// Registers this class's spell/aura scripts by spell id. upstream: `LoadPriestScripts`.
///
/// Dispel Magic (527/988) is its whole script just an `OnInit` that lowers the helpful-threat
/// coefficient to 0.5; that lives as a static lookup in the engine's threat path
/// (`helpful_threat_coefficient`), so there is no spell binding to make here.
pub fn register(registry: &mut ScriptRegistry) {
    registry.bind_spell(10_060, Box::new(PowerInfusion));
    registry.bind_aura(15_326, Box::new(Blackout));
    registry.bind_spell(27_827, Box::new(SpiritOfRedemptionHeal));
    registry.bind_spell(28_376, Box::new(Shadowguard));

    // Holy Nova — each damage rank casts its rank-matched heal pulse onto every swept unit.
    // upstream: the `AddTriggeredSpell` table (15237→23455, 15430→23458, 15431→23459, 27799→27803,
    // 27800→27804, 27801→27805, 25331→25329).
    for &(damage, heal) in HOLY_NOVA_RANKS {
        registry.bind_spell(damage, Box::new(HolyNova { heal }));
    }

    // Power Word: Shield (every rank) applies Weakened Soul (6788) on cast. upstream: the
    // `AddPrecastSpell(6788)` pre-cast.
    for &rank in WEAKENED_SOUL_PRECASTERS {
        registry.bind_spell(rank, Box::new(PowerWordShield));
    }

    // The `RegisterSpellScript` half. `HolyNova` and `PowerWordShield` get no name — upstream has
    // no `ScriptName` for either (they are `AddTriggeredSpell`/`AddPrecastSpell` tables). Blackout
    // only ever had its rank-5 id bound here; the `spell_blackout` rows put the proc guard on ranks
    // 1-4 (15268/15323/15324/15325) as well, which is what upstream binds.
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    registry.bind_spell_name("spell_power_infusion", Box::new(PowerInfusion));
    registry.bind_aura_name("spell_blackout", Box::new(Blackout));
    registry.bind_spell_name(
        "spell_spirit_of_redemption_heal",
        Box::new(SpiritOfRedemptionHeal),
    );
    registry.bind_spell_name("spell_shadowguard", Box::new(Shadowguard));
}

/// Every 1.12 spell the Weakened Soul pre-cast rides. Upstream does not name ranks: it keys on
/// `SpellFamilyName == SPELLFAMILY_PRIEST && SpellFamilyFlags & 0x1`, which the live
/// `spell_template` satisfies for the ten player Power Word: Shield ranks, the NPC copy 27607
/// (Va'jashni in Naxxramas — without this she shields without ever taking Weakened Soul), and
/// 27779 "Divine Protection", the 350-point school-absorb shield that the 27778 proc casts. It is
/// a Power Word: Shield in every sense the engine reads (aura 69, `SPELLFAMILY_PRIEST`, family flag
/// `0x1`, the mask vMaNGOS's `CF_PRIEST_POWER_WORD_SHIELD` checks also key on), so it lands 6788
/// on its target like any other shield.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (the `SPELLFAMILY_PRIEST`
/// `AddPrecastSpell(6788)` arm, :3224-3228)
const WEAKENED_SOUL_PRECASTERS: &[u32] = &[
    17, 592, 600, 3747, 6065, 6066, 10_898, 10_899, 10_900, 10_901, 27_607, 27_779,
];

/// The Holy Nova `(damage rank → paired heal)` table. upstream: the `AddTriggeredSpell` switch in
/// `Spell::cast`.
const HOLY_NOVA_RANKS: &[(u32, u32)] = &[
    (15_237, 23_455),
    (15_430, 23_458),
    (15_431, 23_459),
    (27_799, 27_803),
    (27_800, 27_804),
    (27_801, 27_805),
    (25_331, 25_329),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blackout_never_procs_from_a_heal() {
        assert!(!blackout_proc_allowed(true, true, false));
    }

    #[test]
    fn blackout_procs_from_a_damaging_hit() {
        assert!(blackout_proc_allowed(false, true, false));
    }

    #[test]
    fn blackout_procs_from_a_dot_even_without_direct_damage() {
        assert!(blackout_proc_allowed(false, false, true));
    }

    #[test]
    fn blackout_skips_a_no_damage_non_dot_hit() {
        assert!(!blackout_proc_allowed(false, false, false));
    }

    #[test]
    fn shadowguard_maps_each_rank_to_its_retaliation() {
        assert_eq!(Shadowguard::trigger_for(18137), 28377);
        assert_eq!(Shadowguard::trigger_for(19312), 28382);
    }

    #[test]
    fn shadowguard_folds_an_unknown_rank_onto_rank_one() {
        // upstream's `default: case 18137` — an unrecognised firing rank uses the rank-1 spell.
        assert_eq!(Shadowguard::trigger_for(99999), 28377);
    }

    #[test]
    fn shadowguard_ignores_a_non_triggered_cast() {
        assert_eq!(Shadowguard::trigger_for(0), 0);
    }

    #[test]
    fn holy_nova_pairs_each_damage_rank_with_its_heal() {
        // The rank-1 and rank-7 pairings, straight from the upstream `AddTriggeredSpell` switch.
        assert_eq!(
            HOLY_NOVA_RANKS.iter().find(|&&(d, _)| d == 15_237),
            Some(&(15_237, 23_455))
        );
        assert_eq!(
            HOLY_NOVA_RANKS.iter().find(|&&(d, _)| d == 25_331),
            Some(&(25_331, 25_329))
        );
    }

    /// Holy Nova's heal pulse starts on the damage cast's own `SpellCastTargets`: a nova cast
    /// naming a unit hands that unit on (`TARGET_FLAG_UNIT`), while the client's caster-centred
    /// cast, which names none, starts the heal naming none.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CastTriggerSpells` (:4652-4658,
    /// `spell->SpellStart(&m_targets)`)
    #[tokio::test]
    async fn holy_novas_heal_starts_on_the_novas_own_targets() {
        use world_core::spells::SpellTemplate;
        use world_core::world::testkit::ScriptHarness;
        /// `TARGET_FLAG_UNIT`.
        const TARGET_FLAG_UNIT: u16 = 0x2;
        let caster_aura = |id: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            // `SPELL_EFFECT_APPLY_AURA` / `TARGET_UNIT_CASTER` / `SPELL_AURA_DUMMY`, with a visual
            // so its `SMSG_SPELL_GO` is sent.
            spell.effect = [6, 0, 0];
            spell.implicit_target_a = [1, 0, 0];
            spell.apply_aura = [4, 0, 0];
            spell.spell_visual = 1;
            spell
        };
        let mut map = ScriptHarness::new()
            .with_spells([caster_aura(15_237), caster_aura(23_455)])
            .with_spell_scripts([(
                15_237,
                Box::new(HolyNova { heal: 23_455 }) as Box<dyn world_core::scripts::SpellScript>,
            )]);
        let observer = map.spawn_player();
        let priest = map.spawn_creature(1, |_| {});
        let friend = map.spawn_creature(2, |_| {});

        map.ctx(priest).cast_triggered(friend, 15_237);
        assert_eq!(
            map.spell_go_targets(observer, 23_455),
            vec![(priest.raw(), TARGET_FLAG_UNIT, Some(friend.raw()))],
            "the named unit is handed on"
        );

        map.ctx(priest).cast_triggered_untargeted(15_237);
        assert_eq!(
            map.spell_go_targets(observer, 23_455),
            vec![(priest.raw(), 0, None)],
            "a nova naming no unit starts a heal naming none"
        );
    }

    /// Holy Nova's heal pulse is cast from `Spell::finish`, after the nova's own effects have
    /// landed: when the heal goes off, the aura the nova applies to its caster is already there.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3789-3790,
    /// `CastTriggerSpells` after the effects of `Spell::cast`)
    #[tokio::test]
    async fn holy_novas_heal_fires_after_the_novas_effects_land() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use world_core::spells::SpellTemplate;
        use world_core::world::testkit::ScriptHarness;
        /// Records whether the priest already carries the nova's aura when the heal goes off.
        struct Probe(Arc<AtomicBool>);
        impl SpellScript for Probe {
            fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
                self.0
                    .store(ctx.unit_has_aura(caster, 15_237), Ordering::SeqCst);
            }
        }
        let caster_aura = |id: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            // `SPELL_EFFECT_APPLY_AURA` / `TARGET_UNIT_CASTER` / `SPELL_AURA_DUMMY`, 10 s.
            spell.effect = [6, 0, 0];
            spell.implicit_target_a = [1, 0, 0];
            spell.apply_aura = [4, 0, 0];
            spell.duration_index = 1;
            spell
        };
        let seen = Arc::new(AtomicBool::new(false));
        let mut map = ScriptHarness::new()
            .with_spells([caster_aura(15_237), caster_aura(23_455)])
            .with_spell_scripts([
                (
                    15_237,
                    Box::new(HolyNova { heal: 23_455 })
                        as Box<dyn world_core::scripts::SpellScript>,
                ),
                (
                    23_455,
                    Box::new(Probe(Arc::clone(&seen))) as Box<dyn world_core::scripts::SpellScript>,
                ),
            ]);
        let priest = map.spawn_creature(1, |_| {});

        map.ctx(priest).cast_triggered_untargeted(15_237);

        assert!(
            seen.load(Ordering::SeqCst),
            "the heal pulse went off before the nova's own aura landed"
        );
    }

    #[test]
    fn power_word_shield_uses_the_canonical_weakened_soul_id() {
        assert_eq!(SPELL_WEAKENED_SOUL, 6788);
    }

    /// Upstream keys the Weakened Soul pre-cast on `SPELLFAMILY_PRIEST | 0x1`, not on a rank list,
    /// so the NPC copy 27607 (Va'jashni in Naxxramas) and the 27779 Divine Protection shield are covered too.
    /// Without 27607 she shields without ever applying Weakened Soul.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3224-3228)
    #[test]
    fn the_weakened_soul_precast_covers_every_family_flag_carrier() {
        // The ten player ranks.
        for rank in [
            17, 592, 600, 3747, 6065, 6066, 10_898, 10_899, 10_900, 10_901,
        ] {
            assert!(
                WEAKENED_SOUL_PRECASTERS.contains(&rank),
                "player rank {rank} takes the pre-cast"
            );
        }
        assert!(
            WEAKENED_SOUL_PRECASTERS.contains(&27_607),
            "the NPC copy 27607 carries family 6 flag 0x1 and must take Weakened Soul too"
        );
        assert!(
            WEAKENED_SOUL_PRECASTERS.contains(&27_779),
            "27779 carries the same family flag, so it lands 6788 too"
        );
    }
}
