//! Blasted Lands: the Runes of the Defiler in the Tainted Scar — stepping on one while carrying the
//! Ward of the Defiler teleports the bearer to Razelikh, the last step of "You Are Rakh'likh, Demon".
//!
//! The rune's `pTrapSearching` item gate is bound in `lib.rs`'s `proximity_traps` table (see the
//! comment there for the 153203 spell-focus / 153204 linked-trap split); this module carries the
//! unrelated Fel Curse spell script from the same upstream file.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blasted_lands.cpp`
//! [`go_rune_of_the_defiler` trap search + `FelCurse`].

use shared::ObjectGuid;
use world_core::scripts::SpellScript;
use world_core::world::ScriptCtx;

/// The curse the rune triggers (a dummy that hands off the lasting hex). upstream: `FelCurse` /
/// the `12941` it casts.
const SPELL_FEL_CURSE_TRIGGER: u32 = 12_941;

/// upstream: `FelCurse` (spell 12938) — its dummy effect makes the struck unit cast the lasting
/// fel hex (12941) on itself.
pub struct FelCurse;

impl SpellScript for FelCurse {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // `ctx.me()` is the unit the rune struck.
        // upstream: `spell->GetUnitTarget()->CastSpell(nullptr, 12941, TRIGGERED_OLD_TRIGGERED)`.
        ctx.cast_triggered_untargeted(SPELL_FEL_CURSE_TRIGGER);
    }
}
