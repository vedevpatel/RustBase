//! What the project switcher lists and how typing narrows it.
//!
//! Everything here reads memory and does no I/O, so opening the switcher and
//! every keystroke after it cost the same whether or not a project has ever
//! connected. The window code that draws it lives in `crate::switcher`.

use super::cache::CatalogSnapshot;
use super::management::Discovery;
use super::workspace::{Link, Workspace};

/// What to say next to a project's name, when there is something to say.
pub fn link_label(link: Link) -> Option<&'static str> {
    match link {
        Link::Idle | Link::Online => None,
        Link::Connecting { .. } => Some("Connecting"),
        Link::Offline { .. } => Some("Offline"),
        Link::NeedsPassword => Some("Password needed"),
        Link::Misconfigured => Some("Check settings"),
    }
}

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
}

/// The rows for every saved project, in list order. Reads the in-memory
/// cache only.
pub fn entries(workspace: &Workspace) -> Vec<Entry> {
    let active = workspace.active().map(|profile| profile.id.as_str());
    workspace
        .profiles()
        .iter()
        .map(|profile| {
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
        .collect()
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
