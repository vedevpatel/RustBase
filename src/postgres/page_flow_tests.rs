//! The page cache, prefetching and deduplication (P2.1b.2) against a real
//! server, through the pane's own routing (`browser::flow::PageFlow`)
//! without a window: what a pane would show, where it came from, and how
//! many reads reached the server (`ReadConnection::page_reads`).
//!
//! Each test makes its own schema in `rustbase_schema` as its owner and
//! reads it as `rustbase_reader`. Where a safeguard is checked, a control
//! shows the same steps come out differently without the thing that
//! triggers it, so the assertion is known to exercise it. The cache's own
//! rules (budgets, ages, epochs, scopes) have fault-injected negative
//! controls in `page_cache_tests`.

use std::sync::atomic::Ordering::Relaxed;

use tokio::sync::watch;

use super::tests::{backend_pid, fixture_password, owner, schema_endpoint};
use super::*;
use crate::postgres::browser::flow::{How, Landed, PageFlow, Route, adjacent};
use crate::postgres::browser::paging::{Paging, Step};
use crate::postgres::keyset::{PageKey, Seek, Target};
use crate::postgres::page_cache::{Cached, Limits, PageCaches, ProjectId, Scope};
use crate::postgres::page_read::{self, Answer, FlightId, PageRequest};

/// Runs `test` on a runtime thread with room for the read futures.
fn run(test: impl Future<Output = ()> + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || runtime().unwrap().block_on(Box::pin(test)))
        .unwrap()
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

async fn connect() -> Session {
    Session::connect(&schema_endpoint(), &fixture_password())
        .await
        .unwrap()
        .0
}

/// `schema.t`, `rows` rows: `id` 1… as the key, and a label.
async fn provision(owner: &Client, schema: &str, rows: usize) {
    owner
        .batch_execute(&format!(
            "DROP SCHEMA IF EXISTS {schema} CASCADE;
             CREATE SCHEMA {schema};
             GRANT USAGE ON SCHEMA {schema} TO rustbase_reader;
             CREATE TABLE {schema}.t (id integer PRIMARY KEY, label text);
             INSERT INTO {schema}.t SELECT i, 'row ' || i FROM generate_series(1, {rows}) AS i;
             CREATE TABLE {schema}.other (id integer PRIMARY KEY);
             INSERT INTO {schema}.other VALUES (1);
             GRANT SELECT ON ALL TABLES IN SCHEMA {schema} TO rustbase_reader;"
        ))
        .await
        .unwrap();
}

/// Where a shown page came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Cache,
    Joined,
    Server,
}

/// A pane without a window: its session, its flow, and the page on screen.
struct Pane {
    session: Session,
    flow: PageFlow<()>,
    /// The table, by schema and name: an index into the session's list
    /// would name another table after a reconnect, whose catalog lists
    /// whatever other tests created meanwhile.
    table: (String, String),
    paging: Option<Paging>,
    page: Option<Arc<TablePage>>,
    /// The view `How::View` asks for (P2.1c.1).
    view: ViewRequest,
}

impl Pane {
    async fn open(schema: &str, name: &str) -> Self {
        let session = connect().await;
        Self::open_on(session, schema, name).await
    }

    async fn open_on(session: Session, schema: &str, name: &str) -> Self {
        let table = (schema.to_owned(), name.to_owned());
        let mut flow = PageFlow::new();
        flow.begin_session(&session);
        let mut pane = Self {
            session,
            flow,
            table,
            paging: None,
            page: None,
            view: ViewRequest::default(),
        };
        assert_eq!(pane.show(How::Open).await.unwrap(), Source::Server);
        pane
    }

    /// The table's place in the current session's list.
    fn index(&self) -> usize {
        let (schema, name) = &self.table;
        self.session
            .tables
            .iter()
            .position(|table| table.schema == *schema && table.name == *name)
            .unwrap_or_else(|| panic!("{schema}.{name} is not listed"))
    }

    fn table(&self) -> TableRef {
        self.session.tables[self.index()].clone()
    }

    fn ask(&self, how: How) -> PageAsk {
        match how {
            How::Open => PageAsk::new(Target::Open, ViewRequest::default()),
            How::Step(step) => self
                .paging
                .as_ref()
                .and_then(|paging| paging.ask(step))
                .unwrap_or_else(|| panic!("{step:?} is not offered")),
            How::Retry => self.ask(How::Step(Step::Refresh)),
            How::View => PageAsk::new(Target::Open, self.view.clone()),
        }
    }

    /// Shows the first page of `view`, as the pane's `set_view` does.
    async fn set_view(&mut self, view: &ViewRequest) -> Result<Source, ReadError> {
        self.view = view.clone();
        self.show(How::View).await
    }

    /// Shows the page `how` asks for, as the pane does.
    async fn show(&mut self, how: How) -> Result<Source, ReadError> {
        let ask = self.ask(how);
        let table = self.table();
        let route = self.flow.route(
            &self.session,
            &table,
            &ask,
            how,
            self.page.as_ref(),
            Instant::now(),
        );
        let (result, landed, source) = match route {
            Route::Hit(cached) => (Ok(cached.page.clone()), cached.landed, Source::Cache),
            Route::Join { receiver, fallback } => {
                let answer = page_read::answer(receiver).await;
                match &*answer {
                    Ok(page) => (Ok(page.clone()), None, Source::Joined),
                    Err(_) => {
                        self.flow.read_after_join();
                        let result = self.read(&table, &ask).await;
                        self.flow.read_landed(
                            Some(&self.session),
                            &result,
                            fallback,
                            Instant::now(),
                        );
                        (result, None, Source::Server)
                    }
                }
            }
            Route::Read(sent) => {
                let result = self.read(&table, &ask).await;
                self.flow
                    .read_landed(Some(&self.session), &result, sent, Instant::now());
                (result, None, Source::Server)
            }
        };
        let page = result?;
        self.paging = Some(Paging::after_read_as(self.paging.as_ref(), &page, landed));
        self.page = Some(page);
        Ok(source)
    }

    /// A Refresh that fails, as a stop does: the request drops the table's
    /// cached pages, its read is stopped before anything is sent, and the
    /// page on screen stays (the pane lands nothing after a stop).
    async fn fail_refresh(&mut self) {
        let how = How::Step(Step::Refresh);
        let (ask, table) = (self.ask(how), self.table());
        let route = self.flow.route(
            &self.session,
            &table,
            &ask,
            how,
            self.page.as_ref(),
            Instant::now(),
        );
        assert!(matches!(route, Route::Read(_)), "Refresh did not read");
        let (stop, request) = tokio::sync::oneshot::channel();
        stop.send(()).unwrap();
        let error = match self
            .session
            .reader
            .read_page(&table, &ask, Some(request))
            .await
        {
            Ok(_) => panic!("the stopped Refresh read rows"),
            Err(error) => error,
        };
        assert_eq!((error.kind, error.reconnect), (ReadKind::Stopped, false));
    }

    /// The label of the first row on screen.
    fn first_label(&self) -> String {
        self.page.as_ref().unwrap().cell(0, 1).raw().into_owned()
    }

    /// Where the step `how` would come from at `now`, without taking it.
    fn route_at(&mut self, how: How, now: Instant) -> Source {
        let (ask, table) = (self.ask(how), self.table());
        match self
            .flow
            .route(&self.session, &table, &ask, how, self.page.as_ref(), now)
        {
            Route::Hit(_) => Source::Cache,
            Route::Join { .. } => Source::Joined,
            Route::Read(_) => Source::Server,
        }
    }

    async fn read(&self, table: &TableRef, ask: &PageAsk) -> Result<Arc<TablePage>, ReadError> {
        self.session
            .reader
            .read_page(table, ask, None)
            .await
            .map(Arc::new)
    }

    /// Plans and sends the prefetch the page on screen calls for.
    fn prefetch(&mut self) -> Option<Flight> {
        let table = self.table();
        let planned = self.flow.plan_prefetch(
            &self.session,
            &table,
            self.paging.as_ref()?,
            self.page.as_ref(),
            false,
            Instant::now(),
        )?;
        let ask = planned.ask.clone();
        let request = PageRequest::new(&self.session, self.index(), ask.clone()).unwrap();
        let receiver = request.speculate(runtime().unwrap());
        let id = self.flow.launched(planned, receiver.clone(), |_, _| ());
        Some(Flight { id, receiver, ask })
    }

    /// Waits for a prefetch and hands it to the flow, as the pane does.
    async fn land(&mut self, flight: Flight) -> (Landed, bool) {
        let answer = page_read::answer(flight.receiver).await;
        self.flow
            .prefetched(Some(&self.session), flight.id, &answer, Instant::now())
    }

    fn reads(&self) -> u64 {
        self.session.reader.page_reads.load(Relaxed)
    }

    /// The ids on screen.
    fn ids(&self) -> Vec<String> {
        let page = self.page.as_ref().unwrap();
        (0..page.row_count())
            .map(|row| page.cell(row, 0).raw().into_owned())
            .collect()
    }

    fn position(&self) -> Option<usize> {
        self.paging.as_ref().unwrap().position()
    }
}

struct Flight {
    id: FlightId,
    receiver: watch::Receiver<Option<Answer>>,
    ask: PageAsk,
}

/// Ids `from..=to` as the grid shows them.
fn ids(from: usize, to: usize) -> Vec<String> {
    (from..=to).map(|id| id.to_string()).collect()
}

/// Forward travel is served by prefetches; going back, and forward again,
/// is served from the cache through the adjacency each read records. Three
/// reads reach the server for six pages shown. The page shown for every
/// step equals a fresh read of that step, place included.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn sequential_and_reversed_navigation_reuse_cached_pages() {
    run(async {
        let owner = owner().await;
        provision(&owner, "p21b2_travel", 1000).await;
        let mut pane = Pane::open("p21b2_travel", "t").await;
        assert_eq!(pane.reads(), 1);

        let flight = pane.prefetch().expect("a prefetch after the first page");
        assert!(matches!(&flight.ask.target, Target::Keyset(Seek::After(_))));
        assert_eq!(pane.land(flight).await, (Landed::Kept, false));
        assert!(pane.prefetch().is_none(), "the next page was read twice");
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Cache
        );
        assert_eq!((pane.ids(), pane.position()), (ids(101, 200), Some(100)));

        let flight = pane.prefetch().unwrap();
        assert_eq!(pane.land(flight).await.0, Landed::Kept);
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Cache
        );
        assert_eq!((pane.ids(), pane.position()), (ids(201, 300), Some(200)));
        assert_eq!(pane.reads(), 3);

        // Back: each page is the one read before, by adjacency, with its place.
        assert_eq!(
            pane.show(How::Step(Step::Previous)).await.unwrap(),
            Source::Cache
        );
        assert_eq!((pane.ids(), pane.position()), (ids(101, 200), Some(100)));
        assert!(
            pane.prefetch().is_none(),
            "going back prefetched a page the cache holds"
        );
        assert_eq!(
            pane.show(How::Step(Step::Previous)).await.unwrap(),
            Source::Cache
        );
        assert_eq!((pane.ids(), pane.position()), (ids(1, 100), Some(0)));
        assert!(pane.paging.as_ref().unwrap().at_start());
        // And forward again, by the keys the prefetches were read under.
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Cache
        );
        assert_eq!((pane.ids(), pane.position()), (ids(101, 200), Some(100)));
        assert_eq!(pane.reads(), 3, "a cached page was read again");

        // Each cached answer equals what the server says for that step now.
        let ask = pane.ask(How::Step(Step::Next));
        let fresh = pane.read(&pane.table(), &ask).await.unwrap();
        let fresh_ids: Vec<String> = (0..fresh.row_count())
            .map(|row| fresh.cell(row, 0).raw().into_owned())
            .collect();
        assert_eq!(fresh_ids, ids(201, 300));
        let stats = pane.flow.cache_stats();
        assert!(stats.hits >= 5 && stats.prefetched_used == 2, "{stats:?}");
        let navigation = pane.flow.navigation();
        assert_eq!(
            (
                navigation.reads,
                navigation.prefetches,
                navigation.cache_hits
            ),
            (1, 2, 5)
        );
    });
}

/// A request for a page a prefetch is reading joins it: one read for any
/// number of requests, and a requester that goes away takes nothing from
/// the others.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn a_request_for_a_page_in_flight_joins_it() {
    run(async {
        let owner = owner().await;
        provision(&owner, "p21b2_join", 500).await;
        let mut pane = Pane::open("p21b2_join", "t").await;
        let flight = pane.prefetch().unwrap();
        let table = pane.table();
        let ask = pane.ask(How::Step(Step::Next));
        let mut joined = Vec::new();
        for _ in 0..3 {
            match pane.flow.route(
                &pane.session,
                &table,
                &ask,
                How::Step(Step::Next),
                pane.page.as_ref(),
                Instant::now(),
            ) {
                Route::Join { receiver, .. } => joined.push(receiver),
                _ => panic!("a request for the page in flight read it again"),
            }
        }
        // The first requester goes away before the answer.
        drop(joined.remove(0));
        for receiver in joined {
            let answer = page_read::answer(receiver).await;
            let page = answer.as_ref().as_ref().unwrap();
            assert_eq!(page.cell(0, 0).raw(), "101");
        }
        assert_eq!(
            pane.land(flight).await.0,
            Landed::Kept,
            "the flight lost its page"
        );
        assert_eq!(pane.reads(), 2, "the open and one prefetch");
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Cache
        );

        // Control: with no prefetch in flight, the same request reads.
        let mut control = Pane::open("p21b2_join", "t").await;
        control.flow.prefetcher().set_enabled(false);
        assert!(control.prefetch().is_none());
        assert_eq!(
            control.show(How::Step(Step::Next)).await.unwrap(),
            Source::Server
        );
        assert_eq!(control.reads(), 2);
    });
}

/// Refresh reads the server whatever is cached or in flight; a prefetch
/// sent before it cannot put its page back; and Refresh sends no prefetch.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn refresh_is_authoritative_even_during_a_prefetch() {
    run(async {
        let owner = owner().await;
        provision(&owner, "p21b2_refresh", 500).await;
        let mut pane = Pane::open("p21b2_refresh", "t").await;
        let flight = pane.prefetch().unwrap();
        owner
            .batch_execute("UPDATE p21b2_refresh.t SET label = 'changed' WHERE id = 1")
            .await
            .unwrap();
        assert_eq!(
            pane.show(How::Step(Step::Refresh)).await.unwrap(),
            Source::Server,
            "Refresh did not ask the server"
        );
        assert_eq!(pane.page.as_ref().unwrap().cell(0, 1).raw(), "changed");
        assert_eq!(
            pane.land(flight).await.0,
            Landed::Discarded,
            "a prefetch from before Refresh was kept"
        );
        assert!(pane.prefetch().is_none(), "Refresh sent a prefetch");
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Server
        );
        // Repeated Refreshes: one read each, never the cache.
        let before = pane.reads();
        for _ in 0..3 {
            assert_eq!(
                pane.show(How::Step(Step::Refresh)).await.unwrap(),
                Source::Server
            );
        }
        assert_eq!(pane.reads(), before + 3);
        assert_eq!(pane.flow.navigation().authoritative, 4);

        // Control: the same prefetch without a Refresh is kept.
        let mut control = Pane::open("p21b2_refresh", "t").await;
        let flight = control.prefetch().unwrap();
        assert_eq!(control.land(flight).await.0, Landed::Kept);
    });
}

/// A prefetch the server times out ends without a cancel from the client:
/// the session (the same backend) is kept, nothing is shown, prefetching
/// that table stops until it is refreshed, and a read of the user's that
/// waited behind it waits at most the speculative statement timeout.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn a_timed_out_prefetch_keeps_the_session_and_is_never_shown() {
    run(async {
        let owner = owner().await;
        provision(&owner, "p21b2_timeout", 500).await;
        let mut pane = Pane::open("p21b2_timeout", "t").await;
        let pid = backend_pid(&pane.session).await;
        let locker = super::tests::owner().await;
        locker
            .batch_execute("BEGIN; LOCK TABLE p21b2_timeout.t IN ACCESS EXCLUSIVE MODE")
            .await
            .unwrap();
        let started = Instant::now();
        let flight = pane.prefetch().unwrap();
        // The prefetch holds the connection, blocked on the lock, before
        // the user asks for anything.
        let observer = super::tests::observer().await;
        loop {
            let activity = observe::backend(&observer, pid).await.unwrap().unwrap();
            if activity.wait_event_type.as_deref() == Some("Lock") {
                break;
            }
            assert!(
                started.elapsed() < SPECULATIVE_STATEMENT_TIMEOUT,
                "never blocked"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let blocked_after = started.elapsed();
        // The user's read of another table waits behind the prefetch.
        let other = pane
            .session
            .tables
            .iter()
            .find(|table| table.schema == "p21b2_timeout" && table.name == "other")
            .unwrap()
            .clone();
        let waited = Instant::now();
        let user = pane
            .session
            .reader
            .load_view(&other, &PageAsk::new(Target::Open, ViewRequest::default()))
            .await;
        let waited = waited.elapsed();
        let answer = page_read::answer(flight.receiver.clone()).await;
        let error = answer
            .as_ref()
            .as_ref()
            .err()
            .expect("the prefetch timed out");
        assert_eq!(
            (error.kind, error.reconnect),
            (ReadKind::ServerCancelled, false),
            "{}",
            error.message
        );
        let took = started.elapsed();
        assert!(
            took >= SPECULATIVE_STATEMENT_TIMEOUT && took < SPECULATIVE_STATEMENT_TIMEOUT * 3,
            "the prefetch ended after {took:?}"
        );
        assert!(user.is_ok(), "the user's read failed behind the prefetch");
        // It waited for the rest of the prefetch's statement timeout, and no
        // longer: the bound on a speculative read's delay to the user.
        assert!(
            waited + blocked_after >= SPECULATIVE_STATEMENT_TIMEOUT
                && waited < SPECULATIVE_STATEMENT_TIMEOUT + Duration::from_millis(500),
            "the user's read waited {waited:?} (prefetch blocked after {blocked_after:?})"
        );
        eprintln!(
            "user read behind a blocked prefetch: {waited:?} (prefetch blocked after \
             {blocked_after:?}, ended after {took:?})"
        );
        assert_eq!(pane.land(flight).await.0, Landed::Failed);
        locker.batch_execute("ROLLBACK").await.unwrap();
        assert_eq!(
            backend_pid(&pane.session).await,
            pid,
            "the session was replaced"
        );
        assert!(!pane.session.reader.retired.load(Relaxed));

        // Nothing was shown, the page on screen stays, and the table is not
        // prefetched again until it is refreshed.
        assert_eq!(pane.ids(), ids(1, 100));
        assert!(pane.prefetch().is_none(), "a failed prefetch was repeated");
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Server
        );
        assert!(pane.prefetch().is_none());
        pane.show(How::Step(Step::Refresh)).await.unwrap();
        pane.show(How::Step(Step::Next)).await.unwrap();
        assert!(pane.prefetch().is_some(), "prefetching never resumed");
    });
}

/// Revoked access: a cached page stays visible for at most its age (the
/// documented window), until a read sees the refusal; then the table's
/// cached pages are dropped and the refusal is shown for the page asked
/// for. A prefetch refused is never shown, and drops them too.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn a_revoked_permission_drops_the_tables_pages_once_a_read_sees_it() {
    run(async {
        let owner = owner().await;
        provision(&owner, "p21b2_revoke", 500).await;
        let mut pane = Pane::open("p21b2_revoke", "t").await;
        let flight = pane.prefetch().unwrap();
        pane.land(flight).await;
        pane.show(How::Step(Step::Next)).await.unwrap();
        owner
            .batch_execute("REVOKE SELECT ON p21b2_revoke.t FROM rustbase_reader")
            .await
            .unwrap();
        // Within its age, and with no read since, cached pages are shown.
        assert_eq!(
            pane.show(How::Step(Step::Previous)).await.unwrap(),
            Source::Cache
        );
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Cache
        );
        // A refused prefetch: not shown, and the table's pages are dropped.
        let flight = pane.prefetch().unwrap();
        assert_eq!(pane.land(flight).await.0, Landed::Failed);
        assert_eq!(pane.flow.cache_stats().entries, 0);
        let error = pane.show(How::Step(Step::Next)).await.unwrap_err();
        assert_eq!(error.kind, ReadKind::Rejected, "{}", error.message);

        // The same through Refresh, with no prefetch involved.
        owner
            .batch_execute("GRANT SELECT ON p21b2_revoke.t TO rustbase_reader")
            .await
            .unwrap();
        let mut pane = Pane::open("p21b2_revoke", "t").await;
        pane.flow.prefetcher().set_enabled(false);
        pane.show(How::Step(Step::Next)).await.unwrap();
        assert!(pane.flow.cache_stats().entries >= 2);
        owner
            .batch_execute("REVOKE SELECT ON p21b2_revoke.t FROM rustbase_reader")
            .await
            .unwrap();
        let error = pane.show(How::Step(Step::Refresh)).await.unwrap_err();
        assert_eq!(error.kind, ReadKind::Rejected);
        assert_eq!(pane.flow.cache_stats().entries, 0, "refused pages stayed");
        assert!(pane.show(How::Step(Step::Previous)).await.is_err());
        owner
            .batch_execute("GRANT SELECT ON p21b2_revoke.t TO rustbase_reader")
            .await
            .unwrap();
    });
}

/// A schema change reaches the cache through the next read of the table:
/// its pages from before are dropped, and a page read under the old
/// columns is never shown under the new ones.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn a_schema_change_drops_the_tables_pages_once_a_read_sees_it() {
    run(async {
        let owner = owner().await;
        provision(&owner, "p21b2_schema", 500).await;
        let mut pane = Pane::open("p21b2_schema", "t").await;
        let flight = pane.prefetch().unwrap();
        pane.land(flight).await;
        assert_eq!(pane.page.as_ref().unwrap().column_count(), 2);
        owner
            .batch_execute("ALTER TABLE p21b2_schema.t ADD COLUMN extra text DEFAULT 'x'")
            .await
            .unwrap();
        // No read has seen it yet: the cached page, read 0 s ago, is shown.
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Cache
        );
        assert_eq!(pane.page.as_ref().unwrap().column_count(), 2);
        // Refresh sees it: the view starts again under the new columns.
        assert_eq!(
            pane.show(How::Step(Step::Refresh)).await.unwrap(),
            Source::Server
        );
        let page = pane.page.clone().unwrap();
        assert_eq!(page.column_count(), 3);
        assert!(page.reset.is_some());
        assert_eq!(pane.flow.cache_stats().entries, 0, "old pages stayed");
        // Nothing read under the old columns comes back.
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Server
        );
        assert_eq!(pane.page.as_ref().unwrap().column_count(), 3);
    });
}

/// Another connection never sees a page: a reconnect (or a role change,
/// which is one) starts from an empty partition, and a prefetch sent on the
/// old connection is refused when it lands. Ending the session (disconnect,
/// eviction, account removal) drops everything, and late answers are
/// dropped. Two panes on the same connection keep apart.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn pages_never_cross_connections_or_panes() {
    run(async {
        let owner = owner().await;
        provision(&owner, "p21b2_scope", 500).await;
        let mut pane = Pane::open("p21b2_scope", "t").await;
        let flight = pane.prefetch().unwrap();
        pane.land(flight).await;
        let in_flight = {
            pane.show(How::Step(Step::Next)).await.unwrap();
            pane.prefetch().unwrap()
        };
        // Reconnected: same role, another connection.
        let old = std::mem::replace(&mut pane.session, connect().await);
        pane.flow.begin_session(&pane.session);
        assert_eq!(pane.flow.cache_stats().entries, 0);
        let answer = page_read::answer(in_flight.receiver).await;
        assert!(answer.is_ok());
        let (landed, _) =
            pane.flow
                .prefetched(Some(&pane.session), in_flight.id, &answer, Instant::now());
        assert_eq!(
            landed,
            Landed::Discarded,
            "a page from the old connection was kept"
        );
        drop(old);
        // The page on screen was read on the old connection: its steps read.
        assert_eq!(
            pane.show(How::Step(Step::Previous)).await.unwrap(),
            Source::Server
        );
        assert!(pane.page.as_ref().unwrap().reset.is_some());

        // The session ends: everything goes, and late answers are dropped.
        pane.show(How::Step(Step::Next)).await.unwrap();
        let flight = pane.prefetch().unwrap();
        pane.flow.end_session();
        assert_eq!(pane.flow.cache_stats().entries, 0);
        assert_eq!(pane.flow.in_flight(), 0);
        assert_eq!(pane.land(flight).await.0, Landed::Gone);

        // Two panes on one connection: one's page is not the other's.
        let session = connect().await;
        let mut first = Pane::open_on(session, "p21b2_scope", "t").await;
        let flight = first.prefetch().unwrap();
        first.land(flight).await;
        let mut second: PageFlow<()> = PageFlow::new();
        second.begin_session(&first.session);
        let table = first.table();
        let ask = first.ask(How::Step(Step::Next));
        assert!(matches!(
            second.route(
                &first.session,
                &table,
                &ask,
                How::Step(Step::Next),
                first.page.as_ref(),
                Instant::now()
            ),
            Route::Read(_)
        ));
        assert!(matches!(
            first.flow.route(
                &first.session,
                &table,
                &ask,
                How::Step(Step::Next),
                first.page.as_ref(),
                Instant::now()
            ),
            Route::Hit(_)
        ));
    });
}

/// Steps across rows too large for a cursor skip rows from the nearest
/// cursor; their pages are cached under that exact step, never under the
/// plain one, and no adjacency is assumed across them.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn oversized_cursor_steps_are_cached_by_their_own_keys() {
    run(async {
        let owner = owner().await;
        // The 100th row's key is over 8 KiB: the first page's last row has
        // no cursor, so Next skips one row from the 99th.
        owner
            .batch_execute(
                "DROP SCHEMA IF EXISTS p21b2_large CASCADE;
                 CREATE SCHEMA p21b2_large;
                 GRANT USAGE ON SCHEMA p21b2_large TO rustbase_reader;
                 CREATE TABLE p21b2_large.t (k text PRIMARY KEY, label text);
                 INSERT INTO p21b2_large.t
                 SELECT lpad(i::text, 6, '0')
                        || CASE WHEN i = 100 THEN repeat('x', 9000) ELSE '' END,
                        'n' || i
                 FROM generate_series(1, 500) AS i;
                 GRANT SELECT ON ALL TABLES IN SCHEMA p21b2_large TO rustbase_reader;",
            )
            .await
            .unwrap();
        let mut pane = Pane::open("p21b2_large", "t").await;
        let flight = pane.prefetch().unwrap();
        let Target::Keyset(Seek::AfterSkipping(cursor, 1)) = &flight.ask.target else {
            panic!("expected a skipping step, got {:?}", flight.ask.target);
        };
        let plain = PageKey::new(
            pane.table().oid(),
            &PageAsk::new(
                Target::Keyset(Seek::After(cursor.clone())),
                ViewRequest::default(),
            ),
        );
        assert_ne!(PageKey::new(pane.table().oid(), &flight.ask), plain);
        assert_eq!(pane.land(flight).await.0, Landed::Kept);
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Cache
        );
        let label = |pane: &Pane, row| pane.page.as_ref().unwrap().cell(row, 1).raw().into_owned();
        assert_eq!(
            (label(&pane, 0), label(&pane, 99)),
            ("n101".into(), "n200".into())
        );
        // No adjacency across a skip: the step back is read, and right.
        assert_eq!(
            pane.show(How::Step(Step::Previous)).await.unwrap(),
            Source::Server
        );
        assert_eq!(
            (label(&pane, 0), label(&pane, 99)),
            ("n1".into(), "n100".into())
        );
    });
}

/// Navigation faster than prefetching never builds a queue: at most one
/// prefetch is in flight, a wanted one is a flag that is planned again from
/// the page then on screen, every page is read once, and nothing runs once
/// the reader stops.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn rapid_navigation_never_queues_prefetches() {
    run(async {
        let owner = owner().await;
        provision(&owner, "p21b2_rapid", 2000).await;
        let mut pane = Pane::open("p21b2_rapid", "t").await;
        let mut flight = pane.prefetch();
        let mut joined = 0;
        for page in 1..15 {
            // The reader asks for the next page before its prefetch landed.
            let source = pane.show(How::Step(Step::Next)).await.unwrap();
            assert_eq!(pane.ids(), ids(page * 100 + 1, page * 100 + 100));
            if source == Source::Joined {
                joined += 1;
            }
            // Presented: another prefetch is wanted, but one is in flight.
            assert!(pane.prefetch().is_none() || flight.is_none());
            assert!(pane.flow.in_flight() <= 1);
            if let Some(landing) = flight.take() {
                let (_, wanted) = pane.land(landing).await;
                assert!(wanted, "the wanted prefetch was forgotten");
            }
            flight = pane.prefetch();
            assert!(pane.flow.in_flight() <= 1);
        }
        let last = flight.take().unwrap();
        assert_eq!(pane.land(last).await, (Landed::Kept, false));
        assert_eq!(
            pane.flow.in_flight(),
            0,
            "a prefetch ran after the reader stopped"
        );
        assert!(joined >= 10, "only {joined} requests joined a prefetch");
        // One read per page: the open, then one prefetch for each page after.
        assert_eq!(pane.reads(), 16);
        let navigation = pane.flow.navigation();
        assert_eq!(navigation.reads, 1, "{navigation:?}");
    });
}

/// Real pages are charged what they hold: at least their cells' text, one
/// page shared by two keys is charged once, and a page over the entry limit
/// is refused.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn real_pages_are_charged_what_they_hold() {
    run(async {
        let owner = owner().await;
        owner
            .batch_execute(
                "DROP SCHEMA IF EXISTS p21b2_size CASCADE;
                 CREATE SCHEMA p21b2_size;
                 GRANT USAGE ON SCHEMA p21b2_size TO rustbase_reader;
                 CREATE TABLE p21b2_size.t (id integer PRIMARY KEY, a text, b text, c text);
                 INSERT INTO p21b2_size.t
                 SELECT i, repeat('a', 500), repeat('b', 500), repeat('c', 500)
                 FROM generate_series(1, 300) AS i;
                 GRANT SELECT ON ALL TABLES IN SCHEMA p21b2_size TO rustbase_reader;",
            )
            .await
            .unwrap();
        let pane = Pane::open("p21b2_size", "t").await;
        let page = pane.page.clone().unwrap();
        let text: usize = (0..page.row_count())
            .flat_map(|row| (0..page.column_count()).map(move |col| (row, col)))
            .map(|(row, col)| page.cell(row, col).raw().len())
            .sum();
        assert!(text > 150_000);
        assert!(page.heap_bytes() >= text, "{} < {text}", page.heap_bytes());

        let mut cache: PageCaches<PageKey, Cached> = PageCaches::new(Limits::default());
        let project = ProjectId::next();
        let scope = Scope {
            connection: pane.session.reader.id(),
            role: "rustbase_reader".into(),
        };
        cache.set_scope(project, scope.clone());
        let now = Instant::now();
        let oid = pane.table().oid();
        let key = |target| PageKey::new(oid, &PageAsk::new(target, ViewRequest::default()));
        let cached = |landed| {
            Arc::new(Cached {
                page: page.clone(),
                landed,
            })
        };
        let epoch = cache.epoch(project);
        cache.admit(
            project,
            &scope,
            key(Target::Open),
            cached(None),
            now,
            epoch,
            now,
        );
        let one = cache.stats(project).bytes;
        assert!(one >= text && one < text * 3, "charged {one} for {text}");
        let epoch = cache.epoch(project);
        cache.admit(
            project,
            &scope,
            key(Target::Keyset(Seek::First)),
            cached(None),
            now,
            epoch,
            now,
        );
        let two = cache.stats(project).bytes;
        assert!(
            two - one < 4096,
            "the shared page was charged again: {one} → {two}"
        );

        let mut small: PageCaches<PageKey, Cached> = PageCaches::new(Limits {
            entry: text / 2,
            ..Limits::default()
        });
        small.set_scope(project, scope.clone());
        let epoch = small.epoch(project);
        assert_eq!(
            small.admit(
                project,
                &scope,
                key(Target::Open),
                cached(None),
                now,
                epoch,
                now
            ),
            crate::postgres::page_cache::Admission::Oversized
        );
        // The adjacency rule needs a whole origin page; this one is.
        assert!(adjacent(&key(Target::Open), &page, &page).is_none());
    });
}

/// After the table's pages are invalidated, the page still on screen from
/// before is never cached again: not through the adjacency the next step
/// records from it (its origin), whether that step is the user's read or a
/// prefetch in flight. Each case changes row 1 on the server, steps on from
/// the old page and back, and must see the change. Covered: a failed
/// (stopped) Refresh, a refusal (revoked SELECT), a prefetch sent before
/// the invalidation, a schema change, and, as the control that the steps do
/// exercise the adjacency, the same steps with no invalidation (the old page
/// comes back from the cache, as it may within its age) and after a
/// successful Refresh (the new page comes back).
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn an_old_page_on_screen_is_never_cached_again_after_an_invalidation() {
    run(async {
        let owner = owner().await;
        let change = async |label: &str| {
            owner
                .batch_execute(&format!(
                    "UPDATE p21b2_origin.t SET label = '{label}' WHERE id = 1"
                ))
                .await
                .unwrap();
        };
        provision(&owner, "p21b2_origin", 500).await;
        let next_and_back = async |pane: &mut Pane| {
            let next = pane.show(How::Step(Step::Next)).await.unwrap();
            let back = pane.show(How::Step(Step::Previous)).await.unwrap();
            assert_eq!(pane.ids(), ids(1, 100));
            (next, back, pane.first_label())
        };
        let quiet = async || {
            let mut pane = Pane::open("p21b2_origin", "t").await;
            pane.flow.prefetcher().set_enabled(false);
            pane
        };

        // Control: no invalidation. The old page is the origin of Next, so
        // Previous finds it in the cache (unchanged, within its age).
        let mut pane = quiet().await;
        change("control").await;
        assert_eq!(
            next_and_back(&mut pane).await,
            (Source::Server, Source::Cache, "row 1".into()),
            "the steps did not exercise the adjacency"
        );

        // A failed Refresh: the old page stays on screen, but is not filed
        // again by the step from it.
        let mut pane = quiet().await;
        change("after a failed Refresh").await;
        pane.fail_refresh().await;
        assert_eq!(
            pane.first_label(),
            "control",
            "the old page left the screen"
        );
        assert_eq!(
            next_and_back(&mut pane).await,
            (
                Source::Server,
                Source::Server,
                "after a failed Refresh".into()
            )
        );

        // A refusal: Refresh is refused, the old page stays on screen; once
        // access is back, nothing from before comes back.
        let mut pane = quiet().await;
        owner
            .batch_execute("REVOKE SELECT ON p21b2_origin.t FROM rustbase_reader")
            .await
            .unwrap();
        let error = pane.show(How::Step(Step::Refresh)).await.unwrap_err();
        assert_eq!(error.kind, ReadKind::Rejected);
        owner
            .batch_execute("GRANT SELECT ON p21b2_origin.t TO rustbase_reader")
            .await
            .unwrap();
        change("after a refusal").await;
        assert_eq!(
            next_and_back(&mut pane).await,
            (Source::Server, Source::Server, "after a refusal".into())
        );

        // A prefetch in flight from the old page, landing after a failed
        // Refresh: refused, and so is any alias it would have recorded.
        let mut pane = Pane::open("p21b2_origin", "t").await;
        let flight = pane.prefetch().unwrap();
        pane.fail_refresh().await;
        assert_eq!(pane.land(flight).await.0, Landed::Discarded);
        pane.flow.prefetcher().set_enabled(false);
        change("after a prefetch").await;
        assert_eq!(
            next_and_back(&mut pane).await,
            (Source::Server, Source::Server, "after a prefetch".into())
        );

        // A successful Refresh: the new page is on screen and cached, and
        // it is what the step back finds.
        let mut pane = quiet().await;
        change("refreshed").await;
        pane.show(How::Step(Step::Refresh)).await.unwrap();
        assert_eq!(
            next_and_back(&mut pane).await,
            (Source::Server, Source::Cache, "refreshed".into())
        );

        // A schema change: the old page (two columns) stays on screen
        // through a failed Refresh; every page shown afterwards, the step
        // from the old page included, has the new columns.
        let mut pane = quiet().await;
        owner
            .batch_execute("ALTER TABLE p21b2_origin.t ADD COLUMN extra text DEFAULT 'x'")
            .await
            .unwrap();
        pane.fail_refresh().await;
        assert_eq!(pane.page.as_ref().unwrap().column_count(), 2);
        for step in [Step::Next, Step::Next, Step::Previous, Step::Previous] {
            if pane.paging.as_ref().unwrap().ask(step).is_none() {
                continue;
            }
            pane.show(How::Step(step)).await.unwrap();
            assert_eq!(
                pane.page.as_ref().unwrap().column_count(),
                3,
                "a page read under the old columns came back after {step:?}"
            );
        }
        owner
            .batch_execute("ALTER TABLE p21b2_origin.t DROP COLUMN extra")
            .await
            .unwrap();
    });
}

/// Expired pages are never served, whatever is on screen: the page shown
/// keeps nothing alive. A prefetched next page and the alias back to the
/// page on screen are both found within their age, and both read again
/// after it; an expired entry is dropped when it is found.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn expired_pages_and_their_aliases_are_never_served() {
    run(async {
        let owner = owner().await;
        provision(&owner, "p21b2_expiry", 500).await;
        let mut pane = Pane::open("p21b2_expiry", "t").await;
        let flight = pane.prefetch().unwrap();
        assert_eq!(pane.land(flight).await.0, Landed::Kept);
        pane.flow.prefetcher().set_enabled(false);
        let later = Instant::now() + crate::postgres::page_cache::MAX_AGE;
        // The first page is on screen; its next page is cached.
        assert_eq!(
            pane.route_at(How::Step(Step::Next), Instant::now()),
            Source::Cache
        );
        assert_eq!(pane.route_at(How::Step(Step::Next), later), Source::Server);
        // Dropped when found expired: read again, and now on screen, with
        // the alias back to the first page.
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Server
        );
        let back = How::Step(Step::Previous);
        assert_eq!(pane.route_at(back, Instant::now()), Source::Cache);
        assert_eq!(pane.route_at(back, later), Source::Server);
        assert_eq!(
            pane.route_at(back, Instant::now()),
            Source::Server,
            "an expired alias stayed"
        );
    });
}

/// The filter `id > after`, or `id <= before` read newest first, of `t`:
/// two views whose rows never overlap.
fn above(meta: &TableMeta, after: usize) -> ViewRequest {
    use crate::postgres::filter::{ColumnRef, Condition, Filter, Operator};
    ViewRequest::new(
        crate::postgres::keyset::Ordering::default(),
        Some(
            Filter::condition(Condition::value(
                ColumnRef::of(meta, 0),
                Operator::Greater,
                &after.to_string(),
            ))
            .unwrap(),
        ),
    )
}

fn below_descending(meta: &TableMeta, before: usize) -> ViewRequest {
    use crate::postgres::filter::{ColumnRef, Condition, Filter, Operator};
    use crate::postgres::keyset::{Ordering, SortKey};
    ViewRequest::new(
        Ordering::by([SortKey::descending(meta.columns[0].attnum)]),
        Some(
            Filter::condition(Condition::value(
                ColumnRef::of(meta, 0),
                Operator::LessOrEqual,
                &before.to_string(),
            ))
            .unwrap(),
        ),
    )
}

/// Filtering and sorting (P2.1c.1) in the pane's routing. A new view starts
/// from its first page. A prefetch of the old view still in flight is not
/// joined by the new view's read, lands in the cache under its own view,
/// and is never shown. Going back to a view already read is served from the
/// cache: changing views invalidates nothing. The same filter made again is
/// the same view; the same conditions grouped otherwise are another.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn views_never_share_pages_cursors_or_flights() {
    run(async {
        use crate::postgres::filter::{ColumnRef, Condition, Expr, Filter, Operator};
        let owner = owner().await;
        provision(&owner, "p21c1_views", 300).await;
        let mut pane = Pane::open("p21c1_views", "t").await;
        let meta = pane.page.as_ref().unwrap().meta().clone();
        let a = above(&meta, 150);
        let b = below_descending(&meta, 150);

        assert_eq!(pane.set_view(&a).await.unwrap(), Source::Server);
        assert_eq!(pane.ids(), ids(151, 250));
        assert_eq!(
            pane.position(),
            Some(0),
            "a new view starts at its first row"
        );
        // The next page of A is being prefetched when the view changes.
        let flight = pane.prefetch().expect("A's next page");
        assert_eq!(flight.ask.view, a);
        let reads = pane.reads();
        assert_eq!(
            pane.set_view(&b).await.unwrap(),
            Source::Server,
            "B joined A's prefetch"
        );
        let mut expected_b = ids(51, 150);
        expected_b.reverse();
        assert_eq!(pane.ids(), expected_b);
        assert_eq!(pane.page.as_ref().unwrap().view, b);
        // A's prefetch lands: kept for A, never shown.
        assert_eq!(pane.land(flight).await.0, Landed::Kept);
        assert_eq!(
            pane.ids(),
            expected_b,
            "a prefetch of another view was shown"
        );
        // B's own steps stay in B.
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Server
        );
        assert_eq!(
            pane.ids(),
            vec!["50".to_owned()]
                .into_iter()
                .chain((1..50).rev().map(|i| i.to_string()))
                .collect::<Vec<_>>()
        );
        assert_eq!(pane.page.as_ref().unwrap().view, b);
        // Back to A: its first page, and its prefetched second, from the
        // cache. Nothing was invalidated by the change.
        let before = pane.reads();
        assert_eq!(pane.set_view(&a).await.unwrap(), Source::Cache);
        assert_eq!(pane.ids(), ids(151, 250));
        assert_eq!(
            pane.show(How::Step(Step::Next)).await.unwrap(),
            Source::Cache
        );
        assert_eq!(pane.ids(), ids(251, 300));
        assert_eq!(pane.reads(), before, "going back to a cached view read");
        assert!(pane.reads() > reads);
        // The same filter, made again: the same view.
        let again = above(&meta, 150);
        assert!(!Arc::ptr_eq(
            again.filter.as_ref().unwrap(),
            a.filter.as_ref().unwrap()
        ));
        assert_eq!(pane.set_view(&again).await.unwrap(), Source::Cache);
        // Another value, or the same conditions grouped otherwise: another view.
        assert_eq!(
            pane.set_view(&above(&meta, 151)).await.unwrap(),
            Source::Server
        );
        assert_eq!(pane.ids(), ids(152, 251));
        let id = ColumnRef::of(&meta, 0);
        let c = |operator, value: usize| {
            Expr::Condition(Condition::value(id, operator, &value.to_string()))
        };
        let grouped = |expr| ViewRequest::new(Default::default(), Some(Filter::new(expr).unwrap()));
        // id > 280 AND (id < 10 OR id > 290)  vs  (id > 280 AND id < 10) OR id > 290
        let one = grouped(Expr::all([
            c(Operator::Greater, 280),
            Expr::any([c(Operator::Less, 10), c(Operator::Greater, 290)]),
        ]));
        let other = grouped(Expr::any([
            Expr::all([c(Operator::Greater, 280), c(Operator::Less, 10)]),
            c(Operator::Greater, 290),
        ]));
        assert_ne!(one, other);
        assert_eq!(pane.set_view(&one).await.unwrap(), Source::Server);
        assert_eq!(pane.ids(), ids(291, 300));
        assert_eq!(pane.set_view(&other).await.unwrap(), Source::Server);
        assert_eq!(pane.ids(), ids(291, 300));
        // Refresh stays authoritative in a filtered view.
        assert_eq!(
            pane.show(How::Step(Step::Refresh)).await.unwrap(),
            Source::Server
        );
        assert_eq!(pane.page.as_ref().unwrap().view, other);
    });
}

/// The negative control for the test above: were the cache keyed without
/// the filter (as a filter signature that two views could share would
/// allow), view B would be served view A's page. The real keys tell them
/// apart; a key with the filter stripped does not, and serves A's rows for
/// B, which the row check catches.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn a_key_without_the_filter_would_serve_another_views_page() {
    run(async {
        let owner = owner().await;
        provision(&owner, "p21c1_contaminate", 300).await;
        let mut pane = Pane::open("p21c1_contaminate", "t").await;
        let meta = pane.page.as_ref().unwrap().meta().clone();
        let a = above(&meta, 150);
        let b = above(&meta, 200);
        pane.set_view(&a).await.unwrap();
        let page_a = pane.page.clone().unwrap();
        let oid = pane.table().oid();
        let key = |view: &ViewRequest| PageKey::new(oid, &PageAsk::new(Target::Open, view.clone()));
        let stripped = |view: &ViewRequest| ViewRequest {
            filter: None,
            ..view.clone()
        };
        assert_ne!(key(&a), key(&b));
        assert_eq!(key(&stripped(&a)), key(&stripped(&b)));
        let mut cache: PageCaches<PageKey, Cached> = PageCaches::new(Limits::default());
        let project = ProjectId::next();
        let scope = PageFlow::<()>::scope(&pane.session);
        cache.set_scope(project, scope.clone());
        let now = Instant::now();
        for (key_a, key_b, contaminated) in [
            (key(&a), key(&b), false),
            (key(&stripped(&a)), key(&stripped(&b)), true),
        ] {
            let epoch = cache.epoch(project);
            cache.admit(
                project,
                &scope,
                key_a,
                Arc::new(Cached {
                    page: page_a.clone(),
                    landed: None,
                }),
                page_a.read_at,
                epoch,
                now,
            );
            let served = cache.lookup(project, &scope, &key_b, now, |_| true);
            let shown_for_b = served.map(|cached| {
                (0..cached.page.row_count())
                    .map(|row| cached.page.cell(row, 0).raw().into_owned())
                    .collect::<Vec<_>>()
            });
            let correct_for_b = shown_for_b
                .as_ref()
                .is_none_or(|shown| *shown == ids(201, 300));
            assert_eq!(!correct_for_b, contaminated, "{shown_for_b:?}");
            cache.clear(project);
        }
    });
}
