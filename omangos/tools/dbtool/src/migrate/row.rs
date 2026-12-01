//! Typed access to a `mariadb --batch` result row.
//!
//! The content importer streams batch output straight into a Postgres `COPY`, so it never has to
//! decode it — the two text formats share an escaping scheme. The player migration cannot do that:
//! every row needs remapping, so the fields have to become real Rust values first.
//!
//! `mariadb --batch` emits tab-separated rows with `\t`, `\n`, `\r`, `\0` and `\\` escaped, and the
//! bare token `NULL` for SQL NULL. Because embedded tabs arrive escaped, splitting on a literal tab
//! is sound.
//!
//! That NULL token is **ambiguous**: a text column holding the string `"NULL"` prints identically to
//! a SQL NULL, and the client offers no way to tell them apart. The migration closes that hole on
//! the SQL side instead — every nullable *text* column it reads is wrapped in `COALESCE(col, '')`,
//! so a NULL arrives as an empty field and the token can only come from a numeric or date column,
//! where `"NULL"` is not a legal value and the reading is unambiguous.

use anyhow::{Context, Result, bail};

/// One decoded result row: NULL-aware, positionally addressed.
#[derive(Debug)]
pub struct Row {
    fields: Vec<Option<String>>,
}

impl Row {
    /// Decodes one line of `mariadb --batch` output.
    pub fn parse(line: &str) -> Self {
        Self {
            fields: line.split('\t').map(unescape).collect(),
        }
    }

    /// Decodes every line, checking each has exactly `columns` fields.
    ///
    /// The width check is the whole point: a query and its field accessors drift apart silently
    /// otherwise, and the failure would surface as a plausible-looking value read from the wrong
    /// column rather than as an error.
    ///
    /// # Errors
    /// Returns an error if any line's field count differs from `columns`.
    pub fn parse_all(lines: &[String], columns: usize) -> Result<Vec<Self>> {
        lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let row = Self::parse(line);
                if row.fields.len() != columns {
                    bail!(
                        "row {index} has {} fields, expected {columns}",
                        row.fields.len()
                    );
                }
                Ok(row)
            })
            .collect()
    }

    /// The raw field at `index`, or `None` for SQL NULL.
    ///
    /// # Errors
    /// Returns an error if `index` is past the end of the row.
    pub fn opt_str(&self, index: usize) -> Result<Option<&str>> {
        self.fields
            .get(index)
            .map(|field| field.as_deref())
            .with_context(|| format!("no field at index {index}"))
    }

    /// The field at `index`, treating SQL NULL as the empty string.
    ///
    /// Every text column this migration reads is non-NULL in practice, and where one is nullable
    /// (`pnote`, `offnote`, `subject`) the target column is `NOT NULL DEFAULT ''` — so collapsing
    /// NULL to empty is the mapping, not a papering-over.
    ///
    /// # Errors
    /// Returns an error if `index` is past the end of the row.
    pub fn str(&self, index: usize) -> Result<&str> {
        Ok(self.opt_str(index)?.unwrap_or(""))
    }

    /// The field at `index` parsed as an integer, with SQL NULL and the empty string as `None`.
    ///
    /// Values above `i64::MAX` reinterpret rather than fail: upstream's `ObjectGuid` columns are
    /// `bigint UNSIGNED` and the target's are signed, so the wrap is the mapping.
    ///
    /// # Errors
    /// Returns an error if `index` is past the end of the row or the text is not a valid integer.
    pub fn opt_int(&self, index: usize) -> Result<Option<i64>> {
        let Some(text) = self
            .opt_str(index)?
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            return Ok(None);
        };
        // MySQL renders DECIMAL/float columns with a fractional part; the migration only reads
        // integral columns, so truncating at the point is a parse convenience, not a rounding rule.
        let integral = text.split_once('.').map_or(text, |(whole, _)| whole);
        if let Ok(value) = integral.parse::<i64>() {
            return Ok(Some(value));
        }
        // Upstream's `ObjectGuid` columns (`character_aura.caster_guid`, `characters.transguid`)
        // are `bigint UNSIGNED` and routinely carry the high type bits, so a creature's caster guid
        // exceeds `i64::MAX`. The target's columns are signed `bigint`, and the two-complement
        // reinterpret is the value-preserving mapping — the same one the content importer applies
        // to unsigned bigints (see `import::mapping::ColumnKind`).
        if let Ok(value) = integral.parse::<u64>() {
            return Ok(Some(value.cast_signed()));
        }
        bail!("field {index} is not an integer: {text:?}")
    }

    /// The field at `index` parsed as an integer, with SQL NULL treated as `0`.
    ///
    /// # Errors
    /// Returns an error if `index` is past the end of the row or the text is not a valid integer.
    pub fn int(&self, index: usize) -> Result<i64> {
        Ok(self.opt_int(index)?.unwrap_or(0))
    }

    /// The field at `index` parsed as a 32-bit float, with SQL NULL treated as `0.0`.
    ///
    /// # Errors
    /// Returns an error if `index` is past the end of the row or the text is not a valid float.
    pub fn float(&self, index: usize) -> Result<f32> {
        let Some(text) = self
            .opt_str(index)?
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            return Ok(0.0);
        };
        text.parse::<f32>()
            .with_context(|| format!("field {index} is not a float: {text:?}"))
    }
}

/// Decodes one `mariadb --batch` field: the token `NULL` is SQL NULL, backslash escapes unwrap.
fn unescape(field: &str) -> Option<String> {
    if field == "NULL" {
        return None;
    }
    if !field.contains('\\') {
        return Some(field.to_owned());
    }
    let mut out = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            // A trailing backslash, and an escaped backslash, both yield one backslash.
            Some('\\') | None => out.push('\\'),
            // An escape the client does not produce; keep both characters rather than invent a
            // decoding. Losing a byte here would corrupt a player's mail body or note.
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    Some(out)
}

/// Parses a space-separated list of integers, as CMaNGOS stores `taximask`, `exploredZones`,
/// `enchantments` and `charges`.
///
/// # Errors
/// Returns an error if any element fails to parse.
pub fn int_list(text: &str) -> Result<Vec<i64>> {
    text.split_whitespace()
        .map(|token| {
            token
                .parse::<i64>()
                .with_context(|| format!("not an integer in a packed list: {token:?}"))
        })
        .collect()
}

/// Packs a CMaNGOS space-separated `u32` list into the little-endian `bytea` the port stores.
///
/// `words` fixes the width: `taximask` is 8 words, `exploredZones` is 64. A short source list is
/// zero-filled (upstream grows these lazily); a long one is an error, because silently dropping the
/// tail would quietly erase discovered flight nodes or explored areas.
///
/// # Errors
/// Returns an error if an element fails to parse or the list is longer than `words`.
pub fn packed_le_bytes(text: &str, words: usize, field: &str) -> Result<Vec<u8>> {
    let values = int_list(text).with_context(|| format!("parsing {field}"))?;
    if values.len() > words {
        bail!(
            "{field} has {} words, expected at most {words}",
            values.len()
        );
    }
    let mut bytes = Vec::with_capacity(words * 4);
    for value in &values {
        // The column is `int(10) unsigned` upstream but MySQL hands it back as a signed decimal for
        // values above i32::MAX in some client versions; reinterpret rather than reject.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let word = *value as u32;
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.resize(words * 4, 0);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The client writes the bare token `NULL`, not `\\N` — assuming the latter made every nullable
    /// column parse as the four-character string "NULL", which numeric columns reject outright.
    #[test]
    fn null_fields_decode_to_none_and_empty_fields_do_not() {
        let row = Row::parse("NULL\t\tvalue");

        assert_eq!(row.opt_str(0).expect("field 0"), None);
        assert_eq!(row.opt_str(1).expect("field 1"), Some(""));
        assert_eq!(row.opt_str(2).expect("field 2"), Some("value"));
    }

    /// A guild MOTD or a mail body can legitimately contain a tab or a newline. The client escapes
    /// them, so the row still splits on literal tabs — but the value has to come back intact, or
    /// the migration silently rewrites player-authored text.
    #[test]
    fn escaped_tabs_and_newlines_survive_the_round_trip() {
        let row = Row::parse("a\\tb\tline1\\nline2\tback\\\\slash");

        assert_eq!(row.str(0).expect("field 0"), "a\tb");
        assert_eq!(row.str(1).expect("field 1"), "line1\nline2");
        assert_eq!(row.str(2).expect("field 2"), "back\\slash");
    }

    /// An unknown escape must not eat a byte. Guessing a decoding here would corrupt exactly the
    /// player-authored text this migration exists to preserve.
    #[test]
    fn an_unrecognised_escape_keeps_both_characters() {
        let row = Row::parse("a\\qb");

        assert_eq!(row.str(0).expect("field 0"), "a\\qb");
    }

    #[test]
    fn integers_and_floats_parse_with_null_defaults() {
        let row = Row::parse("42\tNULL\t-1\t3.5");

        assert_eq!(row.int(0).expect("int"), 42);
        assert_eq!(row.opt_int(1).expect("opt int"), None);
        assert_eq!(row.int(1).expect("null int"), 0);
        assert_eq!(row.int(2).expect("negative"), -1);
        assert!((row.float(3).expect("float") - 3.5).abs() < f32::EPSILON);
    }

    /// A query gaining a column while its accessors keep the old indices reads every later field
    /// from the wrong place — plausible values, wrong data. The width check turns that into an error.
    #[test]
    fn parse_all_rejects_a_row_whose_width_does_not_match_the_query() {
        let lines = ["1\t2\t3".to_owned(), "1\t2".to_owned()];

        let err = Row::parse_all(&lines, 3).expect_err("the short row must be rejected");

        assert!(err.to_string().contains("row 1 has 2 fields, expected 3"));
    }

    /// A creature's `ObjectGuid` carries high type bits, so `character_aura.caster_guid` routinely
    /// exceeds `i64::MAX`. Failing the parse would abort the migration on any character who logged
    /// out with a creature-cast buff; the signed reinterpret is what the target column expects.
    #[test]
    fn an_object_guid_above_i64_max_reinterprets_instead_of_failing() {
        let row = Row::parse("17383895155530006560");

        let value = row.int(0).expect("an unsigned 64-bit guid must parse");

        assert_eq!(value, 17_383_895_155_530_006_560_u64.cast_signed());
        assert!(
            value < 0,
            "the high bit is set, so the signed reading is negative"
        );
    }

    #[test]
    fn text_that_is_not_a_number_at_all_still_errors() {
        let row = Row::parse("not-a-number");

        assert!(row.int(0).is_err());
    }

    #[test]
    fn taximask_packs_eight_little_endian_words() {
        let bytes = packed_le_bytes("830150144 306184832 36864 0 0 0 0 0", 8, "taximask")
            .expect("valid taximask");

        assert_eq!(bytes.len(), 32);
        assert_eq!(
            bytes.get(..4),
            Some(&830_150_144_u32.to_le_bytes()[..]),
            "the first word must land little-endian, matching save_taximask"
        );
    }

    /// Upstream grows these lists lazily, so a short one is normal and must zero-fill rather than
    /// produce a stunted `bytea` the server would read as a truncated mask.
    #[test]
    fn a_short_packed_list_zero_fills_to_the_full_width() {
        let bytes = packed_le_bytes("1", 8, "taximask").expect("short list is valid");

        assert_eq!(bytes.len(), 32);
        assert_eq!(bytes.get(4..), Some(&[0_u8; 28][..]));
    }

    /// Dropping the tail would quietly erase explored areas; refuse instead.
    #[test]
    fn an_overlong_packed_list_is_an_error_not_a_truncation() {
        let err = packed_le_bytes("1 2 3", 2, "taximask").expect_err("overlong must be rejected");

        assert!(err.to_string().contains("has 3 words, expected at most 2"));
    }

    /// `exploredZones` words routinely exceed `i32::MAX`; they must reinterpret, not saturate or fail.
    #[test]
    fn a_word_above_i32_max_reinterprets_as_unsigned() {
        let bytes = packed_le_bytes("4294967295", 1, "exploredzones").expect("u32::MAX is valid");

        assert_eq!(bytes, vec![0xFF, 0xFF, 0xFF, 0xFF]);
    }
}
