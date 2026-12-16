//! Page reads of a live session: what to read, running it on the PostgreSQL
//! runtime, and which read a pane has in flight.
//!
//! The pane (`browser.rs`) decides when a read may start and what its result
//! does to the screen. This module holds the rest: building a request from
//! the session, running it off the UI thread, and telling the result of the
//! read in flight from a late one.

use std::sync::Arc;

use gpui_kit::Task;
use tokio::runtime::Runtime;
use tokio_util::task::AbortOnDropHandle;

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

    /// Runs the read on the PostgreSQL runtime. Dropping the returned future
    /// aborts the worker, and the connection then retires itself
    /// (`RetireOnDrop`): a query cut off mid-flight leaves the wire unusable.
    pub async fn execute(self, runtime: &Runtime) -> Result<TablePage, ReadError> {
        let Self {
            reader,
            table,
            offset,
        } = self;
        let worker = AbortOnDropHandle::new(
            runtime.spawn(async move { reader.load_page(&table, offset).await }),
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
    _task: Task<()>,
}

/// A pane's page read: at most one in flight, and which one it is.
///
/// Lifecycle: `start` while idle; then either `finish` when a result arrives
/// (accepted only for the read in flight, which leaves the slot idle), or
/// `stop` when the session ends first (its task is dropped, so no result
/// arrives).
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
    #[cfg(any(test, feature = "trace"))]
    pub fn active(&self) -> Option<ReadId> {
        self.active.as_ref().map(|read| read.id)
    }

    /// Starts a read with a new id. `spawn` builds the task that runs it and
    /// hands its result to `finish` under that id. The caller makes sure no
    /// read is in flight: replacing one would abort it mid-query.
    pub fn start(&mut self, spawn: impl FnOnce(ReadId) -> Task<()>) {
        debug_assert!(self.active.is_none(), "a page read is already in flight");
        self.last += 1;
        let id = ReadId(self.last);
        self.active = Some(ActiveRead {
            id,
            _task: spawn(id),
        });
    }

    /// A result arrived for read `id`. Returns whether it may be applied: only
    /// the read in flight may, and it is then over. A result for any other
    /// read (stopped, already finished, or from an earlier session) is late
    /// and changes nothing.
    pub fn finish(&mut self, id: ReadId) -> bool {
        if self.active.as_ref().is_some_and(|read| read.id == id) {
            self.active = None;
            true
        } else {
            false
        }
    }

    /// Drops the read in flight, if any: its task stops and its worker is
    /// aborted.
    pub fn stop(&mut self) {
        self.active = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(reads: &mut PageReads) -> ReadId {
        reads.start(|_| Task::ready(()));
        reads.active().expect("a read was started")
    }

    #[test]
    fn only_the_read_in_flight_finishes() {
        let mut reads = PageReads::default();
        assert!(!reads.is_pending());
        let first = start(&mut reads);
        assert!(reads.is_pending());
        assert!(
            !reads.finish(ReadId(first.0 + 1)),
            "an unknown read finished"
        );
        assert_eq!(reads.active(), Some(first), "a wrong id ended the read");
        assert!(reads.finish(first));
        assert!(!reads.is_pending());
        assert!(!reads.finish(first), "a read finished twice");
    }

    #[test]
    fn a_stopped_read_cannot_finish() {
        let mut reads = PageReads::default();
        let stopped = start(&mut reads);
        reads.stop();
        assert!(!reads.is_pending());
        assert!(!reads.finish(stopped));
        // Nor once a newer read is in flight: the late result is not its.
        let next = start(&mut reads);
        assert_ne!(stopped, next, "an id was reused");
        assert!(!reads.finish(stopped));
        assert_eq!(reads.active(), Some(next));
    }

    #[test]
    fn ids_are_handed_to_the_task_that_delivers_them() {
        let mut reads = PageReads::default();
        let mut seen = None;
        reads.start(|id| {
            seen = Some(id);
            Task::ready(())
        });
        assert_eq!(seen, reads.active());
    }
}
