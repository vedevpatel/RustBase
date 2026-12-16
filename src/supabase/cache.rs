//! Metadata cache with stale-while-revalidate.
//!
//! Reads never wait for the network. `view` answers from memory with whatever
//! is cached, marked stale once it is older than its time to live.
//! `begin_refresh` hands out at most one background refresh per owner; its
//! result is stored only for the owner it was started for.
//!
//! **Isolation.** An entry belongs to exactly one account (discovery) or
//! profile (catalog). It is looked up, written and deleted by that owner id
//! alone, and the SQLite rows are removed by foreign-key cascade with the
//! owner. A refresh that finishes after its owner was removed or invalidated
//! is discarded, so it cannot resurrect data or land in another owner's slot.
//!
//! **Failure.** A failed refresh keeps the previous value and records why.
//! Transient failures back off exponentially. A rejected token is not retried
//! until the caller forces a refresh, for example after a new token is saved.

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::{OptionalExtension as _, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::management::{ApiError, Discovery};
use super::store::{Store, StoreError, now};

/// Larger payloads stay in memory for the session but are not written to disk.
const MAX_PERSISTED_BYTES: usize = 2 * 1024 * 1024;
const BACKOFF_BASE_SECS: i64 = 2;
const BACKOFF_MAX_SECS: i64 = 60;

/// Something that can be cached for one owner.
pub trait Cacheable: Serialize + DeserializeOwned + Send + Sync + 'static {
    /// SQLite table holding rows of `owner_id, payload, version, fetched_at`.
    /// Always a constant from this module, never user input.
    const TABLE: &'static str;
    /// Bump when the serialized layout changes. Older rows are dropped.
    const VERSION: i64;
    /// Seconds before a value is shown as stale and refreshed in the background.
    const TTL_SECS: i64;
}

impl Cacheable for Discovery {
    const TABLE: &'static str = "cached_discovery";
    const VERSION: i64 = 1;
    const TTL_SECS: i64 = 5 * 60;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedTable {
    pub schema: String,
    pub name: String,
}

/// The tables a role could read, as last seen over a live connection. Shown
/// while offline or reconnecting; opening a table still needs a live session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSnapshot {
    pub role: String,
    pub tables: Vec<CachedTable>,
    pub truncated: bool,
}

impl Cacheable for CatalogSnapshot {
    const TABLE: &'static str = "cached_catalog";
    const VERSION: i64 = 1;
    const TTL_SECS: i64 = 60;
}

/// Why the last refresh failed, in terms the UI can act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The network or Supabase could not be reached. Retries on its own.
    Offline,
    RateLimited,
    /// The token was rejected. Needs a new token.
    NeedsToken,
    /// The token works but may not read this.
    NoAccess,
    Other,
}

impl From<&ApiError> for Problem {
    fn from(error: &ApiError) -> Self {
        match error {
            ApiError::Timeout | ApiError::Unreachable => Self::Offline,
            ApiError::RateLimited { .. } => Self::RateLimited,
            ApiError::Unauthorized => Self::NeedsToken,
            ApiError::Forbidden => Self::NoAccess,
            ApiError::Server(_)
            | ApiError::NotFound
            | ApiError::Malformed
            | ApiError::Invalid(_) => Self::Other,
        }
    }
}

/// What to draw for one owner, from memory, without waiting.
pub struct View<T> {
    pub value: Option<Arc<T>>,
    /// Unix seconds when `value` was fetched.
    pub fetched_at: Option<i64>,
    /// Older than its time to live.
    pub stale: bool,
    pub refreshing: bool,
    /// Set after a failed refresh. Cleared by the next success.
    pub problem: Option<Problem>,
}

type Key = (&'static str, String);

struct Entry {
    value: Arc<dyn Any + Send + Sync>,
    fetched_at: i64,
}

struct Failure {
    problem: Problem,
    attempts: u32,
    /// Unix seconds before which an unforced refresh is not started.
    /// `None` means never, until forced.
    retry_at: Option<i64>,
}

#[derive(Default)]
struct State {
    entries: HashMap<Key, Entry>,
    /// Refreshes in flight, by a token that changes with every refresh.
    flights: HashMap<Key, u64>,
    failures: HashMap<Key, Failure>,
    /// Kinds whose rows are all in memory, so a miss is final.
    warmed: HashSet<&'static str>,
    next_token: u64,
}

pub struct Cache {
    store: Arc<Store>,
    state: Mutex<State>,
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
}

impl Cache {
    pub fn new(store: Arc<Store>) -> Arc<Self> {
        Self::with_clock(store, Box::new(now))
    }

    pub fn with_clock(store: Arc<Store>, clock: Box<dyn Fn() -> i64 + Send + Sync>) -> Arc<Self> {
        Arc::new(Self {
            store,
            state: Mutex::default(),
            clock,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Loads every stored value of this kind into memory, so later reads on
    /// the UI thread never touch the disk. Call once at startup from a
    /// background task.
    pub fn warm<T: Cacheable>(&self) -> Result<usize, StoreError> {
        let rows: Vec<(String, T, i64)> = {
            let conn = self.store.conn();
            let mut statement = conn.prepare(&format!(
                "SELECT owner_id, payload, version, fetched_at FROM {}",
                T::TABLE
            ))?;
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                })?
                .filter_map(Result::ok)
                .filter(|(_, _, version, _)| *version == T::VERSION)
                .filter_map(|(owner, payload, _, fetched)| {
                    Some((owner, serde_json::from_str(&payload).ok()?, fetched))
                })
                .collect()
        };
        let mut state = self.state();
        let count = rows.len();
        // From here a miss in memory is a miss on disk too.
        state.warmed.insert(T::TABLE);
        for (owner, value, fetched_at) in rows {
            state.entries.entry((T::TABLE, owner)).or_insert(Entry {
                value: Arc::new(value),
                fetched_at,
            });
        }
        Ok(count)
    }

    pub fn view<T: Cacheable>(&self, owner: &str) -> View<T> {
        let key = (T::TABLE, owner.to_owned());
        // Memory first. Until `warm` has run, a miss falls back to the disk.
        // After it, a miss is final and never touches the disk, which is what
        // keeps switching to a never-connected project instant.
        let known = {
            let state = self.state();
            state.entries.contains_key(&key) || state.warmed.contains(T::TABLE)
        };
        if !known {
            self.load_from_disk::<T>(owner);
        }
        let now = (self.clock)();
        let state = self.state();
        let entry = state.entries.get(&key);
        View {
            value: entry.and_then(|entry| entry.value.clone().downcast::<T>().ok()),
            fetched_at: entry.map(|entry| entry.fetched_at),
            stale: entry.is_none_or(|entry| now - entry.fetched_at >= T::TTL_SECS),
            refreshing: state.flights.contains_key(&key),
            problem: state.failures.get(&key).map(|failure| failure.problem),
        }
    }

    fn load_from_disk<T: Cacheable>(&self, owner: &str) {
        let row = self
            .store
            .conn()
            .query_row(
                &format!(
                    "SELECT payload, version, fetched_at FROM {} WHERE owner_id = ?1",
                    T::TABLE
                ),
                [owner],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten();
        let Some((payload, version, fetched_at)) = row else {
            return;
        };
        match serde_json::from_str::<T>(&payload) {
            Ok(value) if version == T::VERSION => {
                self.state()
                    .entries
                    .entry((T::TABLE, owner.to_owned()))
                    .or_insert(Entry {
                        value: Arc::new(value),
                        fetched_at,
                    });
            }
            // An older layout or damaged JSON is a miss, and is cleared.
            _ => {
                let _ = self.store.conn().execute(
                    &format!("DELETE FROM {} WHERE owner_id = ?1", T::TABLE),
                    [owner],
                );
            }
        }
    }

    /// Starts a background refresh unless one is already running, or a recent
    /// failure says to wait. `force` ignores the wait and is for explicit user
    /// actions and for a new token. The caller fetches and then calls
    /// `Refresh::finish`.
    pub fn begin_refresh<T: Cacheable>(
        self: &Arc<Self>,
        owner: &str,
        force: bool,
    ) -> Option<Refresh<T>> {
        let key = (T::TABLE, owner.to_owned());
        let now = (self.clock)();
        let mut state = self.state();
        if state.flights.contains_key(&key) {
            return None;
        }
        if !force
            && let Some(failure) = state.failures.get(&key)
            && failure.retry_at.is_none_or(|at| now < at)
        {
            return None;
        }
        state.next_token += 1;
        let token = state.next_token;
        state.flights.insert(key.clone(), token);
        Some(Refresh {
            cache: self.clone(),
            key,
            token,
            done: false,
            marker: std::marker::PhantomData,
        })
    }

    /// Begins a refresh only when the value is missing or stale.
    pub fn refresh_if_needed<T: Cacheable>(self: &Arc<Self>, owner: &str) -> Option<Refresh<T>> {
        if self.view::<T>(owner).stale {
            self.begin_refresh(owner, false)
        } else {
            None
        }
    }

    /// Stores a value fetched outside a refresh, such as a catalog read over a
    /// live connection, for this owner only. Returns whether it was stored:
    /// `false` while another refresh for the owner is in flight.
    ///
    /// Writes to SQLite. Call it from a background task where it can run
    /// often; see `store` for the UI-thread rule.
    pub fn record<T: Cacheable>(self: &Arc<Self>, owner: &str, value: T) -> bool {
        self.begin_refresh::<T>(owner, true)
            .is_some_and(|refresh| refresh.finish(Ok(value)))
    }

    /// Drops one owner's cached value of this kind, in memory and on disk, and
    /// abandons any refresh in flight for it. Only tests use it: they race it
    /// against `Refresh::finish` to check owner isolation. The app removes
    /// owners with `remove_account`.
    #[cfg(test)]
    pub fn invalidate<T: Cacheable>(&self, owner: &str) -> Result<(), StoreError> {
        self.forget((T::TABLE, owner.to_owned()));
        self.store.conn().execute(
            &format!("DELETE FROM {} WHERE owner_id = ?1", T::TABLE),
            [owner],
        )?;
        Ok(())
    }

    /// Removes an account with its profiles, and everything cached for them.
    /// The caller removes the token from the keychain.
    pub fn remove_account(&self, account_id: &str) -> Result<bool, StoreError> {
        let profiles: Vec<_> = self
            .store
            .profiles()?
            .into_iter()
            .filter(|profile| profile.account_id.as_deref() == Some(account_id))
            .map(|profile| profile.id)
            .collect();
        let removed = self.store.remove_account(account_id)?;
        self.forget((Discovery::TABLE, account_id.to_owned()));
        for id in profiles {
            self.forget((CatalogSnapshot::TABLE, id));
        }
        Ok(removed)
    }

    fn owns(&self, key: &Key, token: u64) -> bool {
        self.state().flights.get(key) == Some(&token)
    }

    fn forget(&self, key: Key) {
        let mut state = self.state();
        state.entries.remove(&key);
        state.flights.remove(&key);
        state.failures.remove(&key);
    }
}

/// One refresh in flight. Dropping it without calling `finish` cancels it
/// without counting as a failure.
#[must_use = "a refresh that is not finished or dropped blocks the next one"]
pub struct Refresh<T> {
    cache: Arc<Cache>,
    key: Key,
    token: u64,
    done: bool,
    marker: std::marker::PhantomData<fn() -> T>,
}

impl<T: Cacheable> Refresh<T> {
    /// Records the outcome. Returns whether it was applied: `false` when the
    /// owner was removed or invalidated while the request was in flight.
    pub fn finish(mut self, result: Result<T, ApiError>) -> bool {
        self.done = true;
        let cache = self.cache.clone();
        let now = (cache.clock)();
        match result {
            Ok(value) => {
                // Write to disk without holding the state lock, so a slow disk
                // cannot stall `view` on the UI thread. The store lock is taken
                // first, and the flight is checked while holding it: an
                // `invalidate` that wins the race removes the flight before it
                // deletes, so its delete always lands after our write.
                if let Ok(payload) = serde_json::to_string(&value)
                    && payload.len() <= MAX_PERSISTED_BYTES
                {
                    let conn = cache.store.conn();
                    if !cache.owns(&self.key, self.token) {
                        return false;
                    }
                    // A disk failure only costs the next launch a cold start.
                    let _ = conn.execute(
                        &format!(
                            "INSERT INTO {} (owner_id, payload, version, fetched_at)
                             VALUES (?1, ?2, ?3, ?4)
                             ON CONFLICT(owner_id) DO UPDATE SET payload = excluded.payload,
                                 version = excluded.version, fetched_at = excluded.fetched_at",
                            T::TABLE
                        ),
                        params![self.key.1, payload, T::VERSION, now],
                    );
                }
                let mut state = cache.state();
                if state.flights.get(&self.key) != Some(&self.token) {
                    return false;
                }
                state.flights.remove(&self.key);
                state.failures.remove(&self.key);
                state.entries.insert(
                    self.key.clone(),
                    Entry {
                        value: Arc::new(value),
                        fetched_at: now,
                    },
                );
                true
            }
            Err(error) => {
                let mut state = cache.state();
                if state.flights.get(&self.key) != Some(&self.token) {
                    return false;
                }
                state.flights.remove(&self.key);
                let attempts = state
                    .failures
                    .get(&self.key)
                    .map_or(0, |failure| failure.attempts)
                    + 1;
                let retry_at = match &error {
                    ApiError::Unauthorized | ApiError::Forbidden | ApiError::Invalid(_) => None,
                    _ => {
                        let mut wait =
                            (BACKOFF_BASE_SECS << (attempts - 1).min(5)).min(BACKOFF_MAX_SECS);
                        if let ApiError::RateLimited {
                            retry_after: Some(server),
                        } = &error
                        {
                            wait =
                                wait.max(server.as_secs().min(BACKOFF_MAX_SECS as u64 * 5) as i64);
                        }
                        Some(now + wait)
                    }
                };
                state.failures.insert(
                    self.key.clone(),
                    Failure {
                        problem: Problem::from(&error),
                        attempts,
                        retry_at,
                    },
                );
                true
            }
        }
    }
}

impl<T> Drop for Refresh<T> {
    fn drop(&mut self) {
        if !self.done {
            let mut state = self.cache.state();
            if state.flights.get(&self.key) == Some(&self.token) {
                state.flights.remove(&self.key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::postgres::Endpoint;
    use crate::supabase::management::{Organization, Project};
    use crate::supabase::store::Profile;

    struct Fixture {
        store: Arc<Store>,
        cache: Arc<Cache>,
        clock: Arc<AtomicI64>,
    }

    fn fixture() -> Fixture {
        let store = Arc::new(Store::open_in_memory().unwrap());
        let clock = Arc::new(AtomicI64::new(1_000));
        let cache = Cache::with_clock(store.clone(), {
            let clock = clock.clone();
            Box::new(move || clock.load(Ordering::SeqCst))
        });
        Fixture {
            store,
            cache,
            clock,
        }
    }

    impl Fixture {
        fn advance(&self, secs: i64) {
            self.clock.fetch_add(secs, Ordering::SeqCst);
        }

        fn profile(&self, account: &str, name: &str) -> Profile {
            let endpoint = Endpoint {
                host: format!("{name}.example.com"),
                port: 5432,
                database: "postgres".into(),
                user: "reader".into(),
                ca_file: None,
            };
            self.store
                .save_profile(&Profile::new(
                    Some(account.to_owned()),
                    None,
                    name,
                    &endpoint,
                ))
                .unwrap()
        }
    }

    fn catalog(names: &[&str]) -> CatalogSnapshot {
        CatalogSnapshot {
            role: "reader".into(),
            tables: names
                .iter()
                .map(|name| CachedTable {
                    schema: "public".into(),
                    name: (*name).into(),
                })
                .collect(),
            truncated: false,
        }
    }

    fn fill<T: Cacheable>(f: &Fixture, owner: &str, value: T) {
        assert!(
            f.cache
                .begin_refresh::<T>(owner, true)
                .unwrap()
                .finish(Ok(value))
        );
    }

    #[test]
    fn serves_a_missing_value_as_stale_and_a_stored_one_instantly() {
        let f = fixture();
        let account = f.store.add_account("Work").unwrap();
        let profile = f.profile(&account.id, "prod");
        let empty = f.cache.view::<CatalogSnapshot>(&profile.id);
        assert!(empty.value.is_none() && empty.stale && !empty.refreshing);

        fill(&f, &profile.id, catalog(&["users"]));
        let view = f.cache.view::<CatalogSnapshot>(&profile.id);
        assert_eq!(view.value.unwrap().tables[0].name, "users");
        assert!(!view.stale && view.problem.is_none());
        assert_eq!(view.fetched_at, Some(1_000));

        f.advance(CatalogSnapshot::TTL_SECS);
        let view = f.cache.view::<CatalogSnapshot>(&profile.id);
        assert!(view.stale && view.value.is_some());
    }

    #[test]
    fn survives_a_restart_and_warm_loads_it_into_memory() {
        let f = fixture();
        let account = f.store.add_account("Work").unwrap();
        let profile = f.profile(&account.id, "prod");
        fill(&f, &profile.id, catalog(&["users", "orders"]));
        fill(&f, &account.id, Discovery::default());

        let restarted = Cache::new(f.store.clone());
        assert_eq!(restarted.warm::<CatalogSnapshot>().unwrap(), 1);
        assert_eq!(restarted.warm::<Discovery>().unwrap(), 1);
        let view = restarted.view::<CatalogSnapshot>(&profile.id);
        assert_eq!(view.value.unwrap().tables.len(), 2);
        assert_eq!(view.fetched_at, Some(1_000));
    }

    #[test]
    fn after_warming_a_miss_never_touches_the_disk() {
        let f = fixture();
        let account = f.store.add_account("Work").unwrap();
        let cached = f.profile(&account.id, "cached");
        let never = f.profile(&account.id, "never");
        fill(&f, &cached.id, catalog(&["users"]));
        let restarted = Cache::new(f.store.clone());
        restarted.warm::<CatalogSnapshot>().unwrap();

        // With the database locked, reads of both a hit and a miss return.
        let guard = f.store.conn();
        let (done, finished) = std::sync::mpsc::channel();
        let (c, n) = (cached.id.clone(), never.id.clone());
        std::thread::spawn(move || {
            let hit = restarted.view::<CatalogSnapshot>(&c).value.is_some();
            let miss = restarted.view::<CatalogSnapshot>(&n).value.is_none();
            let _ = done.send(hit && miss);
        });
        assert_eq!(finished.recv_timeout(Duration::from_secs(5)), Ok(true));
        drop(guard);
    }

    #[test]
    fn a_cold_read_falls_back_to_the_disk() {
        let f = fixture();
        let account = f.store.add_account("Work").unwrap();
        let profile = f.profile(&account.id, "prod");
        fill(&f, &profile.id, catalog(&["users"]));
        let restarted = Cache::new(f.store.clone());
        assert!(
            restarted
                .view::<CatalogSnapshot>(&profile.id)
                .value
                .is_some()
        );
    }

    #[test]
    fn entries_are_strictly_isolated_by_owner() {
        let f = fixture();
        let account = f.store.add_account("Work").unwrap();
        let a = f.profile(&account.id, "alpha");
        let b = f.profile(&account.id, "beta");
        fill(&f, &a.id, catalog(&["alpha_only"]));

        assert!(f.cache.view::<CatalogSnapshot>(&b.id).value.is_none());
        fill(&f, &b.id, catalog(&["beta_only"]));
        assert_eq!(
            f.cache.view::<CatalogSnapshot>(&a.id).value.unwrap().tables[0].name,
            "alpha_only"
        );
        assert_eq!(
            f.cache.view::<CatalogSnapshot>(&b.id).value.unwrap().tables[0].name,
            "beta_only"
        );

        // The same holds after a restart, from the disk.
        let restarted = Cache::new(f.store.clone());
        assert_eq!(
            restarted
                .view::<CatalogSnapshot>(&a.id)
                .value
                .unwrap()
                .tables
                .len(),
            1
        );
        assert_eq!(
            restarted
                .view::<CatalogSnapshot>(&b.id)
                .value
                .unwrap()
                .tables[0]
                .name,
            "beta_only"
        );
        // A catalog id is never a valid discovery owner.
        assert!(restarted.view::<Discovery>(&a.id).value.is_none());
    }

    #[test]
    fn a_late_result_lands_only_in_the_owner_it_was_started_for() {
        let f = fixture();
        let account = f.store.add_account("Work").unwrap();
        let a = f.profile(&account.id, "alpha");
        let b = f.profile(&account.id, "beta");
        fill(&f, &b.id, catalog(&["beta_only"]));

        // Refresh A starts, the user switches to B, then A's result arrives.
        let slow = f
            .cache
            .begin_refresh::<CatalogSnapshot>(&a.id, false)
            .unwrap();
        let during = f.cache.view::<CatalogSnapshot>(&b.id);
        assert!(!during.refreshing);
        assert!(slow.finish(Ok(catalog(&["alpha_late"]))));

        assert_eq!(
            f.cache.view::<CatalogSnapshot>(&b.id).value.unwrap().tables[0].name,
            "beta_only"
        );
        assert_eq!(
            f.cache.view::<CatalogSnapshot>(&a.id).value.unwrap().tables[0].name,
            "alpha_late"
        );
    }

    #[test]
    fn only_one_refresh_per_owner_at_a_time() {
        let f = fixture();
        let first = f.cache.begin_refresh::<Discovery>("acct", false).unwrap();
        assert!(f.cache.view::<Discovery>("acct").refreshing);
        assert!(f.cache.begin_refresh::<Discovery>("acct", true).is_none());
        // Another owner is independent.
        assert!(f.cache.begin_refresh::<Discovery>("other", false).is_some());
        drop(first);
        assert!(!f.cache.view::<Discovery>("acct").refreshing);
        assert!(f.cache.begin_refresh::<Discovery>("acct", false).is_some());
    }

    #[test]
    fn a_failure_keeps_the_old_value_and_backs_off() {
        let f = fixture();
        fill(&f, "acct", Discovery::default());
        f.advance(Discovery::TTL_SECS);

        let refresh = f.cache.refresh_if_needed::<Discovery>("acct").unwrap();
        assert!(refresh.finish(Err(ApiError::Unreachable)));
        let view = f.cache.view::<Discovery>("acct");
        assert!(view.value.is_some() && view.stale);
        assert_eq!(view.problem, Some(Problem::Offline));

        // Backoff: 2 s, then 4 s, doubling to a cap of 60 s.
        assert!(f.cache.refresh_if_needed::<Discovery>("acct").is_none());
        f.advance(2);
        let again = f.cache.refresh_if_needed::<Discovery>("acct").unwrap();
        again.finish(Err(ApiError::Timeout));
        f.advance(3);
        assert!(f.cache.refresh_if_needed::<Discovery>("acct").is_none());
        f.advance(1);
        let third = f.cache.refresh_if_needed::<Discovery>("acct").unwrap();
        // A success clears the problem.
        third.finish(Ok(Discovery::default()));
        let view = f.cache.view::<Discovery>("acct");
        assert!(view.problem.is_none() && !view.stale);
    }

    #[test]
    fn backoff_is_capped_and_forcing_skips_it() {
        let f = fixture();
        for _ in 0..12 {
            f.cache
                .begin_refresh::<Discovery>("acct", true)
                .unwrap()
                .finish(Err(ApiError::Server(503)));
        }
        f.advance(59);
        assert!(f.cache.begin_refresh::<Discovery>("acct", false).is_none());
        // Forcing starts one anyway. Cancelling it leaves the backoff intact.
        drop(f.cache.begin_refresh::<Discovery>("acct", true).unwrap());
        assert!(f.cache.begin_refresh::<Discovery>("acct", false).is_none());
        f.advance(1);
        assert!(f.cache.begin_refresh::<Discovery>("acct", false).is_some());
    }

    #[test]
    fn a_rejected_token_is_not_retried_until_forced() {
        let f = fixture();
        f.cache
            .begin_refresh::<Discovery>("acct", false)
            .unwrap()
            .finish(Err(ApiError::Unauthorized));
        f.advance(10_000);
        assert!(f.cache.begin_refresh::<Discovery>("acct", false).is_none());
        assert_eq!(
            f.cache.view::<Discovery>("acct").problem,
            Some(Problem::NeedsToken)
        );
        // A new token forces a refresh, which clears the problem.
        f.cache
            .begin_refresh::<Discovery>("acct", true)
            .unwrap()
            .finish(Ok(Discovery::default()));
        assert!(f.cache.view::<Discovery>("acct").problem.is_none());
    }

    #[test]
    fn a_server_requested_wait_extends_the_backoff() {
        let f = fixture();
        f.cache
            .begin_refresh::<Discovery>("acct", false)
            .unwrap()
            .finish(Err(ApiError::RateLimited {
                retry_after: Some(Duration::from_secs(30)),
            }));
        f.advance(29);
        assert!(f.cache.begin_refresh::<Discovery>("acct", false).is_none());
        f.advance(1);
        assert!(f.cache.begin_refresh::<Discovery>("acct", false).is_some());
    }

    #[test]
    fn removing_an_account_discards_its_data_and_in_flight_refreshes() {
        let f = fixture();
        let a = f.store.add_account("A").unwrap();
        let b = f.store.add_account("B").unwrap();
        let pa = f.profile(&a.id, "alpha");
        let pb = f.profile(&b.id, "beta");
        fill(&f, &a.id, Discovery::default());
        fill(&f, &pa.id, catalog(&["a"]));
        fill(&f, &pb.id, catalog(&["b"]));
        let in_flight = f
            .cache
            .begin_refresh::<CatalogSnapshot>(&pa.id, true)
            .unwrap();

        assert!(f.cache.remove_account(&a.id).unwrap());
        // The late result is discarded and nothing comes back.
        assert!(!in_flight.finish(Ok(catalog(&["resurrected"]))));
        assert!(f.cache.view::<CatalogSnapshot>(&pa.id).value.is_none());
        assert!(f.cache.view::<Discovery>(&a.id).value.is_none());
        assert!(f.cache.view::<CatalogSnapshot>(&pb.id).value.is_some());

        let restarted = Cache::new(f.store.clone());
        assert!(restarted.view::<CatalogSnapshot>(&pa.id).value.is_none());
        assert!(restarted.view::<CatalogSnapshot>(&pb.id).value.is_some());
    }

    #[test]
    fn invalidate_clears_memory_disk_and_the_in_flight_refresh() {
        let f = fixture();
        fill(&f, "acct", Discovery::default());
        let late = f.cache.begin_refresh::<Discovery>("acct", true).unwrap();
        f.cache.invalidate::<Discovery>("acct").unwrap();
        assert!(!late.finish(Ok(Discovery::default())));
        assert!(f.cache.view::<Discovery>("acct").value.is_none());
    }

    #[test]
    fn an_unreadable_or_outdated_row_is_dropped_not_trusted() {
        let f = fixture();
        let account = f.store.add_account("Work").unwrap();
        {
            let conn = f.store.conn();
            conn.execute(
                "INSERT INTO cached_discovery (owner_id, payload, version, fetched_at)
                 VALUES (?1, 'not json', 1, 1)",
                [&account.id],
            )
            .unwrap();
        }
        assert!(f.cache.view::<Discovery>(&account.id).value.is_none());
        let remaining: i64 = f
            .store
            .conn()
            .query_row("SELECT count(*) FROM cached_discovery", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(remaining, 0);

        let other = f.store.add_account("Other").unwrap();
        f.store
            .conn()
            .execute(
                "INSERT INTO cached_discovery (owner_id, payload, version, fetched_at)
                 VALUES (?1, '{\"organizations\":[],\"projects\":[],\"inaccessible\":[],\"truncated\":false}', 99, 1)",
                [&other.id],
            )
            .unwrap();
        assert!(f.cache.view::<Discovery>(&other.id).value.is_none());
    }

    /// The whole offline path against a mocked API: warm data keeps being
    /// served while the API is unreachable, and recovers by itself.
    #[tokio::test]
    async fn serves_cached_data_while_offline_and_recovers() {
        use crate::supabase::management::ManagementClient;
        use crate::supabase::mock::{MockApi, Reply};
        use crate::supabase::token::AccessToken;

        let orgs = r#"[{"id":"1","slug":"acme","name":"Acme"}]"#;
        let projects = r#"{"projects":[{"ref":"abcdefghijklmnopqrst","name":"Prod","region":"us-east-1",
            "is_branch":false,"status":"ACTIVE_HEALTHY"}],"pagination":{"count":1,"limit":100,"offset":0}}"#;
        let api = MockApi::start(vec![
            ("/v1/organizations", Reply::json(orgs)),
            ("/v1/organizations/acme/projects", Reply::json(projects)),
        ])
        .await;
        let client =
            ManagementClient::with_base(&api.base(), AccessToken::parse("sbp_x").unwrap()).unwrap();
        let f = fixture();
        let account = f.store.add_account("Work").unwrap();

        let refresh = f.cache.refresh_if_needed::<Discovery>(&account.id).unwrap();
        assert!(refresh.finish(client.discover().await));
        assert_eq!(
            f.cache
                .view::<Discovery>(&account.id)
                .value
                .unwrap()
                .projects
                .len(),
            1
        );

        // The network drops. The list stays, marked stale and offline.
        f.advance(Discovery::TTL_SECS);
        let down = MockApi::start(vec![]).await;
        let dead_base = down.base();
        drop(down);
        tokio::task::yield_now().await;
        let offline =
            ManagementClient::with_base(&dead_base, AccessToken::parse("sbp_x").unwrap()).unwrap();
        let refresh = f.cache.refresh_if_needed::<Discovery>(&account.id).unwrap();
        assert!(refresh.finish(offline.discover().await));
        let view = f.cache.view::<Discovery>(&account.id);
        assert_eq!(view.value.unwrap().projects[0].name, "Prod");
        assert!(view.stale);
        assert_eq!(view.problem, Some(Problem::Offline));

        // Connectivity returns; the next attempt after the backoff succeeds.
        assert!(
            f.cache
                .refresh_if_needed::<Discovery>(&account.id)
                .is_none()
        );
        f.advance(BACKOFF_BASE_SECS);
        let refresh = f.cache.refresh_if_needed::<Discovery>(&account.id).unwrap();
        assert!(refresh.finish(client.discover().await));
        let view = f.cache.view::<Discovery>(&account.id);
        assert!(!view.stale && view.problem.is_none());
    }

    /// Many threads switch between owners while refreshes finish and owners are
    /// invalidated. A value is only ever seen under the owner that wrote it.
    #[test]
    fn concurrent_use_never_crosses_owners() {
        let f = fixture();
        let owners: Vec<String> = (0..4)
            .map(|i| {
                let account = f.store.add_account(&format!("A{i}")).unwrap();
                f.profile(&account.id, &format!("p{i}")).id
            })
            .collect();
        std::thread::scope(|scope| {
            for (index, owner) in owners.iter().enumerate() {
                let cache = f.cache.clone();
                let owners = &owners;
                scope.spawn(move || {
                    for round in 0..200 {
                        let value = catalog(&[&format!("owned_by_{index}")]);
                        if let Some(refresh) = cache.begin_refresh::<CatalogSnapshot>(owner, true) {
                            refresh.finish(Ok(value));
                        }
                        if round % 50 == 49 {
                            cache.invalidate::<CatalogSnapshot>(owner).unwrap();
                        }
                        for (other, id) in owners.iter().enumerate() {
                            let view = cache.view::<CatalogSnapshot>(id);
                            if let Some(value) = view.value {
                                assert_eq!(value.tables[0].name, format!("owned_by_{other}"));
                            }
                        }
                    }
                });
            }
        });
    }

    #[test]
    fn nothing_secret_is_ever_serialized() {
        // The cached types hold only names and identifiers the API returned.
        let discovery = Discovery {
            organizations: vec![Organization {
                slug: "acme".into(),
                name: "Acme".into(),
            }],
            projects: vec![Project {
                project_ref: "abcdefghijklmnopqrst".into(),
                name: "Prod".into(),
                organization_slug: "acme".into(),
                region: "us-east-1".into(),
                status: "ACTIVE_HEALTHY".into(),
                is_branch: false,
            }],
            ..Default::default()
        };
        let json = serde_json::to_string(&discovery).unwrap().to_lowercase();
        for forbidden in ["token", "password", "secret", "sbp_"] {
            assert!(!json.contains(forbidden));
        }
    }
}
