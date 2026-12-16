//! Page reads of a live session: what to read, running it on the PostgreSQL
//! runtime, and which read a pane has in flight.
//!
//! The pane (`browser.rs`) decides when a read may start and what its result
//! does to the screen. This module holds the rest: building a request from
//! the session, running it off the UI thread, stopping it, and telling the
//! result of the read in flight from a late one.

use std::sync::Arc;

use gpui_kit::Task;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio_util::task::AbortOnDropHandle;

use super::cancel::StopRequest;
use super::connection::{ReadConnection, ReadError, Session, TablePage, TableRef};

/// One page of one table of a live session.
pub(super) struct PageRequest {
    reader: Arc<ReadConnection>,
    table: TableRef,
    offset: usize,
}

impl PageRequest {
    /// The read of the session's table `index` from row `offset`, or `None`
    /// when the session has no such table.
    pub fn new(session: &Session, index: usize, offset: usize) -> Option<Self> {
        let table = session.tables.get(index)?.clone();
        Some(Self {
            reader: session.reader.clone(),
            table,
            offset,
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
        let Self {
            reader,
            table,
            offset,
        } = self;
        let worker = AbortOnDropHandle::new(
            runtime.spawn(async move { reader.read_page(&table, offset, Some(stop)).await }),
        );
        worker.await.unwrap_or_else(|_| {
            Err(ReadError::disconnected(
                "The PostgreSQL read worker stopped.",
            ))
        })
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

    #[test]
    fn a_stop_after_the_worker_finished_still_hides_the_result() {
        let mut reads = PageReads::default();
        let (id, request) = start_listening(&mut reads);
        drop(request); // The worker is done; its result is on its way.
        assert!(reads.request_stop(id));
        assert_eq!(reads.finish(id), Finish::AfterStop);
    }
}
