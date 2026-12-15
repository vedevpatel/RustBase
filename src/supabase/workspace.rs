//! The set of projects the user can switch between, and whether each one is
//! connected. No GPUI and no I/O on the switching path, so it can be tested
//! and benchmarked on its own.
//!
//! Switching is a memory operation: profiles are loaded once, and the cached
//! catalog for the target is already in the cache. Everything slow (connect,
//! revalidate) is started by the caller afterwards and reports back through
//! `Link` and the cache, keyed by profile so a late result cannot reach any
//! other project.

use std::collections::HashMap;
use std::sync::Arc;

use super::cache::{Cache, CatalogSnapshot, View};
use super::management::Discovery;
use super::store::{Account, Profile, Store, StoreError};

const BACKOFF_BASE_SECS: i64 = 2;
const BACKOFF_MAX_SECS: i64 = 60;

/// Why a connection attempt failed, as far as retrying is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No route, timeout, reset, or a server that is down. Worth retrying.
    Network,
    /// The login was rejected. Retrying with the same password would only
    /// risk locking the role, so wait for the user.
    Auth,
    /// The address, database name or certificate is wrong. Wait for an edit.
    Config,
}

impl From<crate::postgres::ConnectKind> for Failure {
    fn from(kind: crate::postgres::ConnectKind) -> Self {
        use crate::postgres::ConnectKind;
        match kind {
            ConnectKind::Network => Self::Network,
            ConnectKind::Auth => Self::Auth,
            ConnectKind::Config => Self::Config,
        }
    }
}

/// The projects whose sessions are open, oldest first. Opening more than
/// `MAX_OPEN` closes the oldest ones; the project just opened always stays.
pub struct OpenProjects<T> {
    entries: Vec<(String, T)>,
}

impl<T> Default for OpenProjects<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<T> OpenProjects<T> {
    pub const MAX_OPEN: usize = 4;

    pub fn get(&self, profile_id: &str) -> Option<&T> {
        self.entries
            .iter()
            .find(|(id, _)| id == profile_id)
            .map(|(_, value)| value)
    }

    /// Takes a project out, whatever its place in the order.
    pub fn remove(&mut self, profile_id: &str) -> Option<T> {
        let index = self.entries.iter().position(|(id, _)| id == profile_id)?;
        Some(self.entries.remove(index).1)
    }

    /// Adds a newly opened project and returns the ones that no longer fit.
    pub fn open(&mut self, profile_id: &str, value: T) -> Vec<(String, T)> {
        self.entries.push((profile_id.to_owned(), value));
        let mut evicted = Vec::new();
        while self.entries.len() > Self::MAX_OPEN {
            match self.entries.iter().position(|(id, _)| id != profile_id) {
                Some(oldest) => evicted.push(self.entries.remove(oldest)),
                None => break,
            }
        }
        evicted
    }
}

/// The connection state of one project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Not connected this run, and nothing is wrong.
    Idle,
    /// `attempts` carries over from the failures before it, so backoff keeps
    /// growing across retries.
    Connecting {
        attempts: u32,
    },
    Online,
    /// Lost or unreachable. Retries on its own at `retry_at` (unix seconds).
    Offline {
        attempts: u32,
        retry_at: i64,
    },
    NeedsPassword,
    Misconfigured,
}

impl Link {
    /// Whether an automatic attempt should start now.
    pub fn due(&self, now: i64) -> bool {
        match self {
            Self::Idle => true,
            Self::Offline { retry_at, .. } => now >= *retry_at,
            _ => false,
        }
    }

    pub fn is_online(&self) -> bool {
        matches!(self, Self::Online)
    }

    /// Cached data may be shown, marked as possibly out of date.
    pub fn shows_cached(&self) -> bool {
        !self.is_online()
    }

    pub fn connecting(&mut self) {
        *self = Self::Connecting {
            attempts: self.attempts(),
        };
    }

    fn attempts(&self) -> u32 {
        match self {
            Self::Offline { attempts, .. } | Self::Connecting { attempts } => *attempts,
            _ => 0,
        }
    }

    pub fn connected(&mut self) {
        *self = Self::Online;
    }

    pub fn failed(&mut self, failure: Failure, now: i64) {
        let previous = self.attempts();
        *self = match failure {
            Failure::Network => Self::offline(previous + 1, now),
            Failure::Auth => Self::NeedsPassword,
            Failure::Config => Self::Misconfigured,
        };
    }

    /// A live session ended without the user asking for it.
    pub fn lost(&mut self, now: i64) {
        *self = Self::offline(1, now);
    }

    /// The user asked to reconnect, or the OS reported the network is back.
    /// Skips any wait. A rejected password is only retried by `reset`.
    pub fn retry_now(&mut self, now: i64) {
        if let Self::Offline { attempts, .. } = self {
            *self = Self::Offline {
                attempts: *attempts,
                retry_at: now,
            };
        }
    }

    /// The session behind this state was closed to make room. Anything that
    /// claimed or awaited a live connection becomes "not connected this run",
    /// so coming back connects again. A rejected password or a bad address is
    /// about the saved settings, not the session, and stays.
    pub fn evicted(&mut self) {
        if matches!(
            self,
            Self::Online | Self::Connecting { .. } | Self::Offline { .. }
        ) {
            *self = Self::Idle;
        }
    }

    /// The password, address or certificate changed.
    pub fn reset(&mut self) {
        *self = Self::Idle;
    }

    fn offline(attempts: u32, now: i64) -> Self {
        let wait = (BACKOFF_BASE_SECS << (attempts - 1).min(5)).min(BACKOFF_MAX_SECS);
        Self::Offline {
            attempts,
            retry_at: now + wait,
        }
    }
}

/// What to draw the instant the user picks a project.
pub struct Switched {
    pub profile: Profile,
    /// The last known tables, from memory. May be absent, and may be stale.
    pub catalog: View<CatalogSnapshot>,
    pub link: Link,
}

pub struct Workspace {
    store: Arc<Store>,
    cache: Arc<Cache>,
    accounts: Vec<Account>,
    profiles: Vec<Profile>,
    active: Option<String>,
    links: HashMap<String, Link>,
}

impl Workspace {
    pub fn load(store: Arc<Store>, cache: Arc<Cache>) -> Result<Self, StoreError> {
        let accounts = store.accounts()?;
        let profiles = store.profiles()?;
        Ok(Self {
            store,
            cache,
            accounts,
            profiles,
            active: None,
            links: HashMap::new(),
        })
    }

    pub fn cache(&self) -> &Arc<Cache> {
        &self.cache
    }

    pub fn accounts(&self) -> &[Account] {
        &self.accounts
    }

    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    pub fn active(&self) -> Option<&Profile> {
        let id = self.active.as_deref()?;
        self.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn link(&self, profile_id: &str) -> Link {
        self.links.get(profile_id).copied().unwrap_or(Link::Idle)
    }

    pub fn link_mut(&mut self, profile_id: &str) -> Option<&mut Link> {
        self.profiles
            .iter()
            .any(|profile| profile.id == profile_id)
            .then(|| {
                self.links
                    .entry(profile_id.to_owned())
                    .or_insert(Link::Idle)
            })
    }

    /// The project's session was closed. Its connection state no longer
    /// describes anything live; its cached tables are kept.
    pub fn release(&mut self, profile_id: &str) {
        if let Some(link) = self.links.get_mut(profile_id) {
            link.evicted();
        }
    }

    /// Makes `profile_id` the active project. Memory only. An unknown id
    /// changes nothing.
    pub fn switch_to(&mut self, profile_id: &str) -> Option<Switched> {
        let profile = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)?
            .clone();
        self.active = Some(profile.id.clone());
        Some(Switched {
            catalog: self.cache.view::<CatalogSnapshot>(&profile.id),
            link: self.link(&profile.id),
            profile,
        })
    }

    /// The project after the active one in list order, wrapping around, or
    /// the first when none is active.
    pub fn next_after_active(&self) -> Option<String> {
        let next = match self.active.as_deref() {
            Some(id) => {
                let index = self.profiles.iter().position(|profile| profile.id == id);
                index.map_or(0, |index| index + 1) % self.profiles.len().max(1)
            }
            None => 0,
        };
        self.profiles.get(next).map(|profile| profile.id.clone())
    }

    /// Cycles to the next project in list order, starting from the first.
    pub fn next_project(&mut self) -> Option<Switched> {
        let next = match self.active.as_deref() {
            Some(id) => {
                let index = self.profiles.iter().position(|profile| profile.id == id);
                (index.map_or(0, |index| index + 1)) % self.profiles.len().max(1)
            }
            None => 0,
        };
        let id = self.profiles.get(next)?.id.clone();
        self.switch_to(&id)
    }

    /// The projects to reconnect right now. Only the active project connects
    /// by itself: background projects wait until they are switched to, so
    /// switching away never leaves connections retrying unseen.
    pub fn due_reconnects(&self, now: i64) -> Option<&Profile> {
        let profile = self.active()?;
        self.link(&profile.id).due(now).then_some(profile)
    }

    /// Stores the organizations and projects an account's token can see.
    /// Applies only to that account, and only while it still exists.
    pub fn record_discovery(&self, account_id: &str, discovery: Discovery) -> bool {
        self.cache
            .begin_refresh::<Discovery>(account_id, true)
            .is_some_and(|refresh| refresh.finish(Ok(discovery)))
    }

    /// Stores the tables seen over a live connection for the next launch and
    /// for offline use. Applies only to this profile.
    pub fn record_catalog(&self, profile_id: &str, snapshot: CatalogSnapshot) -> bool {
        self.cache
            .begin_refresh::<CatalogSnapshot>(profile_id, true)
            .is_some_and(|refresh| refresh.finish(Ok(snapshot)))
    }

    pub fn save_profile(&mut self, profile: &Profile) -> Result<Profile, StoreError> {
        let saved = self.store.save_profile(profile)?;
        match self
            .profiles
            .iter_mut()
            .find(|existing| existing.id == saved.id)
        {
            Some(existing) => *existing = saved.clone(),
            None => self.profiles.push(saved.clone()),
        }
        self.profiles
            .sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        // An edit may change the address or user, so start fresh.
        if let Some(link) = self.links.get_mut(&saved.id) {
            link.reset();
        }
        Ok(saved)
    }

    pub fn remove_profile(&mut self, profile_id: &str) -> Result<bool, StoreError> {
        let removed = self.cache.remove_profile(profile_id)?;
        self.forget_profile(profile_id);
        Ok(removed)
    }

    /// Removes an account with its profiles and cached data. The caller
    /// removes the token from the keychain.
    pub fn remove_account(&mut self, account_id: &str) -> Result<bool, StoreError> {
        let removed = self.cache.remove_account(account_id)?;
        let ids: Vec<_> = self
            .profiles
            .iter()
            .filter(|profile| profile.account_id.as_deref() == Some(account_id))
            .map(|profile| profile.id.clone())
            .collect();
        for id in ids {
            self.forget_profile(&id);
        }
        self.accounts.retain(|account| account.id != account_id);
        Ok(removed)
    }

    pub fn add_account(&mut self, label: &str) -> Result<Account, StoreError> {
        let account = self.store.add_account(label)?;
        self.accounts.push(account.clone());
        self.accounts
            .sort_by(|a, b| (&a.label, &a.id).cmp(&(&b.label, &b.id)));
        Ok(account)
    }

    fn forget_profile(&mut self, profile_id: &str) {
        self.profiles.retain(|profile| profile.id != profile_id);
        self.links.remove(profile_id);
        if self.active.as_deref() == Some(profile_id) {
            self.active = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::postgres::Endpoint;
    use crate::supabase::cache::CachedTable;

    fn workspace() -> Workspace {
        let store = Arc::new(Store::open_in_memory().unwrap());
        let cache = Cache::new(store.clone());
        Workspace::load(store, cache).unwrap()
    }

    fn add(workspace: &mut Workspace, account: Option<&Account>, name: &str) -> Profile {
        let endpoint = Endpoint {
            host: format!("{name}.example.com"),
            port: 5432,
            database: "postgres".into(),
            user: "reader".into(),
            ca_file: None,
        };
        workspace
            .save_profile(&Profile::new(
                account.map(|a| a.id.clone()),
                None,
                name,
                &endpoint,
            ))
            .unwrap()
    }

    fn snapshot(table: &str) -> CatalogSnapshot {
        CatalogSnapshot {
            role: "reader".into(),
            tables: vec![CachedTable {
                schema: "public".into(),
                name: table.into(),
            }],
            truncated: false,
        }
    }

    #[test]
    fn discovery_is_kept_per_account_and_only_while_the_account_exists() {
        use crate::supabase::management::{Organization, Project};

        let mut ws = workspace();
        let first = ws.add_account("First").unwrap();
        let second = ws.add_account("Second").unwrap();
        let discovery = |slug: &str| Discovery {
            organizations: vec![Organization {
                slug: slug.into(),
                name: slug.into(),
            }],
            projects: vec![Project {
                project_ref: "aaaaaaaaaaaaaaaaaaaa".into(),
                name: slug.into(),
                organization_slug: slug.into(),
                region: "us-east-1".into(),
                status: "ACTIVE_HEALTHY".into(),
                is_branch: false,
            }],
            inaccessible: vec![],
            truncated: false,
        };
        assert!(ws.record_discovery(&first.id, discovery("one")));
        assert!(ws.record_discovery(&second.id, discovery("two")));
        let seen = |ws: &Workspace, id: &str| {
            ws.cache()
                .view::<Discovery>(id)
                .value
                .map(|value| value.organizations[0].slug.clone())
        };
        assert_eq!(seen(&ws, &first.id).as_deref(), Some("one"));
        assert_eq!(seen(&ws, &second.id).as_deref(), Some("two"));

        ws.remove_account(&first.id).unwrap();
        assert_eq!(seen(&ws, &first.id), None);
        assert_eq!(seen(&ws, &second.id).as_deref(), Some("two"));
    }

    #[test]
    fn switching_shows_only_the_target_projects_cached_tables() {
        let mut ws = workspace();
        let a = add(&mut ws, None, "alpha");
        let b = add(&mut ws, None, "beta");
        assert!(ws.record_catalog(&a.id, snapshot("alpha_table")));
        assert!(ws.record_catalog(&b.id, snapshot("beta_table")));

        let to_a = ws.switch_to(&a.id).unwrap();
        assert_eq!(to_a.catalog.value.unwrap().tables[0].name, "alpha_table");
        let to_b = ws.switch_to(&b.id).unwrap();
        assert_eq!(to_b.profile.id, b.id);
        assert_eq!(to_b.catalog.value.unwrap().tables[0].name, "beta_table");
        assert_eq!(ws.active().unwrap().id, b.id);

        // A project with nothing cached yet shows nothing, not another's tables.
        let c = add(&mut ws, None, "gamma");
        assert!(ws.switch_to(&c.id).unwrap().catalog.value.is_none());
    }

    #[test]
    fn an_unknown_project_changes_nothing() {
        let mut ws = workspace();
        let a = add(&mut ws, None, "alpha");
        ws.switch_to(&a.id).unwrap();
        assert!(ws.switch_to("missing").is_none());
        assert_eq!(ws.active().unwrap().id, a.id);
    }

    #[test]
    fn next_project_cycles_in_list_order_and_wraps() {
        let mut ws = workspace();
        assert!(ws.next_project().is_none());
        let ids: Vec<_> = ["a", "b", "c"]
            .iter()
            .map(|n| add(&mut ws, None, n).id)
            .collect();
        let order: Vec<_> = (0..4)
            .map(|_| ws.next_project().unwrap().profile.id)
            .collect();
        assert_eq!(
            order,
            [&ids[0], &ids[1], &ids[2], &ids[0]].map(Clone::clone)
        );
    }

    #[test]
    fn each_project_keeps_its_own_connection_state() {
        let mut ws = workspace();
        let a = add(&mut ws, None, "alpha");
        let b = add(&mut ws, None, "beta");
        ws.link_mut(&a.id).unwrap().connected();
        ws.link_mut(&b.id).unwrap().failed(Failure::Network, 100);
        assert!(ws.link(&a.id).is_online());
        assert!(matches!(
            ws.switch_to(&b.id).unwrap().link,
            Link::Offline { .. }
        ));
        assert!(ws.switch_to(&a.id).unwrap().link.is_online());
        assert!(ws.link_mut("missing").is_none());
    }

    #[test]
    fn network_failures_back_off_and_reconnect_by_themselves() {
        let mut link = Link::Idle;
        assert!(link.due(0));
        link.connecting();
        assert!(!link.due(0));
        link.failed(Failure::Network, 100);
        assert_eq!(
            link,
            Link::Offline {
                attempts: 1,
                retry_at: 102
            }
        );
        assert!(!link.due(101) && link.due(102));
        link.failed(Failure::Network, 102);
        assert_eq!(
            link,
            Link::Offline {
                attempts: 2,
                retry_at: 106
            }
        );
        for _ in 0..20 {
            link.failed(Failure::Network, 1_000);
        }
        assert_eq!(
            link,
            Link::Offline {
                attempts: 22,
                retry_at: 1_060
            }
        );
        link.connected();
        assert!(link.is_online() && !link.due(10_000));
    }

    #[test]
    fn a_lost_session_retries_soon_and_the_user_can_skip_the_wait() {
        let mut link = Link::Online;
        link.lost(500);
        assert_eq!(
            link,
            Link::Offline {
                attempts: 1,
                retry_at: 502
            }
        );
        link.connecting();
        link.failed(Failure::Network, 502);
        link.retry_now(503);
        assert!(link.due(503));
        assert!(matches!(link, Link::Offline { attempts: 2, .. }));
    }

    #[test]
    fn a_rejected_login_or_bad_address_never_retries_by_itself() {
        for (failure, expected) in [
            (Failure::Auth, Link::NeedsPassword),
            (Failure::Config, Link::Misconfigured),
        ] {
            let mut link = Link::Idle;
            link.connecting();
            link.failed(failure, 0);
            assert_eq!(link, expected);
            assert!(!link.due(1_000_000));
            link.retry_now(1_000_000); // "network is back" does not retry a bad password
            assert_eq!(link, expected);
            assert!(link.shows_cached());
            link.reset();
            assert!(link.due(0));
        }
    }

    #[test]
    fn only_the_active_project_reconnects_automatically() {
        let mut ws = workspace();
        let a = add(&mut ws, None, "alpha");
        let b = add(&mut ws, None, "beta");
        assert!(ws.due_reconnects(0).is_none());
        ws.switch_to(&a.id).unwrap();
        ws.link_mut(&a.id).unwrap().lost(0);
        ws.link_mut(&b.id).unwrap().lost(0);
        assert!(ws.due_reconnects(1).is_none());
        assert_eq!(ws.due_reconnects(2).unwrap().id, a.id);
        ws.switch_to(&b.id).unwrap();
        assert_eq!(ws.due_reconnects(2).unwrap().id, b.id);
    }

    #[test]
    fn editing_a_profile_resets_its_connection_state() {
        let mut ws = workspace();
        let a = add(&mut ws, None, "alpha");
        ws.link_mut(&a.id).unwrap().failed(Failure::Auth, 0);
        let mut edited = a.clone();
        edited.name = "alpha renamed".into();
        ws.save_profile(&edited).unwrap();
        assert_eq!(ws.link(&a.id), Link::Idle);
        assert_eq!(ws.profiles().len(), 1);
        assert_eq!(ws.profiles()[0].name, "alpha renamed");
    }

    #[test]
    fn removing_a_project_or_account_clears_state_and_cache() {
        let mut ws = workspace();
        let acct = ws.add_account("Work").unwrap();
        let a = add(&mut ws, Some(&acct), "alpha");
        let b = add(&mut ws, None, "beta");
        ws.record_catalog(&a.id, snapshot("a"));
        ws.record_catalog(&b.id, snapshot("b"));
        ws.switch_to(&a.id).unwrap();

        assert!(ws.remove_account(&acct.id).unwrap());
        assert!(ws.active().is_none());
        assert!(ws.accounts().is_empty());
        assert_eq!(ws.profiles().len(), 1);
        assert!(ws.switch_to(&a.id).is_none());
        assert!(ws.switch_to(&b.id).unwrap().catalog.value.is_some());

        assert!(ws.remove_profile(&b.id).unwrap());
        assert!(ws.profiles().is_empty() && ws.active().is_none());
        assert!(!ws.remove_profile(&b.id).unwrap());
    }

    /// The claim behind "instant": the switching path never waits on SQLite.
    /// Another thread holds the database lock for the whole switch, so any
    /// read or write on that path would hang the switch and fail this test.
    #[test]
    fn switching_never_touches_the_database() {
        let store = Arc::new(Store::open_in_memory().unwrap());
        let cache = Cache::new(store.clone());
        let mut ws = Workspace::load(store.clone(), cache).unwrap();
        let ids: Vec<_> = (0..5)
            .map(|i| add(&mut ws, None, &format!("p{i}")).id)
            .collect();
        for id in &ids[..4] {
            ws.record_catalog(id, snapshot("users"));
        }
        // The fifth was never connected, so it has nothing cached. A fresh
        // cache loaded from disk, as at startup, serves it as a final miss.
        let mut ws = {
            let next_run = Cache::new(store.clone());
            next_run.warm::<CatalogSnapshot>().unwrap();
            Workspace::load(store.clone(), next_run).unwrap()
        };

        let locked = store.conn();
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (index, id) in ids.iter().enumerate().cycle().take(50) {
                let switched = ws.switch_to(id).unwrap();
                assert_eq!(switched.catalog.value.is_some(), index < 4);
            }
            ws.next_project().unwrap();
            ws.link_mut(&ids[0]).unwrap().lost(0);
            assert!(ws.due_reconnects(100).is_some() || ws.active().is_some());
            let _ = done.send(());
        });
        finished
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("switching waited on the database");
        drop(locked);
    }

    /// `cargo test --release --locked supabase::workspace::tests::benchmark -- --ignored --nocapture`
    ///
    /// 200 projects with a 1,000-table catalog each, which is more than most
    /// people will ever add. Prints the cost of loading the cache at startup
    /// and the distribution of switch times once it is loaded.
    #[test]
    #[ignore = "benchmark; prints a table"]
    fn benchmark_switching_between_large_cached_projects() {
        use std::time::Instant;

        const PROJECTS: usize = 200;
        const TABLES: usize = 1_000;
        const SWITCHES: usize = 20_000;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bench.sqlite3");
        let store = Arc::new(Store::open(&path).unwrap());
        let cache = Cache::new(store.clone());
        let mut ws = Workspace::load(store, cache).unwrap();
        let ids: Vec<_> = (0..PROJECTS)
            .map(|i| add(&mut ws, None, &format!("project-{i:03}")).id)
            .collect();
        let tables = |project: usize| CatalogSnapshot {
            role: "reader".into(),
            tables: (0..TABLES)
                .map(|t| CachedTable {
                    schema: format!("schema_{}", t % 12),
                    name: format!("table_{project}_{t}"),
                })
                .collect(),
            truncated: false,
        };
        let started = Instant::now();
        for (index, id) in ids.iter().enumerate() {
            assert!(ws.record_catalog(id, tables(index)));
        }
        let write = started.elapsed();
        drop(ws);

        // A new process: open the file, load the cache, then switch.
        let started = Instant::now();
        let store = Arc::new(Store::open(&path).unwrap());
        let open = started.elapsed();
        let cache = Cache::new(store.clone());
        let started = Instant::now();
        let loaded = cache.warm::<CatalogSnapshot>().unwrap();
        let warm = started.elapsed();
        assert_eq!(loaded, PROJECTS);
        let mut ws = Workspace::load(store, cache).unwrap();

        let mut samples = Vec::with_capacity(SWITCHES);
        for step in 0..SWITCHES {
            // A stride coprime with the count visits every project evenly.
            let id = &ids[(step * 37) % PROJECTS];
            let started = Instant::now();
            let switched = ws.switch_to(id).unwrap();
            let tables = switched
                .catalog
                .value
                .as_ref()
                .map_or(0, |value| value.tables.len());
            samples.push(started.elapsed());
            assert_eq!(tables, TABLES);
        }
        samples.sort();
        let at = |q: f64| samples[((samples.len() - 1) as f64 * q) as usize];
        let micros = |d: std::time::Duration| d.as_secs_f64() * 1e6;

        println!("\n| {PROJECTS} projects, {TABLES} tables each | Value |");
        println!("| --- | ---: |");
        println!(
            "| Write {PROJECTS} catalogs (ms) | {:.1} |",
            write.as_secs_f64() * 1e3
        );
        println!(
            "| Open the database (ms) | {:.2} |",
            open.as_secs_f64() * 1e3
        );
        println!(
            "| Load all catalogs into memory (ms) | {:.1} |",
            warm.as_secs_f64() * 1e3
        );
        println!("| Switch p50 (µs) | {:.1} |", micros(at(0.50)));
        println!("| Switch p95 (µs) | {:.1} |", micros(at(0.95)));
        println!("| Switch p99 (µs) | {:.1} |", micros(at(0.99)));
        println!("| Switch max (µs) | {:.1} |", micros(at(1.0)));

        // A frame is 16.7 ms. A switch must be a small fraction of one even
        // in an unoptimized build.
        assert!(
            at(0.99) < std::time::Duration::from_millis(2),
            "{:?}",
            at(0.99)
        );
    }

    #[test]
    fn a_reloaded_workspace_switches_with_the_cache_from_last_run() {
        let store = Arc::new(Store::open_in_memory().unwrap());
        let cache = Cache::new(store.clone());
        let mut ws = Workspace::load(store.clone(), cache).unwrap();
        let a = add(&mut ws, None, "alpha");
        ws.record_catalog(&a.id, snapshot("users"));

        let fresh_cache = Cache::new(store.clone());
        fresh_cache.warm::<CatalogSnapshot>().unwrap();
        let mut next_run = Workspace::load(store, fresh_cache).unwrap();
        let switched = next_run.switch_to(&a.id).unwrap();
        assert_eq!(switched.catalog.value.unwrap().tables[0].name, "users");
        assert_eq!(switched.link, Link::Idle);
    }

    // ----- evicting idle projects -----------------------------------------

    #[test]
    fn opening_a_fifth_project_closes_the_oldest_and_never_the_new_one() {
        let mut open = OpenProjects::default();
        for id in ["a", "b", "c", "d"] {
            assert!(open.open(id, ()).is_empty());
        }
        let closed = open.open("e", ());
        assert_eq!(
            closed.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
            ["a"]
        );
        assert!(open.get("a").is_none() && open.get("e").is_some());
        // Reopening the first closes the next oldest, not itself.
        let closed = open.open("a", ());
        assert_eq!(
            closed.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
            ["b"]
        );
        assert!(open.get("a").is_some());
    }

    #[test]
    fn removing_a_project_leaves_the_others_in_order() {
        let mut open = OpenProjects::default();
        for id in ["a", "b", "c"] {
            open.open(id, id.to_uppercase());
        }
        assert_eq!(open.remove("b").as_deref(), Some("B"));
        assert!(open.remove("b").is_none() && open.remove("zzz").is_none());
        assert!(open.get("a").is_some() && open.get("c").is_some());
        // Room freed by a removal is not filled by closing anything else.
        assert!(open.open("d", "D".into()).is_empty());
        assert!(open.open("e", "E".into()).is_empty());
        assert_eq!(open.open("f", "F".into()).len(), 1);
    }

    #[test]
    fn closing_a_session_clears_what_claimed_it_was_live() {
        for (before, after) in [
            (Link::Online, Link::Idle),
            (Link::Connecting { attempts: 2 }, Link::Idle),
            (
                Link::Offline {
                    attempts: 3,
                    retry_at: 10,
                },
                Link::Idle,
            ),
            // About the saved settings, not the session: kept.
            (Link::NeedsPassword, Link::NeedsPassword),
            (Link::Misconfigured, Link::Misconfigured),
            (Link::Idle, Link::Idle),
        ] {
            let mut link = before;
            link.evicted();
            assert_eq!(link, after, "{before:?}");
        }
    }

    #[test]
    fn five_projects_then_back_to_the_first_reconnects_with_its_cache() {
        let mut ws = workspace();
        let ids: Vec<String> = (0..6)
            .map(|index| add(&mut ws, None, &format!("p{index}")).id)
            .collect();
        let mut open = OpenProjects::default();
        let mut sessions = 0;
        // What the app does on a switch: open, close what no longer fits,
        // connect when the state says one is due.
        let mut switch = |ws: &mut Workspace, open: &mut OpenProjects<()>, id: &str| {
            let switched = ws.switch_to(id).unwrap();
            if open.get(id).is_none() {
                for (closed, _) in open.open(id, ()) {
                    ws.release(&closed);
                }
                if switched.link.due(0) {
                    let link = ws.link_mut(id).unwrap();
                    link.connecting();
                    link.connected();
                    sessions += 1;
                }
            }
        };

        for (index, id) in ids.iter().enumerate() {
            assert!(ws.record_catalog(id, snapshot(&format!("table_{index}"))));
            switch(&mut ws, &mut open, id);
        }
        // Six opened, four kept: the first two were closed and say so.
        assert_eq!(ws.link(&ids[0]), Link::Idle);
        assert_eq!(ws.link(&ids[1]), Link::Idle);
        assert!(ws.link(&ids[2]).is_online() && ws.link(&ids[5]).is_online());
        // Their cached tables survived.
        let view = ws.switch_to(&ids[0]).unwrap().catalog;
        assert_eq!(view.value.unwrap().tables[0].name, "table_0");

        // Back to the first: not marked live, so a connection is due, and it
        // is made. A newer catalog replaces the cached one.
        assert!(ws.link(&ids[0]).due(0));
        switch(&mut ws, &mut open, &ids[0]);
        assert!(ws.link(&ids[0]).is_online());
        assert_eq!(sessions, 7);
        assert!(ws.record_catalog(&ids[0], snapshot("table_0_new")));
        let view = ws.switch_to(&ids[0]).unwrap().catalog;
        assert_eq!(view.value.unwrap().tables[0].name, "table_0_new");
        // Opening it closed the next oldest, which is no longer claimed live.
        assert_eq!(ws.link(&ids[2]), Link::Idle);
    }
}
