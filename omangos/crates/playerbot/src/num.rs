//! Small, audited numeric-conversion helpers.
//!
//! Each function encapsulates a single intentional lossy `as` cast that
//! clippy's pedantic cast lints flag. The lossiness is bounded by the
//! game-data domain (item/spell values, millisecond durations, 0..=1 coverage
//! factors), so these conversions are correct in practice — centralizing them
//! keeps call sites readable and gives one place to audit every lossy cast.
//!
//! Float↔integer conversions have no lossless `std` alternative, so the `as`
//! lives here behind a named, documented boundary rather than scattered through
//! the stat/loot math.

/// Widen a `u32` game value (durations in ms, cooldowns, proc-chance percent)
/// to `f32` for ratio math. These values are well under 2^24, so the f32
/// mantissa represents them exactly; the `precision_loss` lint is theoretical.
#[expect(clippy::cast_precision_loss)]
#[must_use]
#[inline]
pub fn f32_from_u32(x: u32) -> f32 {
    x as f32
}

/// Widen a non-negative `i32` game value (spell duration/cooldown ms,
/// proc-chance percent) to `f32` for ratio math. Same bounded-magnitude
/// reasoning as [`f32_from_u32`]; sign loss can't occur because these fields
/// are non-negative in the game data.
#[expect(clippy::cast_precision_loss)]
#[must_use]
#[inline]
pub fn f32_from_i32(x: i32) -> f32 {
    x as f32
}

/// Truncate a non-negative, domain-bounded `f32` (a computed DPS or scaled
/// amount, far below `i64::MAX`) toward zero into `i64`.
#[expect(clippy::cast_possible_truncation)]
#[must_use]
#[inline]
pub fn trunc_f32_i64(x: f32) -> i64 {
    x as i64
}

/// Scale a bounded `u64` count by a `factor` (typically a 0..=1 coverage
/// fraction) and truncate back to `u64`. Inputs stay well within f64's exact
/// integer range, and the factor is non-negative, so neither the precision
/// loss nor the truncation/sign change can misbehave for game data.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
#[must_use]
#[inline]
pub fn scale_u64(value: u64, factor: f64) -> u64 {
    (value as f64 * factor) as u64
}

/// Truncate an `i64` weight product to `u32`, wrapping on overflow.
///
/// This deliberately mirrors the legacy C++ stat code, which stores weights as
/// `uint32` and lets a negative product underflow through the unsigned type;
/// downstream comparisons rely on that exact bit pattern.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#[must_use]
#[inline]
pub fn wrapping_i64_u32(x: i64) -> u32 {
    x as u32
}

/// Truncate a non-negative, domain-bounded `f32` (e.g. a yard distance) toward
/// zero into `u32`. Distances/counts are small and non-negative, so neither the
/// truncation nor the sign change can misbehave.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#[must_use]
#[inline]
pub fn trunc_f32_u32(x: f32) -> u32 {
    x as u32
}

/// Truncate a non-negative, bounded `f32` (e.g. a 0..=100 percentage) toward
/// zero into `u8`. Callers pass values already clamped to `0..=255`.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#[must_use]
#[inline]
pub fn trunc_f32_u8(x: f32) -> u8 {
    x as u8
}

/// Convert a `u64` to `usize` for slice indexing via modulo. On 64-bit targets
/// this is lossless; on 32-bit the truncation merely changes which in-range
/// index a subsequent `% len` selects (used only for pseudo-random pick).
#[expect(clippy::cast_possible_truncation)]
#[must_use]
#[inline]
pub fn usize_from_u64(x: u64) -> usize {
    x as usize
}

/// Truncate a `u64` millisecond timestamp to a `u32` timer slot, wrapping every
/// ~49 days. Callers only ever compare relative deltas within a short window,
/// so the wrap is harmless.
#[expect(clippy::cast_possible_truncation)]
#[must_use]
#[inline]
pub fn truncate_u64_u32(x: u64) -> u32 {
    x as u32
}

/// Widen a `u64` to `f32` for ratio math (e.g. a masked PRNG word in
/// `0..=0xFFFF`). Values used here are small; precision loss is theoretical.
#[expect(clippy::cast_precision_loss)]
#[must_use]
#[inline]
pub fn f32_from_u64(x: u64) -> f32 {
    x as f32
}

/// Widen a `usize` count/index to `f32` for ratio math. Group/roster sizes are
/// tiny, far below the f32 exact-integer limit.
#[expect(clippy::cast_precision_loss)]
#[must_use]
#[inline]
pub fn f32_from_usize(x: usize) -> f32 {
    x as f32
}

/// Truncate a non-negative, bounded `f32` toward zero into `u64` (e.g. a
/// discipline-scaled hold time). Inputs are small positive game values.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#[must_use]
#[inline]
pub fn trunc_f32_u64(x: f32) -> u64 {
    x as u64
}

/// Narrow an `f64` to `f32` (e.g. a PID-controller output already clamped to a
/// small range). The extra mantissa precision isn't needed downstream.
#[expect(clippy::cast_possible_truncation)]
#[must_use]
#[inline]
pub fn narrow_f64_f32(x: f64) -> f32 {
    x as f32
}
