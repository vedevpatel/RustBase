//! How a pane gets its pages (P2.1b.2): from the page cache, by joining a
//! prefetch in flight, or by reading; what it keeps of each read; and which
//! prefetch it sends after a page is presented. No rendering and no GPUI:
//! the pane runs the reads and shows the pages, and the tests drive this
//! same logic against a real server.
//!
//! The parts: `page_cache` keeps pages within their budgets and ages,
//! `page_read::Flights` is the single-flight table of prefetches, and
//! `prefetch::Prefetcher` decides which page is next. This module ties them
//! to one pane's session.
//!
//! **Scheduling.** The user's reads always come first. A prefetch is sent
//! only when no read of the user's is in flight, at most one at a time per
//! pane, and never queued: a prefetch that cannot start sets one flag, and
//! the pane decides again (from the page then on screen) when the flight in
//! progress lands. A prefetch already running is never cancelled (that
//! would retire the connection under F1b); a read of the user's for the
//! same page joins it, and any other read waits for it on the connection:
//! the server's statement timeout bounds each of the prefetch's statements
//! (`connection::SPECULATIVE_STATEMENT_TIMEOUT`), the network adds to it,
//! and the waiting read's Stop and client deadline apply while it waits
//! (`ReadConnection::supervised`).

use std::sync::Arc;
use std::time::Instant;

use tokio::sync::watch;

use super::paging::{Paging, Step};
use super::prefetch::Prefetcher;
use crate::grid::GridSource as _;
use crate::postgres::connection::{ReadError, ReadKind, Session, TablePage, TableRef};
use crate::postgres::keyset::{Landed as Arrived, PageAsk, PageKey, Seek};
use crate::postgres::page_cache::{self, Admission, Cached, Epoch, ProjectId, Scope};
use crate::postgres::page_read::{Answer, FlightId, Flights};

/// Why a page is being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::postgres) enum How {
    /// A table was chosen in the catalog.
    Open,
    /// A navigation step, Refresh included.
    Step(Step),
    /// Try again after a read that did not finish.
    Retry,
    /// The view changed (P2.1c.1: another filter or ordering): its first
    /// page. Navigation starts again from the beginning; pages of the view
    /// already cached are served as for any request, and pages of other
    /// views stay cached under their own keys.
    View,
}

impl How {
    /// Refresh and Retry ask the server, never the cache or a prefetch in
    /// flight, and drop the table's cached pages first.
    pub fn authoritative(self) -> bool {
        matches!(self, Self::Step(Step::Refresh) | Self::Retry)
    }
}

/// What the pane needs to keep a read's page when it lands.
pub(in crate::postgres) struct Sent {
    pub key: PageKey,
    pub epoch: Epoch,
    /// The page on screen when it was asked for.
    pub origin: Option<Arc<TablePage>>,
}

/// Where a page comes from.
pub(in crate::postgres) enum Route {
    /// Fresh in the cache: show it now, with no read and no loading state.
    Hit(Arc<Cached>),
    /// A prefetch of the same page is in flight: wait for its answer. If it
    /// failed, read the page as `fallback` describes, so any error shown is
    /// the server's answer to the user's own read.
    Join {
        receiver: watch::Receiver<Option<Answer>>,
        fallback: Sent,
    },
    /// Read it.
    Read(Sent),
}

/// A prefetch to send: the pane launches the read and registers it with
/// [`PageFlow::launched`].
pub(in crate::postgres) struct Planned {
    pub key: PageKey,
    pub epoch: Epoch,
    pub ask: PageAsk,
    origin: Option<Arc<TablePage>>,
}

/// What a landed prefetch came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::postgres) enum Landed {
    /// Abandoned meanwhile (the session ended): nothing done.
    Gone,
    /// Kept in the cache.
    Kept,
    /// Not kept: read before an invalidation, oversized, read under changed
    /// metadata, or for a session that ended.
    Discarded,
    /// The server answered with an error; never shown.
    Failed,
}

/// What a pane's navigation did, for the fixtures and the benchmark.
/// Database reads are the ones this pane issued: the user's reads plus
/// prefetches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(any(test, feature = "trace")), allow(dead_code))]
pub struct Navigation {
    /// Pages shown straight from the cache.
    pub cache_hits: u64,
    /// Requests that joined a prefetch in flight instead of reading.
    pub joined: u64,
    /// The user's reads sent to the server (a joined prefetch that failed
    /// and was read again included).
    pub reads: u64,
    /// Of those, Refresh and Retry.
    pub authoritative: u64,
    /// Prefetches sent to the server.
    pub prefetches: u64,
    /// Prefetches whose answer was an error (never shown).
    pub prefetch_failures: u64,
    /// Prefetched pages not kept.
    pub prefetch_discarded: u64,
}

/// One pane's cache partition, prefetches and policy. `H` is what hands a
/// prefetch's answer over (see `page_read::Flight`).
pub(in crate::postgres) struct PageFlow<H> {
    project: ProjectId,
    flights: Flights<H>,
    prefetcher: Prefetcher,
    /// A prefetch was wanted while another was in flight.
    wanted: bool,
    navigation: Navigation,
}

impl<H> Drop for PageFlow<H> {
    fn drop(&mut self) {
        page_cache::shared().remove_project(self.project);
    }
}

impl<H> PageFlow<H> {
    pub fn new() -> Self {
        Self {
            project: ProjectId::next(),
            flights: Flights::default(),
            prefetcher: Prefetcher::default(),
            wanted: false,
            navigation: Navigation::default(),
        }
    }

    #[cfg(any(test, feature = "trace"))]
    pub fn navigation(&self) -> Navigation {
        self.navigation
    }

    /// Prefetches in flight now.
    #[cfg(any(test, feature = "trace"))]
    pub fn in_flight(&self) -> usize {
        self.flights.len()
    }

    #[cfg(test)]
    pub fn prefetcher(&mut self) -> &mut Prefetcher {
        &mut self.prefetcher
    }

    /// The cache scope of `session`: its connection and role.
    pub fn scope(session: &Session) -> Scope {
        Scope {
            connection: session.reader.id(),
            role: session.role.as_str().into(),
        }
    }

    /// A session opened: nothing cached under another connection or role
    /// can be found under this one.
    pub fn begin_session(&mut self, session: &Session) {
        page_cache::shared().set_scope(self.project, Self::scope(session));
    }

    /// The session ended: its cached pages are dropped (they are rows the
    /// next session may not be allowed to see), and its prefetches are
    /// forgotten. Their reads end with the connection; their answers are
    /// never delivered.
    pub fn end_session(&mut self) {
        self.flights.abandon();
        self.wanted = false;
        page_cache::shared().end_session(self.project);
    }

    /// Where the page `ask` names of `table` comes from, for a request made
    /// `how` at `now` from the page `origin` on screen. Refresh and Retry
    /// drop the table's cached pages first and always read; anything else is
    /// shown from the cache when a fresh copy read under the session's
    /// current metadata is there, or joins a prefetch of the same page.
    pub fn route(
        &mut self,
        session: &Session,
        table: &TableRef,
        ask: &PageAsk,
        how: How,
        origin: Option<&Arc<TablePage>>,
        now: Instant,
    ) -> Route {
        let origin = origin.cloned();
        let oid = table.oid();
        match how {
            How::Open | How::View => self.prefetcher.opened(oid),
            How::Step(step) => self.prefetcher.stepped(oid, step),
            How::Retry => self.prefetcher.stepped(oid, Step::Refresh),
        }
        let key = PageKey::new(oid, ask);
        let scope = Self::scope(session);
        let mut cache = page_cache::shared();
        if how.authoritative() {
            cache.invalidate_table(self.project, oid);
        } else {
            let current = session.reader.current_meta(table);
            let connection = scope.connection;
            let hit = cache.lookup(self.project, &scope, &key, now, |cached| {
                current.as_ref().is_some_and(|meta| {
                    cached.page.meta().same_as(meta) && key.valid_under(connection, meta)
                })
            });
            if let Some(page) = hit.filter(|cached| ask.matches_meta(cached.page.meta())) {
                self.navigation.cache_hits += 1;
                return Route::Hit(page);
            }
            if let Some(receiver) = self.flights.subscribe(&key) {
                self.navigation.joined += 1;
                let fallback = Sent {
                    key,
                    epoch: cache.epoch(self.project),
                    origin,
                };
                return Route::Join { receiver, fallback };
            }
        }
        self.navigation.reads += 1;
        if how.authoritative() {
            self.navigation.authoritative += 1;
        }
        Route::Read(Sent {
            epoch: cache.epoch(self.project),
            key,
            origin,
        })
    }

    /// A joined prefetch failed, and the user's request reads the page
    /// itself.
    pub fn read_after_join(&mut self) {
        self.navigation.reads += 1;
    }

    /// A read of the user's landed at `now`. Its page is kept when it can be
    /// found again by the request that read it. A page read under changed
    /// metadata (a reset) or a read the server refused (a revoked
    /// permission, a dropped table) drops the table's cached pages instead.
    /// Returns whether a page was kept.
    pub fn read_landed(
        &mut self,
        session: Option<&Session>,
        result: &Result<Arc<TablePage>, ReadError>,
        sent: Sent,
        now: Instant,
    ) -> bool {
        let Some(scope) = session.map(Self::scope) else {
            return false;
        };
        let mut cache = page_cache::shared();
        match result {
            Ok(page) if page.reset.is_none() => {
                let alias = sent.origin.and_then(|origin| {
                    adjacent(&sent.key, page, &origin).map(|alias| (alias, origin))
                });
                let kept = cache.admit(
                    self.project,
                    &scope,
                    sent.key,
                    Arc::new(Cached {
                        page: page.clone(),
                        landed: None,
                    }),
                    page.read_at,
                    sent.epoch,
                    now,
                ) == Admission::Admitted;
                if kept && let Some(((key, landed), origin)) = alias {
                    cache.admit_alias(
                        self.project,
                        &scope,
                        key,
                        Arc::new(Cached {
                            page: origin,
                            landed: Some(landed),
                        }),
                        sent.epoch,
                        now,
                    );
                }
                kept
            }
            Ok(_) => {
                cache.invalidate_table(self.project, sent.key.oid());
                false
            }
            Err(error) if error.kind == ReadKind::Rejected => {
                cache.invalidate_table(self.project, sent.key.oid());
                false
            }
            Err(_) => false,
        }
    }

    /// The prefetch to send now that `paging`'s page of `table` is on
    /// screen, if any. `busy`: a read of the user's is in flight, which
    /// goes first (its page will be presented, and this asked again). Not
    /// sent when the page is cached and fresh or already in flight; when a
    /// prefetch is in flight already, one flag is set instead of a queue.
    pub fn plan_prefetch(
        &mut self,
        session: &Session,
        table: &TableRef,
        paging: &Paging,
        origin: Option<&Arc<TablePage>>,
        busy: bool,
        now: Instant,
    ) -> Option<Planned> {
        if busy {
            return None;
        }
        let ask = self.prefetcher.next(table.oid(), paging)?;
        let key = PageKey::new(table.oid(), &ask);
        let mut cache = page_cache::shared();
        if cache.holds(self.project, &Self::scope(session), &key, now)
            || self.flights.find(&key).is_some()
        {
            return None;
        }
        if !self.flights.has_room() {
            self.wanted = true;
            return None;
        }
        Some(Planned {
            key,
            epoch: cache.epoch(self.project),
            ask,
            origin: origin.cloned(),
        })
    }

    /// The prefetch `planned` was sent; `receiver` will hold its answer,
    /// and `deliver` builds what hands it over.
    pub fn launched(
        &mut self,
        planned: Planned,
        receiver: watch::Receiver<Option<Answer>>,
        deliver: impl FnOnce(FlightId, watch::Receiver<Option<Answer>>) -> H,
    ) -> FlightId {
        self.navigation.prefetches += 1;
        self.flights.start(
            planned.key,
            planned.epoch,
            planned.origin,
            receiver,
            deliver,
        )
    }

    /// Prefetch `id` landed at `now`. Its page goes into the cache, never
    /// on screen; a request that joined it got the answer on its own. An
    /// error is not shown, and stops prefetching this table until it is
    /// opened or refreshed; a refusal also drops its cached pages. The
    /// second value says whether a prefetch was wanted meanwhile: the pane
    /// then plans again from the page on screen (never from this one).
    pub fn prefetched(
        &mut self,
        session: Option<&Session>,
        id: FlightId,
        answer: &Answer,
        now: Instant,
    ) -> (Landed, bool) {
        let Some(flight) = self.flights.finish(id) else {
            return (Landed::Gone, false);
        };
        let oid = flight.key.oid();
        let landed = match (&**answer, session.map(Self::scope)) {
            (Ok(page), Some(scope)) if page.reset.is_none() => {
                let alias = flight.origin.and_then(|origin| {
                    adjacent(&flight.key, page, &origin).map(|alias| (alias, origin))
                });
                let mut cache = page_cache::shared();
                let admitted = cache.admit_prefetched(
                    self.project,
                    &scope,
                    flight.key,
                    Arc::new(Cached {
                        page: page.clone(),
                        landed: None,
                    }),
                    page.read_at,
                    flight.epoch,
                    now,
                    flight.joined,
                );
                if admitted == Admission::Admitted {
                    if let Some(((key, landed), origin)) = alias {
                        cache.admit_alias(
                            self.project,
                            &scope,
                            key,
                            Arc::new(Cached {
                                page: origin,
                                landed: Some(landed),
                            }),
                            flight.epoch,
                            now,
                        );
                    }
                    Landed::Kept
                } else {
                    Landed::Discarded
                }
            }
            (Ok(page), _) => {
                if page.reset.is_some() {
                    page_cache::shared().invalidate_table(self.project, oid);
                }
                Landed::Discarded
            }
            (Err(error), _) => {
                self.prefetcher.failed(oid);
                if error.kind == ReadKind::Rejected {
                    page_cache::shared().invalidate_table(self.project, oid);
                }
                Landed::Failed
            }
        };
        match landed {
            Landed::Discarded => self.navigation.prefetch_discarded += 1,
            Landed::Failed => self.navigation.prefetch_failures += 1,
            Landed::Kept | Landed::Gone => {}
        }
        (landed, std::mem::take(&mut self.wanted))
    }

    /// This pane's cache partition.
    #[cfg(any(test, feature = "trace"))]
    pub fn cache_stats(&self) -> page_cache::Stats {
        page_cache::shared().stats(self.project)
    }

    /// Empties this pane's cache partition, keeping its scope: for a
    /// fixture step that needs a read to be in flight.
    #[cfg(feature = "trace")]
    pub fn forget_pages(&mut self) {
        page_cache::shared().clear(self.project);
    }

    /// Whether the cache still holds any of this pane's pages.
    pub fn holds_pages(&self) -> bool {
        page_cache::shared().len(self.project) > 0
    }
}

/// The adjacency a read creates (the page cache's aliases): `page`, read for
/// `key` from the page `origin` on screen, is its neighbour, so `origin` is
/// also the answer to the step back from `page`, under that step's own key.
///
/// - `page` read by `After(c)`, with `c` the last row of `origin`: the step
///   back from `page` is `Before(page's first row)`, and its answer is the
///   page-size rows before that row, which are `origin`'s rows when
///   `origin` is a whole page ending at `c`.
/// - Symmetrically, `page` read by `Before(c)` with `c` the first row of a
///   whole `origin`: the step forward from `page`, `After(page's last row)`,
///   finds `origin`.
///
/// Only exact steps qualify: no skipping across oversized rows, no restart
/// from an end, no reset, and `origin` exactly a page of the size the key
/// reads. The alias is as fresh as `origin`'s own read, and is served with
/// the direction the step's own read would have reported. It is kept only
/// while the cache still holds `origin` fresh (`PageCaches::admit_alias`):
/// a page on screen that an invalidation dropped, or that expired, is never
/// filed again.
pub(in crate::postgres) fn adjacent(
    key: &PageKey,
    page: &TablePage,
    origin: &TablePage,
) -> Option<(PageKey, Arrived)> {
    let (Some(found), Some(from)) = (&page.keyset, &origin.keyset) else {
        return None;
    };
    if page.reset.is_some() || origin.reset.is_some() {
        return None;
    }
    if origin.row_count() != key.rows().unwrap_or(page.limit) {
        return None;
    }
    match key.seek()? {
        Seek::After(cursor) if found.landed == Arrived::After => {
            let (index, back) = from.back.as_ref()?;
            let (first, front) = found.front.as_ref()?;
            (*index + 1 == origin.row_count()
                && back.values() == cursor.values()
                && back.view().same_view(cursor.view())
                && *first == 0)
                .then(|| (key.sibling(Seek::Before(front.clone())), Arrived::Before))
        }
        Seek::Before(cursor) if found.landed == Arrived::Before => {
            let (index, front) = from.front.as_ref()?;
            let (last, back) = found.back.as_ref()?;
            (*index == 0
                && front.values() == cursor.values()
                && front.view().same_view(cursor.view())
                && *last + 1 == page.row_count())
            .then(|| (key.sibling(Seek::After(back.clone())), Arrived::After))
        }
        _ => None,
    }
}
