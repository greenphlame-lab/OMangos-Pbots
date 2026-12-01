//! Casting: `cast()` (the one path every spell leaf goes through) and its shapeshift-form gate.

use super::is_self_bot;
use super::qtrace;
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, World};

/// `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED` (bit 19) — a spell that names forms in `Stances`
/// yet stays castable outside them. 244 live 1.12 rows carry it (Renew, Thorns, Power Word:
/// Fortitude, Dispel Magic …), so a form filter that ignores it would refuse most priest and druid
/// buffs. upstream: classic/src/game/Spells/SpellDefines.h:121
/// `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED`.
pub(super) const SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED: u32 = 0x0008_0000;

/// Whether the bot's current shapeshift form is *known* to forbid `spell`, decided locally from the
/// spell's `Stances` / `StancesNot` masks without a cast attempt.
///
/// This is the rotation-side half of the server's `GetErrorAtShapeshiftedCast`. It is deliberately
/// a **conservative under-approximation**: it answers `true` only for the cases upstream refuses no
/// matter what `SpellShapeshiftForm.dbc` says, and `false` — "go ask the server" — for the rest.
/// So it never suppresses a cast the server would have taken, and the server stays the authority.
///
/// The three arms, in upstream's order:
///
/// * `StancesNot` names the current form → refused, always. (Tested first, so a form named by both
///   masks is refused.)
/// * `Stances` names the current form → admitted, always.
/// * Otherwise, if `Stances` is non-empty and the spell does **not** carry
///   `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED`, upstream refuses down *both* of its remaining
///   branches (`actAsShifted` or not), so the DBC form flags cannot change the answer and neither
///   can we. That arm is what keeps Maul out of cat form, Overpower out of defensive stance, and
///   Ambush out of the open.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetErrorAtShapeshiftedCast` (:389-433)
pub(super) fn form_forbids_cast<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    spell: SpellId,
) -> bool {
    let Some(info) = ctx.interface.get_spell_info(spell.raw()) else {
        // Unknown spell: the cast gate rejects it outright, and guessing here would only hide that.
        return false;
    };
    if info.stances == 0 && info.stances_not == 0 {
        // The overwhelming majority of spells. Skip the form read entirely.
        return false;
    }
    let form = ctx.self_shapeshift_form();
    // `convertEnumToFlag(form)`: bit `form - 1`, and the empty mask for "no form".
    let stance_mask = if form == 0 {
        0
    } else {
        1_u32.checked_shl(u32::from(form) - 1).unwrap_or(0)
    };
    if info.stances_not & stance_mask != 0 {
        return true;
    }
    if info.stances & stance_mask != 0 {
        return false;
    }
    info.stances != 0 && info.attributes_ex2 & SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED == 0
}

pub(crate) fn cast<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    spell: SpellId,
    target: u64,
) -> BtResult {
    // Down-rank to the highest rank of this spell the bot actually knows. Class rotations request a
    // fixed (usually max) rank; a leveling bot that hasn't trained that rank yet would otherwise fail
    // every cast (`knows=false`) and just auto-attack. Keeps the requested rank when known, so an
    // intentional exact-rank cast is unaffected. upstream: casting by name resolves the learned rank.
    let spell = ctx.interface.highest_known_rank(spell);
    // Don't interrupt an in-progress cast (e.g. Summon Demon, Hearthstone).
    if ctx.self_is_casting() {
        let name = ctx.spell_name(spell);
        ctx.monitor(format_args!(
            "CAST {name} on 0x{target:X}: SKIP (already casting spell={})",
            ctx.self_casting_spell_id(),
        ));
        if is_self_bot(ctx) {
            qtrace(ctx, "cast SKIP: already casting");
        }
        return BtResult::Failure;
    }
    if ctx.gcd_active() {
        // GCD is too spammy for chat/monitor - only log when explicitly asked.
        // DIAGNOSTIC: print the GCD remaining + the server clock. If `now` keeps
        // advancing but `rem` stays pinned near 1500, something re-arms the GCD
        // every tick; if `now` is frozen, the snapshot clock isn't advancing.
        if is_self_bot(ctx) {
            qtrace(
                ctx,
                &format!(
                    "cast SKIP: GCD active rem={}ms now={}",
                    ctx.timers.gcd_remaining_ms(ctx.server_time_ms),
                    ctx.server_time_ms,
                ),
            );
        }
        if ctx.tracing_decisions() {
            let rem = ctx.timers.gcd_remaining_ms(ctx.server_time_ms);
            ctx.why(format_args!("global cooldown ({rem}ms left)"));
        }
        return BtResult::Failure;
    }
    if ctx.timers.spell_on_cooldown(spell, ctx.server_time_ms) {
        let rem = ctx.timers.cooldown_remaining_ms(spell, ctx.server_time_ms);
        let name = ctx.spell_name(spell);
        ctx.monitor(format_args!(
            "CAST {name} on 0x{target:X}: CD ({rem}ms left)",
        ));
        return BtResult::Failure;
    }
    // The form/stance gate. Since `GetErrorAtShapeshiftedCast` was ported, the server refuses a
    // form ability cast out of its form — so a rotation that lists one unconditionally (a feral
    // druid's Maul, a warrior's Overpower, a rogue's Ambush) would re-attempt a refused cast every
    // tick for the whole fight. Deciding it here from the spell's own masks is one spell-info
    // lookup, and lets the priority Sel fall straight through to the next ability instead. The
    // spec trees already shift into their working form ahead of the rotation (bear/cat for feral,
    // battle/berserker/defensive for the three warrior specs), so this only suppresses the casts
    // that shifting cannot rescue.
    if form_forbids_cast(ctx, spell) {
        let name = ctx.spell_name(spell);
        let form = ctx.self_shapeshift_form();
        ctx.monitor(format_args!(
            "CAST {name} on 0x{target:X}: SKIP (form {form} forbids it)",
        ));
        return BtResult::Failure;
    }
    // Don't even ATTEMPT a cast at a target we have no line of sight to. This is
    // the deadlock that pinned bots in place (e.g. stuck inside a house staring
    // at a mob outside): a cast-time spell calls StopMoving() server-side BEFORE
    // the LOS check rejects it, so the rotation's per-tick cast attempt kept
    // cancelling the positioning's walk-to-LOS — the bot could never close the
    // gap. Skipping here lets it WALK to line of sight, then cast. (Self-casts
    // always have LOS to self, so they're unaffected.)
    if target != ctx.bot_handle && !ctx.interface.has_los(target) {
        return ctx.fail_why(format_args!("no line of sight to 0x{target:X}"));
    }
    // The authoritative caster-side readiness gate. `BotTimers` is only a cache and cannot stand in
    // for it: bot decision runs against a read-only snapshot of the map, where `cast_spell` merely
    // RECORDS the cast as an intent for the apply phase and returns `true` unconditionally — so the
    // post-cast `spell_cooldown_ms` read that used to arm the cache saw the map as it was *before*
    // the cast and always answered 0, which `set_cooldown` then discarded. With nothing arming the
    // cache, a 2- or 5-minute ability was re-picked every tick for the whole fight; and because
    // `boost()` is the first child of every class combat `Sel!`, that Success short-circuited the
    // entire rotation below it (mages never cast a damage spell, warriors never took a stance).
    // Asking the map directly is exactly what a real client's cooldown sweep does, and it is the
    // same subset of `Spell::CheckCast` the cast itself re-runs on apply, so the two cannot drift.
    // upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady`, as the reference's
    // `SpellNoCooldownTrigger` / `PlayerbotAI::CanCastSpell` consult it before queueing an action.
    if !ctx.interface.can_cast(spell, target) {
        let rem = ctx.interface.spell_cooldown_ms(spell);
        let name = ctx.spell_name(spell);
        if rem > 0 {
            // Cache it so the cheap local check short-circuits the next ticks of this cooldown.
            ctx.timers.set_cooldown(spell, rem, ctx.server_time_ms);
            ctx.monitor(format_args!(
                "CAST {name} on 0x{target:X}: CD ({rem}ms left)",
            ));
        } else if ctx.interface.cast_recently_refused(spell) {
            ctx.monitor(format_args!(
                "CAST {name} on 0x{target:X}: SKIP (the server refused it last time — held)",
            ));
        } else {
            ctx.monitor(format_args!(
                "CAST {name} on 0x{target:X}: SKIP (not castable: target / range / LoS / power / reagents)",
            ));
        }
        return BtResult::Failure;
    }
    if ctx.interface.cast_spell(spell, target) {
        ctx.note_spell_cast(spell);
        let name = ctx.spell_name(spell);
        ctx.monitor(format_args!("CAST {name} on 0x{target:X}: OK"));
        // DIAGNOSTIC: prove a cast was actually SENT (cast_spell returned true)
        // and which spell armed the GCD. If we see this for Frostbolt but the
        // next tick's snapshot is_casting=false, the cast isn't persisting
        // server-side (started then cancelled, or it's instant).
        if is_self_bot(ctx) {
            qtrace(
                ctx,
                &format!("cast {name} SENT (gcd armed, now={})", ctx.server_time_ms),
            );
        }
        BtResult::Success
    } else {
        let dist = ctx.interface.unit_distance(target);
        let moving = ctx.self_is_moving();
        let name = ctx.spell_name(spell);
        // `can_cast` passed just above, so what refused the cast is one of the `Spell::CheckCast`
        // gates the brain's pre-check does not model: a cast-time spell while moving, silence /
        // pacify / stun, an aura-state or target-state requirement, a talent-priced cost. (Not
        // range, line of sight, mana, reagents, form or cooldowns — `can_cast` covers those, so the
        // old "no known rank / range / mana / stance" and "GCD / facing" labels named exactly the
        // causes this branch cannot have; the cast also turns the bot to a facing-required target
        // itself.) A host that records casts as intents never reaches this branch: it learns the
        // same refusal a tick later, through the cast outcome that holds the spell off.
        let reason = "refused by CheckCast (moving / crowd-controlled / aura or target state)";
        ctx.monitor(format_args!(
            "CAST {name} on 0x{target:X}: FAIL ({reason}) dist={dist:.1}y moving={moving}",
        ));
        if is_self_bot(ctx) {
            crate::log_trace!(
                "[QTrace][SELF] cast {name} FAIL: {reason} (dist={dist:.0} mov={moving})"
            );
        }
        BtResult::Failure
    }
}
