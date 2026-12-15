//! What the Supabase section decides, apart from how it is drawn: the words
//! for each failure, which projects match a search, and the defaults for a
//! new connection. None of this touches GPUI, so it is tested directly.

use std::collections::HashSet;

use super::management::{ApiError, Discovery, Organization, Project, ProjectDetail};
use super::store::{Account, Profile};
use crate::postgres::Endpoint;

/// The API address for the running app: always the official one.
///
/// There is deliberately no environment or setting that changes it. A mock
/// endpoint is passed in by the native fixtures (`open_supabase_fixture`), which
/// run against an in-memory keychain and fake tokens, so a real personal access
/// token is never sent anywhere else.
pub fn api_base() -> String {
    super::management::DEFAULT_BASE.into()
}

/// One line saying what happened and one saying what to do about it.
pub struct Message {
    pub what: String,
    pub next: &'static str,
}

pub fn explain(error: &ApiError) -> Message {
    let next = match error {
        ApiError::Unauthorized => "Create a new personal access token and paste it here.",
        ApiError::Forbidden => "Create a token with read access to organizations and projects.",
        ApiError::Timeout | ApiError::Unreachable => {
            "Check your connection. Saved projects keep working offline."
        }
        ApiError::RateLimited { .. } => "Wait a moment, then refresh.",
        ApiError::Server(_) | ApiError::Malformed => "Try again in a moment.",
        ApiError::NotFound => "The project may have been deleted. Refresh the list.",
        ApiError::Invalid(_) => "Check the API address setting.",
    };
    Message {
        what: error.to_string(),
        next,
    }
}

/// "just now", "3 min ago", "2 h ago", "4 d ago".
pub fn ago(now: i64, then: i64) -> String {
    let seconds = (now - then).max(0);
    match seconds {
        0..=44 => "just now".into(),
        45..=3599 => format!("{} min ago", (seconds + 30) / 60),
        3600..=86_399 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86_400),
    }
}

/// A label for a new account, taken from what the token can see.
pub fn account_label(discovery: &Discovery) -> String {
    match discovery.organizations.as_slice() {
        [] => "Supabase".to_owned(),
        [only] => only.name.clone(),
        [first, rest @ ..] => format!("{} +{}", first.name, rest.len()),
    }
}

pub struct Row<'a> {
    pub project: &'a Project,
    /// Already saved as a connection for this account.
    pub added: bool,
}

pub struct Group<'a> {
    pub organization: &'a Organization,
    /// This token may not list the organization's projects.
    pub inaccessible: bool,
    pub rows: Vec<Row<'a>>,
}

/// Projects grouped by organization, filtered by a search over name,
/// reference, region and organization. Preview branches are left out: they
/// are separate databases, not projects to open from a list.
pub fn groups<'a>(discovery: &'a Discovery, query: &str, saved: &HashSet<&str>) -> Vec<Group<'a>> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|term| term.to_lowercase())
        .collect();
    discovery
        .organizations
        .iter()
        .filter_map(|organization| {
            let inaccessible = discovery.inaccessible.contains(&organization.slug);
            let rows: Vec<_> = discovery
                .projects
                .iter()
                .filter(|project| project.organization_slug == organization.slug)
                .filter(|project| !project.is_branch)
                .filter(|project| {
                    let haystack = format!(
                        "{} {} {} {}",
                        project.name, project.project_ref, project.region, organization.name
                    )
                    .to_lowercase();
                    terms.iter().all(|term| haystack.contains(term))
                })
                .map(|project| Row {
                    added: saved.contains(project.project_ref.as_str()),
                    project,
                })
                .collect();
            // While searching, drop groups with nothing to show.
            (terms.is_empty() || !rows.is_empty()).then_some(Group {
                organization,
                inaccessible,
                rows,
            })
        })
        .collect()
}

/// What Supabase's direct connection uses. The user can change any of it
/// before saving, for example to use the session pooler.
pub fn default_endpoint(detail: &ProjectDetail) -> Endpoint {
    Endpoint {
        host: detail.database_host.clone(),
        port: 5432,
        database: "postgres".into(),
        user: "postgres".into(),
        ca_file: None,
    }
}

pub fn profile_for(account: &Account, project: &Project, endpoint: &Endpoint) -> Profile {
    Profile::new(
        Some(account.id.clone()),
        Some(project.project_ref.clone()),
        &project.name,
        endpoint,
    )
}

/// A project that cannot take connections yet.
pub fn status_note(project: &Project) -> Option<&'static str> {
    match project.status.as_str() {
        "ACTIVE_HEALTHY" => None,
        "PAUSED" | "INACTIVE" => Some("Paused"),
        "COMING_UP" | "RESTORING" | "UPGRADING" | "RESIZING" => Some("Starting"),
        "GOING_DOWN" | "REMOVED" => Some("Removed"),
        _ => Some("Unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_running_app_ignores_an_environment_override() {
        // Nothing else reads this variable, so setting it cannot race another test.
        // SAFETY: single-threaded access to a variable no other code uses.
        unsafe { std::env::set_var("RUSTBASE_SUPABASE_API", "http://127.0.0.1:1") };
        let base = api_base();
        unsafe { std::env::remove_var("RUSTBASE_SUPABASE_API") };
        assert_eq!(base, "https://api.supabase.com");
        assert_eq!(base, crate::supabase::management::DEFAULT_BASE);
    }

    fn project(name: &str, reference: &str, org: &str, branch: bool) -> Project {
        Project {
            project_ref: reference.into(),
            name: name.into(),
            organization_slug: org.into(),
            region: "us-east-1".into(),
            status: "ACTIVE_HEALTHY".into(),
            is_branch: branch,
        }
    }

    fn discovery() -> Discovery {
        Discovery {
            organizations: vec![
                Organization {
                    slug: "acme".into(),
                    name: "Acme".into(),
                },
                Organization {
                    slug: "hobby".into(),
                    name: "Hobby".into(),
                },
                Organization {
                    slug: "locked".into(),
                    name: "Locked".into(),
                },
            ],
            projects: vec![
                project("Billing", "aaaaaaaaaaaaaaaaaaaa", "acme", false),
                project("Billing preview", "bbbbbbbbbbbbbbbbbbbb", "acme", true),
                project("Blog", "cccccccccccccccccccc", "hobby", false),
            ],
            inaccessible: vec!["locked".into()],
            truncated: false,
        }
    }

    #[test]
    fn groups_by_organization_without_branches() {
        let discovery = discovery();
        let groups = groups(&discovery, "", &HashSet::new());
        let shown: Vec<_> = groups
            .iter()
            .map(|g| (g.organization.slug.as_str(), g.rows.len(), g.inaccessible))
            .collect();
        assert_eq!(
            shown,
            [("acme", 1, false), ("hobby", 1, false), ("locked", 0, true)]
        );
    }

    #[test]
    fn search_matches_every_term_across_fields_and_hides_empty_groups() {
        let discovery = discovery();
        let none = HashSet::new();
        let by_name = groups(&discovery, "BILL", &none);
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].rows[0].project.name, "Billing");

        let by_ref = groups(&discovery, "cccc", &none);
        assert_eq!(by_ref[0].rows[0].project.name, "Blog");

        let by_org_and_name = groups(&discovery, "hobby blog", &none);
        assert_eq!(by_org_and_name.len(), 1);

        assert!(groups(&discovery, "acme blog", &none).is_empty());
        assert!(groups(&discovery, "nothing", &none).is_empty());
    }

    #[test]
    fn marks_projects_already_saved() {
        let discovery = discovery();
        let saved = HashSet::from(["cccccccccccccccccccc"]);
        let groups = groups(&discovery, "", &saved);
        assert!(!groups[0].rows[0].added);
        assert!(groups[1].rows[0].added);
    }

    #[test]
    fn every_failure_says_what_to_do() {
        for error in [
            ApiError::Unauthorized,
            ApiError::Forbidden,
            ApiError::NotFound,
            ApiError::RateLimited { retry_after: None },
            ApiError::Server(502),
            ApiError::Timeout,
            ApiError::Unreachable,
            ApiError::Malformed,
            ApiError::Invalid("x"),
        ] {
            let message = explain(&error);
            assert!(!message.what.is_empty() && !message.next.is_empty());
        }
        assert!(explain(&ApiError::Unauthorized).next.contains("new"));
        assert!(explain(&ApiError::Unreachable).next.contains("offline"));
    }

    #[test]
    fn ages_read_naturally() {
        assert_eq!(ago(100, 100), "just now");
        assert_eq!(ago(100, 200), "just now");
        assert_eq!(ago(300, 100), "3 min ago");
        assert_eq!(ago(10_000, 0), "2 h ago");
        assert_eq!(ago(3 * 86_400 + 5, 0), "3 d ago");
    }

    #[test]
    fn labels_accounts_by_what_they_can_see() {
        let mut discovery = discovery();
        assert_eq!(account_label(&discovery), "Acme +2");
        discovery.organizations.truncate(1);
        assert_eq!(account_label(&discovery), "Acme");
        discovery.organizations.clear();
        assert_eq!(account_label(&discovery), "Supabase");
    }

    #[test]
    fn new_connections_start_from_the_direct_endpoint() {
        let detail = ProjectDetail {
            project_ref: "aaaaaaaaaaaaaaaaaaaa".into(),
            name: "Billing".into(),
            organization_slug: "acme".into(),
            status: "ACTIVE_HEALTHY".into(),
            database_host: "db.aaaaaaaaaaaaaaaaaaaa.supabase.co".into(),
            database_version: "17".into(),
        };
        let endpoint = default_endpoint(&detail);
        assert_eq!(endpoint.validate(), Ok(()));
        assert_eq!(endpoint.host, "db.aaaaaaaaaaaaaaaaaaaa.supabase.co");
        assert_eq!((endpoint.port, endpoint.user.as_str()), (5432, "postgres"));
    }

    #[test]
    fn only_healthy_projects_are_unflagged() {
        let mut project = project("a", "aaaaaaaaaaaaaaaaaaaa", "acme", false);
        assert_eq!(status_note(&project), None);
        project.status = "PAUSED".into();
        assert_eq!(status_note(&project), Some("Paused"));
        project.status = "SOMETHING_NEW".into();
        assert_eq!(status_note(&project), Some("Unavailable"));
    }
}
