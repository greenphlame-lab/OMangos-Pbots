//! The files a realm advertises to its players — game clients, addon packs, tools, patches.
//!
//! The rows live in `portal.download`, written only through realmd's `AdminService`
//! (`mangos-admin download ...`); the portal reads them. A row with no `realm_id` is site-wide and
//! is shown in its own section rather than under a realm.
//!
//! The view component lives in `app.rs` alongside the other cards; this module owns the data types,
//! the `#[server]` function, and the two display vocabularies.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

/// One download link, as the portal renders it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    /// The link text, e.g. "Windows Client".
    pub label: String,
    /// Where the file lives (off-site; always `http`/`https`, see [`is_web_url`]).
    pub url: String,
    /// What the file is — one of [`DOWNLOAD_KINDS`], which decides its section.
    pub kind: String,
    /// Which platform it is built for — one of [`DOWNLOAD_PLATFORMS`], which picks its icon.
    pub platform: String,
    /// A short operator note, rendered as a badge beside the label. Empty = none.
    pub note: String,
}

/// Every download in one scope: a realm's, or — when `realm` is `None` — the site-wide set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadGroup {
    /// The realm these belong to, or `None` for the downloads tied to no realm.
    pub realm: Option<String>,
    /// The downloads, in the operator's chosen order.
    pub items: Vec<Download>,
}

/// The section headings, as `(portal.download.kind, heading)`, in the order the card lists them.
///
/// This mirrors the vocabulary realmd validates writes against
/// (`bin/realmd/src/admin/db.rs`'s `DownloadKind`). The two are deliberately *not* shared: the
/// portal pins sqlx 0.8 while the workspace is on 0.9, and a crate for four string constants is not
/// worth that version-boundary friction. Drift is safe by construction — an unrecognised kind falls
/// into [`OTHER_HEADING`] rather than disappearing.
pub const DOWNLOAD_KINDS: [(&str, &str); 4] = [
    ("client", "Game client"),
    ("addons", "Add-ons"),
    ("tools", "Tools"),
    ("patch", "Patches"),
];

/// Where a download whose `kind` this build does not recognise is filed.
pub const OTHER_HEADING: &str = "Other";

/// The platform vocabulary, mirroring realmd's `DownloadPlatform` for the same reason
/// [`DOWNLOAD_KINDS`] does.
pub const DOWNLOAD_PLATFORMS: [&str; 4] = ["any", "windows", "macos", "linux"];

/// The section heading a download's `kind` files it under.
#[must_use]
pub fn kind_heading(kind: &str) -> &'static str {
    DOWNLOAD_KINDS
        .iter()
        .find(|(value, _)| *value == kind)
        .map_or(OTHER_HEADING, |(_, heading)| *heading)
}

/// Whether `url` is an absolute `http`/`https` URL.
///
/// The control plane already refuses anything else, so this is the second of two checks, not the
/// only one: `url` is rendered into an `href`, and while leptos escapes the attribute's value, a
/// `javascript:` URL in an `href` still executes. The column outlives any one writer — a hand-edited
/// row must not be able to put a script on a player-facing page.
#[must_use]
pub fn is_web_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    !rest.is_empty()
        && (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
}

/// The raw download columns joined to their realm's name.
#[cfg(feature = "ssr")]
type DownloadRow = (Option<String>, String, String, String, String, String);

/// Every configured download, grouped by scope, in display order.
///
/// The site-wide set comes first (`realm_id NULLS FIRST`), then each realm's, and within a scope the
/// operator's `sort_order`.
#[server]
pub async fn list_downloads() -> Result<Vec<DownloadGroup>, ServerFnError> {
    let pool = expect_context::<crate::app::DbPool>();
    let rows: Vec<DownloadRow> = sqlx::query_as(
        "SELECT r.name, d.label, d.url, d.kind, d.platform, d.note \
         FROM portal.download d \
         LEFT JOIN realm.list r ON r.id = d.realm_id \
         ORDER BY d.realm_id NULLS FIRST, d.sort_order, d.id",
    )
    .fetch_all(&pool)
    .await?;

    Ok(group_downloads(rows.into_iter().map(
        |(realm, label, url, kind, platform, note)| {
            (
                realm,
                Download {
                    label,
                    url,
                    kind,
                    platform,
                    note,
                },
            )
        },
    )))
}

/// Collects `(realm, download)` pairs, already in display order, into one group per scope.
///
/// Split out from the query so the grouping — the part with a rule worth stating, that rows keep
/// their order and a scope keeps its rows — is testable without a database.
#[must_use]
pub fn group_downloads(
    rows: impl IntoIterator<Item = (Option<String>, Download)>,
) -> Vec<DownloadGroup> {
    let mut groups: Vec<DownloadGroup> = Vec::new();
    for (realm, download) in rows {
        // A non-web URL never reaches the page: see `is_web_url`.
        if !is_web_url(&download.url) {
            continue;
        }
        match groups.last_mut() {
            Some(group) if group.realm == realm => group.items.push(download),
            _ => groups.push(DownloadGroup {
                realm,
                items: vec![download],
            }),
        }
    }
    // A scope whose every row was filtered out cannot happen (a group is only created by a kept
    // row), so there is nothing to prune here.
    groups
}

/// Splits one scope's downloads into sections by kind, in [`DOWNLOAD_KINDS`] order with the
/// unrecognised ones last, dropping the sections nothing landed in.
///
/// Ordering *within* a section stays the operator's `sort_order` — the sections group the list, they
/// do not re-rank it. A scope whose rows are all one kind comes back as a single section, which is
/// what lets the card skip the headings entirely for the common case.
#[must_use]
pub fn kind_sections(items: Vec<Download>) -> Vec<(&'static str, Vec<Download>)> {
    let mut sections: Vec<(&'static str, Vec<Download>)> = DOWNLOAD_KINDS
        .iter()
        .map(|(_, heading)| (*heading, Vec::new()))
        .chain(std::iter::once((OTHER_HEADING, Vec::new())))
        .collect();
    for item in items {
        let heading = kind_heading(&item.kind);
        if let Some((_, bucket)) = sections.iter_mut().find(|(name, _)| *name == heading) {
            bucket.push(item);
        }
    }
    sections.retain(|(_, bucket)| !bucket.is_empty());
    sections
}

#[cfg(test)]
mod tests {
    use super::{
        DOWNLOAD_KINDS, DOWNLOAD_PLATFORMS, Download, OTHER_HEADING, group_downloads, is_web_url,
        kind_heading, kind_sections,
    };

    /// A download with the given label and url, so each test varies only what it is about.
    fn download(label: &str, url: &str) -> Download {
        Download {
            label: label.to_owned(),
            url: url.to_owned(),
            kind: "client".to_owned(),
            platform: "windows".to_owned(),
            note: String::new(),
        }
    }

    /// Each group's labels, so an assertion can name the whole shape rather than index into it.
    fn labels_of(groups: &[super::DownloadGroup]) -> Vec<Vec<&str>> {
        groups
            .iter()
            .map(|group| group.items.iter().map(|d| d.label.as_str()).collect())
            .collect()
    }

    /// The same, with an explicit kind.
    fn of_kind(label: &str, kind: &str) -> Download {
        Download {
            kind: kind.to_owned(),
            ..download(label, "https://e.com/f.zip")
        }
    }

    #[test]
    fn every_kind_has_a_heading() {
        for (kind, heading) in DOWNLOAD_KINDS {
            assert_eq!(kind_heading(kind), heading, "{kind} should have a section");
        }
    }

    #[test]
    fn an_unknown_kind_falls_back_to_other() {
        // realmd validates writes, so this only happens if the table was edited by hand — the row
        // still has to render.
        assert_eq!(kind_heading("screensaver"), OTHER_HEADING);
    }

    #[test]
    fn the_platform_vocabulary_starts_with_the_neutral_one() {
        // `any` is the column default, so it must be a value this build recognises.
        assert_eq!(DOWNLOAD_PLATFORMS.first(), Some(&"any"));
    }

    #[test]
    fn grouping_keeps_each_scope_together_in_order() {
        // Arrange — the query's order: site-wide first, then one realm at a time.
        let rows = vec![
            (None, download("Addon Pack", "https://e.com/a.zip")),
            (
                Some("Karazhan".to_owned()),
                download("Windows", "https://e.com/w.zip"),
            ),
            (
                Some("Karazhan".to_owned()),
                download("Linux", "https://e.com/l.zip"),
            ),
            (
                Some("Emerald".to_owned()),
                download("Windows", "https://e.com/w2.zip"),
            ),
        ];

        // Act
        let groups = group_downloads(rows);

        // Assert
        let shape: Vec<(Option<&str>, usize)> = groups
            .iter()
            .map(|g| (g.realm.as_deref(), g.items.len()))
            .collect();
        assert_eq!(
            shape,
            [(None, 1), (Some("Karazhan"), 2), (Some("Emerald"), 1)]
        );
    }

    #[test]
    fn grouping_preserves_the_order_within_a_scope() {
        let rows = vec![
            (
                Some("Karazhan".to_owned()),
                download("first", "https://e.com/1.zip"),
            ),
            (
                Some("Karazhan".to_owned()),
                download("second", "https://e.com/2.zip"),
            ),
        ];

        let groups = group_downloads(rows);

        assert_eq!(labels_of(&groups), [["first", "second"]]);
    }

    #[test]
    fn non_web_urls_are_dropped_before_they_reach_the_page() {
        // Arrange
        let rows = vec![
            (None, download("evil", "javascript:alert(1)")),
            (None, download("fine", "https://e.com/ok.zip")),
        ];

        // Act
        let groups = group_downloads(rows);

        // Assert
        assert_eq!(labels_of(&groups), [["fine"]]);
    }

    #[test]
    fn web_urls_are_accepted_in_either_case() {
        assert!(is_web_url("http://example.com/a.zip"));
        assert!(is_web_url("HTTPS://example.com/a.zip"));
    }

    #[test]
    fn no_downloads_means_no_groups() {
        assert!(group_downloads(Vec::new()).is_empty());
    }

    #[test]
    fn one_kind_yields_one_section() {
        // This is the case the card renders without any headings at all.
        let sections = kind_sections(vec![of_kind("a", "client"), of_kind("b", "client")]);

        let headings: Vec<&str> = sections.iter().map(|(heading, _)| *heading).collect();
        assert_eq!(headings, ["Game client"]);
    }

    #[test]
    fn sections_follow_the_declared_kind_order() {
        // Arrange — supplied addons-first.
        let items = vec![of_kind("pack", "addons"), of_kind("game", "client")];

        // Act
        let sections = kind_sections(items);

        // Assert
        let headings: Vec<&str> = sections.iter().map(|(heading, _)| *heading).collect();
        assert_eq!(headings, ["Game client", "Add-ons"]);
    }

    #[test]
    fn an_unrecognised_kind_sorts_last() {
        let sections = kind_sections(vec![
            of_kind("mystery", "screensaver"),
            of_kind("game", "client"),
        ]);

        let headings: Vec<&str> = sections.iter().map(|(heading, _)| *heading).collect();
        assert_eq!(headings, ["Game client", OTHER_HEADING]);
    }

    #[test]
    fn sectioning_keeps_the_operators_order_within_a_section() {
        let items = vec![of_kind("first", "client"), of_kind("second", "client")];

        let sections = kind_sections(items);

        let labels: Vec<Vec<&str>> = sections
            .iter()
            .map(|(_, items)| items.iter().map(|d| d.label.as_str()).collect())
            .collect();
        assert_eq!(labels, [["first", "second"]]);
    }

    #[test]
    fn empty_sections_are_dropped() {
        assert!(kind_sections(Vec::new()).is_empty());
    }
}
