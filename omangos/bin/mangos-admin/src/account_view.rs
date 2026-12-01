//! How the account commands render what realmd returns: the `account get` detail block and the
//! `account list` activity table. Pure formatting over the proto messages, with the time zone passed
//! in, so the output is testable without a server or the host's zone.

use std::io::{self, Write};

use admin_proto::v1::{Account, AccountActivity, ActivityCharacter};
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// A unix-seconds timestamp as `YYYY-MM-DD HH:MM` in `tz`; `never` for 0 (the protocol's "unset").
/// A value outside jiff's range prints as the raw seconds rather than failing the whole listing.
pub(crate) fn format_time(secs: i64, tz: &TimeZone) -> String {
    if secs == 0 {
        return "never".to_owned();
    }
    Timestamp::from_second(secs).map_or_else(
        |_| secs.to_string(),
        |at| {
            at.to_zoned(tz.clone())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        },
    )
}

/// The 1.12 playable race name for a `ChrRaces` id, or the bare id for anything else.
pub(crate) fn race_name(race: i32) -> String {
    match race {
        1 => "Human",
        2 => "Orc",
        3 => "Dwarf",
        4 => "Night Elf",
        5 => "Undead",
        6 => "Tauren",
        7 => "Gnome",
        8 => "Troll",
        _ => return format!("race {race}"),
    }
    .to_owned()
}

/// The 1.12 class name for a `ChrClasses` id, or the bare id for anything else.
pub(crate) fn class_name(class: i32) -> String {
    match class {
        1 => "Warrior",
        2 => "Paladin",
        3 => "Hunter",
        4 => "Rogue",
        5 => "Priest",
        7 => "Shaman",
        8 => "Mage",
        9 => "Warlock",
        11 => "Druid",
        _ => return format!("class {class}"),
    }
    .to_owned()
}

/// One `account get` character line: name, level, race, class, last logout, deleted marker.
fn character_line(character: &ActivityCharacter, tz: &TimeZone) -> String {
    let deleted = if character.deleted { " (deleted)" } else { "" };
    format!(
        "{} — level {} {} {}, last logout {}{deleted}",
        character.name,
        character.level,
        race_name(character.race),
        class_name(character.class),
        format_time(character.logout_time, tz),
    )
}

/// Writes an account's admin-visible fields (the `account get` view, also echoed after a change).
pub(crate) fn print_account(
    out: &mut impl Write,
    account: &Account,
    tz: &TimeZone,
) -> io::Result<()> {
    writeln!(out, "account #{} {}", account.id, account.username)?;
    let kind = if account.is_bot { "bot" } else { "player" };
    writeln!(out, "  kind:          {kind}")?;
    if !account.email.is_empty() {
        writeln!(out, "  email:         {}", account.email)?;
    }
    writeln!(out, "  gm level:      {}", account.security_level)?;
    writeln!(out, "  expansion:     {}", account.expansion)?;
    writeln!(
        out,
        "  created:       {}",
        format_time(account.created_at, tz)
    )?;
    writeln!(
        out,
        "  last login:    {}",
        format_time(account.last_login, tz)
    )?;
    if !account.last_ip.is_empty() {
        writeln!(out, "  last ip:       {}", account.last_ip)?;
    }
    writeln!(out, "  failed logins: {}", account.failed_logins)?;
    if !account.locale.is_empty() {
        writeln!(out, "  locale:        {}", account.locale)?;
    }
    if account.mute_until != 0 {
        writeln!(
            out,
            "  muted until:   {}",
            format_time(account.mute_until, tz)
        )?;
    }
    let lock = if account.locked_ip.is_empty() {
        String::new()
    } else {
        format!(" ({})", account.locked_ip)
    };
    writeln!(out, "  locked:        {}{lock}", account.locked)?;
    writeln!(out, "  banned:        {}", account.banned)?;
    if let Some(ban) = &account.ban {
        writeln!(out, "    reason:      {}", ban.reason)?;
        writeln!(out, "    banned by:   {}", ban.banned_by)?;
        writeln!(out, "    since:       {}", format_time(ban.banned_at, tz))?;
        let until = if ban.expires_at == 0 {
            "permanent".to_owned()
        } else {
            format_time(ban.expires_at, tz)
        };
        writeln!(out, "    until:       {until}")?;
    }
    for count in &account.character_counts {
        writeln!(
            out,
            "  realm count:   {} (#{}): {}",
            count.realm_name, count.realm_id, count.count
        )?;
    }
    if account.characters.is_empty() {
        writeln!(out, "  characters:    none")?;
    } else {
        writeln!(out, "  characters:")?;
        for character in &account.characters {
            writeln!(out, "    {}", character_line(character, tz))?;
        }
    }
    Ok(())
}

/// The `account list` column headings, in cell order.
const ACTIVITY_HEADINGS: [&str; 7] = [
    "ACCOUNT",
    "CHARACTER",
    "LEVEL",
    "RACE",
    "CLASS",
    "LAST LOGIN",
    "LAST LOGOUT",
];

/// One `account list` row's cells, in [`ACTIVITY_HEADINGS`] order. A bot account is marked, and an
/// account with no characters leaves the character cells empty.
fn activity_cells(row: &AccountActivity, tz: &TimeZone) -> [String; 7] {
    let account = if row.is_bot {
        format!("{} (bot)", row.username)
    } else {
        row.username.clone()
    };
    let last_login = format_time(row.last_login, tz);
    match &row.character {
        Some(character) => [
            account,
            character.name.clone(),
            character.level.to_string(),
            race_name(character.race),
            class_name(character.class),
            last_login,
            format_time(character.logout_time, tz),
        ],
        None => [
            account,
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            last_login,
            String::new(),
        ],
    }
}

/// Writes the `account list` table: a heading row, then one aligned row per entry, in the order the
/// server returned them (newest activity first). Trailing padding is trimmed.
pub(crate) fn write_activity_table(
    out: &mut impl Write,
    rows: &[AccountActivity],
    tz: &TimeZone,
) -> io::Result<()> {
    if rows.is_empty() {
        return writeln!(out, "no accounts");
    }
    let cells: Vec<[String; 7]> = rows.iter().map(|row| activity_cells(row, tz)).collect();
    let mut widths = ACTIVITY_HEADINGS.map(|heading| heading.chars().count());
    for row in &cells {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let headings = ACTIVITY_HEADINGS.map(str::to_owned);
    for row in std::iter::once(&headings).chain(&cells) {
        let line: Vec<String> = row
            .iter()
            .zip(widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        let line = line.join("  ");
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use admin_proto::v1::{
        Account, AccountActivity, AccountBan, ActivityCharacter, RealmCharacterCount,
    };
    use jiff::tz::TimeZone;

    use super::{format_time, print_account, write_activity_table};

    /// 2026-10-28 20:15:00 UTC.
    const EVENING: i64 = 1_793_218_500;

    fn render_account(account: &Account) -> String {
        let mut out = Vec::new();
        print_account(&mut out, account, &TimeZone::UTC).expect("writing to a Vec");
        String::from_utf8(out).expect("utf-8 output")
    }

    fn render_table(rows: &[AccountActivity]) -> String {
        let mut out = Vec::new();
        write_activity_table(&mut out, rows, &TimeZone::UTC).expect("writing to a Vec");
        String::from_utf8(out).expect("utf-8 output")
    }

    fn character(name: &str, logout_time: i64, deleted: bool) -> ActivityCharacter {
        ActivityCharacter {
            name: name.to_owned(),
            level: 60,
            race: 4,
            class: 11,
            logout_time,
            deleted,
        }
    }

    #[test]
    fn a_zero_timestamp_reads_never() {
        assert_eq!(format_time(0, &TimeZone::UTC), "never");
    }

    #[test]
    fn a_timestamp_prints_to_the_minute_in_the_given_zone() {
        // Arrange
        let stockholm = TimeZone::get("Europe/Stockholm").expect("bundled tz database");

        // Act / Assert — CET is UTC+1 on that date.
        assert_eq!(format_time(EVENING, &TimeZone::UTC), "2026-10-28 20:15");
        assert_eq!(format_time(EVENING, &stockholm), "2026-10-28 21:15");
    }

    #[test]
    fn account_get_shows_kind_times_ip_and_locale() {
        // Arrange
        let account = Account {
            id: 7,
            username: "CARL".to_owned(),
            created_at: EVENING - 86_400,
            last_login: EVENING,
            last_ip: "10.0.0.5".to_owned(),
            failed_logins: 2,
            locale: "enUS".to_owned(),
            ..Account::default()
        };

        // Act
        let text = render_account(&account);

        // Assert
        assert!(text.contains("kind:          player"), "{text}");
        assert!(text.contains("created:       2026-10-27 20:15"), "{text}");
        assert!(text.contains("last login:    2026-10-28 20:15"), "{text}");
        assert!(text.contains("last ip:       10.0.0.5"), "{text}");
        assert!(text.contains("failed logins: 2"), "{text}");
        assert!(text.contains("locale:        enUS"), "{text}");
        assert!(
            !text.contains("muted"),
            "an unmuted account shows no mute: {text}"
        );
        assert!(text.contains("characters:    none"), "{text}");
    }

    #[test]
    fn account_get_of_a_never_used_bot_says_never() {
        let account = Account {
            is_bot: true,
            ..Account::default()
        };

        let text = render_account(&account);

        assert!(text.contains("kind:          bot"), "{text}");
        assert!(text.contains("last login:    never"), "{text}");
        assert!(!text.contains("last ip"), "{text}");
    }

    #[test]
    fn account_get_shows_an_active_mute() {
        let account = Account {
            mute_until: EVENING,
            ..Account::default()
        };

        assert!(render_account(&account).contains("muted until:   2026-10-28 20:15"));
    }

    #[test]
    fn account_get_details_a_temporary_ban() {
        // Arrange
        let account = Account {
            banned: true,
            ban: Some(AccountBan {
                reason: "gold selling".to_owned(),
                banned_by: "gm".to_owned(),
                banned_at: EVENING,
                expires_at: EVENING + 3_600,
            }),
            ..Account::default()
        };

        // Act
        let text = render_account(&account);

        // Assert
        assert!(text.contains("banned:        true"), "{text}");
        assert!(text.contains("reason:      gold selling"), "{text}");
        assert!(text.contains("banned by:   gm"), "{text}");
        assert!(text.contains("since:       2026-10-28 20:15"), "{text}");
        assert!(text.contains("until:       2026-10-28 21:15"), "{text}");
    }

    #[test]
    fn account_get_calls_a_ban_without_expiry_permanent() {
        let account = Account {
            banned: true,
            ban: Some(AccountBan {
                expires_at: 0,
                banned_at: EVENING,
                ..AccountBan::default()
            }),
            ..Account::default()
        };

        assert!(render_account(&account).contains("until:       permanent"));
    }

    #[test]
    fn account_get_lists_characters_marking_deleted_ones_and_the_realm_count() {
        // Arrange
        let account = Account {
            characters: vec![
                character("Moonleaf", EVENING, false),
                character("Oldname", 0, true),
            ],
            character_counts: vec![RealmCharacterCount {
                realm_id: 1,
                realm_name: "OMaNGOS".to_owned(),
                count: 1,
            }],
            ..Account::default()
        };

        // Act
        let text = render_account(&account);

        // Assert
        assert!(
            text.contains(
                "    Moonleaf — level 60 Night Elf Druid, last logout 2026-10-28 20:15\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("    Oldname — level 60 Night Elf Druid, last logout never (deleted)\n"),
            "{text}"
        );
        assert!(text.contains("realm count:   OMaNGOS (#1): 1"), "{text}");
    }

    #[test]
    fn the_activity_table_aligns_columns_and_keeps_server_order() {
        // Arrange — newest first, as the server sorts them.
        let rows = vec![
            AccountActivity {
                username: "carl".to_owned(),
                is_bot: false,
                last_login: EVENING,
                character: Some(character("Moonleaf", EVENING, false)),
            },
            AccountActivity {
                username: "newbie".to_owned(),
                is_bot: false,
                last_login: 0,
                character: None,
            },
        ];

        // Act
        let text = render_table(&rows);

        // Assert
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "ACCOUNT  CHARACTER  LEVEL  RACE       CLASS  LAST LOGIN        LAST LOGOUT",
                "carl     Moonleaf   60     Night Elf  Druid  2026-10-28 20:15  2026-10-28 20:15",
                "newbie                                       never",
            ]
        );
    }

    #[test]
    fn the_activity_table_marks_bot_accounts() {
        let rows = vec![AccountActivity {
            username: "rndbot1".to_owned(),
            is_bot: true,
            last_login: 0,
            character: None,
        }];

        assert!(render_table(&rows).contains("rndbot1 (bot)"));
    }

    #[test]
    fn an_empty_activity_table_says_so() {
        assert_eq!(render_table(&[]), "no accounts\n");
    }
}
