//! The value-mapping layer: transform a `MySQL` row into a Postgres `COPY` row.
//!
//! Rows are streamed as tab-separated text (`mariadb --batch` output). Its tab/backslash/newline
//! escaping matches Postgres `COPY ... FROM STDIN` text format, but it differs in two ways this layer
//! fixes: it prints SQL `NULL` as the literal string `NULL` (not `\N`), and it leaves carriage returns
//! literal (Postgres COPY would treat a bare CR as a row terminator). Two value transforms are then
//! needed, both keyed off the *source* `MySQL` column type:
//!
//! - **`bigint unsigned`** → reinterpret the unsigned value's bits as a signed `i64` (Postgres has no
//!   unsigned 64-bit type; the read side reverses this). `u32`/`u16`/`u8` unsigned values already fit
//!   a wider signed Postgres type, so they pass through unchanged.
//! - **`bit(1)`** → a Postgres `boolean` literal.
//!
//! Everything else (integers in range, decimals, text, timestamps) passes through verbatim. This is
//! the place the mapping diverges from identity once the schema is later changed by a DBA.

use anyhow::{Context, Result, bail};

/// The Postgres `COPY` text-format marker for a SQL `NULL`.
pub const COPY_NULL: &str = "\\N";

/// How `mariadb --batch` prints a SQL `NULL`: the literal string `NULL`. (A genuine string value of
/// `"NULL"` is therefore indistinguishable and would be imported as `NULL` — verified absent in
/// cmangos content; if upstream ever adds one, this is where it would need disambiguating.)
const MARIADB_NULL: &str = "NULL";

/// How a column's values must be transformed, derived from its `MySQL` column type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    /// Value is already valid Postgres `COPY` text; emit unchanged.
    Passthrough,
    /// `MySQL` `bigint unsigned`: reinterpret the bit pattern as a signed `i64`.
    UnsignedBigInt,
    /// `MySQL` `bit(1)`: emit a boolean literal.
    BitBool,
}

impl ColumnKind {
    /// Classifies a column from its `MySQL` `COLUMN_TYPE` (e.g. `"bigint(20) unsigned"`, `"bit(1)"`).
    #[must_use]
    pub fn from_mysql_type(column_type: &str) -> Self {
        let normalized = column_type.to_ascii_lowercase();
        if normalized.starts_with("bit") {
            Self::BitBool
        } else if normalized.starts_with("bigint") && normalized.contains("unsigned") {
            Self::UnsignedBigInt
        } else {
            Self::Passthrough
        }
    }
}

/// Maps a single tab-separated field value for the given column kind.
///
/// # Errors
/// Returns an error if an `UnsignedBigInt` field is not a valid unsigned integer.
pub fn map_field(kind: ColumnKind, raw: &str) -> Result<String> {
    if raw == MARIADB_NULL {
        return Ok(COPY_NULL.to_owned());
    }
    let mapped = match kind {
        // `mariadb --batch` escapes \t, \n and \\ (matching COPY) but leaves carriage returns
        // literal; Postgres COPY treats a bare CR as a row terminator, so escape it here.
        ColumnKind::Passthrough => raw.replace('\r', "\\r"),
        ColumnKind::UnsignedBigInt => {
            let value: u64 = raw
                .parse()
                .with_context(|| format!("`{raw}` is not a valid bigint unsigned"))?;
            // Reinterpret the bit pattern (lossless); the read side reverses it.
            i64::from_ne_bytes(value.to_ne_bytes()).to_string()
        }
        // bit(1): cmangos stores it as a 0/1 flag; anything non-zero is true.
        ColumnKind::BitBool => {
            if matches!(raw, "0" | "") {
                "f".to_owned()
            } else {
                "t".to_owned()
            }
        }
    };
    Ok(mapped)
}

/// Transforms one `mariadb --batch` row into a Postgres `COPY` row.
///
/// # Errors
/// Returns an error if the row's field count does not match `kinds`, or a field fails to map.
pub fn transform_row(kinds: &[ColumnKind], row: &str) -> Result<String> {
    let fields: Vec<&str> = row.split('\t').collect();
    if fields.len() != kinds.len() {
        bail!(
            "row has {} field(s) but the table has {} column(s)",
            fields.len(),
            kinds.len()
        );
    }
    let mapped: Vec<String> = fields
        .iter()
        .zip(kinds)
        .map(|(field, kind)| map_field(*kind, field))
        .collect::<Result<_>>()?;
    Ok(mapped.join("\t"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_columns_from_mysql_types() {
        // Only bigint unsigned needs reinterpret; narrower unsigned values fit a wider signed type.
        assert_eq!(
            ColumnKind::from_mysql_type("bigint(20) unsigned"),
            ColumnKind::UnsignedBigInt
        );
        assert_eq!(
            ColumnKind::from_mysql_type("BIGINT UNSIGNED"),
            ColumnKind::UnsignedBigInt
        );
        assert_eq!(ColumnKind::from_mysql_type("bit(1)"), ColumnKind::BitBool);
        assert_eq!(
            ColumnKind::from_mysql_type("int(10) unsigned"),
            ColumnKind::Passthrough
        );
        assert_eq!(
            ColumnKind::from_mysql_type("mediumint(8) unsigned"),
            ColumnKind::Passthrough
        );
        assert_eq!(
            ColumnKind::from_mysql_type("varchar(100)"),
            ColumnKind::Passthrough
        );
        assert_eq!(
            ColumnKind::from_mysql_type("bigint(20)"),
            ColumnKind::Passthrough
        );
    }

    #[test]
    fn mariadb_null_becomes_copy_null_for_every_kind() {
        // mariadb prints SQL NULL as the literal "NULL"; every kind maps it to the COPY null marker.
        for kind in [
            ColumnKind::Passthrough,
            ColumnKind::UnsignedBigInt,
            ColumnKind::BitBool,
        ] {
            assert_eq!(map_field(kind, "NULL").expect("maps in test"), COPY_NULL);
        }
    }

    #[test]
    fn passthrough_leaves_values_unchanged() {
        assert_eq!(
            map_field(ColumnKind::Passthrough, "1234").expect("maps in test"),
            "1234"
        );
        assert_eq!(
            map_field(ColumnKind::Passthrough, "Thrall").expect("maps in test"),
            "Thrall"
        );
        assert_eq!(
            map_field(ColumnKind::Passthrough, "-1").expect("maps in test"),
            "-1"
        );
    }

    #[test]
    fn passthrough_escapes_literal_carriage_returns() {
        // mariadb leaves CR literal; COPY would otherwise treat it as a row terminator. (A real field
        // never contains a literal LF — that is the line terminator — but may contain a CR.)
        assert_eq!(
            map_field(ColumnKind::Passthrough, "a\rb").expect("maps in test"),
            "a\\rb"
        );
    }

    #[test]
    fn unsigned_bigint_reinterprets_high_values_as_negative() {
        // u64::MAX -> -1; i64::MAX stays itself; 0 stays 0.
        assert_eq!(
            map_field(ColumnKind::UnsignedBigInt, "18446744073709551615").expect("maps in test"),
            "-1"
        );
        assert_eq!(
            map_field(ColumnKind::UnsignedBigInt, "9223372036854775807").expect("maps in test"),
            "9223372036854775807"
        );
        assert_eq!(
            map_field(ColumnKind::UnsignedBigInt, "0").expect("maps in test"),
            "0"
        );
    }

    #[test]
    fn unsigned_bigint_reinterpret_round_trips() {
        for value in [0u64, 1, 42, i64::MAX as u64, u64::MAX, u64::MAX - 7] {
            let stored = i64::from_ne_bytes(value.to_ne_bytes());
            let recovered = u64::from_ne_bytes(stored.to_ne_bytes());
            assert_eq!(recovered, value, "reinterpret must be lossless");
        }
    }

    #[test]
    fn bit_maps_to_boolean_literal() {
        assert_eq!(
            map_field(ColumnKind::BitBool, "0").expect("maps in test"),
            "f"
        );
        assert_eq!(
            map_field(ColumnKind::BitBool, "1").expect("maps in test"),
            "t"
        );
        assert_eq!(
            map_field(ColumnKind::BitBool, "").expect("maps in test"),
            "f"
        );
    }

    #[test]
    fn transform_row_maps_each_column() {
        let kinds = [
            ColumnKind::Passthrough,
            ColumnKind::UnsignedBigInt,
            ColumnKind::BitBool,
        ];
        let row = "5\t18446744073709551615\t1";
        assert_eq!(
            transform_row(&kinds, row).expect("maps in test"),
            "5\t-1\tt"
        );
    }

    #[test]
    fn transform_row_translates_nulls_in_any_column() {
        let kinds = [
            ColumnKind::Passthrough,
            ColumnKind::UnsignedBigInt,
            ColumnKind::BitBool,
        ];
        // mariadb prints each SQL NULL as "NULL"; all become the COPY null marker.
        assert_eq!(
            transform_row(&kinds, "Thrall\tNULL\tNULL").expect("maps in test"),
            "Thrall\t\\N\t\\N"
        );
    }

    #[test]
    fn transform_row_rejects_wrong_field_count() {
        let kinds = [ColumnKind::Passthrough, ColumnKind::Passthrough];
        assert!(transform_row(&kinds, "only_one_field").is_err());
    }
}
