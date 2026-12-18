//! What to prefetch after a page is presented (P2.1b.2). No connection, no
//! cache and no rendering: the pane asks [`Prefetcher::next`] once the page
//! is on screen, checks the cache and the flights in progress, and starts
//! the read.
//!
//! - One page, next to the page presented, in the direction of travel:
//!   forward at first, backward once the reader goes back, forward again
//!   when they go on.
//! - Only from a page the reader is looking at, never from a prefetched page
//!   that landed in the cache: a prefetch starts nothing when it lands.
//! - Never past a known end: the step must be one the page offers
//!   (`Paging::ask`), so the last page prefetches nothing forward and the
//!   first nothing backward.
//! - Not after Refresh, which asks the server for this page only: repeated
//!   Refreshes stay one read each.
//! - Not for a table whose last prefetch failed, until it is opened or
//!   refreshed again: a speculative failure is never shown, and is not
//!   repeated on every page.

use super::paging::{Paging, Step};
use crate::postgres::keyset::PageAsk;

/// Which way the reader is going.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::postgres) enum Direction {
    #[default]
    Forward,
    Backward,
}

/// A pane's prefetch policy.
#[derive(Debug)]
pub(in crate::postgres) struct Prefetcher {
    direction: Direction,
    /// The table whose last prefetch failed.
    suppressed: Option<u32>,
    /// The last presentation was a Refresh.
    refreshed: bool,
    enabled: bool,
}

impl Default for Prefetcher {
    fn default() -> Self {
        Self {
            direction: Direction::Forward,
            suppressed: None,
            refreshed: false,
            enabled: true,
        }
    }
}

impl Prefetcher {
    /// Prefetching off: what main did, for comparisons and fixtures.
    #[cfg(test)]
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    #[cfg(test)]
    pub fn direction(&self) -> Direction {
        self.direction
    }

    /// A table was opened: forward, and a failed prefetch of it is
    /// forgotten.
    pub fn opened(&mut self, oid: u32) {
        self.direction = Direction::Forward;
        self.refreshed = false;
        if self.suppressed == Some(oid) {
            self.suppressed = None;
        }
    }

    /// The reader asked for `step` on table `oid`.
    pub fn stepped(&mut self, oid: u32, step: Step) {
        self.refreshed = step == Step::Refresh;
        match step {
            Step::Next | Step::First => self.direction = Direction::Forward,
            Step::Previous | Step::Last => self.direction = Direction::Backward,
            Step::Refresh => {
                if self.suppressed == Some(oid) {
                    self.suppressed = None;
                }
            }
        }
    }

    /// A prefetch of table `oid` failed: no more prefetches of it until it
    /// is opened or refreshed again.
    pub fn failed(&mut self, oid: u32) {
        self.suppressed = Some(oid);
    }

    /// The page to prefetch now that `paging`'s page of table `oid` is on
    /// screen, if any.
    pub fn next(&self, oid: u32, paging: &Paging) -> Option<PageAsk> {
        if !self.enabled || self.refreshed || self.suppressed == Some(oid) {
            return None;
        }
        paging.ask(match self.direction {
            Direction::Forward => Step::Next,
            Direction::Backward => Step::Previous,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn travel_sets_the_direction() {
        let mut prefetcher = Prefetcher::default();
        assert_eq!(prefetcher.direction(), Direction::Forward, "initially");
        for (step, expected) in [
            (Step::Next, Direction::Forward),
            (Step::Previous, Direction::Backward),
            (Step::Refresh, Direction::Backward),
            (Step::Next, Direction::Forward),
            (Step::Last, Direction::Backward),
            (Step::First, Direction::Forward),
        ] {
            prefetcher.stepped(1, step);
            assert_eq!(prefetcher.direction(), expected, "after {step:?}");
        }
        prefetcher.stepped(1, Step::Previous);
        prefetcher.opened(2);
        assert_eq!(prefetcher.direction(), Direction::Forward, "a new table");
    }

    #[test]
    fn a_failure_suppresses_only_that_table_until_it_is_reopened_or_refreshed() {
        let mut prefetcher = Prefetcher::default();
        prefetcher.failed(1);
        assert_eq!(prefetcher.suppressed, Some(1));
        prefetcher.stepped(1, Step::Next);
        assert_eq!(prefetcher.suppressed, Some(1), "a step lifted it");
        prefetcher.opened(2);
        assert_eq!(prefetcher.suppressed, Some(1), "another table lifted it");
        prefetcher.stepped(1, Step::Refresh);
        assert_eq!(prefetcher.suppressed, None);
        prefetcher.failed(1);
        prefetcher.opened(1);
        assert_eq!(prefetcher.suppressed, None);
    }
}
