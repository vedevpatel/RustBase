//! Read-only client for the Supabase Management API.
//!
//! Only the organization and project listing calls are used. They need a
//! personal access token with read access to organizations and projects; a
//! token without that scope gets a 403, which is reported as such.
//!
//! The base URL must be HTTPS, except for a loopback address so that tests
//! and local fixtures can serve canned responses. Redirects are never
//! followed, so the bearer token cannot be forwarded to another host.

use std::fmt;
use std::time::Duration;

use reqwest::header::{ACCEPT, RETRY_AFTER};
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use super::token::AccessToken;

pub const DEFAULT_BASE: &str = "https://api.supabase.com";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// A 429 is retried once, and only when the server asks for a short wait.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(5);
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const PAGE_SIZE: usize = 100;
/// 5,000 projects per organization. Beyond this the result is marked truncated.
const MAX_PAGES: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    /// 401: the token is wrong, revoked or expired.
    Unauthorized,
    /// 403: valid token, but it lacks access to this resource.
    Forbidden,
    NotFound,
    RateLimited {
        retry_after: Option<Duration>,
    },
    Server(u16),
    /// The request did not complete in time.
    Timeout,
    /// Could not reach the API: no route, DNS failure, refused or reset.
    Unreachable,
    /// The server answered with something this client cannot use.
    Malformed,
    /// A configuration problem, such as an insecure base URL.
    Invalid(&'static str),
}

impl ApiError {
    /// The API could not be reached. Cached data may still be shown.
    pub fn is_offline(&self) -> bool {
        matches!(self, Self::Timeout | Self::Unreachable)
    }

    /// The same request may succeed later without any user action.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::Timeout | Self::Unreachable | Self::RateLimited { .. } | Self::Server(500..)
        )
    }

    /// The saved token should be replaced.
    pub fn needs_new_token(&self) -> bool {
        matches!(self, Self::Unauthorized)
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => f.write_str("Supabase rejected the access token."),
            Self::Forbidden => f.write_str(
                "The access token cannot read this. Give it read access to organizations and projects.",
            ),
            Self::NotFound => f.write_str("Supabase could not find that project."),
            Self::RateLimited { .. } => f.write_str("Supabase is rate limiting requests."),
            Self::Server(code) => write!(f, "Supabase returned an error (HTTP {code})."),
            Self::Timeout => f.write_str("Supabase did not respond in time."),
            Self::Unreachable => f.write_str("Could not reach Supabase."),
            Self::Malformed => f.write_str("Supabase returned an unexpected response."),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Organization {
    pub slug: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    #[serde(rename = "ref")]
    pub project_ref: String,
    pub name: String,
    pub organization_slug: String,
    pub region: String,
    pub status: String,
    pub is_branch: bool,
}

impl Project {
    pub fn is_active(&self) -> bool {
        self.status == "ACTIVE_HEALTHY"
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectDetail {
    pub project_ref: String,
    pub name: String,
    pub organization_slug: String,
    pub status: String,
    pub database_host: String,
    pub database_version: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discovery {
    pub organizations: Vec<Organization>,
    pub projects: Vec<Project>,
    /// Organizations whose projects the token may not list (403). The rest of
    /// the result is still complete.
    pub inaccessible: Vec<String>,
    /// Some organization had more projects than the page cap.
    pub truncated: bool,
}

#[derive(Deserialize)]
struct RawOrganization {
    slug: String,
    name: String,
}

#[derive(Deserialize)]
struct RawOrgProjects {
    projects: Vec<RawOrgProject>,
    pagination: RawPagination,
}

#[derive(Deserialize)]
struct RawOrgProject {
    #[serde(rename = "ref")]
    project_ref: String,
    name: String,
    #[serde(default)]
    region: String,
    status: String,
    #[serde(default)]
    is_branch: bool,
}

#[derive(Deserialize)]
struct RawPagination {
    count: u64,
}

#[derive(Deserialize)]
struct RawProjectDetail {
    #[serde(rename = "ref")]
    project_ref: String,
    name: String,
    organization_slug: String,
    status: String,
    database: RawDatabase,
}

#[derive(Deserialize)]
struct RawDatabase {
    host: String,
    version: String,
}

pub struct ManagementClient {
    http: Client,
    base: Url,
    token: AccessToken,
    timeout: Duration,
}

impl ManagementClient {
    pub fn new(token: AccessToken) -> Result<Self, ApiError> {
        Self::with_base(DEFAULT_BASE, token)
    }

    pub fn with_base(base: &str, token: AccessToken) -> Result<Self, ApiError> {
        let base = Url::parse(base).map_err(|_| ApiError::Invalid("Invalid API address."))?;
        let loopback = match base.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain(name)) => name == "localhost",
            None => false,
        };
        let secure = base.scheme() == "https" || (base.scheme() == "http" && loopback);
        if !secure || base.cannot_be_a_base() || !base.username().is_empty() {
            return Err(ApiError::Invalid("The API address must use HTTPS."));
        }
        let http = Client::builder()
            .user_agent(concat!("RustBase/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(Policy::none())
            .build()
            .map_err(|_| ApiError::Invalid("Could not initialize TLS."))?;
        Ok(Self {
            http,
            base,
            token,
            timeout: REQUEST_TIMEOUT,
        })
    }

    /// Deadline for one request, including reading the body.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub async fn organizations(&self) -> Result<Vec<Organization>, ApiError> {
        let raw: Vec<RawOrganization> = self.get(&["v1", "organizations"], &[]).await?;
        Ok(raw
            .into_iter()
            .map(|org| Organization {
                slug: org.slug,
                name: org.name,
            })
            .collect())
    }

    /// Lists every project of one organization, following pagination.
    /// The flag is set when the page cap stopped the listing early.
    pub async fn projects(&self, organization: &str) -> Result<(Vec<Project>, bool), ApiError> {
        if !valid_slug(organization) {
            return Err(ApiError::Invalid("Invalid organization."));
        }
        let mut projects = Vec::new();
        let mut offset = 0;
        for _ in 0..MAX_PAGES {
            let page: RawOrgProjects = self
                .get(
                    &["v1", "organizations", organization, "projects"],
                    &[
                        ("limit", PAGE_SIZE.to_string()),
                        ("offset", offset.to_string()),
                    ],
                )
                .await?;
            let received = page.projects.len();
            projects.extend(page.projects.into_iter().map(|project| Project {
                project_ref: project.project_ref,
                name: project.name,
                organization_slug: organization.to_owned(),
                region: project.region,
                status: project.status,
                is_branch: project.is_branch,
            }));
            offset += received;
            if received == 0 || offset as u64 >= page.pagination.count {
                return Ok((projects, false));
            }
        }
        Ok((projects, true))
    }

    pub async fn project(&self, project_ref: &str) -> Result<ProjectDetail, ApiError> {
        if !valid_ref(project_ref) {
            return Err(ApiError::Invalid("Invalid project reference."));
        }
        let raw: RawProjectDetail = self.get(&["v1", "projects", project_ref], &[]).await?;
        if raw.project_ref != project_ref {
            return Err(ApiError::Malformed);
        }
        Ok(ProjectDetail {
            project_ref: raw.project_ref,
            name: raw.name,
            organization_slug: raw.organization_slug,
            status: raw.status,
            database_host: raw.database.host,
            database_version: raw.database.version,
        })
    }

    /// Organizations and all of their projects.
    ///
    /// A 403 on one organization's projects skips only that organization.
    /// A rejected token, an unreachable API or any other failure fails the
    /// whole call so that a partial result is never mistaken for a full one.
    pub async fn discover(&self) -> Result<Discovery, ApiError> {
        let organizations = self.organizations().await?;
        let mut discovery = Discovery::default();
        for organization in &organizations {
            match self.projects(&organization.slug).await {
                Ok((projects, truncated)) => {
                    discovery.truncated |= truncated;
                    discovery.projects.extend(projects);
                }
                Err(ApiError::Forbidden) => discovery.inaccessible.push(organization.slug.clone()),
                Err(error) => return Err(error),
            }
        }
        discovery.organizations = organizations;
        Ok(discovery)
    }

    async fn get<T: DeserializeOwned>(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
    ) -> Result<T, ApiError> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| ApiError::Invalid("Invalid API address."))?
            .pop_if_empty()
            .extend(segments);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }

        let mut retried = false;
        loop {
            let response = self
                .http
                .get(url.clone())
                .bearer_auth(self.token.expose())
                .header(ACCEPT, "application/json")
                .timeout(self.timeout)
                .send()
                .await
                .map_err(transport_error)?;
            let status = response.status();
            match status {
                StatusCode::OK => return read_json(response).await,
                StatusCode::TOO_MANY_REQUESTS => {
                    let retry_after = response
                        .headers()
                        .get(RETRY_AFTER)
                        .and_then(|value| value.to_str().ok())
                        .and_then(|value| value.trim().parse::<u64>().ok())
                        .map(Duration::from_secs);
                    match retry_after {
                        Some(wait) if !retried && wait <= MAX_RETRY_WAIT => {
                            retried = true;
                            tokio::time::sleep(wait).await;
                        }
                        _ => return Err(ApiError::RateLimited { retry_after }),
                    }
                }
                StatusCode::UNAUTHORIZED => return Err(ApiError::Unauthorized),
                StatusCode::FORBIDDEN => return Err(ApiError::Forbidden),
                StatusCode::NOT_FOUND => return Err(ApiError::NotFound),
                other if other.is_server_error() => return Err(ApiError::Server(other.as_u16())),
                // Redirects, other 4xx and unexpected 2xx.
                _ => return Err(ApiError::Malformed),
            }
        }
    }
}

async fn read_json<T: DeserializeOwned>(mut response: reqwest::Response) -> Result<T, ApiError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_BODY_BYTES as u64)
    {
        return Err(ApiError::Malformed);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
        if body.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(ApiError::Malformed);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| ApiError::Malformed)
}

/// Map a transport failure without keeping the original, whose text can
/// include the request URL.
fn transport_error(error: reqwest::Error) -> ApiError {
    if error.is_timeout() {
        ApiError::Timeout
    } else if error.is_decode() {
        ApiError::Malformed
    } else {
        ApiError::Unreachable
    }
}

fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 128
        && slug
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// Project references are exactly 20 lowercase letters.
pub fn valid_ref(project_ref: &str) -> bool {
    project_ref.len() == 20 && project_ref.bytes().all(|byte| byte.is_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supabase::mock::{MockApi, Reply};

    fn token() -> AccessToken {
        AccessToken::parse("sbp_test_token_value").unwrap()
    }

    fn client(api: &MockApi) -> ManagementClient {
        ManagementClient::with_base(&api.base(), token()).unwrap()
    }

    const REF_A: &str = "aaaaaaaaaaaaaaaaaaaa";
    const REF_B: &str = "bbbbbbbbbbbbbbbbbbbb";

    fn org_projects(refs: &[&str], count: usize) -> String {
        let projects: Vec<_> = refs
            .iter()
            .map(|r| {
                format!(
                    r#"{{"ref":"{r}","name":"Project {r}","cloud_provider":"AWS","region":"us-east-1",
                        "is_branch":false,"status":"ACTIVE_HEALTHY","inserted_at":"2026-01-01",
                        "databases":[{{"identifier":"{r}"}}]}}"#
                )
            })
            .collect();
        format!(
            r#"{{"projects":[{}],"pagination":{{"count":{count},"limit":100,"offset":0}}}}"#,
            projects.join(",")
        )
    }

    #[tokio::test]
    async fn discovers_organizations_and_projects() {
        let api = MockApi::start(vec![
            (
                "/v1/organizations",
                Reply::json(
                    r#"[{"id":"1","slug":"acme","name":"Acme","extra":true},
                        {"id":"2","slug":"zeta-co","name":"Zeta"}]"#,
                ),
            ),
            (
                "/v1/organizations/acme/projects?limit=100&offset=0",
                Reply::json(&org_projects(&[REF_A], 1)),
            ),
            (
                "/v1/organizations/zeta-co/projects?limit=100&offset=0",
                Reply::json(&org_projects(&[REF_B], 1)),
            ),
        ])
        .await;
        let discovery = client(&api).discover().await.unwrap();
        assert_eq!(discovery.organizations.len(), 2);
        assert_eq!(discovery.projects.len(), 2);
        assert_eq!(discovery.projects[1].organization_slug, "zeta-co");
        assert!(discovery.projects[0].is_active());
        assert!(discovery.inaccessible.is_empty() && !discovery.truncated);

        // Every request carried the token and nothing else identifying.
        let requests = api.requests();
        assert_eq!(requests.len(), 3);
        for request in &requests {
            assert_eq!(
                request.header("authorization"),
                Some("Bearer sbp_test_token_value")
            );
            assert_eq!(request.method, "GET");
        }
    }

    #[tokio::test]
    async fn follows_pagination_until_the_reported_count() {
        let first: Vec<String> = (0..100u8)
            .map(|i| {
                format!(
                    "{}{}{}",
                    "c".repeat(18),
                    char::from(b'a' + i / 26),
                    char::from(b'a' + i % 26)
                )
            })
            .collect();
        let first_refs: Vec<&str> = first.iter().map(String::as_str).collect();
        let api = MockApi::start(vec![
            (
                "/v1/organizations/acme/projects?limit=100&offset=0",
                Reply::json(&org_projects(&first_refs, 101)),
            ),
            (
                "/v1/organizations/acme/projects?limit=100&offset=100",
                Reply::json(&org_projects(&[REF_A], 101)),
            ),
        ])
        .await;
        let (projects, truncated) = client(&api).projects("acme").await.unwrap();
        assert_eq!(projects.len(), 101);
        assert!(!truncated);
        assert_eq!(projects[100].project_ref, REF_A);
    }

    #[tokio::test]
    async fn a_forbidden_organization_is_skipped_but_reported() {
        let api = MockApi::start(vec![
            (
                "/v1/organizations",
                Reply::json(r#"[{"id":"1","slug":"acme","name":"Acme"},{"id":"2","slug":"locked","name":"Locked"}]"#),
            ),
            (
                "/v1/organizations/acme/projects?limit=100&offset=0",
                Reply::json(&org_projects(&[REF_A], 1)),
            ),
            (
                "/v1/organizations/locked/projects?limit=100&offset=0",
                Reply::status(403),
            ),
        ])
        .await;
        let discovery = client(&api).discover().await.unwrap();
        assert_eq!(discovery.projects.len(), 1);
        assert_eq!(discovery.inaccessible, ["locked"]);
    }

    #[tokio::test]
    async fn maps_failures_to_distinct_errors() {
        let api = MockApi::start(vec![
            ("/v1/projects/aaaaaaaaaaaaaaaaaaaa", Reply::status(401)),
            ("/v1/projects/bbbbbbbbbbbbbbbbbbbb", Reply::status(404)),
            ("/v1/organizations", Reply::status(503)),
            (
                "/v1/organizations/acme/projects?limit=100&offset=0",
                Reply::json("not json"),
            ),
        ])
        .await;
        let client = client(&api);
        assert_eq!(
            client.project(REF_A).await.unwrap_err(),
            ApiError::Unauthorized
        );
        assert!(ApiError::Unauthorized.needs_new_token());
        assert_eq!(client.project(REF_B).await.unwrap_err(), ApiError::NotFound);
        let error = client.organizations().await.unwrap_err();
        assert_eq!(error, ApiError::Server(503));
        assert!(error.is_transient() && !error.is_offline());
        assert_eq!(
            client.projects("acme").await.unwrap_err(),
            ApiError::Malformed
        );
    }

    #[tokio::test]
    async fn retries_a_short_rate_limit_once_and_surfaces_a_long_one() {
        let api = MockApi::start(vec![
            (
                "/v1/organizations",
                Reply::sequence(vec![Reply::status(429).retry_after("0"), Reply::json("[]")]),
            ),
            (
                "/v1/projects/aaaaaaaaaaaaaaaaaaaa",
                Reply::status(429).retry_after("120"),
            ),
            ("/v1/projects/bbbbbbbbbbbbbbbbbbbb", Reply::status(429)),
        ])
        .await;
        let client = client(&api);
        assert!(client.organizations().await.unwrap().is_empty());
        assert_eq!(
            client.project(REF_A).await.unwrap_err(),
            ApiError::RateLimited {
                retry_after: Some(Duration::from_secs(120))
            }
        );
        assert_eq!(
            client.project(REF_B).await.unwrap_err(),
            ApiError::RateLimited { retry_after: None }
        );
        // The long wait was not slept through or retried.
        assert_eq!(api.requests().len(), 4);
    }

    #[tokio::test]
    async fn never_follows_redirects_so_the_token_stays_put() {
        let elsewhere = MockApi::start(vec![("/stolen", Reply::json("[]"))]).await;
        let api = MockApi::start(vec![(
            "/v1/organizations",
            Reply::redirect(&format!("{}/stolen", elsewhere.base())),
        )])
        .await;
        assert_eq!(
            client(&api).organizations().await.unwrap_err(),
            ApiError::Malformed
        );
        assert!(elsewhere.requests().is_empty());
    }

    #[tokio::test]
    async fn bounds_response_size() {
        let api = MockApi::start(vec![(
            "/v1/organizations",
            Reply::json(&format!("[{}]", " ".repeat(MAX_BODY_BYTES + 1))),
        )])
        .await;
        assert_eq!(
            client(&api).organizations().await.unwrap_err(),
            ApiError::Malformed
        );
    }

    #[tokio::test]
    async fn reads_project_detail_and_rejects_a_mismatched_ref() {
        let body = |r: &str| {
            format!(
                r#"{{"id":"{r}","ref":"{r}","organization_id":"1","organization_slug":"acme",
                   "name":"Prod","region":"us-east-1","created_at":"x","status":"ACTIVE_HEALTHY",
                   "database":{{"host":"db.{r}.supabase.co","version":"17.6","postgres_engine":"17","release_channel":"ga"}}}}"#
            )
        };
        let api = MockApi::start(vec![
            (
                "/v1/projects/aaaaaaaaaaaaaaaaaaaa",
                Reply::json(&body(REF_A)),
            ),
            (
                "/v1/projects/bbbbbbbbbbbbbbbbbbbb",
                Reply::json(&body(REF_A)),
            ),
        ])
        .await;
        let client = client(&api);
        let detail = client.project(REF_A).await.unwrap();
        assert_eq!(detail.database_host, format!("db.{REF_A}.supabase.co"));
        assert_eq!(detail.organization_slug, "acme");
        assert_eq!(
            client.project(REF_B).await.unwrap_err(),
            ApiError::Malformed
        );
    }

    #[tokio::test]
    async fn rejects_unsafe_identifiers_before_any_request() {
        let api = MockApi::start(vec![]).await;
        let client = client(&api);
        for bad in [
            "",
            "../x",
            "A".repeat(20).as_str(),
            "short",
            "aaaaaaaaaaaaaaaaaaa/",
        ] {
            assert!(matches!(
                client.project(bad).await,
                Err(ApiError::Invalid(_))
            ));
        }
        assert!(matches!(
            client.projects("a/../b").await,
            Err(ApiError::Invalid(_))
        ));
        assert!(api.requests().is_empty());
    }

    #[tokio::test]
    async fn unreachable_and_slow_servers_count_as_offline() {
        let api = MockApi::start(vec![]).await;
        let closed = api.base();
        drop(api);
        tokio::task::yield_now().await;
        let error = ManagementClient::with_base(&closed, token())
            .unwrap()
            .organizations()
            .await
            .unwrap_err();
        assert_eq!(error, ApiError::Unreachable);
        assert!(error.is_offline() && error.is_transient());
        assert!(ApiError::Timeout.is_offline());
    }

    #[tokio::test]
    async fn a_slow_server_times_out() {
        let api = MockApi::start(vec![(
            "/v1/organizations",
            Reply::json("[]").delayed(Duration::from_secs(5)),
        )])
        .await;
        let error = client(&api)
            .with_timeout(Duration::from_millis(100))
            .organizations()
            .await
            .unwrap_err();
        assert_eq!(error, ApiError::Timeout);
        assert!(error.is_offline());
    }

    #[test]
    fn requires_https_except_on_loopback() {
        for base in [
            "https://api.supabase.com",
            "http://127.0.0.1:1",
            "http://localhost:9",
        ] {
            assert!(ManagementClient::with_base(base, token()).is_ok(), "{base}");
        }
        for base in [
            "http://api.supabase.com",
            "ftp://127.0.0.1",
            "https://user:pw@api.supabase.com",
            "not a url",
            "http://127.0.0.1.evil.example",
        ] {
            assert!(
                ManagementClient::with_base(base, token()).is_err(),
                "{base}"
            );
        }
    }

    #[test]
    fn errors_never_include_the_token() {
        for error in [
            ApiError::Unauthorized,
            ApiError::Forbidden,
            ApiError::Timeout,
            ApiError::Unreachable,
            ApiError::Malformed,
        ] {
            assert!(!error.to_string().contains("sbp_"));
        }
    }
}
