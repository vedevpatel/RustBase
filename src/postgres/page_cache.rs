//! The page cache (P2.1b.2): pages already read, kept in memory so that
//! going back to one, or on to a prefetched one, needs no round trip.
//!
//! No connection and no UI: the pane decides what to look up and what to
//! keep, and passes the time in, so every rule here is tested with a clock
//! the test controls.
//!
//! **Partitions.** Each open project has its own partition, tied to one
//! [`Scope`]: the connection that read its pages and the role it logged in
//! as. A page is never found under another scope, so nothing crosses
//! projects, sessions, reconnects or roles. Within a partition a page is
//! found by its exact [`CacheKey`]: the relation, the view, the seek with its
//! direction and inclusiveness, the cursor's typed values, the rows passed
//! over and the page size (`keyset::PageKey`). The caller also checks the
//! page's metadata against the session's current metadata on every lookup.
//!
//! **Freshness.** A page is served for at most [`MAX_AGE`] after its read was
//! *sent* (the server's snapshot is no older than that). Expired pages are
//! never served and are swept away. Nothing resets that clock: a hit, an
//! alias (the same page filed under another key) and a page admitted again
//! all keep the original read's time, and a page never replaces a newer
//! read of the same key. Nothing is revalidated in the
//! background: a hit costs nothing on the network, and Refresh is the way to
//! ask the server again. See `docs/page-cache.md` for the policy and the
//! longest a change or a revoked permission can stay hidden.
//!
//! **Epochs.** Every invalidation (Refresh, a table found changed, a failed
//! read, a session ending) moves the partition's epoch on. A read records the
//! epoch when it is sent, and its page is admitted only if the epoch has not
//! moved since: a read that was already in flight cannot put back what an
//! invalidation removed. An alias (see [`PageCaches::admit_alias`]) files a
//! page the cache already holds under another key, so it is admitted only
//! while the cache still holds that page fresh: an invalidation removes the
//! page, and with it any later alias of it, such as one made from the same
//! page still on screen.
//!
//! **Memory.** Bytes are counted from what is actually retained: each page's
//! own heap (cells' text by capacity, row vectors, keys, cursor values), its
//! shared allocation and inline size, its key, and the partition's
//! containers by capacity. Allocations several pages share (a table's
//! metadata, a view) are charged once per partition, while any page holding
//! them is cached. Each project may hold [`PROJECT_BUDGET`]; all projects
//! together [`GLOBAL_BUDGET`]; one page at most [`MAX_ENTRY`], and a larger
//! page is never admitted. The least recently used page goes first: the
//! project's own when it is over its budget, then the whole app's when the
//! app is over its ceiling. Nothing is ever written to disk.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::connection::TablePage;
use super::keyset::{Landed, PageKey};

/// The most one project's pages may hold.
pub(super) const PROJECT_BUDGET: usize = 32 << 20;
/// The most every project's pages together may hold: two projects' worth.
/// Four projects can be open (`OpenProjects`), so without it the worst case
/// would be 128 MiB of cached rows.
pub(super) const GLOBAL_BUDGET: usize = 64 << 20;
/// The largest page admitted: a quarter of a project's budget, so a project
/// always keeps at least the page on screen and its neighbours. A page of
/// 100 rows with every cell at its 512-character preview reaches this at
/// about 80 text columns.
pub(super) const MAX_ENTRY: usize = 8 << 20;
/// How long after its read was sent a page may be shown from the cache.
pub(super) const MAX_AGE: Duration = Duration::from_secs(15);

/// What the cache needs to know about the pages it keeps.
pub(super) trait Weigh {
    /// Heap bytes this page alone holds.
    fn own_bytes(&self) -> usize;
    /// Allocations it shares with others, as (address, bytes).
    fn shared(&self, each: &mut dyn FnMut(usize, usize));
    /// Whether `other` was read under the same metadata: a cached page of a
    /// table read again under other metadata is dropped.
    fn same_version(&self, other: &Self) -> bool;
    /// Whether `other` is this very page, from the same read, whatever key
    /// it is filed under.
    fn same_read(&self, other: &Self) -> bool;
}

/// What the cache needs to know about the keys it finds pages by.
pub(super) trait CacheKey: Hash + Eq + Clone {
    /// The relation the page is of.
    fn table(&self) -> u32;
    /// Heap bytes the key holds.
    fn heap_bytes(&self) -> usize;
}

/// One open project: a pane, for as long as it exists. Never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct ProjectId(u64);

impl ProjectId {
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Whose pages a partition holds: the connection that read them and the
/// role it logged in as. A reconnect opens a new connection, so its scope
/// differs even for the same role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Scope {
    pub connection: u64,
    pub role: Arc<str>,
}

/// A partition's invalidation count, as a read saw it when it was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Epoch(u64);

/// The bounds a cache keeps to.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    pub project: usize,
    pub global: usize,
    pub entry: usize,
    pub max_age: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            project: PROJECT_BUDGET,
            global: GLOBAL_BUDGET,
            entry: MAX_ENTRY,
            max_age: MAX_AGE,
        }
    }
}

/// Safeguards a cache could lack, switched off one at a time by the
/// negative controls to show the tests would catch it.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Faults {
    /// Find and admit pages whatever the partition's scope.
    pub ignore_scope: bool,
    /// Admit pages read before an invalidation.
    pub ignore_epoch: bool,
    /// Serve and admit pages whatever their age.
    pub ignore_age: bool,
    /// Admit pages of any size.
    pub ignore_entry_limit: bool,
    /// Never evict.
    pub no_eviction: bool,
    /// Admit aliases whether or not their page is still held.
    pub ignore_origin: bool,
    /// Let a page replace a newer read of the same key.
    pub replace_newer: bool,
}

/// What became of a page offered to the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Admission {
    Admitted,
    /// Larger than [`Limits::entry`]: never kept.
    Oversized,
    /// Read before an invalidation, or under another scope, or older than
    /// the page already kept for its key; for an alias, its page is no
    /// longer held: not kept.
    Stale,
    /// Already past [`Limits::max_age`].
    Expired,
}

/// What a partition has done, for the tests and the benchmark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Stats {
    pub hits: u64,
    pub misses: u64,
    /// Lookups that found a page too old to show.
    pub expired: u64,
    pub admitted: u64,
    /// Pages refused for their size.
    pub oversized: u64,
    /// Pages refused because their read predates an invalidation.
    pub stale: u64,
    /// Pages dropped to keep within a budget.
    pub evicted: u64,
    /// Pages dropped by an invalidation or a failed metadata check.
    pub invalidated: u64,
    /// Prefetched pages served at least once.
    pub prefetched_used: u64,
    /// Prefetched pages dropped without ever being served: wasted reads.
    pub prefetched_unused: u64,
    pub entries: usize,
    pub bytes: usize,
    pub peak_bytes: usize,
}

struct Entry<K, P> {
    key: K,
    page: Arc<P>,
    table: u32,
    read_at: Instant,
    used: u64,
    /// The page's own heap, its allocation, and its key's heap.
    bytes: usize,
    /// Admitted by a prefetch, and whether it has been served since.
    prefetched: bool,
    served: bool,
}

struct Partition<K, P> {
    scope: Option<Scope>,
    epoch: u64,
    index: HashMap<K, u64>,
    entries: HashMap<u64, Entry<K, P>>,
    lru: BTreeMap<u64, u64>,
    /// Shared allocations: address → (pages holding it, bytes).
    shared: HashMap<usize, (usize, usize)>,
    own_bytes: usize,
    shared_bytes: usize,
    stats: Stats,
}

impl<K: CacheKey, P: Weigh> Partition<K, P> {
    fn new() -> Self {
        Self {
            scope: None,
            epoch: 0,
            index: HashMap::new(),
            entries: HashMap::new(),
            lru: BTreeMap::new(),
            shared: HashMap::new(),
            own_bytes: 0,
            shared_bytes: 0,
            stats: Stats::default(),
        }
    }

    /// The containers' own memory, by capacity. B-tree nodes are not
    /// exposed: they are estimated at twice their elements.
    fn containers(&self) -> usize {
        use std::mem::size_of;
        self.index.capacity() * (size_of::<K>() + size_of::<u64>() + 1)
            + self.entries.capacity() * (size_of::<(u64, Entry<K, P>)>() + 1)
            + self.lru.len() * 2 * size_of::<(u64, u64)>()
            + self.shared.capacity() * (size_of::<(usize, (usize, usize))>() + 1)
    }

    fn bytes(&self) -> usize {
        self.own_bytes + self.shared_bytes + self.containers()
    }

    /// Bytes `page` would add in shared allocations not yet charged here.
    fn new_shared(&self, page: &P) -> usize {
        let mut bytes = 0;
        let mut seen = Vec::new();
        page.shared(&mut |address, size| {
            if !self.shared.contains_key(&address) && !seen.contains(&address) {
                seen.push(address);
                bytes += size;
            }
        });
        bytes
    }

    fn charge(&mut self, page: &P) {
        let mut seen = Vec::new();
        page.shared(&mut |address, size| {
            if seen.contains(&address) {
                return;
            }
            seen.push(address);
            let held = self.shared.entry(address).or_insert((0, size));
            if held.0 == 0 {
                self.shared_bytes += size;
            }
            held.0 += 1;
        });
    }

    fn release(&mut self, page: &P) {
        let mut seen = Vec::new();
        page.shared(&mut |address, _| {
            if seen.contains(&address) {
                return;
            }
            seen.push(address);
            if let Some(held) = self.shared.get_mut(&address) {
                held.0 -= 1;
                if held.0 == 0 {
                    self.shared_bytes -= held.1;
                    self.shared.remove(&address);
                }
            }
        });
    }

    /// Removes entry `id`, returning its use tick.
    fn remove(&mut self, id: u64) -> Option<u64> {
        let entry = self.entries.remove(&id)?;
        if entry.prefetched && !entry.served {
            self.stats.prefetched_unused += 1;
        }
        self.index.remove(&entry.key);
        self.lru.remove(&entry.used);
        self.own_bytes -= entry.bytes;
        self.release(&entry.page);
        self.stats.entries = self.entries.len();
        Some(entry.used)
    }

    fn remove_where(&mut self, mut doomed: impl FnMut(&Entry<K, P>) -> bool) -> Vec<u64> {
        let ids: Vec<u64> = self
            .entries
            .iter()
            .filter(|(_, entry)| doomed(entry))
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter().filter_map(|id| self.remove(id)).collect()
    }

    fn update_bytes(&mut self) {
        self.stats.bytes = self.bytes();
        self.stats.peak_bytes = self.stats.peak_bytes.max(self.stats.bytes);
        self.stats.entries = self.entries.len();
    }
}

/// Every project's partition, and the order pages were last used in across
/// them all.
pub(super) struct PageCaches<K, P> {
    limits: Limits,
    #[cfg(test)]
    pub faults: Faults,
    partitions: HashMap<ProjectId, Partition<K, P>>,
    /// Use tick → (project, entry), oldest first. Ticks are unique.
    order: BTreeMap<u64, (ProjectId, u64)>,
    clock: u64,
    next_entry: u64,
    peak: usize,
}

impl<K: CacheKey, P: Weigh> PageCaches<K, P> {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            #[cfg(test)]
            faults: Faults::default(),
            partitions: HashMap::new(),
            order: BTreeMap::new(),
            clock: 0,
            next_entry: 0,
            peak: 0,
        }
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn partition(&mut self, project: ProjectId) -> &mut Partition<K, P> {
        self.partitions
            .entry(project)
            .or_insert_with(Partition::new)
    }

    /// Ties `project`'s partition to `scope`. A different scope (another
    /// connection or role) drops every page it held and moves its epoch on.
    pub fn set_scope(&mut self, project: ProjectId, scope: Scope) {
        let partition = self.partition(project);
        if partition.scope.as_ref() == Some(&scope) {
            return;
        }
        partition.scope = Some(scope);
        self.clear(project);
    }

    /// The epoch a read of `project` records when it is sent.
    pub fn epoch(&mut self, project: ProjectId) -> Epoch {
        Epoch(self.partition(project).epoch)
    }

    /// The page cached for `key`, if it is fresh at `now` and `valid` (the
    /// caller's metadata check) accepts it. A page found too old or invalid
    /// is dropped. Counts a hit or a miss.
    pub fn lookup(
        &mut self,
        project: ProjectId,
        scope: &Scope,
        key: &K,
        now: Instant,
        valid: impl FnOnce(&P) -> bool,
    ) -> Option<Arc<P>> {
        let max_age = self.limits.max_age;
        let tick = self.tick();
        #[cfg(test)]
        let faults = self.faults;
        let partition = self.partitions.get_mut(&project)?;
        #[cfg(test)]
        let scoped = faults.ignore_scope || partition.scope.as_ref() == Some(scope);
        #[cfg(not(test))]
        let scoped = partition.scope.as_ref() == Some(scope);
        let found = scoped.then(|| partition.index.get(key).copied()).flatten();
        let Some(id) = found else {
            partition.stats.misses += 1;
            return None;
        };
        let entry = &partition.entries[&id];
        #[cfg(test)]
        let aged = !faults.ignore_age && now.saturating_duration_since(entry.read_at) >= max_age;
        #[cfg(not(test))]
        let aged = now.saturating_duration_since(entry.read_at) >= max_age;
        if aged {
            partition.stats.expired += 1;
            partition.stats.misses += 1;
            if let Some(used) = partition.remove(id) {
                self.order.remove(&used);
            }
            partition.update_bytes();
            return None;
        }
        if !valid(&entry.page) {
            partition.stats.invalidated += 1;
            partition.stats.misses += 1;
            if let Some(used) = partition.remove(id) {
                self.order.remove(&used);
            }
            partition.update_bytes();
            return None;
        }
        partition.stats.hits += 1;
        let entry = partition.entries.get_mut(&id).expect("found above");
        if entry.prefetched && !entry.served {
            partition.stats.prefetched_used += 1;
        }
        entry.served = true;
        partition.lru.remove(&entry.used);
        self.order.remove(&entry.used);
        entry.used = tick;
        partition.lru.insert(tick, id);
        self.order.insert(tick, (project, id));
        Some(entry.page.clone())
    }

    /// Whether a fresh page is cached for `key`: nothing is counted or
    /// reordered. For deciding not to prefetch it.
    pub fn holds(&self, project: ProjectId, scope: &Scope, key: &K, now: Instant) -> bool {
        self.partitions.get(&project).is_some_and(|partition| {
            partition.scope.as_ref() == Some(scope)
                && partition.index.get(key).is_some_and(|id| {
                    now.saturating_duration_since(partition.entries[id].read_at)
                        < self.limits.max_age
                })
        })
    }

    /// Offers `page`, read for `key` from a request sent at `read_at` when
    /// the partition's epoch was `epoch`. Kept only if it is within the size
    /// limit, under the partition's scope, from the current epoch and not
    /// already expired. Cached pages of the same table read under other
    /// metadata are dropped. Then the least recently used pages go until
    /// the project and the app are within their budgets.
    #[allow(clippy::too_many_arguments)]
    pub fn admit(
        &mut self,
        project: ProjectId,
        scope: &Scope,
        key: K,
        page: Arc<P>,
        read_at: Instant,
        epoch: Epoch,
        now: Instant,
    ) -> Admission {
        self.offer(project, scope, key, page, read_at, epoch, now, false)
    }

    /// [`Self::admit`], for a page a prefetch read: counted as used when it
    /// is first served (`joined`: a request already waited for it), and as
    /// wasted if it leaves unserved.
    #[allow(clippy::too_many_arguments)]
    pub fn admit_prefetched(
        &mut self,
        project: ProjectId,
        scope: &Scope,
        key: K,
        page: Arc<P>,
        read_at: Instant,
        epoch: Epoch,
        now: Instant,
        joined: bool,
    ) -> Admission {
        let admitted = self.offer(project, scope, key, page, read_at, epoch, now, true);
        if joined && admitted == Admission::Admitted {
            let partition = self.partitions.get_mut(&project).expect("admitted into it");
            let newest = partition.lru.values().next_back().copied();
            if let Some(entry) = newest.and_then(|id| partition.entries.get_mut(&id)) {
                entry.served = true;
                partition.stats.prefetched_used += 1;
            }
        }
        admitted
    }

    /// Files `page`, which the partition already holds (fresh, under
    /// another key), under `key` too: an adjacency (`browser::flow`), made
    /// when a read lands from the page on screen. Keeps the held page's
    /// original read time. Refused (`Stale`) unless the page is held and
    /// fresh at `now`: a page an invalidation removed, or one that expired
    /// or was evicted, is not brought back through a page still on screen.
    /// Otherwise as [`Self::admit`], `epoch` being the landing read's.
    pub fn admit_alias(
        &mut self,
        project: ProjectId,
        scope: &Scope,
        key: K,
        page: Arc<P>,
        epoch: Epoch,
        now: Instant,
    ) -> Admission {
        let max_age = self.limits.max_age;
        #[cfg(test)]
        let ignore_origin = self.faults.ignore_origin;
        #[cfg(not(test))]
        let ignore_origin = false;
        let held = self.partitions.get(&project).and_then(|partition| {
            partition
                .entries
                .values()
                .filter(|entry| entry.page.same_read(&page))
                .map(|entry| entry.read_at)
                .find(|read_at| now.saturating_duration_since(*read_at) < max_age)
        });
        let read_at = match (held, ignore_origin) {
            (Some(read_at), _) => read_at,
            // Negative control: the time the caller would have passed.
            (None, true) => now,
            (None, false) => {
                self.partition(project).stats.stale += 1;
                return Admission::Stale;
            }
        };
        self.offer(project, scope, key, page, read_at, epoch, now, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn offer(
        &mut self,
        project: ProjectId,
        scope: &Scope,
        key: K,
        page: Arc<P>,
        read_at: Instant,
        epoch: Epoch,
        now: Instant,
        prefetched: bool,
    ) -> Admission {
        let limits = self.limits;
        let tick = self.tick();
        self.next_entry += 1;
        let id = self.next_entry;
        #[cfg(test)]
        let faults = self.faults;
        let partition = self
            .partitions
            .entry(project)
            .or_insert_with(Partition::new);
        #[cfg(test)]
        let (scoped, current, aged) = (
            faults.ignore_scope || partition.scope.as_ref() == Some(scope),
            faults.ignore_epoch || partition.epoch == epoch.0,
            !faults.ignore_age && now.saturating_duration_since(read_at) >= limits.max_age,
        );
        #[cfg(not(test))]
        let (scoped, current, aged) = (
            partition.scope.as_ref() == Some(scope),
            partition.epoch == epoch.0,
            now.saturating_duration_since(read_at) >= limits.max_age,
        );
        if !scoped || !current {
            partition.stats.stale += 1;
            return Admission::Stale;
        }
        if aged {
            partition.stats.stale += 1;
            return Admission::Expired;
        }
        let bytes = page.own_bytes()
            + std::mem::size_of::<P>()
            + 2 * std::mem::size_of::<usize>()
            + key.heap_bytes();
        #[cfg(test)]
        let entry_limit = if faults.ignore_entry_limit {
            usize::MAX
        } else {
            limits.entry
        };
        #[cfg(not(test))]
        let entry_limit = limits.entry;
        if bytes + partition.new_shared(&page) > entry_limit {
            partition.stats.oversized += 1;
            return Admission::Oversized;
        }
        #[cfg(test)]
        let replace_newer = faults.replace_newer;
        #[cfg(not(test))]
        let replace_newer = false;
        if !replace_newer
            && let Some(old) = partition.index.get(&key)
            && partition.entries[old].read_at > read_at
        {
            partition.stats.stale += 1;
            return Admission::Stale;
        }
        let table = key.table();
        let mut dropped = Vec::new();
        if let Some(&old) = partition.index.get(&key) {
            dropped.extend(partition.remove(old));
        }
        let before = partition.entries.len();
        dropped.extend(
            partition.remove_where(|entry| entry.table == table && !entry.page.same_version(&page)),
        );
        partition.stats.invalidated += (before - partition.entries.len()) as u64;
        partition.charge(&page);
        partition.own_bytes += bytes;
        partition.index.insert(key.clone(), id);
        partition.entries.insert(
            id,
            Entry {
                key,
                page,
                table,
                read_at,
                used: tick,
                bytes,
                prefetched,
                served: false,
            },
        );
        partition.lru.insert(tick, id);
        partition.stats.admitted += 1;
        for used in dropped {
            self.order.remove(&used);
        }
        self.order.insert(tick, (project, id));
        self.enforce(project);
        Admission::Admitted
    }

    /// Evicts least recently used pages until `project` is within its
    /// budget, then until the app is within its ceiling. The page used last
    /// is never evicted to make room for itself.
    fn enforce(&mut self, project: ProjectId) {
        let limits = self.limits;
        #[cfg(test)]
        if self.faults.no_eviction {
            self.peak = self.peak.max(self.total_bytes());
            return;
        }
        loop {
            let partition = self.partitions.get_mut(&project).expect("admitted into it");
            if partition.bytes() <= limits.project || partition.entries.len() <= 1 {
                break;
            }
            let (_, &oldest) = partition.lru.iter().next().expect("more than one page");
            let used = partition.remove(oldest).expect("listed in its order");
            partition.stats.evicted += 1;
            self.order.remove(&used);
        }
        while self.total_bytes() > limits.global && self.order.len() > 1 {
            let (&used, &(owner, oldest)) = self.order.iter().next().expect("more than one page");
            self.order.remove(&used);
            if let Some(partition) = self.partitions.get_mut(&owner) {
                partition.remove(oldest);
                partition.stats.evicted += 1;
                partition.update_bytes();
            }
        }
        if let Some(partition) = self.partitions.get_mut(&project) {
            partition.update_bytes();
        }
        self.peak = self.peak.max(self.total_bytes());
    }

    /// Drops every page of table `oid` in `project` and moves its epoch on,
    /// so a read already in flight cannot put one back. Returns how many
    /// were dropped.
    pub fn invalidate_table(&mut self, project: ProjectId, oid: u32) -> usize {
        let partition = self
            .partitions
            .entry(project)
            .or_insert_with(Partition::new);
        partition.epoch += 1;
        let dropped = partition.remove_where(|entry| entry.table == oid);
        partition.stats.invalidated += dropped.len() as u64;
        partition.update_bytes();
        let count = dropped.len();
        for used in dropped {
            self.order.remove(&used);
        }
        count
    }

    /// Drops every page of `project` and moves its epoch on: the session
    /// ended, or its scope changed. The partition keeps its scope (if any)
    /// and statistics.
    pub fn clear(&mut self, project: ProjectId) {
        let partition = self
            .partitions
            .entry(project)
            .or_insert_with(Partition::new);
        partition.epoch += 1;
        let dropped = partition.remove_where(|_| true);
        partition.stats.invalidated += dropped.len() as u64;
        // Give the containers' memory back too.
        partition.index = HashMap::new();
        partition.entries = HashMap::new();
        partition.shared = HashMap::new();
        partition.update_bytes();
        for used in dropped {
            self.order.remove(&used);
        }
    }

    /// Drops `project`'s scope and every page it held: the session is gone.
    pub fn end_session(&mut self, project: ProjectId) {
        self.clear(project);
        self.partition(project).scope = None;
    }

    /// Forgets `project` altogether: its pane is gone.
    pub fn remove_project(&mut self, project: ProjectId) {
        if self.partitions.remove(&project).is_some() {
            self.order.retain(|_, (owner, _)| *owner != project);
        }
    }

    /// Drops every page past its age at `now`, in every project. Returns
    /// how many were dropped.
    pub fn sweep(&mut self, now: Instant) -> usize {
        let max_age = self.limits.max_age;
        let mut dropped = Vec::new();
        for partition in self.partitions.values_mut() {
            let gone = partition
                .remove_where(|entry| now.saturating_duration_since(entry.read_at) >= max_age);
            partition.stats.expired += gone.len() as u64;
            partition.update_bytes();
            dropped.extend(gone);
        }
        let count = dropped.len();
        for used in dropped {
            self.order.remove(&used);
        }
        count
    }

    /// Pages `project` holds.
    pub fn len(&self, project: ProjectId) -> usize {
        self.partitions
            .get(&project)
            .map_or(0, |partition| partition.entries.len())
    }

    #[cfg_attr(
        not(any(test, feature = "trace")),
        expect(dead_code, reason = "read by the tests and the benchmark")
    )]
    pub fn stats(&self, project: ProjectId) -> Stats {
        self.partitions
            .get(&project)
            .map(|partition| Stats {
                bytes: partition.bytes(),
                entries: partition.entries.len(),
                ..partition.stats
            })
            .unwrap_or_default()
    }

    /// Bytes every partition holds, with the app-wide order.
    pub fn total_bytes(&self) -> usize {
        self.partitions
            .values()
            .map(Partition::bytes)
            .sum::<usize>()
            + self.order.len() * 2 * std::mem::size_of::<(u64, (ProjectId, u64))>()
    }

    /// The most [`Self::total_bytes`] has been after an admission.
    #[cfg_attr(
        not(any(test, feature = "trace")),
        expect(dead_code, reason = "read by the tests and the benchmark")
    )]
    pub fn peak_bytes(&self) -> usize {
        self.peak
    }
}

impl CacheKey for PageKey {
    fn table(&self) -> u32 {
        self.oid()
    }

    fn heap_bytes(&self) -> usize {
        PageKey::heap_bytes(self)
    }
}

/// A page as one key finds it: the page itself, shared by every key that
/// finds it and charged once, and for a key it was not read by (an
/// adjacency, see `browser::flow`) what a read of that key would have
/// reported, so the reader's place is counted as a read would count it.
pub(super) struct Cached {
    pub page: Arc<TablePage>,
    pub landed: Option<Landed>,
}

impl Weigh for Cached {
    fn own_bytes(&self) -> usize {
        0
    }

    fn shared(&self, each: &mut dyn FnMut(usize, usize)) {
        each(
            Arc::as_ptr(&self.page) as usize,
            2 * std::mem::size_of::<usize>()
                + std::mem::size_of::<TablePage>()
                + self.page.heap_bytes(),
        );
        self.page.shared_allocations(each);
    }

    fn same_version(&self, other: &Self) -> bool {
        self.page.meta().same_as(other.page.meta())
    }

    fn same_read(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.page, &other.page)
    }
}

/// The app's page cache. Used from the UI thread only; the lock is never
/// held across an await.
pub(super) fn shared() -> MutexGuard<'static, PageCaches<PageKey, Cached>> {
    static CACHES: LazyLock<Mutex<PageCaches<PageKey, Cached>>> =
        LazyLock::new(|| Mutex::new(PageCaches::new(Limits::default())));
    // Nothing a panic could leave half done breaks a later lookup: at worst
    // a page is counted twice, which only makes the bounds stricter.
    CACHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
#[path = "page_cache_tests.rs"]
mod tests;
