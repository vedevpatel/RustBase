//! What the project switcher lists and how typing narrows it.
//!
//! Everything here reads memory and does no I/O, so opening the switcher and
//! every keystroke after it cost the same whether or not a project has ever
//! connected. The window code that draws it lives in `crate::switcher`.

use std::collections::HashMap;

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
    /// What tells this project from another with the same name and detail:
    /// short, so the row can show it whole even when `detail` is cut off.
    /// Empty when nothing needs telling apart.
    pub distinguisher: String,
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
            distinguisher: String::new(),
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
            self.full_detail(),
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

    /// The detail with whatever tells it from a same-named project, whole:
    /// for the tooltip and for assistive technology.
    pub fn full_detail(&self) -> String {
        if self.distinguisher.is_empty() {
            self.detail.clone()
        } else {
            format!("{} · {}", self.detail, self.distinguisher)
        }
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

/// Gives same-named projects a short `distinguisher`. Rows that share a name
/// (any case) and a detail are grouped once, by a key built once per row, so
/// the work is linear in the number of projects. Within a group, the port,
/// database, user and project reference are shown wherever they differ. Rows
/// that are still identical after that, because a third project differed but
/// these two did not, are numbered in list order. Display order never changes.
fn distinguish(entries: &mut [Entry], qualifiers: &[[String; 4]]) {
    /// Project references are 20 letters; the start of one is enough when the
    /// starts differ.
    const REF_PREFIX: usize = 8;

    let keys: Vec<(String, &str)> = entries
        .iter()
        .map(|entry| (entry.name.to_lowercase(), entry.detail.as_str()))
        .collect();
    let mut by_key: HashMap<&(String, &str), usize> = HashMap::with_capacity(entries.len());
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (index, key) in keys.iter().enumerate() {
        let group = *by_key.entry(key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[group].push(index);
    }

    let mut found: Vec<(usize, String)> = Vec::new();
    for group in groups.iter().filter(|group| group.len() > 1) {
        let differ: [bool; 4] = std::array::from_fn(|field| {
            group
                .iter()
                .any(|&member| qualifiers[member][field] != qualifiers[group[0]][field])
        });
        // The start of a reference is enough only if cutting every one of
        // them short leaves as many different ones as there were.
        let starts: std::collections::HashSet<&str> = group
            .iter()
            .map(|&member| {
                let reference = &qualifiers[member][3];
                reference.get(..REF_PREFIX).unwrap_or(reference)
            })
            .collect();
        let whole: std::collections::HashSet<&str> = group
            .iter()
            .map(|&member| qualifiers[member][3].as_str())
            .collect();
        let short_ref = starts.len() == whole.len();
        let parts: Vec<String> = group
            .iter()
            .map(|&member| {
                let [port, database, user, reference] = &qualifiers[member];
                let mut parts = Vec::new();
                if differ[0] {
                    parts.push(format!("port {port}"));
                }
                if differ[1] {
                    parts.push(format!("db {database}"));
                }
                if differ[2] {
                    parts.push(format!("user {user}"));
                }
                if differ[3] && !reference.is_empty() {
                    let shown = if short_ref {
                        reference.get(..REF_PREFIX).unwrap_or(reference)
                    } else {
                        reference
                    };
                    parts.push(format!("ref {shown}"));
                }
                parts.join(" · ")
            })
            .collect();
        // Members that are still alike are numbered, in list order.
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let mut alike: HashMap<&str, usize> = HashMap::new();
        for text in &parts {
            *alike.entry(text.as_str()).or_default() += 1;
        }
        for (&member, text) in group.iter().zip(&parts) {
            let distinguisher = if alike[text.as_str()] > 1 {
                let number = seen.entry(text.as_str()).or_default();
                *number += 1;
                if text.is_empty() {
                    format!("#{number}")
                } else {
                    format!("{text} #{number}")
                }
            } else {
                text.clone()
            };
            found.push((member, distinguisher));
        }
    }
    for (member, distinguisher) in found {
        let entry = &mut entries[member];
        entry.keywords.push(distinguisher.to_lowercase());
        entry.distinguisher = distinguisher;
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
                distinguisher: String::new(),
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

    fn marks(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.distinguisher.as_str()).collect()
    }

    #[test]
    fn same_named_projects_are_told_apart_by_what_differs() {
        let mut entries = pair("Self-hosted · localhost");
        distinguish(
            &mut entries,
            &[
                q("5432", "app", "reader", ""),
                q("5433", "app", "reader", ""),
                q("5432", "app", "reader", ""),
            ],
        );
        // The names differ only in case, so these two are the same name.
        assert_eq!(marks(&entries), ["port 5432", "port 5433", ""]);
        // A project with a name of its own is left alone, and the visible
        // detail line is untouched.
        assert_eq!(entries[0].detail, "Self-hosted · localhost");
        assert_eq!(
            entries[1].full_detail(),
            "Self-hosted · localhost · port 5433"
        );
        // What was added can be searched for.
        assert_eq!(rank(&entries, "5433"), vec![1]);
    }

    #[test]
    fn several_differences_are_all_shown_briefly() {
        let mut entries = pair("Acme · db.example");
        distinguish(
            &mut entries,
            &[
                q("5432", "one", "alice", "abcdefghijklmnopqrst"),
                q("5432", "two", "alice", "tsrqponmlkjihgfedcba"),
                q("5432", "one", "alice", ""),
            ],
        );
        // The reference is cut to its start, since the starts differ.
        assert_eq!(entries[0].distinguisher, "db one · ref abcdefgh");
        assert_eq!(entries[1].distinguisher, "db two · ref tsrqponm");
        assert_eq!(entries[2].distinguisher, "");
    }

    #[test]
    fn references_that_share_a_start_are_shown_whole() {
        let mut entries = pair("Acme · db.example");
        entries.truncate(2);
        distinguish(
            &mut entries,
            &[
                q("5432", "a", "u", "abcdefghijklmnopqrst"),
                q("5432", "a", "u", "abcdefghzzzzzzzzzzzz"),
            ],
        );
        assert_eq!(entries[0].distinguisher, "ref abcdefghijklmnopqrst");
        assert_eq!(entries[1].distinguisher, "ref abcdefghzzzzzzzzzzzz");
    }

    #[test]
    fn identical_qualifiers_are_numbered_in_list_order() {
        let mut entries = pair("Acme · db.example");
        let one = q("5432", "one", "alice", "");
        distinguish(&mut entries, &[one.clone(), one.clone(), one]);
        assert_eq!(marks(&entries), ["#1", "#2", ""]);
        assert_ne!(entries[0].full_detail(), entries[1].full_detail());
    }

    #[test]
    fn a_third_project_that_differs_does_not_hide_two_that_do_not() {
        // a and b are alike in everything; c differs by port. Showing only the
        // port would leave a and b indistinguishable.
        let mut entries = vec![
            Entry::for_test("a", "Billing", "Acme · db.example"),
            Entry::for_test("b", "Billing", "Acme · db.example"),
            Entry::for_test("c", "Billing", "Acme · db.example"),
        ];
        distinguish(
            &mut entries,
            &[
                q("5432", "app", "u", ""),
                q("5432", "app", "u", ""),
                q("5433", "app", "u", ""),
            ],
        );
        assert_eq!(
            marks(&entries),
            ["port 5432 #1", "port 5432 #2", "port 5433"]
        );
        let all: std::collections::HashSet<String> =
            entries.iter().map(Entry::full_detail).collect();
        assert_eq!(all.len(), 3, "every row reads differently");
        // Negative control: before numbering, a and b would have matched.
        assert_eq!(
            entries[0].distinguisher.trim_end_matches(" #1"),
            entries[1].distinguisher.trim_end_matches(" #2")
        );
    }

    #[test]
    fn long_identifiers_leave_the_distinguisher_short_and_the_detail_whole() {
        let host = "db.a-very-long-hostname-that-the-row-will-cut-off.example.com";
        let org = "An Organization With A Remarkably Long Display Name Inc";
        let detail = format!("{org} · {host}");
        let mut entries = vec![
            Entry::for_test("a", "Billing", &detail),
            Entry::for_test("b", "Billing", &detail),
        ];
        distinguish(
            &mut entries,
            &[
                q("5432", "app", "u", "abcdefghijklmnopqrst"),
                q("5433", "app", "u", "abcdefghijklmnopqrst"),
            ],
        );
        // The distinguisher is what the row shows in full; it does not grow
        // with the host or the organization.
        assert_eq!(marks(&entries), ["port 5432", "port 5433"]);
        assert!(entries.iter().all(|e| e.distinguisher.len() < 16));
        // The whole text, for the tooltip and for assistive technology.
        assert_eq!(entries[0].full_detail(), format!("{detail} · port 5432"));
        assert!(entries[1].accessible_name().contains(host));
        assert!(entries[1].accessible_name().contains("port 5433"));
    }

    #[test]
    fn grouping_keeps_list_order_and_is_not_quadratic() {
        // 4,000 projects in 2,000 same-named pairs, interleaved so a pair's
        // members are far apart. Quadratic grouping would be 16 million
        // comparisons; this is two passes.
        let n = 2_000;
        let mut entries: Vec<Entry> = (0..n * 2)
            .map(|i| Entry::for_test(&i.to_string(), &format!("project {}", i % n), "Acme · h"))
            .collect();
        let qualifiers: Vec<[String; 4]> = (0..n * 2)
            .map(|i| q(&(5432 + i / n).to_string(), "app", "u", ""))
            .collect();
        let started = std::time::Instant::now();
        distinguish(&mut entries, &qualifiers);
        assert!(started.elapsed() < std::time::Duration::from_millis(250));
        for (i, entry) in entries.iter().enumerate() {
            assert_eq!(entry.id, i.to_string(), "order is untouched");
            assert_eq!(entry.distinguisher, format!("port {}", 5432 + i / n));
        }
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
