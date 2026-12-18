//! The page cache's rules, with a clock the tests control and pages whose
//! size is chosen. Each safeguard has a negative control: the same steps
//! with that safeguard switched off (`Faults`) must break the property, so
//! the test is known to exercise it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;

#[derive(Debug)]
struct Page {
    own: usize,
    shared: Vec<(usize, usize)>,
    version: u32,
    label: &'static str,
}

impl Page {
    fn new(label: &'static str, own: usize) -> Arc<Self> {
        Arc::new(Self {
            own,
            shared: Vec::new(),
            version: 0,
            label,
        })
    }

    fn sharing(label: &'static str, own: usize, shared: &[(usize, usize)]) -> Arc<Self> {
        Arc::new(Self {
            own,
            shared: shared.to_vec(),
            version: 0,
            label,
        })
    }

    fn version(label: &'static str, own: usize, version: u32) -> Arc<Self> {
        Arc::new(Self {
            own,
            shared: Vec::new(),
            version,
            label,
        })
    }
}

impl Weigh for Page {
    fn own_bytes(&self) -> usize {
        self.own
    }

    fn shared(&self, each: &mut dyn FnMut(usize, usize)) {
        for &(address, bytes) in &self.shared {
            each(address, bytes);
        }
    }

    fn same_version(&self, other: &Self) -> bool {
        self.version == other.version
    }

    fn same_read(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    table: u32,
    page: u32,
}

fn key(table: u32, page: u32) -> Key {
    Key { table, page }
}

impl CacheKey for Key {
    fn table(&self) -> u32 {
        self.table
    }

    fn heap_bytes(&self) -> usize {
        0
    }
}

const KIB: usize = 1024;

fn limits(project: usize, global: usize, entry: usize) -> Limits {
    Limits {
        project,
        global,
        entry,
        max_age: Duration::from_secs(30),
    }
}

fn scope(connection: u64) -> Scope {
    Scope {
        connection,
        role: "reader".into(),
    }
}

/// A cache, a project tied to connection 1, and a fixed start time.
struct Setup {
    cache: PageCaches<Key, Page>,
    project: ProjectId,
    scope: Scope,
    t0: Instant,
}

impl Setup {
    fn new(limits: Limits) -> Self {
        let mut cache = PageCaches::new(limits);
        let project = ProjectId::next();
        let scope = scope(1);
        cache.set_scope(project, scope.clone());
        Self {
            cache,
            project,
            scope,
            t0: Instant::now(),
        }
    }

    fn at(&self, seconds: u64) -> Instant {
        self.t0 + Duration::from_secs(seconds)
    }

    fn admit(&mut self, key: Key, page: Arc<Page>) -> Admission {
        let epoch = self.cache.epoch(self.project);
        let now = self.t0;
        self.cache
            .admit(self.project, &self.scope, key, page, now, epoch, now)
    }

    fn get(&mut self, key: &Key) -> Option<&'static str> {
        let now = self.t0;
        self.cache
            .lookup(self.project, &self.scope, key, now, |_| true)
            .map(|page| page.label)
    }
}

#[test]
fn the_least_recently_used_page_goes_first() {
    // Room for about three 10 KiB pages and the containers.
    let mut setup = Setup::new(limits(36 * KIB, usize::MAX, 16 * KIB));
    for (page, label) in [(1, "a"), (2, "b"), (3, "c")] {
        assert_eq!(
            setup.admit(key(7, page), Page::new(label, 10 * KIB)),
            Admission::Admitted
        );
    }
    // Using "a" makes "b" the oldest.
    assert_eq!(setup.get(&key(7, 1)), Some("a"));
    assert_eq!(
        setup.admit(key(7, 4), Page::new("d", 10 * KIB)),
        Admission::Admitted
    );
    assert_eq!(setup.get(&key(7, 2)), None, "the oldest page was kept");
    assert_eq!(
        setup.get(&key(7, 1)),
        Some("a"),
        "a page used since was evicted"
    );
    assert_eq!(setup.get(&key(7, 4)), Some("d"));
    let stats = setup.cache.stats(setup.project);
    assert_eq!(stats.evicted, 1);
    assert!(stats.bytes <= 36 * KIB, "{} bytes", stats.bytes);
}

/// Pages of varied sizes, admitted and looked up in a seeded order: after
/// every step the project stays within its budget. Without eviction the
/// same steps go over it, so the budget is really what is tested.
#[test]
fn a_project_never_holds_more_than_its_budget() {
    fn run(no_eviction: bool) -> usize {
        let mut setup = Setup::new(limits(256 * KIB, usize::MAX, 64 * KIB));
        setup.cache.faults.no_eviction = no_eviction;
        let mut seed = 0x5EED_u64;
        let mut worst = 0;
        for step in 0..400u32 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let size = 1 + (seed >> 33) as usize % (60 * KIB);
            let page = (seed >> 20) as u32 % 50;
            if step % 3 == 0 {
                setup.get(&key(1, page));
            } else {
                setup.admit(key(1, page), Page::new("x", size));
            }
            worst = worst.max(setup.cache.stats(setup.project).bytes);
        }
        worst
    }
    let worst = run(false);
    assert!(
        worst <= 256 * KIB,
        "held {worst} bytes over a 256 KiB budget"
    );
    let unbounded = run(true);
    assert!(
        unbounded > 256 * KIB,
        "negative control: without eviction the workload stayed within budget ({unbounded})"
    );
}

#[test]
fn a_page_larger_than_the_entry_limit_is_never_kept() {
    let mut setup = Setup::new(limits(64 * KIB, usize::MAX, 16 * KIB));
    setup.admit(key(1, 1), Page::new("small", 4 * KIB));
    // Larger than the entry limit, and than the whole budget.
    for size in [17 * KIB, 100 * KIB] {
        assert_eq!(
            setup.admit(key(1, 2), Page::new("big", size)),
            Admission::Oversized
        );
        assert_eq!(setup.get(&key(1, 2)), None);
    }
    assert_eq!(
        setup.get(&key(1, 1)),
        Some("small"),
        "an oversized page evicted others"
    );
    assert_eq!(setup.cache.stats(setup.project).oversized, 2);

    // Negative control: without the limit, the 100 KiB page goes in and
    // pushes everything else out.
    let mut control = Setup::new(limits(64 * KIB, usize::MAX, 16 * KIB));
    control.cache.faults.ignore_entry_limit = true;
    control.admit(key(1, 1), Page::new("small", 4 * KIB));
    assert_eq!(
        control.admit(key(1, 2), Page::new("big", 100 * KIB)),
        Admission::Admitted
    );
    assert_eq!(control.get(&key(1, 1)), None);
}

/// Shared allocations count toward the entry limit only the first time.
#[test]
fn shared_allocations_are_charged_once_per_project() {
    let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    let meta = (0xA000, 20 * KIB);
    setup.admit(key(1, 1), Page::sharing("a", 2 * KIB, &[meta]));
    let one = setup.cache.stats(setup.project).bytes;
    setup.admit(key(1, 2), Page::sharing("b", 2 * KIB, &[meta, meta]));
    let two = setup.cache.stats(setup.project).bytes;
    assert!(
        two - one < 10 * KIB,
        "the metadata was charged again: {one} → {two}"
    );
    // Released when the last page holding it leaves.
    setup.cache.invalidate_table(setup.project, 1);
    assert!(setup.cache.stats(setup.project).bytes < 4 * KIB);
}

#[test]
fn projects_never_see_each_others_pages() {
    let mut cache = PageCaches::new(limits(1 << 20, usize::MAX, 64 * KIB));
    let (a, b) = (ProjectId::next(), ProjectId::next());
    // The same connection number and role, and the same key: only the
    // project tells them apart.
    cache.set_scope(a, scope(1));
    cache.set_scope(b, scope(1));
    let now = Instant::now();
    let epoch = cache.epoch(a);
    cache.admit(
        a,
        &scope(1),
        key(1, 1),
        Page::new("a", KIB),
        now,
        epoch,
        now,
    );
    assert!(
        cache
            .lookup(b, &scope(1), &key(1, 1), now, |_| true)
            .is_none(),
        "project b saw project a's page"
    );
    let epoch = cache.epoch(b);
    cache.admit(
        b,
        &scope(1),
        key(1, 1),
        Page::new("b", KIB),
        now,
        epoch,
        now,
    );
    let label = |cache: &mut PageCaches<Key, Page>, project| {
        cache
            .lookup(project, &scope(1), &key(1, 1), now, |_| true)
            .map(|page| page.label)
    };
    assert_eq!(label(&mut cache, a), Some("a"));
    assert_eq!(label(&mut cache, b), Some("b"));
    cache.end_session(a);
    assert_eq!(label(&mut cache, a), None);
    assert_eq!(
        label(&mut cache, b),
        Some("b"),
        "ending one session cleared another"
    );
}

#[test]
fn another_connection_or_role_never_sees_a_page() {
    let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    setup.admit(key(1, 1), Page::new("first session", KIB));
    let now = setup.t0;
    let other_role = Scope {
        connection: 1,
        role: "owner".into(),
    };
    for other in [scope(2), other_role.clone()] {
        assert!(
            setup
                .cache
                .lookup(setup.project, &other, &key(1, 1), now, |_| true)
                .is_none(),
            "{other:?} saw the page"
        );
    }
    // A late answer from the first session after a reconnect is refused.
    setup.cache.set_scope(setup.project, scope(2));
    let epoch = setup.cache.epoch(setup.project);
    assert_eq!(
        setup.cache.admit(
            setup.project,
            &scope(1),
            key(1, 2),
            Page::new("late", KIB),
            now,
            epoch,
            now
        ),
        Admission::Stale
    );
    assert_eq!(
        setup.cache.len(setup.project),
        0,
        "the reconnect kept pages"
    );

    // Negative control: ignoring the scope, the other role finds the page.
    let mut control = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    control.cache.faults.ignore_scope = true;
    control.admit(key(1, 1), Page::new("first session", KIB));
    assert!(
        control
            .cache
            .lookup(control.project, &other_role, &key(1, 1), now, |_| true)
            .is_some()
    );
}

/// A read sent before an invalidation is refused when it lands, so a late
/// prefetch cannot repopulate what Refresh removed.
#[test]
fn a_read_from_before_an_invalidation_is_not_admitted() {
    let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    setup.admit(key(1, 1), Page::new("old", KIB));
    let sent = setup.cache.epoch(setup.project);
    assert_eq!(setup.cache.invalidate_table(setup.project, 1), 1);
    assert_eq!(setup.get(&key(1, 1)), None);
    let now = setup.t0;
    let late = |cache: &mut PageCaches<Key, Page>, project| {
        cache.admit(
            project,
            &scope(1),
            key(1, 2),
            Page::new("late", KIB),
            now,
            sent,
            now,
        )
    };
    assert_eq!(late(&mut setup.cache, setup.project), Admission::Stale);
    assert_eq!(setup.get(&key(1, 2)), None);
    // The same page from after the invalidation is admitted: the epoch, not
    // anything else about it, is why it was refused.
    assert_eq!(
        setup.admit(key(1, 2), Page::new("fresh", KIB)),
        Admission::Admitted
    );

    // Negative control: ignoring epochs, the late page goes in.
    let mut control = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    control.cache.faults.ignore_epoch = true;
    control.cache.invalidate_table(control.project, 1);
    assert_eq!(
        late(&mut control.cache, control.project),
        Admission::Admitted
    );
}

#[test]
fn invalidating_a_table_leaves_other_tables() {
    let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    setup.admit(key(1, 1), Page::new("one", KIB));
    setup.admit(key(1, 2), Page::new("one next", KIB));
    setup.admit(key(2, 1), Page::new("two", KIB));
    assert_eq!(setup.cache.invalidate_table(setup.project, 1), 2);
    assert_eq!(setup.get(&key(1, 1)), None);
    assert_eq!(setup.get(&key(1, 2)), None);
    assert_eq!(setup.get(&key(2, 1)), Some("two"));
}

#[test]
fn a_page_is_served_for_at_most_its_age() {
    let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    setup.admit(key(1, 1), Page::new("a", KIB));
    let (project, scope) = (setup.project, setup.scope.clone());
    let at = |setup: &mut Setup, seconds: u64| {
        let now = setup.at(seconds);
        setup
            .cache
            .lookup(project, &scope, &key(1, 1), now, |_| true)
            .is_some()
    };
    assert!(at(&mut setup, 29));
    assert!(!at(&mut setup, 30), "served at its age");
    assert_eq!(setup.cache.len(project), 0, "an expired page stayed");
    assert_eq!(setup.cache.stats(project).expired, 1);

    // A page whose read was sent too long ago is not admitted at all.
    let epoch = setup.cache.epoch(project);
    let now = setup.at(31);
    assert_eq!(
        setup.cache.admit(
            project,
            &scope,
            key(1, 2),
            Page::new("b", KIB),
            setup.t0,
            epoch,
            now
        ),
        Admission::Expired
    );

    // The sweep drops expired pages nobody looks up.
    setup.admit(key(1, 3), Page::new("c", KIB));
    assert_eq!(setup.cache.sweep(setup.at(10)), 0);
    assert_eq!(setup.cache.sweep(setup.at(30)), 1);
    assert!(setup.cache.stats(project).bytes < KIB);

    // Negative control: ignoring age, the old page is served.
    let mut control = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    control.cache.faults.ignore_age = true;
    control.admit(key(1, 1), Page::new("a", KIB));
    let now = control.at(3600);
    assert!(
        control
            .cache
            .lookup(control.project, &control.scope, &key(1, 1), now, |_| true)
            .is_some()
    );
}

/// A table read again under other metadata drops its pages from before.
#[test]
fn a_new_metadata_version_drops_the_tables_older_pages() {
    let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    setup.admit(key(1, 1), Page::version("v0 first", KIB, 0));
    setup.admit(key(1, 2), Page::version("v0 next", KIB, 0));
    setup.admit(key(2, 1), Page::version("other table", KIB, 0));
    setup.admit(key(1, 1), Page::version("v1 first", KIB, 1));
    assert_eq!(setup.get(&key(1, 1)), Some("v1 first"));
    assert_eq!(
        setup.get(&key(1, 2)),
        None,
        "a page of the old version stayed"
    );
    assert_eq!(setup.get(&key(2, 1)), Some("other table"));
}

/// The caller's metadata check can refuse a page; it is then dropped.
#[test]
fn a_page_the_caller_finds_invalid_is_dropped() {
    let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    setup.admit(key(1, 1), Page::new("a", KIB));
    let now = setup.t0;
    assert!(
        setup
            .cache
            .lookup(setup.project, &setup.scope, &key(1, 1), now, |_| false)
            .is_none()
    );
    assert_eq!(setup.cache.len(setup.project), 0);
}

/// Two projects each within their own budget, over the app's ceiling
/// together: the app's least recently used page goes, whichever project
/// holds it.
#[test]
fn the_app_wide_ceiling_evicts_across_projects() {
    let mut cache = PageCaches::new(limits(64 * KIB, 80 * KIB, 32 * KIB));
    let (a, b) = (ProjectId::next(), ProjectId::next());
    cache.set_scope(a, scope(1));
    cache.set_scope(b, scope(2));
    let now = Instant::now();
    let admit = |cache: &mut PageCaches<Key, Page>, project, scope: &Scope, page| {
        let epoch = cache.epoch(project);
        cache.admit(
            project,
            scope,
            key(1, page),
            Page::new("p", 20 * KIB),
            now,
            epoch,
            now,
        )
    };
    admit(&mut cache, a, &scope(1), 1);
    admit(&mut cache, a, &scope(1), 2);
    admit(&mut cache, b, &scope(2), 1);
    admit(&mut cache, b, &scope(2), 2);
    assert!(
        cache.total_bytes() <= 80 * KIB,
        "{} bytes over an 80 KiB ceiling",
        cache.total_bytes()
    );
    assert!(cache.peak_bytes() <= 80 * KIB);
    assert!(
        cache
            .lookup(a, &scope(1), &key(1, 1), now, |_| true)
            .is_none(),
        "the app's oldest page, project a's first, was kept"
    );
    assert!(
        cache
            .lookup(b, &scope(2), &key(1, 2), now, |_| true)
            .is_some()
    );
    assert!(cache.stats(a).bytes <= 64 * KIB && cache.stats(b).bytes <= 64 * KIB);
}

#[test]
fn forgetting_a_project_frees_everything_it_held() {
    let mut cache = PageCaches::new(limits(1 << 20, usize::MAX, 64 * KIB));
    let project = ProjectId::next();
    cache.set_scope(project, scope(1));
    let now = Instant::now();
    let epoch = cache.epoch(project);
    cache.admit(
        project,
        &scope(1),
        key(1, 1),
        Page::new("a", 8 * KIB),
        now,
        epoch,
        now,
    );
    assert!(cache.total_bytes() > 8 * KIB);
    cache.remove_project(project);
    assert_eq!(cache.total_bytes(), 0);
}

#[test]
fn prefetched_pages_count_as_used_once_or_as_wasted() {
    let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    let (project, scope, now) = (setup.project, setup.scope.clone(), setup.t0);
    for page in [1, 2] {
        let epoch = setup.cache.epoch(project);
        setup.cache.admit_prefetched(
            project,
            &scope,
            key(1, page),
            Page::new("prefetched", KIB),
            now,
            epoch,
            now,
            false,
        );
    }
    setup.admit(key(1, 3), Page::new("read", KIB));
    setup.get(&key(1, 1));
    setup.get(&key(1, 1));
    setup.get(&key(1, 3));
    setup.cache.invalidate_table(project, 1);
    let stats = setup.cache.stats(project);
    assert_eq!(
        (stats.prefetched_used, stats.prefetched_unused),
        (1, 1),
        "{stats:?}"
    );
}

#[test]
fn a_joined_prefetch_counts_as_used() {
    let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    let (project, scope, now) = (setup.project, setup.scope.clone(), setup.t0);
    let epoch = setup.cache.epoch(project);
    setup.cache.admit_prefetched(
        project,
        &scope,
        key(1, 1),
        Page::new("joined", KIB),
        now,
        epoch,
        now,
        true,
    );
    setup.cache.invalidate_table(project, 1);
    let stats = setup.cache.stats(project);
    assert_eq!((stats.prefetched_used, stats.prefetched_unused), (1, 0));
}

/// Admits `page` under `key`, read at `read_at`, at `now`.
fn admit_at(
    setup: &mut Setup,
    key: Key,
    page: Arc<Page>,
    read_at: Instant,
    now: Instant,
) -> Admission {
    let epoch = setup.cache.epoch(setup.project);
    setup
        .cache
        .admit(setup.project, &setup.scope, key, page, read_at, epoch, now)
}

/// Files `page` under `key` as an alias, at `now`.
fn alias_at(setup: &mut Setup, key: Key, page: Arc<Page>, now: Instant) -> Admission {
    let epoch = setup.cache.epoch(setup.project);
    setup
        .cache
        .admit_alias(setup.project, &setup.scope, key, page, epoch, now)
}

fn found_at(setup: &mut Setup, key: &Key, now: Instant) -> Option<&'static str> {
    setup
        .cache
        .lookup(setup.project, &setup.scope, key, now, |_| true)
        .map(|page| page.label)
}

/// An alias files a page the cache holds under a second key (the step back
/// to it). It keeps the page's own read time, so neither it nor the hits
/// on it make the page last longer; and it is admitted only while the page
/// is held and fresh, so an invalidation, expiry or eviction takes the
/// page's eligibility with it: a page still on screen (the origin of the
/// next step) is never filed again. Control: without the rule, a page a
/// Refresh dropped comes back through its alias.
#[test]
fn an_alias_needs_its_page_held_and_fresh_and_keeps_its_age() {
    let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
    let t0 = setup.t0;
    let at = |seconds| t0 + Duration::from_secs(seconds);

    // Held: admitted, with the page's read time, not the alias's.
    let shown = Page::new("on screen", KIB);
    admit_at(&mut setup, key(1, 1), shown.clone(), t0, t0);
    assert_eq!(
        alias_at(&mut setup, key(1, 2), shown.clone(), at(20)),
        Admission::Admitted
    );
    assert_eq!(found_at(&mut setup, &key(1, 2), at(29)), Some("on screen"));
    assert_eq!(
        found_at(&mut setup, &key(1, 2), at(30)),
        None,
        "the alias outlived its page's read"
    );

    // Expired (though it would still be on screen): not filed again.
    let old = Page::new("expired", KIB);
    admit_at(&mut setup, key(2, 1), old.clone(), t0, t0);
    assert_eq!(
        alias_at(&mut setup, key(2, 2), old, at(30)),
        Admission::Stale
    );
    assert_eq!(found_at(&mut setup, &key(2, 2), at(1)), None);

    // Never held (an oversized page, or one evicted): not filed.
    assert_eq!(
        alias_at(&mut setup, key(3, 1), Page::new("never held", KIB), t0),
        Admission::Stale
    );

    // Invalidated: Refresh dropped it, and the page stays on screen. The
    // next step lands under the new epoch; its alias of that page is refused.
    let refreshed = |ignore_origin: bool| {
        let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
        setup.cache.faults.ignore_origin = ignore_origin;
        let shown = Page::new("before Refresh", KIB);
        let t0 = setup.t0;
        let at = |seconds| t0 + Duration::from_secs(seconds);
        admit_at(&mut setup, key(1, 1), shown.clone(), t0, t0);
        setup.cache.invalidate_table(setup.project, 1);
        let now = at(1);
        admit_at(&mut setup, key(1, 2), Page::new("next", KIB), now, now);
        let admitted = alias_at(&mut setup, key(1, 3), shown, now);
        (admitted, found_at(&mut setup, &key(1, 3), now))
    };
    assert_eq!(refreshed(false), (Admission::Stale, None));
    assert_eq!(
        refreshed(true),
        (Admission::Admitted, Some("before Refresh")),
        "negative control: the dropped page did not come back"
    );
}

/// A page never replaces a newer read of the same key: an alias of an
/// older page, or a late read, would show older rows for longer than the
/// newer page's age. Control: allowed to, the older page is served.
#[test]
fn an_older_read_never_replaces_a_newer_one() {
    let run = |replace_newer: bool| {
        let mut setup = Setup::new(limits(1 << 20, usize::MAX, 64 * KIB));
        setup.cache.faults.replace_newer = replace_newer;
        let t0 = setup.t0;
        let at = |seconds| t0 + Duration::from_secs(seconds);
        let t5 = at(5);
        let older = Page::new("older", KIB);
        admit_at(&mut setup, key(1, 1), older.clone(), t0, t0);
        admit_at(&mut setup, key(1, 2), Page::new("newer", KIB), t5, t5);
        let aliased = alias_at(&mut setup, key(1, 2), older, at(6));
        let late = admit_at(&mut setup, key(1, 2), Page::new("late", KIB), t0, at(6));
        (aliased, late, found_at(&mut setup, &key(1, 2), at(6)))
    };
    assert_eq!(
        run(false),
        (Admission::Stale, Admission::Stale, Some("newer"))
    );
    assert_ne!(
        run(true).2,
        Some("newer"),
        "negative control: the newer page stayed"
    );
}
