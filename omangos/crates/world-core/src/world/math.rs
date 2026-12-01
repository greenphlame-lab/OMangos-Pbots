//! Generic numeric and vitals helpers, relocated verbatim from [`super`](super).
//!
//! Pure module-scope free functions: signed/percent stat modifiers, reward-rate scaling,
//! spirit-based regen, health/percentage math, and the crowd-control flag word. Byte-identical
//! moves — bodies, doc comments, and `upstream:` provenance tags are carried unchanged.

/// The fog-of-war health pair to show: `(ceil(100·health/max), 100)`. A sliver of health rounds up
/// so it never reads as 0%; a zero `max` (uninitialized) is passed through as `(health, 0)`.
/// upstream: `Object::BuildValuesUpdate`'s `ceil((100.0 * value) / maxhealth)` health rewrite.
pub(crate) fn health_as_percent(health: u32, max: u32) -> (u32, u32) {
    if max == 0 {
        return (health, 0);
    }
    let percent = (u64::from(health) * 100).div_ceil(u64::from(max));
    (u32::try_from(percent).unwrap_or(100), 100)
}

/// Lossless on 64-bit; clamps the impossible 32-bit overflow.
pub(crate) fn usize_from_u64(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// Out-of-combat health regenerated per second from spirit, by class.
///
/// upstream: `Unit::OCTRegenHPPerSpirit`.
// Stats are two-digit values, far inside f32 precision.
#[expect(clippy::cast_precision_loss)]
pub(crate) fn health_per_spirit(class: u8, spirit: u32) -> f32 {
    let spirit = spirit as f32;
    match class {
        1 => spirit.mul_add(1.26, -22.6), // warrior
        2 => spirit * 0.25,               // paladin
        3 => spirit.mul_add(0.43, -5.5),  // hunter
        4 => spirit.mul_add(0.84, -13.0), // rogue
        5 => spirit.mul_add(0.15, 1.4),   // priest
        7 => spirit.mul_add(0.28, -3.6),  // shaman
        9 => spirit.mul_add(0.12, 1.5),   // warlock
        _ => spirit.mul_add(0.11, 1.0),   // mage, druid
    }
}

/// Mana regenerated per 2s regen tick from spirit, by class.
///
/// upstream: `Unit::OCTRegenMPPerSpirit` (the per-tick value; the reference halves it to per-second
/// and multiplies back by the 2s tick, which cancels out).
// Stats are two-digit values, far inside f32 precision.
#[expect(clippy::cast_precision_loss)]
pub(crate) fn mana_per_spirit(class: u8, spirit: u32) -> f32 {
    let spirit = spirit as f32;
    match class {
        5 | 8 => spirit / 4.0 + 12.5, // priest, mage
        7 => spirit / 5.0 + 17.0,     // shaman
        _ => spirit / 5.0 + 15.0,     // paladin, hunter, druid, warlock
    }
}

/// Spirit mana regenerated on one two-second player tick after aura 110 and the five-second-rule
/// interrupt fraction. Aura 110 scales the spirit base before aura 134 selects the fraction retained
/// during recent casting.
///
/// upstream: classic/src/game/Entities/StatSystem.cpp `Player::UpdateManaRegen` and
/// classic/src/game/Entities/Player.cpp `Player::Regenerate(POWER_MANA)`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "upstream stores the multiplier and resulting regeneration as float"
)]
pub(crate) fn player_mana_regen_tick(
    class: u8,
    spirit: u32,
    regen_mult: f64,
    flat_mp5: i32,
    recently_cast: bool,
    interrupt_pct: i32,
) -> f32 {
    let mut amount = mana_per_spirit(class, spirit).max(0.0) * regen_mult as f32;
    if recently_cast {
        amount *= interrupt_pct.clamp(0, 100) as f32 / 100.0;
    }
    // Aura 85 is stored as mana per five seconds. It is unaffected by the five-second rule and
    // joins this two-second tick before Rate.Mana scales the complete result.
    // upstream: classic/src/game/Entities/StatSystem.cpp `Player::UpdateManaRegen`.
    (amount + flat_mp5 as f32 * 2.0 / 5.0).max(0.0)
}

/// One fixed two-second player-health regeneration tick. Out of combat the health-percent auras
/// scale normal spirit regeneration; in combat aura 116 replaces that modifier with its allowed
/// fraction. Sitting scales either normal arm by 1.5, then the always-active flat aura 161 is added
/// per second and the complete rate is expanded to the two-second tick.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::RegenerateHealth`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "upstream computes these small bounded multipliers and percentages as float"
)]
pub(crate) fn player_health_regen_tick(
    spirit_per_second: f32,
    health_rate: f32,
    in_combat: bool,
    sitting: bool,
    out_of_combat_mult: f64,
    combat_allowed_pct: i32,
    combat_flat_per_second: i32,
) -> f32 {
    let has_normal_regen = !in_combat || combat_allowed_pct != 0;
    let mut per_second = if !has_normal_regen {
        0.0
    } else if in_combat {
        spirit_per_second * health_rate * combat_allowed_pct as f32 / 100.0
    } else {
        spirit_per_second * health_rate * out_of_combat_mult as f32
    };
    if has_normal_regen && sitting {
        per_second *= 1.5;
    }
    (per_second + combat_flat_per_second as f32).max(0.0) * 2.0
}

/// Truncates a small non-negative regen amount into the vitals' `u32`.
// Regen amounts are tiny bounded values, so the cast cannot truncate or lose sign.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn to_amount(value: f32) -> u32 {
    value.max(0.0) as u32
}

/// A small count as f32 (threat shares; far inside f32 precision).
#[expect(clippy::cast_precision_loss)]
pub(crate) fn to_f32_count(value: usize) -> f32 {
    value as f32
}

/// The stat bonus for max vitals (duplicated from entities to keep the load path private).
pub(crate) fn stat_bonus_local(stat: u32, per_point: u32) -> u32 {
    let base = stat.min(20);
    base + (stat - base) * per_point
}

/// `floor(cost * discount)`, mirroring the C++ `uint32(floor(price * fDiscountMod))` order
/// used at every reputation-discounted cost site (trainer, vendor, repair).
///
/// The product is taken in `f32`, exactly as the reference's `float fDiscountMod` arithmetic, so
/// the floored result is byte-identical (the f32 rounding of e.g. `0.9` matters — `⌊50 × 0.9f⌋`
/// is `44`, not `45`). The `f64` floor afterwards is exact for any `f32`.
///
/// upstream: `Player::GetReputationPriceDiscount` call sites.
pub(crate) fn floor_discount(cost: u32, discount: f32) -> u32 {
    // The discount is one of {1.0, 0.9}, so the result is non-negative and never exceeds `cost`;
    // `u32::MAX` is an unreachable saturation cap that keeps the cast total.
    #[expect(
        clippy::cast_precision_loss,
        reason = "matches the reference's float promotion of the uint32 price"
    )]
    let product = cost as f32 * discount;
    let discounted = f64::from(product).floor();
    if discounted >= f64::from(u32::MAX) {
        u32::MAX
    } else if discounted <= 0.0 {
        0
    } else {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "bounded to 0..=u32::MAX above and floored"
        )]
        let value = discounted as u32;
        value
    }
}

/// Applies a signed aura modifier to a base stat, clamping at zero.
pub(crate) fn add_mod(base: u32, modifier: i32) -> u32 {
    if modifier >= 0 {
        base + u32::try_from(modifier).unwrap_or(0)
    } else {
        base.saturating_sub(u32::try_from(-modifier).unwrap_or(0))
    }
}

/// Widens a small modifier total for the attack-power float math.
// Modifier totals are small bounded values, far inside f32 precision.
#[expect(clippy::cast_precision_loss)]
pub(crate) fn to_f32_mod(value: i32) -> f32 {
    value as f32
}

/// Applies a [`total_pct_product`] multiplier to a base value: `base × mult`, truncated toward
/// zero, with a non-positive product flooring the result to 0 (mirroring `GetModifierValue`
/// returning 0 for a `TOTAL_PCT` slot that has dropped to `<= 0`).
/// upstream: `Unit::GetTotalStatValue`/`GetTotalResistanceValue` (`* GetModifierValue(TOTAL_PCT)`).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the scaled stat/resistance value is a small, bounded amount floored at 0"
)]
pub(crate) fn pct_mult_mod(base: u32, mult: f64) -> u32 {
    if mult <= 0.0 {
        return 0;
    }
    let scaled = f64::from(base) * mult;
    if scaled > 0.0 { scaled as u32 } else { 0 }
}

/// The unit stat-modifier arithmetic, split from the aura lookups so it is unit-testable:
///   `value = (race_class + item_template) × base_pct`, then `+ enchant + flat`, then
///   `× total_pct`.
/// `base_pct` (the `MOD_PERCENT_STAT` 80 product) scales the created race/class base and item
/// template stats in `BASE_VALUE`; enchant stats and flat `MOD_STAT` (29) auras live in
/// `TOTAL_VALUE` and are not base-scaled. `total_pct` (`MOD_TOTAL_STAT_PERCENTAGE` 137) multiplies
/// the whole.
/// upstream: `Unit::GetTotalStatValue` (`BASE_VALUE × BASE_PCT + TOTAL_VALUE) × TOTAL_PCT`).
pub(crate) fn stat_chain(
    base_value: u32,
    enchant: u32,
    base_pct: f64,
    flat: i32,
    total_pct: f64,
) -> u32 {
    let total_value = add_mod(pct_mult_mod(base_value, base_pct) + enchant, flat);
    pct_mult_mod(total_value, total_pct)
}

/// Applies a `DoneTotalMod`/`TakenTotalMod` percent multiplier to an already-additive
/// damage/heal value, truncating toward zero and flooring at 0.
/// upstream: `(int32(pdamage) + DoneTotal*stack) * DoneTotalMod` (`tmpDamage > 0 ? … : 0`).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the scaled spell value is a small, bounded amount floored at 0"
)]
pub(crate) fn apply_total_mult(value: u32, mult: f64) -> u32 {
    let scaled = f64::from(value) * mult;
    if scaled > 0.0 { scaled as u32 } else { 0 }
}

/// Scales a base reward amount by a `mangosd.conf` rate multiplier, rounding to nearest.
/// upstream: the `* sWorld.getConfig(rate)` applied to XP/money/honor/reputation awards.
pub(crate) fn apply_rate(value: u32, rate: f32) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "reward amounts are small; round-to-nearest matches the C++ multiply"
    )]
    {
        (f64::from(value) * f64::from(rate)).round().max(0.0) as u32
    }
}

/// Whether `current`/`max` as a percentage falls within the inclusive `[min_pct, max_pct]` window
/// an `EVENT_T_*` percent event tests. A `max` of `0` (no pool) is never inside any window.
///
/// upstream: the `perc <= percentMax && perc >= percentMin` check the `EVENT_T_*` percent arms of
/// `CreatureEventAI::CheckEvent` share (HP, mana, target HP, target mana).
pub(crate) fn percent_in_window(current: u32, max: u32, max_pct: u32, min_pct: u32) -> bool {
    let Some(percent) = (current * 100).checked_div(max) else {
        return false;
    };
    percent <= max_pct && percent >= min_pct
}

/// Whether the `UNIT_FIELD_*` index `ACTION_T_SET_UNIT_FIELD` targets is writable: it must fall in
/// the unit field range `[OBJECT_END, UNIT_END)` — the reference rejects object-header and
/// out-of-range indices to protect integrity fields. upstream: CreatureEventAI.cpp
/// `ACTION_T_SET_UNIT_FIELD` (`field < OBJECT_END || field >= UNIT_END` → reject).
pub(crate) fn set_unit_field_writable(field: u32) -> bool {
    /// `OBJECT_END` — the first unit field. upstream: UpdateFields.h.
    const OBJECT_END: u32 = 6;
    /// `UNIT_END` — one past the last unit field (1.12.1). upstream: UpdateFields.h.
    const UNIT_END: u32 = 188;
    (OBJECT_END..UNIT_END).contains(&field)
}

/// The `UNIT_FIELD_FLAGS` bits this engine derives from crowd-control auras. `PREVENT_ANIM`
/// (`0x20000000`) rides along because it is derived the same way — from the presence of an aura,
/// here any aura whose spell carries `SPELL_ATTR_EX_PREVENTS_ANIM` — and so must be *stripped*
/// before the recompute for the clear to take. upstream: Unit.h
/// (`UNIT_FLAG_SILENCED`/`PACIFIED`/`STUNNED`/`CONFUSED`/`FLEEING`/`PREVENT_ANIM`).
pub(crate) const UNIT_CC_FLAGS: u32 =
    0x0000_2000 | 0x0002_0000 | 0x0004_0000 | 0x0040_0000 | 0x0080_0000 | 0x2000_0000;

/// Rebuilds a unit's flag word from its base flags and the `active` CC bit set: the CC bits this
/// engine owns are first stripped from `base` (so a clear actually removes the bit), then the
/// currently-active ones (a subset of [`UNIT_CC_FLAGS`]) are set. upstream: the
/// `ApplyModFlag(UNIT_FIELD_FLAGS, …)` calls in `Unit::SetStunned`/`SetConfused`/`SetFleeing`/
/// `HandleAuraModSilence`/`HandleAuraModPacify`.
pub(crate) fn cc_flag_word(base: u32, active: u32) -> u32 {
    (base & !UNIT_CC_FLAGS) | (active & UNIT_CC_FLAGS)
}

/// The effective health restored by a heal: the requested `heal` capped so the target never
/// exceeds `max` (overheal does not count). Healing threat draws on this gain, not the request.
///
/// upstream: `Unit::ModifyHealth` returns the clamped `gain`, which `Spell::EffectHeal` feeds to
/// `threatAssist` (`Spell.cpp:1253`).
pub(crate) fn heal_gain(before: u32, heal: u32, max: u32) -> u32 {
    (before + heal).min(max) - before
}

/// A unit's health as a percentage of its maximum on the 0–100 scale, `0.0` for a zero-max unit (an
/// uninitialised or visual creature) — the percent form item/area scripts gate on. upstream:
/// `Unit::GetHealthPercent` (`100.0f * GetHealth() / GetMaxHealth()`).
#[expect(
    clippy::cast_possible_truncation,
    reason = "a [0,100] health percentage fits f32 precision"
)]
pub(crate) fn health_percent(health: u32, max_health: u32) -> f32 {
    if max_health == 0 {
        0.0
    } else {
        (f64::from(health) / f64::from(max_health) * 100.0) as f32
    }
}

/// The holder's `UNIT_DYNAMIC_FLAGS` after Beast Lore (`SPELL_AURA_EMPATHY`) applies or fades: the
/// `UNIT_DYNFLAG_SPECIALINFO` bit is set on apply and cleared on remove only when no *other* empathy
/// aura still holds the unit (`other_remains`). Every other bit is preserved. upstream:
/// classic/src/game/Spells/SpellAuras.cpp [`Aura::HandleAuraEmpathy`] (`ApplyModUInt32Value`).
pub(crate) fn empathy_dynamic_flags(current: u32, apply: bool, other_remains: bool) -> u32 {
    /// `UNIT_DYNFLAG_SPECIALINFO`. upstream: SharedDefines.h `UnitDynFlags`.
    const UNIT_DYNFLAG_SPECIALINFO: u32 = 0x10;
    if apply {
        current | UNIT_DYNFLAG_SPECIALINFO
    } else if other_remains {
        current
    } else {
        current & !UNIT_DYNFLAG_SPECIALINFO
    }
}

/// Parse the leading ASCII digits of `s` as a `u32`, mirroring C++ `atoi` (stops at the first
/// non-digit; `0` when there is no leading number). Used for the guild GINFO member-cap hint.
pub(crate) fn atoi_leading_u32(s: &str) -> u32 {
    let digits: String = s
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().unwrap_or(0)
}

/// Whether a race id belongs to the Alliance (else Horde). upstream: `Player::TeamForRace`.
pub(crate) fn is_alliance_race(race: u8) -> bool {
    matches!(race, 1 | 3 | 4 | 7)
}

/// Splits a chat message into a plugin `(verb, args)` if it is a `.`-prefixed command — the form a
/// plugin's `#[command("verb")]` handles (e.g. `.boost`). Returns `None` for ordinary chat or an
/// escaped `..` message.
#[cfg(feature = "plugins")]
pub(crate) fn parse_plugin_command(message: &str) -> Option<(&str, &str)> {
    let line = message.strip_prefix('.')?;
    if line.starts_with('.') {
        return None;
    }
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let mut parts = line.splitn(2, char::is_whitespace);
    let verb = parts.next()?;
    let args = parts.next().unwrap_or("").trim();
    Some((verb, args))
}

/// The three world queries the front-leap walk makes, factored out so the walk itself is pure and
/// testable against a synthetic map. Each is one reference call:
///
/// * [`height_in_range`](Self::height_in_range) — `Map::GetHeightInRange(x, y, z&, maxSearchDist)`,
///   which returns the walkable surface only when it is within `maxSearchDist` of the probe and
///   leaves `z` alone otherwise. `None` is the reference's `false`.
/// * [`liquid_level`](Self::liquid_level) — `TerrainInfo::IsInWater(x, y, z, &liquidData)` plus the
///   `liquidData.level` it fills in. `None` is the reference's `false`.
/// * [`hit_position`](Self::hit_position) — `Map::GetHitPosition(from, to&, modifyDist)`, returning
///   the clamped stop point when the leg is blocked and `None` when it is clear.
///
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeightInRange` (:2850) / `Map::GetHitPosition`,
/// classic/src/game/Maps/GridMap.cpp `TerrainInfo::IsInWater` (:1122)
pub(crate) trait LeapProbe {
    /// The walkable surface at `(x, y)` within `max_search_dist` of `z`.
    fn height_in_range(&mut self, x: f32, y: f32, z: f32, max_search_dist: f32) -> Option<f32>;
    /// The liquid surface level at `(x, y, z)` when the probe is in liquid there.
    fn liquid_level(&mut self, x: f32, y: f32, z: f32) -> Option<f32>;
    /// Where a straight leg `from`→`to` first meets geometry, pulled back by `modify_dist`.
    fn hit_position(
        &mut self,
        from: (f32, f32, f32),
        to: (f32, f32, f32),
        modify_dist: f32,
    ) -> Option<(f32, f32, f32)>;
}

/// Walks a front-leap (Blink) `dist` yards along `orientation` from `from`, two yards at a time,
/// and returns where the leaper actually ends up.
///
/// Each step re-seats the probe on the ground (or on the liquid surface, `IN_OR_UNDER_LIQUID_RANGE`
/// below it), then rejects the step outright — leaving the leaper at the last good point — when any
/// of four things happen:
///
/// * neither a surface nor liquid can be found (the leaper would be leaping into nothing);
/// * the step crosses from dry land onto water whose surface is more than 2 yards off (a cliff edge
///   above a lake);
/// * a `GetHitPosition` cast 1.5 yards above the two points hits geometry (a wall);
/// * the step's rise is steeper than 50 degrees (a cliff face).
///
/// The `jumping` arm is upstream's "falling case", taken only when the caster has no ground within
/// 3 yards AND its last movement packet carried `MOVEFLAG_JUMPING`: a mid-air Blink drops 2 yards,
/// snaps onto liquid within 10 yards or ground within 10 yards, refuses a drop over 40 yards, and
/// otherwise clamps against a single `GetHitPosition` cast.
///
/// `nextZPointEstimation` starts at 1 yard and afterwards carries HALF the previous step's rise, so
/// the probe leads the slope it is already climbing — reproduced exactly, including that a leap of
/// zero length never enters the loop.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap`,
/// `TARGET_LOCATION_CASTER_FRONT_LEAP` (:1854-2007)
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the step count is `ceil(|dist| / 2)` over a spell radius — a small positive integer"
)]
// One sequential walk carried straight from the reference's own loop; the length is its four
// rejection arms, and splitting them would hide which comment belongs to which upstream line.
#[expect(clippy::too_many_lines)]
pub(crate) fn front_leap_destination<P: LeapProbe>(
    probe: &mut P,
    from: (f32, f32, f32),
    orientation: f32,
    dist: f32,
    jumping: bool,
) -> (f32, f32, f32) {
    /// "range to make player under liquid or on liquid surface from liquid level".
    const IN_OR_UNDER_LIQUID_RANGE: f32 = 0.8;
    /// "step length before next check slope/edge/water".
    const STEP: f32 = 2.0;
    /// "50(degree) max seem best value for walkable slope", in radians.
    const MAX_SLOPE_IN_RADIAN: f32 = 50.0 / 180.0 * std::f32::consts::PI;
    let (mut prev, mut next) = (from, from);
    // `float groundZ = prevPos.z;` — left untouched when the range probe fails.
    let ground_z = probe.height_in_range(prev.0, prev.1, prev.2, 3.0);
    if ground_z.is_none() && jumping {
        // The falling case: a Blink cast mid-air continues the fall rather than appearing to rise.
        next.0 = orientation.cos().mul_add(dist, prev.0);
        next.1 = orientation.sin().mul_add(dist, prev.1);
        next.2 = prev.2 - 2.0;
        if let Some(level) = probe.liquid_level(next.0, next.1, next.2) {
            if (next.2 - level).abs() < 10.0 {
                next.2 = level - IN_OR_UNDER_LIQUID_RANGE;
            }
        } else if let Some(ground) = probe.height_in_range(next.0, next.1, next.2, 10.0) {
            // "fix z to ground if near of it"
            next.2 = ground;
        }
        if (prev.2 - next.2).abs() > 40.0 {
            // "dont move too high - magical constant - might need verification"
            next = (prev.0, prev.1, prev.2 - 2.0);
        } else if let Some(clamped) = probe.hit_position(
            (prev.0, prev.1, prev.2 + 0.5),
            (next.0, next.1, next.2),
            -0.5,
        ) {
            next = clamped;
        }
        return next;
    }
    // "fix origin position if player was jumping and near of the ground but not in ground"
    if let Some(ground) = ground_z
        && (prev.2 - ground).abs() > 0.5
    {
        prev.2 = ground;
    }
    let mut is_prev_in_liquid = probe.liquid_level(prev.0, prev.1, prev.2).is_some();
    let mut next_z_point_estimation = 1.0_f32;
    let dest_x = orientation.cos().mul_add(dist, prev.0);
    let dest_y = orientation.sin().mul_add(dist, prev.1);
    let num_checks = (dist / STEP).abs().ceil() as u32;
    if num_checks == 0 {
        // `nextPos` never leaves its initial value when the loop body never runs.
        return prev;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "the step count is a small positive integer"
    )]
    let checks = num_checks as f32;
    let delta_x = (dest_x - prev.0) / checks;
    let delta_y = (dest_y - prev.1) / checks;
    for _ in 0..num_checks {
        // "compute next point average position"
        next.0 = prev.0 + delta_x;
        next.1 = prev.1 + delta_y;
        next.2 = prev.2 + next_z_point_estimation;
        let mut is_in_liquid = false;
        let mut is_in_liquid_tested = false;
        let mut is_on_ground = false;
        let mut liquid_level = 0.0_f32;
        // "try fix height for next position"
        if let Some(ground) = probe.height_in_range(next.0, next.1, next.2, 4.0) {
            next.2 = ground;
            is_on_ground = true; // "player is on ground"
        } else if let Some(level) = probe.liquid_level(next.0, next.1, next.2) {
            // "we cant so test if we are on water"
            liquid_level = level;
            is_in_liquid = true;
            is_in_liquid_tested = true;
        } else {
            // "not in water and cannot get correct height, maybe flying?"
            next = prev;
            break;
        }
        // `isInLiquid || (!isInLiquidTested && IsInWater(...))` — the second test is skipped when
        // the height probe already failed into the water branch, which filled `liquidData` there.
        if !is_in_liquid_tested && let Some(level) = probe.liquid_level(next.0, next.1, next.2) {
            liquid_level = level;
            is_in_liquid = true;
        }
        if is_in_liquid {
            if !is_prev_in_liquid && (liquid_level - prev.2).abs() > 2.0 {
                // "on edge of water with difference a bit to high to continue"
                next = prev;
                break;
            }
            if (liquid_level - IN_OR_UNDER_LIQUID_RANGE) > next.2 {
                next.2 = prev.2; // "we are under water so next z equal prev z"
            } else {
                // "we are on water surface, so next z equal liquid level"
                next.2 = liquid_level - IN_OR_UNDER_LIQUID_RANGE;
            }
            if let Some(ground) = probe.height_in_range(next.0, next.1, next.2, 4.0)
                && next.2 < ground
            {
                next.2 = ground;
                is_on_ground = true; // "player is on ground of the water"
            }
        }
        if probe
            .hit_position(
                (prev.0, prev.1, prev.2 + 1.5),
                (next.0, next.1, next.2 + 1.5),
                -1.0,
            )
            .is_some()
        {
            // "Blink collision detected!"
            next = prev;
            break;
        }
        if is_on_ground {
            // "project vector to get only positive value" then "compute slope (in radian)"
            let slope = ((prev.2 - next.2).abs() / STEP).atan();
            if slope > MAX_SLOPE_IN_RADIAN {
                // "bad slope detected!"
                next = prev;
                break;
            }
        }
        next_z_point_estimation = (next.2 - prev.2) / 2.0;
        is_prev_in_liquid = is_in_liquid;
        prev = next;
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empathy_apply_sets_special_info_bit() {
        // Arrange
        let current = 0x0001; // an unrelated bit (loot sparkle) already lit

        // Act
        let next = empathy_dynamic_flags(current, true, false);

        // Assert
        assert_eq!(
            next,
            0x0001 | 0x0010,
            "apply must add SPECIALINFO and keep other bits"
        );
    }

    #[test]
    fn empathy_remove_clears_bit_when_last() {
        // Arrange
        let current = 0x0001 | 0x0010;

        // Act
        let next = empathy_dynamic_flags(current, false, false);

        // Assert
        assert_eq!(
            next, 0x0001,
            "the last empathy aura clears SPECIALINFO, keeping other bits"
        );
    }

    #[test]
    fn empathy_remove_keeps_bit_while_another_holds() {
        // Arrange
        let current = 0x0010;

        // Act
        let next = empathy_dynamic_flags(current, false, true);

        // Assert
        assert_eq!(
            next, 0x0010,
            "a second inspecting hunter keeps SPECIALINFO lit"
        );
    }

    #[test]
    fn health_percent_scales_to_zero_through_hundred() {
        // Full, half, and empty on a 200-max unit.
        assert!((health_percent(200, 200) - 100.0).abs() < f32::EPSILON);
        assert!((health_percent(100, 200) - 50.0).abs() < f32::EPSILON);
        assert!(health_percent(0, 200).abs() < f32::EPSILON);
        // The Orb of Draconic Energy's "< 10%" gate: 19/200 = 9.5% passes, 21/200 = 10.5% fails.
        assert!(health_percent(19, 200) < 10.0);
        assert!(health_percent(21, 200) > 10.0);
    }

    #[test]
    fn health_percent_of_a_zero_max_unit_is_zero() {
        // A visual/uninitialised creature with no max health reads 0%, never divides by zero.
        assert!(health_percent(0, 0).abs() < f32::EPSILON);
        assert!(health_percent(5, 0).abs() < f32::EPSILON);
    }

    #[test]
    fn mana_window_includes_the_bounds_and_excludes_an_empty_pool() {
        // Arrange: a 30%-mana unit and an EVENT_T_MANA window of [param2=20, param1=40].
        let (current, max) = (30, 100);

        // Act / Assert: inside the window, on each inclusive bound, and outside it.
        assert!(
            percent_in_window(current, max, 40, 20),
            "30% is inside 20–40"
        );
        assert!(
            percent_in_window(40, max, 40, 20),
            "the max bound is inclusive"
        );
        assert!(
            percent_in_window(20, max, 40, 20),
            "the min bound is inclusive"
        );
        assert!(!percent_in_window(50, max, 40, 20), "above the window");
        assert!(!percent_in_window(10, max, 40, 20), "below the window");
        // A no-mana creature (max 0) is never inside any window — `HasMana()` fails upstream.
        assert!(
            !percent_in_window(0, 0, 100, 0),
            "an empty pool reads as no mana"
        );
    }

    #[test]
    fn set_unit_field_rejects_object_header_fields() {
        // Arrange / Act / Assert: indices below OBJECT_END (the object header) are not writable.
        assert!(!set_unit_field_writable(0));
        assert!(!set_unit_field_writable(5));
    }

    #[test]
    fn set_unit_field_accepts_unit_fields() {
        // UNIT_NPC_FLAGS (147) and UNIT_FIELD_POWER1 (23) sit inside the writable unit range.
        assert!(set_unit_field_writable(147));
        assert!(set_unit_field_writable(23));
    }

    #[test]
    fn set_unit_field_rejects_indices_past_the_unit_block() {
        // Arrange / Act / Assert: UNIT_END (188) and beyond fall outside the unit field range.
        assert!(!set_unit_field_writable(188));
        assert!(!set_unit_field_writable(500));
    }

    #[test]
    fn apply_rate_scales_and_rounds_a_reward() {
        // A 1.0 rate is identity; 2.0 doubles; 0.5 halves with round-to-nearest.
        assert_eq!(apply_rate(100, 1.0), 100);
        assert_eq!(apply_rate(100, 2.0), 200);
        assert_eq!(apply_rate(101, 0.5), 51, "50.5 rounds to 51");
        assert_eq!(apply_rate(100, 0.0), 0);
    }

    #[test]
    fn heal_max_health_on_a_hurt_target_restores_only_the_missing_amount() {
        // Arrange: a tank at 4000/5000 healed for its full max (Lay on Hands folds in 5000).
        let before = 4000;
        let max = 5000;
        let requested = max; // EffectHealMaxHealth adds the caster's max health.

        // Act: the effective gain that feeds healing threat.
        let gain = heal_gain(before, requested, max);

        // Assert: only the 1000 actually missing is restored (overheal does not count).
        assert_eq!(gain, 1000);
    }

    #[test]
    fn heal_gain_caps_at_the_missing_health_so_overheal_draws_no_extra_threat() {
        // A full-health target gains nothing — and so generates no healing threat.
        assert_eq!(heal_gain(5000, 5000, 5000), 0);
        // A partially-hurt target gains exactly the deficit, never the full request.
        assert_eq!(heal_gain(4500, 1000, 5000), 500);
    }

    #[test]
    fn innervate_multiplies_spirit_mana_and_keeps_it_inside_the_five_second_rule() {
        // Druid at 100 Spirit: 100/5 + 15 = 35 mana/tick. Innervate's aura 110 amount 400 is a
        // 5x multiplier, while its aura 134 amount 100 retains all of that under the FSR.
        let normal = player_mana_regen_tick(11, 100, 1.0, 0, false, 0);
        let innervated = player_mana_regen_tick(11, 100, 5.0, 0, true, 100);
        let ordinary_casting = player_mana_regen_tick(11, 100, 1.0, 0, true, 0);

        assert!((normal - 35.0).abs() < f32::EPSILON);
        assert!((innervated - 175.0).abs() < f32::EPSILON);
        assert!(ordinary_casting.abs() < f32::EPSILON);
    }

    #[test]
    fn flat_mp5_uses_the_two_second_mana_tick_and_ignores_the_five_second_rule() {
        let out_of_cast = player_mana_regen_tick(11, 100, 1.0, 25, false, 0);
        let recently_cast = player_mana_regen_tick(11, 100, 1.0, 25, true, 0);

        assert!((out_of_cast - 45.0).abs() < f32::EPSILON);
        assert!((recently_cast - 10.0).abs() < f32::EPSILON);
    }

    #[test]
    fn combat_health_regen_orders_normal_sitting_and_flat_terms_like_cmangos() {
        // In combat, aura 88 is ignored. Aura 116 keeps half of the 10/s spirit rate, sitting
        // scales that normal arm to 7.5/s, then aura 161 adds 3/s and the two-second tick yields 21.
        assert!(
            (player_health_regen_tick(10.0, 1.0, true, true, 9.0, 50, 3) - 21.0).abs()
                < f32::EPSILON
        );
        // Without aura 116 there is no normal arm (and therefore no seated multiplier), but the
        // always-active flat combat regeneration still contributes 3/s for 6 per tick.
        assert!(
            (player_health_regen_tick(10.0, 1.0, true, true, 9.0, 0, 3) - 6.0).abs() < f32::EPSILON
        );
        // Out of combat aura 88 scales normal regen, then sitting multiplies it.
        assert!(
            (player_health_regen_tick(10.0, 1.0, false, true, 2.0, 0, 0) - 60.0).abs()
                < f32::EPSILON
        );
        // Rate.Health scales spirit regeneration before the flat term; it never doubles aura 161.
        assert!(
            (player_health_regen_tick(10.0, 2.0, true, false, 1.0, 50, 3) - 26.0).abs()
                < f32::EPSILON
        );
    }

    #[test]
    fn base_pct_stat_aura_scales_item_template_stats_but_not_enchants() {
        // Resurrection sickness applies MOD_PERCENT_STAT (80) −76% as a BASE_PCT: it scales the
        // race/class + item-template BASE_VALUE (100 + 200) but leaves enchant TOTAL_VALUE (50)
        // untouched. So 300·0.24 + 50 = 122.
        let base_value = 300;
        let enchant = 50;
        let base_pct = 0.24; // (100 − 76) / 100

        // Act
        let with_sickness = stat_chain(base_value, enchant, base_pct, 0, 1.0);

        // Assert
        assert_eq!(with_sickness, 122, "item stats scale; enchant stats do not");
        assert_eq!(
            stat_chain(base_value, enchant, 1.0, 0, 1.0),
            350,
            "no auras = base value + total value unchanged"
        );
    }

    #[test]
    fn stat_chain_orders_flat_before_total_pct() {
        // A flat MOD_STAT (29) adds into TOTAL_VALUE before the TOTAL_PCT (137) multiplier:
        // (100 base + 200 gear + 10 flat) × 1.1 = 341.
        assert_eq!(stat_chain(100, 200, 1.0, 10, 1.1), 341);
    }

    #[test]
    fn reputation_discount_floors_the_f32_product_like_the_reference() {
        // upstream GetReputationPriceDiscount tiers: 1.0 (none) and 0.9 (Honored+). The product is
        // taken in f32 — the reference's `float fDiscountMod` — which rounds to nearest before the
        // floor: `1000 × 0.9f` rounds to 900.0, but `999 × 0.9f` is 899.1 → 899.
        assert_eq!(floor_discount(1000, 1.0), 1000, "no discount is identity");
        assert_eq!(floor_discount(1000, 0.9), 900, "10% off 1000 is 900");
        assert_eq!(floor_discount(999, 0.9), 899, "899.1 floors to 899");
        // A free item stays free.
        assert_eq!(floor_discount(0, 0.9), 0, "zero cost stays zero");
    }

    #[test]
    fn discounted_repair_never_drops_a_damaged_item_to_free() {
        // upstream DurabilityRepair: `costs = uint32(costs * discountMod)` then the
        // `costs == 0 -> 1` artifact floor. `repair_cost` already applied `.max(1)`, so a base of
        // 1 discounted to ⌊1 × 0.9f⌋ = 0 must be re-floored to 1 — a damaged item is never free.
        assert_eq!(
            floor_discount(1, 0.9).max(1),
            1,
            "a 1-copper bill stays at 1"
        );
        // A larger bill discounts normally: 50 × 0.9f rounds to 45.0.
        assert_eq!(
            floor_discount(50, 0.9).max(1),
            45,
            "50 copper bill drops to 45"
        );
    }

    #[test]
    fn fog_of_war_health_rounds_up_to_a_percentage() {
        // Half health reads as 50%, max as 100.
        assert_eq!(health_as_percent(50, 100), (50, 100));
        // A sliver rounds up so it never reads 0% (1/1000 → 1%).
        assert_eq!(health_as_percent(1, 1000), (1, 100));
        // Full health reads 100%.
        assert_eq!(health_as_percent(1000, 1000), (100, 100));
        // A zero max (uninitialized) is passed through untouched.
        assert_eq!(health_as_percent(7, 0), (7, 0));
    }

    /// A synthetic map for the front-leap walk: a ground height function of `x`, an optional wall
    /// at an `x` the leg crosses, and an optional flat lake past an `x`.
    struct FlatMap {
        /// `(x) -> ground height`, or `None` where nothing can answer (open air).
        ground: fn(f32) -> Option<f32>,
        /// The `x` a wall stands at; any leg whose `to.0` reaches it is blocked.
        wall_x: Option<f32>,
        /// `(first x of the lake, its surface level)`.
        lake: Option<(f32, f32)>,
    }

    impl LeapProbe for FlatMap {
        fn height_in_range(
            &mut self,
            x: f32,
            _y: f32,
            z: f32,
            max_search_dist: f32,
        ) -> Option<f32> {
            // The surface must be within `maxSearchDist` of the probe, measured as the true
            // vertical distance (UPSTREAM_BUGS.md: `GetHeightInRange` measures the distance
            // between absolute heights).
            let ground = (self.ground)(x)?;
            ((z - ground).abs() < max_search_dist).then_some(ground)
        }

        fn liquid_level(&mut self, x: f32, _y: f32, z: f32) -> Option<f32> {
            let (from_x, level) = self.lake?;
            // In water only where the lake is and the probe is not above its surface by more than
            // a yard — the `LIQUID_MAP_NO_WATER` boundary the port's `classify_liquid` draws.
            (x >= from_x && z - level < 1.0).then_some(level)
        }

        fn hit_position(
            &mut self,
            _from: (f32, f32, f32),
            to: (f32, f32, f32),
            _modify_dist: f32,
        ) -> Option<(f32, f32, f32)> {
            self.wall_x
                .filter(|&wall| to.0 >= wall)
                .map(|wall| (wall, to.1, to.2))
        }
    }

    /// Blink's 20-yard leap over open, flat, walkable ground lands the full distance; the same leap
    /// into a wall stops at the last step before it, NOT at the wall and NOT at the full radius.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap`,
    /// `TARGET_LOCATION_CASTER_FRONT_LEAP` (:1854-2007)
    #[test]
    fn a_front_leap_walks_the_full_distance_over_flat_ground_and_stops_short_at_a_wall() {
        let flat: fn(f32) -> Option<f32> = |_| Some(0.0);
        // Clear ground: ten 2-yard steps land exactly 20 yards along +x.
        let mut map = FlatMap {
            ground: flat,
            wall_x: None,
            lake: None,
        };
        let dest = front_leap_destination(&mut map, (0.0, 0.0, 0.0), 0.0, 20.0, false);
        assert!(
            (dest.0 - 20.0).abs() < 0.01 && dest.1.abs() < 0.01 && dest.2.abs() < 0.01,
            "flat ground: the whole 20 yards, seated on the ground — got {dest:?}"
        );

        // A wall 7 yards out: the step that would cross it is rejected, so the leaper is left at
        // the last accepted point — 6 yards, the third 2-yard step.
        let mut map = FlatMap {
            ground: flat,
            wall_x: Some(7.0),
            lake: None,
        };
        let dest = front_leap_destination(&mut map, (0.0, 0.0, 0.0), 0.0, 20.0, false);
        assert!(
            (dest.0 - 6.0).abs() < 0.01,
            "a wall at 7 yards stops the leap at the last clear step (6 yards), not past it — \
             got {dest:?}"
        );
    }

    /// The three other rejections: open air under the next step, a cliff steeper than 50 degrees,
    /// and a water edge more than 2 yards below dry land. Each leaves the leaper at the last good
    /// point rather than at the full radius.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap`,
    /// `TARGET_LOCATION_CASTER_FRONT_LEAP` (:1854-2007)
    #[test]
    fn a_front_leap_refuses_open_air_a_cliff_face_and_a_water_edge() {
        // Open air past 5 yards: nothing to stand on and no water — "maybe flying?".
        let mut map = FlatMap {
            ground: |x| (x < 5.0).then_some(0.0),
            wall_x: None,
            lake: None,
        };
        let dest = front_leap_destination(&mut map, (0.0, 0.0, 0.0), 0.0, 20.0, false);
        assert!(
            (dest.0 - 4.0).abs() < 0.01,
            "no surface and no liquid past 5 yards: the leap ends at 4 — got {dest:?}"
        );

        // A cliff: past 5 yards the ground jumps 3 yards per 2-yard step, `atan(3/2) = 56.3°`,
        // over the 50° walkable limit. The step is refused.
        let mut map = FlatMap {
            ground: |x| Some(if x < 5.0 { 0.0 } else { 3.0 }),
            wall_x: None,
            lake: None,
        };
        let dest = front_leap_destination(&mut map, (0.0, 0.0, 0.0), 0.0, 20.0, false);
        assert!(
            (dest.0 - 4.0).abs() < 0.01 && dest.2.abs() < 0.01,
            "a 56° rise is steeper than the 50° limit: the leap ends at 4, still at ground — \
             got {dest:?}"
        );

        // A water edge: dry land to 5 yards, then a lake whose surface is 6 yards down — more than
        // the 2-yard tolerance, so the leaper does not step off the bank.
        let mut map = FlatMap {
            ground: |x| (x < 5.0).then_some(0.0),
            wall_x: None,
            lake: Some((5.0, -6.0)),
        };
        let dest = front_leap_destination(&mut map, (0.0, 0.0, 0.0), 0.0, 20.0, false);
        assert!(
            (dest.0 - 4.0).abs() < 0.01,
            "a 6-yard drop to the water surface is past the 2-yard edge tolerance — got {dest:?}"
        );
    }

    /// The falling case: with no ground within 3 yards and `MOVEFLAG_JUMPING` set, the leap drops
    /// 2 yards and takes a SINGLE hit-position clamp instead of the stepped walk. A floor far below
    /// is not snapped onto, so the fall continues.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap`,
    /// `TARGET_LOCATION_CASTER_FRONT_LEAP` (:1868-1896)
    #[test]
    fn a_leap_cast_mid_air_continues_the_fall_past_a_floor_far_below() {
        // Airborne at z = 50 with the ground far below: the fall case takes z - 2 and the full
        // 20 yards, since the ground at 10 yards' search cannot be reached either.
        let mut map = FlatMap {
            ground: |_| Some(0.0),
            wall_x: None,
            lake: None,
        };
        let dest = front_leap_destination(&mut map, (0.0, 0.0, 50.0), 0.0, 20.0, true);
        assert!(
            (dest.0 - 20.0).abs() < 0.01 && (dest.2 - 48.0).abs() < 0.01,
            "airborne: 20 yards along, 2 yards down — got {dest:?}"
        );

        // Without the jumping flag the same airborne caster takes the stepped walk, which finds no
        // surface within 4 yards of z = 50 and no water, so it goes nowhere.
        let mut map = FlatMap {
            ground: |_| Some(0.0),
            wall_x: None,
            lake: None,
        };
        let dest = front_leap_destination(&mut map, (0.0, 0.0, 50.0), 0.0, 20.0, false);
        assert!(
            dest.0.abs() < 0.01 && (dest.2 - 50.0).abs() < 0.01,
            "not jumping: the stepped walk finds nothing to stand on — got {dest:?}"
        );

        // A pit floor at -25 under a caster 30 yards up is 53 yards below the dropped probe, far
        // outside the 10-yard window, so it is not snapped onto: the fall continues 20 yards along
        // and 2 yards down. Upstream's `fabs(fabs(z) - fabs(height))` read |28| vs |-25| as 3 apart,
        // snapped onto the floor and then refused the 55-yard drop with its 40-yard guard, which a
        // true-distance window can no longer reach — UPSTREAM_BUGS.md (`GetHeightInRange` measures
        // the distance between absolute heights).
        let mut map = FlatMap {
            ground: |_| Some(-25.0),
            wall_x: None,
            lake: None,
        };
        let dest = front_leap_destination(&mut map, (0.0, 0.0, 30.0), 0.0, 20.0, true);
        assert!(
            (dest.0 - 20.0).abs() < 0.01 && (dest.2 - 28.0).abs() < 0.01,
            "a floor 53 yards below is not snapped onto: 20 yards along, 2 down — got {dest:?}"
        );
    }

    #[test]
    fn atoi_leading_u32_mirrors_c_atoi() {
        assert_eq!(atoi_leading_u32("25"), 25);
        // Leading digits only — stops at the first non-digit, like C++ atoi.
        assert_eq!(atoi_leading_u32("30 members"), 30);
        assert_eq!(atoi_leading_u32("  12abc"), 12);
        // No leading number → 0 (the GINFO fallback-to-urand case).
        assert_eq!(atoi_leading_u32(""), 0);
        assert_eq!(atoi_leading_u32("none"), 0);
    }
}
