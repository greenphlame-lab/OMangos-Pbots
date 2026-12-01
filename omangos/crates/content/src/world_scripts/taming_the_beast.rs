//! The hunter *Taming the Beast* quest chain (quests 6061–6064, 6082–6088, 6101–6102): the two
//! halves of the twelve taming-rod scripts.
//!
//! A level-10 hunter is handed a **Taming Rod** (items 15908/15911/15913–15917/15919–15923). Using
//! it channels the rod's own `Tame <Beast>` spell (19548, 19674, 19687–19689, 19692–19694,
//! 19696–19697, 19699–19700) at the named beast: a `SPELL_EFFECT_THREAT` to pull it plus a
//! `SPELL_AURA_DUMMY` that rides the 20 s channel. When that dummy comes off:
//!
//! 1. [`QuestTameRodChannel`] — the hunter casts the *paired* quest-tame spell (19597, 19676–19686)
//!    at the beast. That spell charms it, fires `SPELL_EFFECT_QUEST_COMPLETE` on the hunter for the
//!    matching *Taming the Beast* quest, and carries a periodic despawn trigger.
//!    upstream: `Aura::HandleAuraDummy`'s AT-REMOVE `IsQuestTameSpell` arm (the twelve-case
//!    `finalSpellId` switch), not a named script — expressed here as an `AuraScript` because that is
//!    the port's dummy-aura removal surface.
//! 2. [`TamingPetRodAura`] — bound to those twelve paired spells: on apply the charmed beast heels
//!    at the hunter's side, and when the charm runs its course the beast is force-despawned.
//!    upstream: `TamingPetRodAura` (`RegisterSpellScript("spell_taming_pet_rod")`), bound by
//!    `sql/scriptdev2/spell.sql` to exactly those twelve ids.
//!
//! Engine reach, measured rather than assumed: the twelve rods (items with `spelltrigger` "on use"),
//! the twelve quests, `Spell::EffectQuestComplete` and `SPELL_AURA_MOD_CHARM` all exist in the port,
//! so the chain has every piece except one — the port dispatches `AuraScript::on_remove` from the
//! natural-expiry sweep and the death path only, never from `aura_state::remove_aura`, which is what
//! `MapState::stop_spell_channel` calls when a channel completes. The reference's arm hangs off
//! `Aura::HandleAuraDummy`, which runs on *every* removal mode including the channel's own
//! `SendChannelUpdate(0)` teardown, so [`QuestTameRodChannel`] fires here only when the beast's dummy
//! aura outlives its channel and expires on its own clock. Closing that needs a world-core hook
//! (an explicit-removal `on_remove` dispatch carrying a distinct `AURA_REMOVE_BY_DEFAULT` mode —
//! distinct because [`TamingPetRodAura`] must keep despawning on expiry *only*), which is not this
//! module's to add.
//!
//! upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Hunter.cpp [`TamingPetRodAura`]
//! + classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy`
//! + classic/src/game/Spells/Spell.cpp [`IsQuestTameSpell`].

use shared::ObjectGuid;
use world_core::scripts::{AuraRemoveMode, AuraScript};
use world_core::world::ScriptCtx;

/// Rod-channel spell → the quest-tame spell the hunter casts when the channel's dummy aura leaves
/// the beast, in the reference's case order.
///
/// upstream: `Aura::HandleAuraDummy`'s `switch (GetId())` `finalSpellId` table.
pub const QUEST_TAME_PAIRS: [(u32, u32); 12] = [
    (19_548, 19_597), // Ice Claw Bear
    (19_674, 19_677), // Large Crag Boar
    (19_687, 19_676), // Snow Leopard
    (19_688, 19_678), // Adult Plainstrider
    (19_689, 19_679), // Prairie Stalker
    (19_692, 19_680), // Swoop
    (19_693, 19_684), // Webwood Lurker
    (19_694, 19_681), // Dire Mottled Boar
    (19_696, 19_682), // Surf Crawler
    (19_697, 19_683), // Armored Scorpid
    (19_699, 19_685), // Nightsaber Stalker
    (19_700, 19_686), // Strigid Screecher
];

/// Whether the rod channel hands over to its paired quest-tame spell as the dummy aura leaves.
///
/// The reference reads `IsQuestTameSpell(GetId()) && target->IsAlive()` and then bails on a missing
/// or dead caster — a beast that died mid-channel, or a hunter who did, gets nothing. The arm sits
/// ahead of the reference's remove-mode switch, so *how* the aura left does not matter; a holder
/// that left by dying is already excluded by the alive check.
///
/// upstream: the `IsQuestTameSpell(GetId()) && target->IsAlive()` gate plus
/// `if (!caster || !caster->IsAlive()) return;`.
#[must_use]
pub fn rod_channel_hands_over(
    mode: AuraRemoveMode,
    target_alive: bool,
    caster_alive: bool,
) -> bool {
    mode != AuraRemoveMode::Death && target_alive && caster_alive
}

/// Whether the charmed beast heels at the hunter as the quest-tame aura lands: only a creature
/// holder follows, and only a player caster is worth following.
///
/// upstream: `TamingPetRodAura::OnApply`'s `if (!target->IsCreature()) return;` and
/// `if (caster && caster->IsPlayer())`.
#[must_use]
pub const fn taming_rod_aura_follows(target_is_creature: bool, caster_is_player: bool) -> bool {
    target_is_creature && caster_is_player
}

/// Whether the beast is force-despawned as the quest-tame aura leaves: only a creature holder can
/// despawn, and only a charm that ran its full course takes the beast with it — one broken off
/// early (the holder died, a dispel) leaves the beast standing.
///
/// upstream: `TamingPetRodAura::OnApply`'s else-branch `if (aura->GetRemoveMode() ==
/// AURA_REMOVE_BY_EXPIRE) creature->ForcedDespawn();`.
#[must_use]
pub fn taming_rod_aura_despawns(target_is_creature: bool, mode: AuraRemoveMode) -> bool {
    target_is_creature && mode == AuraRemoveMode::Expire
}

/// One taming rod's channel (19548, 19674, 19687–19689, 19692–19694, 19696–19697, 19699–19700): the
/// `SPELL_AURA_DUMMY` that rides the 20 s channel on the beast. When it comes off with both hunter
/// and beast alive, the hunter casts the paired quest-tame spell at the beast — the cast that
/// charms it and credits the quest.
///
/// upstream: `Aura::HandleAuraDummy`'s AT-REMOVE `IsQuestTameSpell` arm.
pub struct QuestTameRodChannel {
    /// The paired quest-tame spell this rod hands over to, or `0` for a rod the table does not
    /// name. upstream: `finalSpellId`.
    final_spell: u32,
}

impl QuestTameRodChannel {
    /// The channel script for `rod_spell`, resolved through [`QUEST_TAME_PAIRS`] so the pairing has
    /// one home. An id the table does not name leaves `final_spell` at `0` and the hand-over never
    /// fires. upstream: the `switch (GetId())` defaulting `finalSpellId = 0`.
    #[must_use]
    pub fn for_rod(rod_spell: u32) -> Self {
        Self {
            final_spell: QUEST_TAME_PAIRS
                .iter()
                .find(|&&(rod, _)| rod == rod_spell)
                .map_or(0, |&(_, tame)| tame),
        }
    }
}

impl AuraScript for QuestTameRodChannel {
    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        caster: ObjectGuid,
        mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        // upstream: `if (finalSpellId)` — an unlisted rod casts nothing.
        if self.final_spell == 0 {
            return;
        }
        let beast = ctx.me();
        // An absent caster reads as the empty guid here, which is never alive — the reference's
        // `!caster` arm.
        if !rod_channel_hands_over(mode, ctx.unit_alive(beast), ctx.unit_alive(caster)) {
            return;
        }
        // upstream: `caster->CastSpell(target, finalSpellId, TRIGGERED_OLD_TRIGGERED, nullptr, this)`.
        ctx.creature_cast_triggered(caster, beast, self.final_spell);
    }
}

/// The quest-tame charm (19597, 19676–19686): while it holds, the beast heels at the hunter's side
/// like a pet; when it runs out the beast is force-despawned rather than left standing charmed.
///
/// upstream: `TamingPetRodAura` (`spell_taming_pet_rod`).
pub struct TamingPetRodAura;

impl AuraScript for TamingPetRodAura {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, _eff_index: usize) {
        let beast = ctx.me();
        if !taming_rod_aura_follows(beast.is_any_creature(), caster.is_player()) {
            return;
        }
        // upstream: `creature->GetMotionMaster()->MoveFollow(caster, PET_FOLLOW_DIST,
        // PET_FOLLOW_ANGLE)` — which is exactly the heel offset `ScriptCtx::follow` uses.
        ctx.follow(caster);
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        let beast = ctx.me();
        if !taming_rod_aura_despawns(beast.is_any_creature(), mode) {
            return;
        }
        // upstream: `creature->ForcedDespawn()`.
        ctx.despawn();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        QUEST_TAME_PAIRS, QuestTameRodChannel, rod_channel_hands_over, taming_rod_aura_despawns,
        taming_rod_aura_follows,
    };
    use world_core::scripts::AuraRemoveMode;

    #[test]
    fn quest_tame_pairs_match_the_upstream_switch() {
        // upstream: `Aura::HandleAuraDummy`'s twelve `case <rod>: finalSpellId = <tame>;` lines.
        // A crossed pair would credit the wrong quest and charm the beast with another zone's spell.
        assert_eq!(
            QUEST_TAME_PAIRS,
            [
                (19_548, 19_597),
                (19_674, 19_677),
                (19_687, 19_676),
                (19_688, 19_678),
                (19_689, 19_679),
                (19_692, 19_680),
                (19_693, 19_684),
                (19_694, 19_681),
                (19_696, 19_682),
                (19_697, 19_683),
                (19_699, 19_685),
                (19_700, 19_686),
            ]
        );
    }

    #[test]
    fn both_taming_families_are_bound_by_id() {
        // Without the registry rows neither half runs: the rod channel would fizzle out silently
        // (no quest credit) and the charm would leave a permanently charmed beast standing.
        let registry = crate::registry();
        for (rod, tame) in QUEST_TAME_PAIRS {
            assert!(
                registry.aura_script(rod).is_some(),
                "rod channel {rod} must carry QuestTameRodChannel",
            );
            assert!(
                registry.aura_script(tame).is_some(),
                "quest-tame spell {tame} must carry TamingPetRodAura",
            );
        }
    }

    #[test]
    fn each_rod_resolves_to_its_paired_quest_tame_spell() {
        // upstream: the `switch (GetId())` maps each rod to one `finalSpellId`.
        for (rod, tame) in QUEST_TAME_PAIRS {
            assert_eq!(
                QuestTameRodChannel::for_rod(rod).final_spell,
                tame,
                "rod {rod} must hand over to {tame}",
            );
        }
        // upstream: an id outside the switch leaves `finalSpellId = 0` and casts nothing — the
        // hunter's own Tame Beast (1515) shares the rod's threat + dummy-aura shape.
        assert_eq!(QuestTameRodChannel::for_rod(1_515).final_spell, 0);
    }

    #[test]
    fn the_rod_channel_hands_over_only_with_both_parties_alive() {
        // upstream: `IsQuestTameSpell(GetId()) && target->IsAlive()` then
        // `if (!caster || !caster->IsAlive()) return;`.
        assert!(rod_channel_hands_over(AuraRemoveMode::Expire, true, true));
        // A beast that died under the channel is never handed over.
        assert!(!rod_channel_hands_over(AuraRemoveMode::Expire, false, true));
        // Nor is one whose hunter died — and an absent caster reads as a dead one.
        assert!(!rod_channel_hands_over(AuraRemoveMode::Expire, true, false));
        // The holder dying carries the aura off; the alive check already excludes it.
        assert!(!rod_channel_hands_over(AuraRemoveMode::Death, true, true));
        // The arm sits ahead of the reference's remove-mode switch: a dispel still hands over.
        assert!(rod_channel_hands_over(AuraRemoveMode::Dispel, true, true));
    }

    #[test]
    fn only_a_player_gets_heeled_and_only_by_a_creature() {
        // upstream: `if (!target->IsCreature()) return;` + `if (caster && caster->IsPlayer())`.
        assert!(taming_rod_aura_follows(true, true));
        // A player holder (the charm landing somewhere it should not) never follows.
        assert!(!taming_rod_aura_follows(false, true));
        // Nor does the beast heel at a non-player caster.
        assert!(!taming_rod_aura_follows(true, false));
    }

    #[test]
    fn only_an_expired_charm_despawns_the_beast() {
        // upstream: `if (aura->GetRemoveMode() == AURA_REMOVE_BY_EXPIRE) creature->ForcedDespawn();`.
        assert!(taming_rod_aura_despawns(true, AuraRemoveMode::Expire));
        // A beast that died already left; force-despawning it would eat its corpse and loot.
        assert!(!taming_rod_aura_despawns(true, AuraRemoveMode::Death));
        // A dispelled charm frees the beast rather than deleting it.
        assert!(!taming_rod_aura_despawns(true, AuraRemoveMode::Dispel));
        // A non-creature holder is left alone entirely.
        assert!(!taming_rod_aura_despawns(false, AuraRemoveMode::Expire));
    }
}
