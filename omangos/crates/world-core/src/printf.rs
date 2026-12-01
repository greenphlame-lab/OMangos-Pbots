//! The `printf` substitution the localized string tables need.
//!
//! # Why this exists
//!
//! Upstream's system messages are `printf` format strings kept in the database, and its senders are
//! varargs:
//!
//! ```cpp
//! void ChatHandler::PSendSysMessage(int32 entry, ...)
//! {
//!     const char* format = GetMangosString(entry);
//!     ...
//!     vsnprintf(str, 2048, format, ap);
//! }
//! ```
//!
//! A Rust `format!` cannot do that — its format string must be a compile-time literal. So a port
//! that wants the *database* text (and therefore per-locale text, and therefore an operator who can
//! edit a message without a rebuild) has to interpret the directives itself. That is this module.
//!
//! # The contract
//!
//! [`format`] walks the template left to right and consumes `args` **positionally, in the order the
//! upstream `PSendSysMessage` call pushes them**. That order is the whole correctness story: the
//! only thing standing between `Item '%i' '%s' added to list with maxcount '%i' and incrtime '%i'`
//! and a message naming the wrong number is the argument slice being in upstream's order. Call
//! sites therefore transcribe the upstream argument list verbatim, left to right.
//!
//! # How it degrades
//!
//! Never by panicking, and never by silently dropping text. A row is realm-editable content: an
//! operator can, and eventually will, save one with the wrong number of `%s`. Every disagreement
//! resolves to *visible, logged, still-sent* output:
//!
//! | disagreement | result |
//! |---|---|
//! | more directives than arguments | the starved directive is emitted **verbatim** (`%s` reaches the player) and the rest of the template still renders |
//! | more arguments than directives | the extras are dropped |
//! | the argument's kind is not the conversion's (a string for `%u`) | the argument renders in its own natural form, still padded to the field width |
//! | an unrecognised conversion (`%q`, a trailing bare `%`) | emitted verbatim, no argument consumed |
//!
//! Every one of those also returns a [`FormatReport`] naming what happened, which
//! [`MangosStrings::format`](crate::mangos_strings::MangosStrings::format) turns into a `tracing`
//! warning carrying the offending row id. C's answer to the same mistakes is undefined behaviour,
//! so this is strictly the safer half of the trade; the cost is that a broken row produces a
//! slightly wrong line instead of a crash, which is the right way round for a chat message.
//!
//! # What is supported
//!
//! `%s`, `%d`, `%i`, `%u`, `%x`, `%X`, `%o`, `%f`, `%c` and `%%`, each with the `-`, `+`, ` `, `#`
//! and `0` flags, a decimal field width, and a `.precision`. Length modifiers (`h`, `hh`, `l`,
//! `ll`, `L`, `z`, `j`, `t`) parse and are ignored, because the arguments arrive already widened to
//! `i64`/`u64`/`f64`. `*` (width-from-argument) and the floating `%e`/`%g` families are *not*
//! supported: no row in the shipped table uses either, and both fall through the
//! unrecognised-conversion arm above rather than guessing.
//!
//! upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::PSendSysMessage(int32 entry, ...)`
//! (:1194) → `vsnprintf`

use std::borrow::Cow;
use std::fmt::Write as _;

/// One substitution argument.
///
/// The variants are the four vararg shapes upstream's `PSendSysMessage` calls actually push: a
/// C string, a signed integer, an unsigned integer, and a double. Everything narrower is widened
/// on the way in exactly as C's default argument promotions widen it.
#[derive(Clone, Debug, PartialEq)]
pub enum FmtArg<'a> {
    /// A `%s` argument.
    Str(Cow<'a, str>),
    /// A `%d`/`%i` argument.
    Int(i64),
    /// A `%u`/`%x`/`%o` argument.
    Uint(u64),
    /// A `%f` argument.
    Float(f64),
    /// A `%c` argument.
    Char(char),
}

impl<'a> From<&'a str> for FmtArg<'a> {
    fn from(value: &'a str) -> FmtArg<'a> {
        FmtArg::Str(Cow::Borrowed(value))
    }
}

impl From<String> for FmtArg<'static> {
    fn from(value: String) -> FmtArg<'static> {
        FmtArg::Str(Cow::Owned(value))
    }
}

impl<'a> From<&'a String> for FmtArg<'a> {
    fn from(value: &'a String) -> FmtArg<'a> {
        FmtArg::Str(Cow::Borrowed(value.as_str()))
    }
}

impl From<char> for FmtArg<'static> {
    fn from(value: char) -> FmtArg<'static> {
        FmtArg::Char(value)
    }
}

/// Widens an integer type into [`FmtArg`] the way C's default argument promotions do.
macro_rules! impl_from_int {
    ($($signed:ty),* ; $($unsigned:ty),*) => {
        $(impl From<$signed> for FmtArg<'static> {
            fn from(value: $signed) -> FmtArg<'static> { FmtArg::Int(i64::from(value)) }
        })*
        $(impl From<$unsigned> for FmtArg<'static> {
            fn from(value: $unsigned) -> FmtArg<'static> { FmtArg::Uint(u64::from(value)) }
        })*
    };
}

impl_from_int!(i8, i16, i32, i64 ; u8, u16, u32, u64);

impl From<f32> for FmtArg<'static> {
    fn from(value: f32) -> FmtArg<'static> {
        FmtArg::Float(f64::from(value))
    }
}

impl From<f64> for FmtArg<'static> {
    fn from(value: f64) -> FmtArg<'static> {
        FmtArg::Float(value)
    }
}

impl From<bool> for FmtArg<'static> {
    /// `bool` promotes to `int`, as it does through a C vararg list.
    fn from(value: bool) -> FmtArg<'static> {
        FmtArg::Int(i64::from(value))
    }
}

impl FmtArg<'_> {
    /// The argument's own natural rendering, used when the conversion asks for a different kind.
    fn natural(&self) -> String {
        match self {
            FmtArg::Str(text) => text.as_ref().to_owned(),
            FmtArg::Int(value) => value.to_string(),
            FmtArg::Uint(value) => value.to_string(),
            FmtArg::Float(value) => format!("{value}"),
            FmtArg::Char(value) => value.to_string(),
        }
    }
}

/// What went wrong (if anything) while substituting a template — the raw material for the caller's
/// warning. `Default` is the everything-agreed case.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormatReport {
    /// Directives that found no argument left and were emitted verbatim.
    pub starved_directives: u32,
    /// Arguments the template had no directive for.
    pub unused_arguments: u32,
    /// Directives whose argument was of another kind and rendered naturally instead.
    pub kind_mismatches: u32,
    /// `%`-sequences this module does not implement, emitted verbatim.
    pub unknown_directives: u32,
}

impl FormatReport {
    /// Whether the template and the arguments agreed on everything.
    #[must_use]
    pub fn is_clean(self) -> bool {
        self == FormatReport::default()
    }
}

/// `-`: left-align inside the field width.
const FLAG_LEFT_ALIGN: u8 = 1 << 0;
/// `0`: pad the field width with zeroes rather than spaces.
const FLAG_ZERO_PAD: u8 = 1 << 1;
/// `+`: always print a sign on a signed conversion.
const FLAG_PLUS: u8 = 1 << 2;
/// ` `: print a space where a `+` sign would go.
const FLAG_SPACE: u8 = 1 << 3;
/// `#`: alternate form (`0x`/`0X`/leading `0`).
const FLAG_ALTERNATE: u8 = 1 << 4;

/// The flags, width and precision of one conversion. The flags are a bitmask rather than five
/// `bool` fields so the struct stays a value type worth copying.
#[derive(Clone, Copy, Debug, Default)]
struct Spec {
    flags: u8,
    width: usize,
    precision: Option<usize>,
    conversion: char,
}

impl Spec {
    /// Whether `flag` is set.
    const fn has(self, flag: u8) -> bool {
        self.flags & flag != 0
    }
}

/// Substitutes `args` into the `printf` `template`, positionally.
///
/// Always returns a string; see the module docs for how each disagreement degrades. The
/// [`FormatReport`] is `is_clean()` exactly when the template and the arguments agreed.
#[must_use]
pub fn format(template: &str, args: &[FmtArg<'_>]) -> (String, FormatReport) {
    let mut out = String::with_capacity(template.len() + args.len() * 8);
    let mut report = FormatReport::default();
    let mut next_arg = 0usize;
    let mut chars = template.char_indices().peekable();

    while let Some((start, ch)) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        // `%%` is a literal percent and consumes no argument.
        if chars.peek().map(|&(_, next)| next) == Some('%') {
            chars.next();
            out.push('%');
            continue;
        }
        let Some(spec) = parse_spec(&mut chars) else {
            // An unterminated or unimplemented directive: copy the `%` and whatever the scanner
            // walked past, so nothing of the operator's text is lost.
            out.push_str(scanned(template, start, &mut chars));
            report.unknown_directives += 1;
            continue;
        };
        let Some(arg) = args.get(next_arg) else {
            out.push_str(scanned(template, start, &mut chars));
            report.starved_directives += 1;
            continue;
        };
        next_arg += 1;
        if !render(&spec, arg, &mut out) {
            report.kind_mismatches += 1;
        }
    }

    report.unused_arguments =
        u32::try_from(args.len().saturating_sub(next_arg)).unwrap_or(u32::MAX);
    (out, report)
}

/// The slice of `template` the scanner walked from `start` up to wherever it stopped — the text a
/// directive that could not be honoured is echoed from.
fn scanned<'a>(template: &'a str, start: usize, chars: &mut Scanner<'_>) -> &'a str {
    let end = chars.peek().map_or(template.len(), |&(index, _)| index);
    template.get(start..end).unwrap_or_default()
}

/// The template cursor: byte-indexed characters with one character of lookahead.
type Scanner<'a> = std::iter::Peekable<std::str::CharIndices<'a>>;

/// Parses everything after a leading `%`, leaving the iterator just past the conversion character.
/// `None` for a conversion this module does not implement (the caller then copies the run
/// verbatim), which deliberately includes `*` widths and the `%e`/`%g` families.
fn parse_spec(chars: &mut Scanner<'_>) -> Option<Spec> {
    let mut spec = Spec::default();
    // Flags.
    while let Some(&(_, ch)) = chars.peek() {
        spec.flags |= match ch {
            '-' => FLAG_LEFT_ALIGN,
            '0' => FLAG_ZERO_PAD,
            '+' => FLAG_PLUS,
            ' ' => FLAG_SPACE,
            '#' => FLAG_ALTERNATE,
            _ => break,
        };
        chars.next();
    }
    // Width.
    spec.width = parse_number(chars);
    // Precision.
    if chars.peek().map(|&(_, ch)| ch) == Some('.') {
        chars.next();
        spec.precision = Some(parse_number(chars));
    }
    // Length modifiers: parsed and dropped — the arguments arrive already widened.
    while let Some(&(_, ch)) = chars.peek() {
        if matches!(ch, 'h' | 'l' | 'L' | 'z' | 'j' | 't') {
            chars.next();
        } else {
            break;
        }
    }
    let &(_, conversion) = chars.peek()?;
    if !matches!(
        conversion,
        's' | 'd' | 'i' | 'u' | 'x' | 'X' | 'o' | 'f' | 'F' | 'c'
    ) {
        return None;
    }
    chars.next();
    spec.conversion = conversion;
    Some(spec)
}

/// A decimal run at the cursor (`0` when there is none), saturating rather than wrapping on an
/// absurd width an operator might paste in.
fn parse_number(chars: &mut Scanner<'_>) -> usize {
    let mut value = 0usize;
    while let Some(&(_, ch)) = chars.peek() {
        let Some(digit) = ch.to_digit(10) else { break };
        value = value
            .saturating_mul(10)
            .saturating_add(usize::try_from(digit).unwrap_or_default());
        chars.next();
    }
    value
}

/// Renders one argument under `spec`. Returns `false` when the argument's kind was not the
/// conversion's and it had to be rendered naturally.
fn render(spec: &Spec, arg: &FmtArg<'_>, out: &mut String) -> bool {
    let (body, matched) = match spec.conversion {
        's' => match arg {
            FmtArg::Str(text) => (truncate(text.as_ref(), spec.precision), true),
            other => (truncate(&other.natural(), spec.precision), false),
        },
        'd' | 'i' => match arg {
            FmtArg::Int(value) => (signed(*value, spec), true),
            // A `u64` too large for `i64` is not representable as a signed decimal; upstream's
            // vararg would reinterpret the bits, which is exactly the sort of nonsense a port
            // should not reproduce. Rendered naturally and reported instead.
            FmtArg::Uint(value) => match i64::try_from(*value) {
                Ok(value) => (signed(value, spec), true),
                Err(_) => (arg.natural(), false),
            },
            other => (other.natural(), false),
        },
        'u' | 'x' | 'X' | 'o' => match arg {
            FmtArg::Uint(value) => (unsigned(*value, spec), true),
            FmtArg::Int(value) if *value >= 0 => (unsigned(value.unsigned_abs(), spec), true),
            other => (other.natural(), false),
        },
        'f' | 'F' => match arg {
            FmtArg::Float(value) => (float(*value, spec), true),
            // An integer where a double was expected still renders as the number the operator asked
            // for; it is the one cross-kind case that loses nothing but the exactness of very large
            // magnitudes, and it is still reported.
            FmtArg::Int(value) => (float(int_as_float(*value), spec), false),
            FmtArg::Uint(value) => (float(uint_as_float(*value), spec), false),
            other => (other.natural(), false),
        },
        'c' => match arg {
            FmtArg::Char(value) => (value.to_string(), true),
            other => (other.natural(), false),
        },
        // `parse_spec` only ever yields the conversions above.
        other => (other.to_string(), false),
    };
    pad(&body, spec, out);
    matched
}

/// `%s`'s precision is a maximum length. Counted in `char`s rather than C's bytes so a multi-byte
/// locale override can never be cut mid-codepoint.
fn truncate(text: &str, precision: Option<usize>) -> String {
    match precision {
        Some(max) => text.chars().take(max).collect(),
        None => text.to_owned(),
    }
}

/// An `i64` as the `double` a C vararg list would have carried. Magnitudes past 2^53 round, which
/// is exactly what `printf("%f", (double)x)` does with them.
#[expect(
    clippy::cast_precision_loss,
    reason = "matches C's int-to-double widening"
)]
fn int_as_float(value: i64) -> f64 {
    value as f64
}

/// A `u64` as the `double` a C vararg list would have carried. See [`int_as_float`].
#[expect(
    clippy::cast_precision_loss,
    reason = "matches C's int-to-double widening"
)]
fn uint_as_float(value: u64) -> f64 {
    value as f64
}

/// A signed decimal with `+`/space sign flags and an integer `.precision` (minimum digits).
fn signed(value: i64, spec: &Spec) -> String {
    let sign = if value < 0 {
        "-"
    } else if spec.has(FLAG_PLUS) {
        "+"
    } else if spec.has(FLAG_SPACE) {
        " "
    } else {
        ""
    };
    let digits = value.unsigned_abs().to_string();
    format!("{sign}{}", zero_extend(&digits, spec.precision))
}

/// An unsigned decimal/hex/octal with the `#` alternate-form prefix and an integer `.precision`.
fn unsigned(value: u64, spec: &Spec) -> String {
    let mut digits = match spec.conversion {
        'x' => format!("{value:x}"),
        'X' => format!("{value:X}"),
        'o' => format!("{value:o}"),
        _ => value.to_string(),
    };
    digits = zero_extend(&digits, spec.precision);
    if spec.has(FLAG_ALTERNATE) && value != 0 {
        match spec.conversion {
            'x' => digits.insert_str(0, "0x"),
            'X' => digits.insert_str(0, "0X"),
            'o' => digits.insert(0, '0'),
            _ => {}
        }
    }
    digits
}

/// A fixed-point double; `printf`'s default precision is 6.
fn float(value: f64, spec: &Spec) -> String {
    let precision = spec.precision.unwrap_or(6);
    let sign = if value.is_sign_negative() {
        ""
    } else if spec.has(FLAG_PLUS) {
        "+"
    } else if spec.has(FLAG_SPACE) {
        " "
    } else {
        ""
    };
    format!("{sign}{value:.precision$}")
}

/// Left-pads `digits` with zeroes to an integer conversion's `.precision`.
fn zero_extend(digits: &str, precision: Option<usize>) -> String {
    match precision {
        Some(min) if digits.len() < min => {
            let mut padded = String::with_capacity(min);
            for _ in digits.len()..min {
                padded.push('0');
            }
            padded.push_str(digits);
            padded
        }
        _ => digits.to_owned(),
    }
}

/// Applies the field width. `0` pads after the sign, and — as in C — is ignored for `%s` and
/// whenever `-` is present.
fn pad(body: &str, spec: &Spec, out: &mut String) {
    let width = spec.width.saturating_sub(body.chars().count());
    if width == 0 {
        out.push_str(body);
        return;
    }
    if spec.has(FLAG_LEFT_ALIGN) {
        out.push_str(body);
        for _ in 0..width {
            out.push(' ');
        }
        return;
    }
    let zero_pad = spec.has(FLAG_ZERO_PAD) && !matches!(spec.conversion, 's' | 'c');
    if zero_pad {
        // Zeroes go after the sign, not before it: `%05d` of -42 is `-0042`, never `000-42`.
        let (sign, rest) = match body.strip_prefix(['-', '+', ' ']) {
            Some(rest) => (body.get(..1).unwrap_or_default(), rest),
            None => ("", body),
        };
        out.push_str(sign);
        for _ in 0..width {
            out.push('0');
        }
        out.push_str(rest);
    } else {
        for _ in 0..width {
            out.push(' ');
        }
        out.push_str(body);
    }
}

/// Counts the conversion directives in a template (`%%` excluded) — how many arguments it wants.
/// Used by the tests that pin a row's arity against its call site.
#[must_use]
pub fn directive_count(template: &str) -> usize {
    let (_, report) = format(template, &[]);
    report.starved_directives as usize
}

/// Renders `template` and discards the report — for the callers that have already decided a
/// mismatch is not worth logging (the tests, and the doc examples).
#[must_use]
pub fn format_lossy(template: &str, args: &[FmtArg<'_>]) -> String {
    format(template, args).0
}

/// Renders the report as a compact `key=count` list for a log line, or `None` when it is clean.
pub(crate) fn report_summary(report: FormatReport) -> Option<String> {
    if report.is_clean() {
        return None;
    }
    let mut summary = String::new();
    for (label, count) in [
        ("starved", report.starved_directives),
        ("unused", report.unused_arguments),
        ("kind-mismatch", report.kind_mismatches),
        ("unknown", report.unknown_directives),
    ] {
        if count > 0 {
            if !summary.is_empty() {
                summary.push(' ');
            }
            let _ = write!(summary, "{label}={count}");
        }
    }
    Some(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_substitute_in_upstream_order() {
        // Arrange: `mangos_string` 206 verbatim. Upstream pushes item, name, maxcount, incrtime —
        // four arguments of two kinds, where any transposition still renders and still type-checks.
        let template = "Item '%i' '%s' added to list with maxcount '%i' and incrtime '%i'";

        // Act
        let (text, report) = format(
            template,
            &[
                FmtArg::from(2589u32),
                FmtArg::from("Linen Cloth"),
                FmtArg::from(10u32),
                FmtArg::from(3600u32),
            ],
        );

        // Assert
        assert_eq!(
            text,
            "Item '2589' 'Linen Cloth' added to list with maxcount '10' and incrtime '3600'"
        );
        assert!(report.is_clean(), "{report:?}");
    }

    #[test]
    fn a_starved_directive_is_emitted_verbatim_and_reported() {
        // Arrange: an operator saved a row with one more `%s` than the call site passes.
        // Act
        let (text, report) = format(
            "Item '%i' '%s' and '%s'",
            &[FmtArg::from(7u32), FmtArg::from("Bronze Tube")],
        );

        // Assert: the text still reaches the player, the gap is visible, and nothing panicked.
        assert_eq!(text, "Item '7' 'Bronze Tube' and '%s'");
        assert_eq!(report.starved_directives, 1);
        assert!(!report.is_clean());
    }

    #[test]
    fn surplus_arguments_are_reported_not_appended() {
        let (text, report) = format("Zone %u.", &[FmtArg::from(12u32), FmtArg::from("spare")]);
        assert_eq!(text, "Zone 12.");
        assert_eq!(report.unused_arguments, 1);
    }

    #[test]
    fn a_kind_mismatch_renders_the_argument_naturally() {
        // A string where `%u` was expected: still printed, still padded, and reported.
        let (text, report) = format("[%6u]", &[FmtArg::from("oops")]);
        assert_eq!(text, "[  oops]");
        assert_eq!(report.kind_mismatches, 1);
        assert_eq!(report.starved_directives, 0);
    }

    #[test]
    fn an_unknown_directive_survives_verbatim_and_consumes_nothing() {
        // `%q` is not a C conversion this module implements; the argument must stay available for
        // the directive that follows.
        let (text, report) = format("%q %u", &[FmtArg::from(5u32)]);
        assert_eq!(text, "%q 5");
        assert_eq!(report.unknown_directives, 1);
        assert_eq!(report.unused_arguments, 0);
        assert_eq!(report.starved_directives, 0);
    }

    #[test]
    fn a_trailing_percent_is_not_a_panic() {
        let (text, report) = format("100%", &[]);
        assert_eq!(text, "100%");
        assert_eq!(report.unknown_directives, 1);
    }

    #[test]
    fn double_percent_is_a_literal_and_consumes_no_argument() {
        let (text, report) = format("%u%% done", &[FmtArg::from(50u32)]);
        assert_eq!(text, "50% done");
        assert!(report.is_clean());
    }

    #[test]
    fn widths_flags_and_precisions_match_c() {
        // Every width/flag/precision combination the shipped `mangos_string` table actually uses.
        assert_eq!(format_lossy("%2.2f", &[FmtArg::from(1.23456f64)]), "1.23");
        assert_eq!(format_lossy("%.2f", &[FmtArg::from(0.5f64)]), "0.50");
        assert_eq!(format_lossy("%f", &[FmtArg::from(1.5f64)]), "1.500000");
        assert_eq!(format_lossy("%010u", &[FmtArg::from(42u32)]), "0000000042");
        assert_eq!(format_lossy("%-10s|", &[FmtArg::from("ab")]), "ab        |");
        assert_eq!(
            format_lossy("%15s|", &[FmtArg::from("ab")]),
            "             ab|"
        );
        assert_eq!(format_lossy("%6u", &[FmtArg::from(7u32)]), "     7");
        assert_eq!(format_lossy("%9d", &[FmtArg::from(-7i32)]), "       -7");
        assert_eq!(format_lossy("%x", &[FmtArg::from(255u32)]), "ff");
        assert_eq!(format_lossy("%X", &[FmtArg::from(255u32)]), "FF");
    }

    #[test]
    fn zero_padding_goes_after_the_sign() {
        assert_eq!(format_lossy("%05d", &[FmtArg::from(-42i32)]), "-0042");
        assert_eq!(format_lossy("%+05d", &[FmtArg::from(42i32)]), "+0042");
    }

    #[test]
    fn string_precision_truncates_on_char_boundaries() {
        // A German override is not ASCII; C would cut bytes, which can split a codepoint.
        assert_eq!(format_lossy("%.3s", &[FmtArg::from("Grüße")]), "Grü");
    }

    #[test]
    fn length_modifiers_parse_and_are_ignored() {
        assert_eq!(format_lossy("%llu", &[FmtArg::from(9u64)]), "9");
        assert_eq!(format_lossy("%hd", &[FmtArg::from(-9i32)]), "-9");
    }

    #[test]
    fn directive_count_counts_conversions_not_percent_escapes() {
        assert_eq!(directive_count("Item '%i' '%s' 100%% done %u"), 3);
        assert_eq!(directive_count("no directives here"), 0);
    }

    #[test]
    fn report_summary_names_every_disagreement() {
        assert_eq!(report_summary(FormatReport::default()), None);
        let (_, report) = format("%s %s", &[]);
        assert_eq!(report_summary(report).as_deref(), Some("starved=2"));
    }
}
