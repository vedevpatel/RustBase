//! Page reads of a live session: what to read, running it on the PostgreSQL
//! runtime, and which read a pane has in flight.
//!
//! The pane (`browser.rs`) decides when a read may start and what its result
//! does to the screen. This module holds the rest: building a request from
//! the session, running it off the UI thread, stopping it, and telling the
//! result of the read in flight from a late one.

use std::future::poll_fn;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;

use gpui_kit::Task;
use tokio::runtime::Runtime;
use tokio::sync::{oneshot, watch};
use tokio_util::task::AbortOnDropHandle;

use super::cancel::StopRequest;
use super::connection::{Deadline, ReadConnection, ReadError, Session, TablePage, TableRef};
use super::keyset::{PageAsk, PageKey};
use super::page_cache::Epoch;

/// One page of one table of a live session.
pub(super) struct PageRequest {
    reader: Arc<ReadConnection>,
    table: TableRef,
    ask: PageAsk,
}

impl PageRequest {
    /// The read of the page `ask` names in the session's table `index`, or
    /// `None` when the session has no such table.
    pub fn new(session: &Session, index: usize, ask: PageAsk) -> Option<Self> {
        let table = session.tables.get(index)?.clone();
        Some(Self {
            reader: session.reader.clone(),
            table,
            ask,
        })
    }

    /// Runs the read on the PostgreSQL runtime. `stop` stops it on the
    /// server and recovers the session (see `cancel`). Dropping the returned
    /// future instead aborts the worker, and the connection then retires
    /// itself (`RetireOnDrop`) after one background cancel request.
    pub async fn execute(
        self,
        runtime: &Runtime,
        stop: StopRequest,
    ) -> Result<TablePage, ReadError> {
        self.execute_by(runtime, stop, Deadline::foreground()).await
    }

    /// [`Self::execute`], within what is left of `deadline`.
    pub async fn execute_by(
        self,
        runtime: &Runtime,
        stop: StopRequest,
        deadline: Deadline,
    ) -> Result<TablePage, ReadError> {
        let Self { reader, table, ask } = self;
        let worker = AbortOnDropHandle::new(runtime.spawn(async move {
            reader
                .read_page_by(deadline, &table, &ask, Some(stop))
                .await
        }));
        worker.await.unwrap_or_else(|_| {
            Err(ReadError::disconnected(
                "The PostgreSQL read worker stopped.",
            ))
        })
    }
}

impl PageRequest {
    /// The table the read is of.
    pub fn table(&self) -> &TableRef {
        &self.table
    }

    /// What the read asks for.
    pub fn ask(&self) -> &PageAsk {
        &self.ask
    }

    /// Starts the read as a prefetch (P2.1b.2) on the PostgreSQL runtime and
    /// returns where its answer will be. Nothing can stop it and nothing
    /// aborts it: the worker is detached and runs to its answer, which the
    /// server bounds (`connection::SPECULATIVE_STATEMENT_TIMEOUT`). Stopping
    /// it from the client would retire the connection under F1b, so an
    /// obsolete prefetch is left to finish and its answer is dropped.
    /// Dropping every receiver loses only the answer.
    pub fn speculate(self, runtime: &Runtime) -> watch::Receiver<Option<Answer>> {
        let Self { reader, table, ask } = self;
        let (sender, receiver) = watch::channel(None);
        drop(runtime.spawn(async move {
            let result = reader
                .read_page_speculatively(&table, &ask)
                .await
                .map(Arc::new);
            let _ = sender.send(Some(Arc::new(result)));
        }));
        receiver
    }
}

/// A read's answer, shared by everyone waiting for it.
pub(super) type Answer = Arc<Result<Arc<TablePage>, ReadError>>;

/// Waits for a flight's answer. The sender dropped without answering (the
/// runtime shutting down) counts as a lost connection.
pub(super) async fn answer(mut receiver: watch::Receiver<Option<Answer>>) -> Answer {
    match receiver.wait_for(Option::is_some).await {
        Ok(answer) => answer.clone().expect("waited for an answer"),
        Err(_) => Arc::new(Err(ReadError::disconnected(
            "The PostgreSQL read worker stopped.",
        ))),
    }
}

/// What a foreground read that joined a prefetch came to.
pub(super) enum Joined {
    /// The prefetch answered.
    Answered(Answer),
    /// The user stopped waiting. The prefetch carries on, and its answer
    /// still goes to the cache.
    Stopped,
    /// The request's deadline passed first. As for a stop, the prefetch
    /// carries on.
    TimedOut,
}

/// Waits for the prefetch a foreground read joined, or for the user to
/// stop waiting, or for `expiry` (the request's deadline), whichever comes
/// first. A stop is never sent to the server here: the prefetch is bounded,
/// and cancelling it would retire the connection. A request that reads the
/// page itself afterwards does so within what is left of the same deadline.
///
/// `expiry` is the caller's timer: the pane waits on GPUI's executor, which
/// has no Tokio runtime to make a Tokio timer on.
pub(super) async fn join(
    receiver: watch::Receiver<Option<Answer>>,
    stop: &mut StopRequest,
    expiry: impl Future<Output = ()>,
) -> Joined {
    let mut answered = pin!(answer(receiver));
    let mut timer = pin!(expiry);
    let mut listening = true;
    poll_fn(|cx| {
        if let Poll::Ready(answer) = answered.as_mut().poll(cx) {
            return Poll::Ready(Joined::Answered(answer));
        }
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Joined::TimedOut);
        }
        if listening {
            match std::pin::Pin::new(&mut *stop).poll(cx) {
                Poll::Ready(Ok(())) => return Poll::Ready(Joined::Stopped),
                // Nobody can stop it any more: wait for the answer.
                Poll::Ready(Err(_)) => listening = false,
                Poll::Pending => {}
            }
        }
        Poll::Pending
    })
    .await
}

/// Names one speculative read (prefetch) of a pane. Never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FlightId(u64);

/// A prefetch in flight. `H` is what hands its answer over: the pane's
/// GPUI task, or nothing in the tests, which await the answer themselves.
pub(super) struct Flight<H> {
    pub id: FlightId,
    pub key: PageKey,
    /// The cache partition's epoch when it was sent: its page is admitted
    /// only if nothing was invalidated since.
    pub epoch: Epoch,
    /// The page on screen it was planned from: its neighbour.
    pub origin: Option<Arc<TablePage>>,
    /// A request of the user's joined it: its page was used.
    pub joined: bool,
    receiver: watch::Receiver<Option<Answer>>,
    /// Hands the answer to the pane. Dropping it drops only that: the read
    /// itself runs on (see [`PageRequest::speculate`]).
    _handle: H,
}

/// A pane's prefetches in flight, by the page they read: the single-flight
/// table (P2.1b.2). At most [`Self::LIMIT`] at a time, so rapid navigation
/// never builds a queue: a prefetch that cannot start is not queued; the
/// pane decides again once the flight in progress lands.
pub(super) struct Flights<H> {
    last: u64,
    flights: Vec<Flight<H>>,
}

impl<H> Default for Flights<H> {
    fn default() -> Self {
        Self {
            last: 0,
            flights: Vec::new(),
        }
    }
}

impl<H> Flights<H> {
    /// Prefetches in flight at once, per pane. The connection runs one read
    /// at a time anyway (see `ReadConnection::supervised`).
    pub const LIMIT: usize = 1;

    /// Prefetches in flight now.
    #[cfg(any(test, feature = "trace"))]
    pub fn len(&self) -> usize {
        self.flights.len()
    }

    pub fn has_room(&self) -> bool {
        self.flights.len() < Self::LIMIT
    }

    /// The prefetch reading `key`, if one is in flight.
    pub fn find(&self, key: &PageKey) -> Option<&Flight<H>> {
        self.flights.iter().find(|flight| flight.key == *key)
    }

    /// A receiver for the answer of the prefetch reading `key`: a request
    /// for the same page joins it instead of reading it again.
    pub fn subscribe(&mut self, key: &PageKey) -> Option<watch::Receiver<Option<Answer>>> {
        let flight = self.flights.iter_mut().find(|flight| flight.key == *key)?;
        flight.joined = true;
        Some(flight.receiver.clone())
    }

    /// Registers a prefetch of `key`, sent under `epoch` from the page
    /// `origin`, whose answer `receiver` will hold. `deliver` builds what
    /// hands the answer over under the flight's id. The caller checks
    /// [`Self::has_room`] and that `key` is not in flight already.
    pub fn start(
        &mut self,
        key: PageKey,
        epoch: Epoch,
        origin: Option<Arc<TablePage>>,
        receiver: watch::Receiver<Option<Answer>>,
        deliver: impl FnOnce(FlightId, watch::Receiver<Option<Answer>>) -> H,
    ) -> FlightId {
        debug_assert!(self.has_room(), "too many prefetches in flight");
        debug_assert!(self.find(&key).is_none(), "the page is already in flight");
        self.last += 1;
        let id = FlightId(self.last);
        let handle = deliver(id, receiver.clone());
        self.flights.push(Flight {
            id,
            key,
            epoch,
            origin,
            joined: false,
            receiver,
            _handle: handle,
        });
        id
    }

    /// The flight `id` landed: it leaves the table. `None` if it was
    /// abandoned meanwhile (its answer is then dropped).
    pub fn finish(&mut self, id: FlightId) -> Option<Flight<H>> {
        let index = self.flights.iter().position(|flight| flight.id == id)?;
        Some(self.flights.swap_remove(index))
    }

    /// Forgets every flight: the session ended. Their reads run to their
    /// answers on a connection that is closing, and nothing is delivered.
    pub fn abandon(&mut self) {
        self.flights.clear();
    }
}

/// Names one read, so its result can be matched with the read that asked for
/// it. Never reused within a pane, across sessions included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ReadId(u64);

/// The read in flight. It owns the task that runs the read and delivers its
/// result: dropping it stops both, so nothing is delivered afterwards.
struct ActiveRead {
    id: ReadId,
    /// Asks the worker to stop the read on the server. Taken by the first
    /// stop request, so there is never a second.
    stop: Option<oneshot::Sender<()>>,
    _task: Task<()>,
}

/// What a result for a read means to the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Finish {
    /// The read in flight answered: show its result.
    Apply,
    /// The read in flight answered after a stop was requested. Its rows, if
    /// it found any before the stop reached the server, are not shown.
    AfterStop,
    /// Not the read in flight: stopped with its session, finished already,
    /// or from an earlier session. Changes nothing.
    Late,
}

/// A pane's page read: at most one in flight, and which one it is.
///
/// Lifecycle: Idle → `start` → Reading → `request_stop` → Stopping (the
/// worker cancels on the server and recovers the session) → `finish` →
/// Idle. `finish` also ends a read that was never stopped. `abandon` drops
/// the read from any state when its session ends (its task is dropped, so
/// no result arrives). Nothing can start until the slot is idle, so no query
/// follows a stop until its recovery has resolved.
#[derive(Default)]
pub(super) struct PageReads {
    last: u64,
    active: Option<ActiveRead>,
}

impl PageReads {
    pub fn is_pending(&self) -> bool {
        self.active.is_some()
    }

    /// The read in flight, if any.
    pub fn active(&self) -> Option<ReadId> {
        self.active.as_ref().map(|read| read.id)
    }

    /// A stop was requested for the read in flight, and its result has not
    /// arrived yet.
    pub fn is_stopping(&self) -> bool {
        self.active.as_ref().is_some_and(|read| read.stop.is_none())
    }

    /// Starts a read with a new id. `spawn` builds the task that runs it,
    /// listens on its stop request, and hands its result to `finish` under
    /// that id. The caller makes sure no read is in flight: replacing one
    /// would abort it mid-query.
    pub fn start(&mut self, spawn: impl FnOnce(ReadId, StopRequest) -> Task<()>) {
        debug_assert!(self.active.is_none(), "a page read is already in flight");
        self.last += 1;
        let id = ReadId(self.last);
        let (stop, request) = oneshot::channel();
        self.active = Some(ActiveRead {
            id,
            stop: Some(stop),
            _task: spawn(id, request),
        });
    }

    /// Asks read `id` to stop. Only the read in flight can be asked, and only
    /// once: returns whether this call asked. A worker that has already
    /// finished cannot hear it; its result then arrives as `AfterStop`.
    pub fn request_stop(&mut self, id: ReadId) -> bool {
        match self.active.as_mut() {
            Some(read) if read.id == id => read
                .stop
                .take()
                .map(|stop| {
                    let _ = stop.send(());
                })
                .is_some(),
            _ => false,
        }
    }

    /// A result arrived for read `id`. Only the read in flight is answered,
    /// and it is then over.
    pub fn finish(&mut self, id: ReadId) -> Finish {
        match &self.active {
            Some(read) if read.id == id => {
                let stopped = read.stop.is_none();
                self.active = None;
                if stopped {
                    Finish::AfterStop
                } else {
                    Finish::Apply
                }
            }
            _ => Finish::Late,
        }
    }

    /// Drops the read in flight, if any: its task stops and its worker is
    /// aborted (see `PageRequest::execute`).
    pub fn abandon(&mut self) {
        self.active = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(reads: &mut PageReads) -> ReadId {
        reads.start(|_, _| Task::ready(()));
        reads.active().expect("a read was started")
    }

    /// Starts a read and keeps the worker's end of its stop request.
    fn start_listening(reads: &mut PageReads) -> (ReadId, StopRequest) {
        let mut request = None;
        reads.start(|_, stop| {
            request = Some(stop);
            Task::ready(())
        });
        (reads.active().unwrap(), request.unwrap())
    }

    #[test]
    fn only_the_read_in_flight_finishes() {
        let mut reads = PageReads::default();
        assert!(!reads.is_pending());
        let first = start(&mut reads);
        assert!(reads.is_pending());
        assert_eq!(
            reads.finish(ReadId(first.0 + 1)),
            Finish::Late,
            "an unknown read finished"
        );
        assert_eq!(reads.active(), Some(first), "a wrong id ended the read");
        assert_eq!(reads.finish(first), Finish::Apply);
        assert!(!reads.is_pending());
        assert_eq!(reads.finish(first), Finish::Late, "a read finished twice");
    }

    #[test]
    fn an_abandoned_read_cannot_finish() {
        let mut reads = PageReads::default();
        let abandoned = start(&mut reads);
        reads.abandon();
        assert!(!reads.is_pending());
        assert_eq!(reads.finish(abandoned), Finish::Late);
        // Nor once a newer read is in flight: the late result is not its.
        let next = start(&mut reads);
        assert_ne!(abandoned, next, "an id was reused");
        assert_eq!(reads.finish(abandoned), Finish::Late);
        assert_eq!(reads.active(), Some(next));
    }

    #[test]
    fn ids_are_handed_to_the_task_that_delivers_them() {
        let mut reads = PageReads::default();
        let mut seen = None;
        reads.start(|id, _| {
            seen = Some(id);
            Task::ready(())
        });
        assert_eq!(seen, reads.active());
    }

    #[test]
    fn a_stop_is_sent_once_and_only_to_the_read_in_flight() {
        let mut reads = PageReads::default();
        let (id, mut request) = start_listening(&mut reads);
        assert!(
            !reads.request_stop(ReadId(id.0 + 1)),
            "an unknown read stopped"
        );
        assert!(!reads.is_stopping());
        assert!(request.try_recv().is_err(), "the worker heard a stray stop");
        assert!(reads.request_stop(id));
        assert!(reads.is_stopping() && reads.is_pending());
        assert!(!reads.request_stop(id), "a second stop was sent");
        assert!(
            request.try_recv().is_ok(),
            "the worker did not hear the stop"
        );
        // Its result is not shown, and the slot is idle again.
        assert_eq!(reads.finish(id), Finish::AfterStop);
        assert!(!reads.is_pending() && !reads.is_stopping());
    }

    #[test]
    fn a_stale_id_cannot_stop_a_newer_read() {
        let mut reads = PageReads::default();
        let first = start(&mut reads);
        assert_eq!(reads.finish(first), Finish::Apply);
        let (second, mut request) = start_listening(&mut reads);
        assert!(!reads.request_stop(first));
        assert!(!reads.is_stopping());
        assert!(request.try_recv().is_err());
        assert_eq!(reads.finish(second), Finish::Apply);
    }

    /// A joined request waits for the prefetch within its own deadline,
    /// and a stop ends the wait at once; the answer wins a tie. Control: the
    /// same unanswered flight with time left is still waiting.
    #[test]
    fn a_joined_request_waits_within_its_deadline() {
        use std::time::{Duration, Instant};
        let runtime = super::super::connection::runtime().unwrap();
        runtime.block_on(async {
            let (_sender, receiver) = watch::channel(None);
            let (_keep, mut stop) = oneshot::channel();
            let started = Instant::now();
            let joined = join(
                receiver.clone(),
                &mut stop,
                tokio::time::sleep(Duration::from_millis(50)),
            )
            .await;
            let took = started.elapsed();
            assert!(matches!(joined, Joined::TimedOut));
            assert!(
                took >= Duration::from_millis(50) && took < Duration::from_secs(1),
                "{took:?}"
            );
            // Control: with time left, it is still waiting.
            let waiting = tokio::time::timeout(
                Duration::from_millis(100),
                join(
                    receiver.clone(),
                    &mut stop,
                    tokio::time::sleep(Duration::from_secs(30)),
                ),
            )
            .await;
            assert!(waiting.is_err(), "an unanswered join ended");

            let (stopper, mut stop) = oneshot::channel();
            stopper.send(()).unwrap();
            let joined = join(
                receiver,
                &mut stop,
                tokio::time::sleep(Duration::from_secs(30)),
            )
            .await;
            assert!(matches!(joined, Joined::Stopped));

            let (sender, receiver) = watch::channel(None);
            sender
                .send(Some(Arc::new(Err(ReadError::stopped_waiting()))))
                .unwrap();
            let (stopper, mut stop) = oneshot::channel();
            stopper.send(()).unwrap();
            let joined = join(receiver, &mut stop, std::future::ready(())).await;
            assert!(
                matches!(joined, Joined::Answered(_)),
                "the answer lost a tie"
            );
        });
    }

    #[test]
    fn a_stop_after_the_worker_finished_still_hides_the_result() {
        let mut reads = PageReads::default();
        let (id, request) = start_listening(&mut reads);
        drop(request); // The worker is done; its result is on its way.
        assert!(reads.request_stop(id));
        assert_eq!(reads.finish(id), Finish::AfterStop);
    }
}
