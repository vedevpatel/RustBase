//! What the project switcher lists and how typing narrows it.
//!
//! Everything here reads memory and does no I/O, so opening the switcher and
//! every keystroke after it cost the same whether or not a project has ever
//! connected. The window code that draws it lives in `crate::switcher`.

use super::cache::CatalogSnapshot;
use super::management::Discovery;
use super::workspace::{Link, Workspace};
use crate::ui::link_status;

/// One row of the switcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    /// Organization or self-hosted marker, then the host.
    pub detail: String,
    pub link: Link,
    /// Tables seen the last time this project connected.
    pub tables: Option<usize>,
    pub active: bool,
    /// Lowercase text the query is matched against, best field first.
    keywords: Vec<String>,
}

impl Entry {
    #[cfg(test)]
    pub fn for_test(id: &str, name: &str, detail: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            detail: detail.to_owned(),
            link: Link::Idle,
            tables: None,
            active: false,
            keywords: vec![name.to_lowercase(), detail.to_lowercase()],
        }
    }

    /// The whole row as one phrase, for assistive technology: the name, where
    /// the project lives, whether it is connected, and which one is current.
    pub fn accessible_name(&self) -> String {
        let mut name = format!(
            "{}, {}, {}",
            self.name,
            self.detail,
            link_status(self.link).1
        );
        match self.tables {
            Some(1) => name.push_str(", 1 table"),
            Some(n) => name.push_str(&format!(", {n} tables")),
            None => {}
        }
        if self.active {
            name.push_str(", current project");
        }
        name
    }

    /// The first letter or digit of the name, upper case, for the avatar.
    pub fn initial(&self) -> String {
        self.name
            .chars()
            .find(|c| c.is_alphanumeric())
            .or_else(|| self.name.chars().next())
            .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect())
    }
}

/// Adds what tells same-named projects apart to their detail lines. Two rows
/// that share a name and a detail get the port, database, user and project
/// reference wherever those differ, and a number if nothing does. Rows that
/// are already distinguishable are left alone.
fn distinguish(entries: &mut [Entry], qualifiers: &[[String; 4]]) {
    const LABELS: [&str; 4] = ["port", "database", "user", "ref"];
    let mut seen = vec![false; entries.len()];
    for first in 0..entries.len() {
        if seen[first] {
            continue;
        }
        let group: Vec<usize> = (first..entries.len())
            .filter(|&other| {
                entries[other].name.to_lowercase() == entries[first].name.to_lowercase()
                    && entries[other].detail == entries[first].detail
            })
            .collect();
        for &member in &group {
            seen[member] = true;
        }
        if group.len() < 2 {
            continue;
        }
        let differing: Vec<usize> = (0..LABELS.len())
            .filter(|&field| {
                group
                    .iter()
                    .any(|&member| qualifiers[member][field] != qualifiers[first][field])
            })
            .collect();
        for (number, &member) in group.iter().enumerate() {
            let mut extra: Vec<String> = differing
                .iter()
                .filter(|&&field| !qualifiers[member][field].is_empty())
                .map(|&field| format!("{} {}", LABELS[field], qualifiers[member][field]))
                .collect();
            if differing.is_empty() {
                extra.push(format!("#{}", number + 1));
            }
            let entry = &mut entries[member];
            for text in &extra {
                entry.detail.push_str(" · ");
                entry.detail.push_str(text);
                entry.keywords.push(text.to_lowercase());
            }
        }
    }
}

/// The rows for every saved project, in list order. Reads the in-memory
/// cache only.
pub fn entries(workspace: &Workspace) -> Vec<Entry> {
    let active = workspace.active().map(|profile| profile.id.as_str());
    let mut qualifiers = Vec::new();
    let mut entries: Vec<Entry> = workspace
        .profiles()
        .iter()
        .map(|profile| {
            qualifiers.push([
                profile.port.to_string(),
                profile.database.clone(),
                profile.user.clone(),
                profile.project_ref.clone().unwrap_or_default(),
            ]);
            let organization = profile
                .account_id
                .as_deref()
                .zip(profile.project_ref.as_deref())
                .and_then(|(account, project_ref)| {
                    let view = workspace.cache().view::<Discovery>(account);
                    let discovery = view.value?;
                    let project = discovery
                        .projects
                        .iter()
                        .find(|project| project.project_ref == project_ref)?;
                    let slug = &project.organization_slug;
                    Some(
                        discovery
                            .organizations
                            .iter()
                            .find(|organization| &organization.slug == slug)
                            .map_or_else(|| slug.clone(), |organization| organization.name.clone()),
                    )
                });
            let tables = workspace
                .cache()
                .view::<CatalogSnapshot>(&profile.id)
                .value
                .map(|snapshot| snapshot.tables.len());
            let origin = match (&organization, &profile.project_ref) {
                (Some(organization), _) => organization.clone(),
                (None, Some(_)) => "Supabase".to_owned(),
                (None, None) => "Self-hosted".to_owned(),
            };
            let mut keywords = vec![profile.name.to_lowercase()];
            keywords.extend(profile.project_ref.iter().map(|text| text.to_lowercase()));
            keywords.extend(organization.iter().map(|text| text.to_lowercase()));
            keywords.push(profile.host.to_lowercase());
            Entry {
                id: profile.id.clone(),
                name: profile.name.clone(),
                detail: format!("{origin} · {}", profile.host),
                link: workspace.link(&profile.id),
                tables,
                active: active == Some(profile.id.as_str()),
                keywords,
            }
        })
        .collect();
    distinguish(&mut entries, &qualifiers);
    entries
}

/// How well one word matches an entry; lower is better, `None` is no match.
fn score_word(entry: &Entry, word: &str) -> Option<u8> {
    let name = &entry.keywords[0];
    if name.starts_with(word) {
        return Some(0);
    }
    if name
        .split(|c: char| !c.is_alphanumeric())
        .any(|part| part.starts_with(word))
    {
        return Some(1);
    }
    if name.contains(word) {
        return Some(2);
    }
    if entry.keywords[1..].iter().any(|field| field.contains(word)) {
        return Some(3);
    }
    // The letters in order, as in "mpr" for "my-production".
    let mut letters = name.chars();
    word.chars()
        .all(|wanted| letters.any(|c| c == wanted))
        .then_some(4)
}

/// Indexes into `entries`, best match first. Every word of the query must
/// match. An empty query lists everything in order.
pub fn rank(entries: &[Entry], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut hits: Vec<(u32, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let mut total = 0u32;
            for word in &words {
                total += u32::from(score_word(entry, word)?);
            }
            Some((total, index))
        })
        .collect();
    hits.sort();
    hits.into_iter().map(|(_, index)| index).collect()
}

/// Moves a selection by `delta` rows, wrapping at both ends.
pub fn step(selected: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    (selected as isize + delta).rem_euclid(len as isize) as usize
}

/// Where the selection starts: on the active project when it is listed.
pub fn initial_selection(entries: &[Entry], ranked: &[usize]) -> usize {
    ranked
        .iter()
        .position(|&index| entries[index].active)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Entry> {
        vec![
            Entry::for_test("a", "analytics", "Acme · db.aaa.supabase.co"),
            Entry::for_test("b", "my-production", "Acme · db.bbb.supabase.co"),
            Entry::for_test("c", "staging", "Self-hosted · pg.internal"),
        ]
    }

    fn names(entries: &[Entry], ranked: &[usize]) -> Vec<String> {
        ranked.iter().map(|&i| entries[i].name.clone()).collect()
    }

    #[test]
    fn empty_query_keeps_list_order() {
        let entries = sample();
        assert_eq!(rank(&entries, ""), vec![0, 1, 2]);
        assert_eq!(rank(&entries, "   "), vec![0, 1, 2]);
    }

    #[test]
    fn prefix_beats_word_start_beats_substring() {
        let entries = vec![
            Entry::for_test("1", "xprod", ""),
            Entry::for_test("2", "my-prod", ""),
            Entry::for_test("3", "prod-eu", ""),
        ];
        assert_eq!(
            names(&entries, &rank(&entries, "prod")),
            ["prod-eu", "my-prod", "xprod"]
        );
    }

    #[test]
    fn other_fields_match_after_the_name() {
        let entries = sample();
        assert_eq!(
            names(&entries, &rank(&entries, "acme")),
            ["analytics", "my-production"]
        );
        assert_eq!(names(&entries, &rank(&entries, "internal")), ["staging"]);
    }

    #[test]
    fn every_word_must_match() {
        let entries = sample();
        assert_eq!(
            names(&entries, &rank(&entries, "acme prod")),
            ["my-production"]
        );
        assert!(rank(&entries, "acme staging").is_empty());
    }

    #[test]
    fn letters_in_order_match_loosely() {
        let entries = sample();
        assert_eq!(names(&entries, &rank(&entries, "mpr")), ["my-production"]);
        assert!(rank(&entries, "zzz").is_empty());
    }

    #[test]
    fn matching_ignores_case() {
        let entries = sample();
        assert_eq!(names(&entries, &rank(&entries, "STAG")), ["staging"]);
    }

    fn pair(detail: &str) -> Vec<Entry> {
        vec![
            Entry::for_test("a", "Billing", detail),
            Entry::for_test("b", "billing", detail),
            Entry::for_test("c", "Analytics", detail),
        ]
    }

    fn q(port: &str, database: &str, user: &str, project_ref: &str) -> [String; 4] {
        [port, database, user, project_ref].map(str::to_owned)
    }

    #[test]
    fn same_named_projects_are_told_apart_by_what_differs() {
        let mut entries = pair("Self-hosted · localhost");
        let qualifiers = [
            q("5432", "app", "reader", ""),
            q("5433", "app", "reader", ""),
            q("5432", "app", "reader", ""),
        ];
        distinguish(&mut entries, &qualifiers);
        assert_eq!(entries[0].detail, "Self-hosted · localhost · port 5432");
        assert_eq!(entries[1].detail, "Self-hosted · localhost · port 5433");
        // A project with a name of its own is left alone.
        assert_eq!(entries[2].detail, "Self-hosted · localhost");
        // What was added can be searched for.
        assert_eq!(rank(&entries, "5433"), vec![1]);
    }

    #[test]
    fn several_differences_are_all_shown_and_identical_rows_are_numbered() {
        let mut entries = pair("Acme · db.example");
        distinguish(
            &mut entries,
            &[
                q("5432", "one", "alice", "abcdefghijklmnopqrst"),
                q("5432", "two", "alice", "tsrqponmlkjihgfedcba"),
                q("5432", "one", "alice", ""),
            ],
        );
        assert_eq!(
            entries[0].detail,
            "Acme · db.example · database one · ref abcdefghijklmnopqrst"
        );
        assert_eq!(
            entries[1].detail,
            "Acme · db.example · database two · ref tsrqponmlkjihgfedcba"
        );

        let mut same = pair("Acme · db.example");
        let one = q("5432", "one", "alice", "");
        distinguish(&mut same, &[one.clone(), one.clone(), one]);
        assert_eq!(same[0].detail, "Acme · db.example · #1");
        assert_eq!(same[1].detail, "Acme · db.example · #2");
        assert_eq!(same[2].detail, "Acme · db.example");
    }

    #[test]
    fn different_details_need_nothing_added() {
        let mut entries = vec![
            Entry::for_test("a", "Billing", "Acme · one.example"),
            Entry::for_test("b", "Billing", "Acme · two.example"),
        ];
        let before = entries.clone();
        distinguish(&mut entries, &[q("1", "a", "u", ""), q("2", "b", "v", "")]);
        assert_eq!(entries, before);
    }

    #[test]
    fn a_row_reads_as_one_phrase_with_its_connection_and_place_in_the_list() {
        let mut entry = Entry::for_test("a", "Billing", "Acme · localhost");
        assert_eq!(
            entry.accessible_name(),
            "Billing, Acme · localhost, Not connected"
        );
        entry.link = Link::Online;
        entry.tables = Some(31);
        entry.active = true;
        assert_eq!(
            entry.accessible_name(),
            "Billing, Acme · localhost, Connected, 31 tables, current project"
        );
        entry.link = Link::Offline {
            attempts: 1,
            retry_at: 0,
        };
        entry.tables = Some(1);
        entry.active = false;
        assert_eq!(
            entry.accessible_name(),
            "Billing, Acme · localhost, Offline, 1 table"
        );
    }

    #[test]
    fn the_avatar_uses_the_first_letter_or_digit() {
        let initial = |name: &str| Entry::for_test("a", name, "").initial();
        assert_eq!(initial("billing"), "B");
        assert_eq!(initial("  ~my-prod"), "M");
        assert_eq!(initial("élan"), "É");
        assert_eq!(initial("42 lanes"), "4");
        assert_eq!(initial("—"), "—");
    }

    #[test]
    fn selection_wraps_and_survives_an_empty_list() {
        assert_eq!(step(0, 3, -1), 2);
        assert_eq!(step(2, 3, 1), 0);
        assert_eq!(step(1, 3, 1), 2);
        assert_eq!(step(0, 0, 1), 0);
    }

    #[test]
    fn selection_starts_on_the_active_project() {
        let mut entries = sample();
        entries[1].active = true;
        let ranked = rank(&entries, "");
        assert_eq!(initial_selection(&entries, &ranked), 1);
        let ranked = rank(&entries, "stag");
        assert_eq!(initial_selection(&entries, &ranked), 0);
    }
}
