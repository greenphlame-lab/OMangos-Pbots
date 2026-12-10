use crate::{Sel, Seq};
/// Frost Mage behavior tree (Classic / Vanilla).
///
/// Priority: Ice Block → Evocation → Counterspell → Frost Nova → turn + Blink
///   → Cone of Cold (on frozen target) → Fire Blast execute → Frostbolt
use crate::{
    data::spells::vanilla::mage::{
        BLINK, BLIZZARD, CONE_OF_COLD, COUNTERSPELL, EVOCATION, FIRE_BLAST, FIREBALL, FROST_NOVA,
        FROSTBOLT, ICE_BLOCK,
    },
    engine::aura_helpers::FROST_NOVA_RANKS,
    engine::bt::{
        BehaviorLeaf,
        Bt::{
            self, CastAoEOnTarget, CastOnSelf, CastOnTarget, Cmp, HasFocusTarget, InCombat,
            TargetIsCasting,
        },
        Op::{AtLeast, Below},
        Resource::{AoeClusterCount, SelfHealthPct, SelfManaPct, TargetDistance, TargetHealthPct},
    },
    engine::bt_nodes::BtResult,
    engine::context::TickContext,
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::World;

/// How far a mage backs off a Frost Nova-rooted mob before it plants and casts again. Frostbolt
/// reaches 30y; 15y leaves two casts (the second slowed by the chill) before the mob is back.
const KITE_RANGE: f32 = 15.0;
/// [`KITE_RANGE`] in whole yards, for the `TargetDistance` comparison, derived so the two never
/// drift apart.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "KITE_RANGE is a small positive whole number of yards"
)]
const KITE_RANGE_YARDS: u32 = KITE_RANGE as u32;

/// True only when Blink is actually castable right now (learned, off cooldown, enough mana, not
/// stunned/silenced/on GCD). Checking `KnowsSpell(BLINK)` alone let `FaceAwayFromTarget` spin the
/// mage 180° away every tick while Blink was on its 15 s cooldown, twitching in place instead of
/// casting Frostbolt.
fn blink_ready<W: World + 'static>() -> Bt<W> {
    Bt::Custom(BehaviorLeaf {
        label: "BlinkReady",
        handler: |ctx: &mut TickContext<'_, W>| {
            if ctx.interface.can_cast(BLINK, ctx.bot_handle) {
                BtResult::Success
            } else {
                BtResult::Failure
            }
        },
        display_text: None,
    })
}

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

/// The frost leveling rotation. Exposed to the sibling spec modules because it
/// uses ONLY baseline mage spells (Frostbolt, Frost Nova, Cone of Cold, Blink,
/// Evocation, Counterspell, Blizzard, Fire Blast — no frost-talent-locked
/// spells), so every mage spec uses it while leveling. Per Icy Veins, all mages
/// level as frost: Frostbolt is the reliable single-target nuke at every level.
pub(super) fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (mage-wide list).
        super::boost(),
        // Positioning handled by the `position_ranged` behaviour.
        Seq!(Cmp(SelfHealthPct, Below(20)), CastOnSelf(ICE_BLOCK)),
        Seq!(
            // `InCombat` OR a deliberate focus target: a focus engagement (set
            // by a pull/attack command or the autonomous quest engage) opens
            // the offensive block pre-combat so the bot CASTS its opener
            // (Frostbolt) at a NEUTRAL quest mob to start the fight — without
            // this it stood at range holding a melee order it could never land.
            Sel!(InCombat, HasFocusTarget),
            Sel!(
                // Mana gem first when low — instant, off the GCD, used before channeling Evocation.
                Seq!(Cmp(SelfManaPct, Below(20)), Bt::UseManaGem),
                // Evocation: low mana, channeled — only when not moving.
                Seq!(
                    Cmp(SelfManaPct, Below(15)),
                    Bt::IsMoving.not(),
                    CastOnSelf(EVOCATION),
                ),
                // Interrupt.
                Seq!(TargetIsCasting, CastOnTarget(COUNTERSPELL)),
                // Enemy in melee — Frost Nova to root, then turn 180° and Blink
                // away. CRITICAL: the FaceAwayFromTarget→Blink escape is gated on
                // actually KNOWING Blink. Without that gate, a low-level mage
                // (no Frost Nova/Blink until 10) turned 180° away EVERY tick a
                // mob was within 5y — which cancelled its own Frostbolt and made
                // it spin helplessly in melee, never landing a nuke (the "won't
                // kill a mob, cancels the cast by turning the other way" bug).
                // FrostNova self-gates via CastOnTarget (skipped if unknown); the
                // turn must NOT fire unless the Blink that justifies it is usable.
                // With neither, this whole arm fails and the bot nukes at
                // point-blank (CB_CastSpell re-faces the target before casting).
                // 1. Root the mob in place (instant; fails if on CD / not
                //    learned → fall through).
                Seq!(Cmp(TargetDistance, Below(5)), CastOnTarget(FROST_NOVA)),
                // 2. Rooted → ESCAPE to real casting range, then DPS. The IDEAL
                //    is BLINK (instant ~20y teleport) when we have it;
                //    otherwise RUN out to KITE_RANGE. This arm is gated on the
                //    distance to the rooted mob, NOT on "still in melee": the old
                //    `< 5y` gate dropped the run the moment the mage crossed 5y,
                //    so Frostbolt planted it at 5-8y and the mob was back in
                //    melee as the root broke (live Dec 10: 55% of mage combat
                //    samples within 5y, mages dying in 28 of 100 fights).
                Seq!(
                    Bt::target_has_any_rank(FROST_NOVA_RANKS),
                    Cmp(TargetDistance, Below(KITE_RANGE_YARDS)),
                    Sel!(
                        Seq!(
                            Cmp(TargetDistance, Below(5)),
                            blink_ready(),
                            Bt::FaceAwayFromTarget,
                            CastOnSelf(BLINK),
                        ),
                        Bt::KiteFromTarget(KITE_RANGE),
                    ),
                ),
                // 3. Mob in melee but Frost Nova on CD / not learned — if Blink
                //    is ready, blink out anyway; else nuke at point-blank.
                Seq!(
                    Cmp(TargetDistance, Below(5)),
                    blink_ready(),
                    Bt::FaceAwayFromTarget,
                    CastOnSelf(BLINK),
                ),
                // Cone of Cold on a rooted mob still in its 10y cone (only when the
                // kite above could not move us, e.g. no retreat spot).
                Seq!(
                    Bt::target_has_any_rank(FROST_NOVA_RANKS),
                    Cmp(TargetDistance, Below(10)),
                    CastOnSelf(CONE_OF_COLD),
                ),
                // AoE: Blizzard when 3+ attackers.
                Seq!(Cmp(AoeClusterCount, AtLeast(3)), CastAoEOnTarget(BLIZZARD)),
                // Instant execute.
                Seq!(Cmp(TargetHealthPct, Below(20)), CastOnTarget(FIRE_BLAST)),
                // Main nuke.
                CastOnTarget(FROSTBOLT),
                // Low-level fallback: a mage has Fireball from level 1 but
                // doesn't learn Frostbolt until level 4 (and no spec talents
                // below 10). Fireball keeps a low-level frost mage attacking
                // with a spell instead of flailing in melee. Downranks to the
                // known rank in CB_CastSpell.
                CastOnTarget(FIREBALL),
            ),
        ),
    )
}
