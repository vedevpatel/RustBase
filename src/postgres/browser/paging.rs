//! Where the reader is in the open table, and what each navigation step
//! asks for (P2.1b.1). No rendering and no connection: the pane turns a
//! [`Step`] into a [`PageAsk`] here, sends it, and builds the next
//! [`Paging`] from the page that comes back.
//!
//! A keyset page knows its neighbours by its first and last rows' cursors.
//! Its place in the table (the number of its first row) is known only when
//! the reader got there from the first page, one page at a time: First
//! starts at row 1, Next adds the rows of the page left, Previous takes off
//! the rows of the page arrived at, and a read that reaches the start puts
//! it back at row 1. After Last it is unknown, and rows are not numbered:
//! nothing counts the table. Under concurrent inserts and deletes a known
//! place is the count of rows paged past, as they were when each page was
//! read, not a live position.

use crate::grid::{GridSource as _, thousands};

use super::super::connection::{MAX_PREVIEW_ROWS, TablePage};
use super::super::keyset::{Cursor, KeysetPage, Landed, PageAsk, Reset, Seek, Target, ViewRequest};
use super::super::value::CursorProblem;

/// A navigation the user can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    First,
    Previous,
    Next,
    Last,
    /// The same page again, anchored at its first row.
    Refresh,
}

/// The navigation state of the page on screen.
pub(in crate::postgres) struct Paging {
    /// The view the pages belong to. P2.1b.1 has no sort or filter
    /// controls, so this is always the default: primary key order.
    view: ViewRequest,
    rows: usize,
    mode: Mode,
    /// Said above the grid when the last read was reset; see [`Reset`].
    note: Option<&'static str>,
}

enum Mode {
    /// The bounded OFFSET preview: keyless tables, and tables whose rows
    /// cannot be identified or ordered by keyset (see `keyset::Ineligible`).
    Offset {
        offset: usize,
        limit: usize,
        has_more: bool,
        ordered: bool,
        preview_limit_reached: bool,
        /// The table could be paged by keyset (a fallback page from an
        /// oversized cursor): First and Last go back to keyset.
        keyset_capable: bool,
    },
    Keyset {
        first: Option<Result<Cursor, CursorProblem>>,
        last: Option<Result<Cursor, CursorProblem>>,
        before: bool,
        after: bool,
        position: Option<usize>,
        landed: Landed,
        limit: usize,
    },
}

impl Paging {
    /// The state after `page` arrived, read from `previous` (the page on
    /// screen before, for the same table and view; `None` when the table
    /// was just opened).
    pub fn after_read(previous: Option<&Paging>, page: &TablePage) -> Self {
        let rows = page.row_count();
        let note = page.reset.map(|reset| match reset {
            Reset::ViewChanged => {
                "The table changed since the last page was read, so it was read again from its \
                 first page."
            }
            Reset::Fallback(_) => {
                "This table can no longer be paged by its key, so it shows its first rows by \
                 position, up to 10,000."
            }
        });
        let mode = match &page.keyset {
            None => Mode::Offset {
                offset: page.offset,
                limit: page.limit,
                has_more: page.has_more,
                ordered: page.ordered,
                preview_limit_reached: page.preview_limit_reached,
                keyset_capable: page.keyset_capable(),
            },
            Some(keyset) => {
                let position = position(previous, keyset, rows);
                Mode::Keyset {
                    first: keyset.first.clone(),
                    last: keyset.last.clone(),
                    before: keyset.before,
                    after: keyset.after,
                    position,
                    landed: keyset.landed,
                    limit: page.limit,
                }
            }
        };
        Self {
            view: previous.map(|p| p.view.clone()).unwrap_or_default(),
            rows,
            mode,
            note,
        }
    }

    /// Rows on the page.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// The first row's place in the table, from 0, when it is known.
    pub fn position(&self) -> Option<usize> {
        match self.mode {
            Mode::Offset { offset, .. } => Some(offset),
            Mode::Keyset { position, .. } => position,
        }
    }

    /// The rows come in a stable order, so moving between pages means
    /// something. An unordered (keyless) preview has one page.
    pub fn paged(&self) -> bool {
        match self.mode {
            Mode::Offset { ordered, .. } => ordered,
            Mode::Keyset { .. } => true,
        }
    }

    /// First and Last are offered: the table can be paged by keyset.
    pub fn has_ends(&self) -> bool {
        match self.mode {
            Mode::Offset { keyset_capable, .. } => keyset_capable,
            Mode::Keyset { .. } => true,
        }
    }

    pub fn preview_limit_reached(&self) -> bool {
        matches!(
            self.mode,
            Mode::Offset {
                preview_limit_reached: true,
                ..
            }
        )
    }

    pub fn note(&self) -> Option<&'static str> {
        self.note
    }

    /// Whether the page is the first one: an empty table, or no rows before.
    pub fn at_start(&self) -> bool {
        match self.mode {
            Mode::Offset { offset, .. } => offset == 0,
            Mode::Keyset { before, .. } => !before,
        }
    }

    /// Whether nothing follows the page.
    pub fn at_end(&self) -> bool {
        match self.mode {
            Mode::Offset { has_more, .. } => !has_more,
            Mode::Keyset { after, .. } => !after,
        }
    }

    /// The status line's description of the rows on screen. No count of
    /// the table is ever claimed: only what was read.
    pub fn label(&self) -> String {
        let rows = self.rows;
        match self.mode {
            _ if rows == 0 => "No visible rows".into(),
            Mode::Offset { ordered: false, .. } => {
                format!("Rows 1–{} · unordered preview", thousands(rows))
            }
            Mode::Offset { offset, .. }
            | Mode::Keyset {
                position: Some(offset),
                ..
            } => format!(
                "Rows {}–{}",
                thousands(offset + 1),
                thousands(offset + rows)
            ),
            Mode::Keyset { after: false, .. } => format!("Last {} rows", thousands(rows)),
            Mode::Keyset { .. } => format!("{} rows", thousands(rows)),
        }
    }

    /// Whether `step` would read anything.
    pub fn can(&self, step: Step) -> bool {
        self.ask(step).is_some()
    }

    /// The read `step` asks for, or `None` when there is nowhere to go.
    pub fn ask(&self, step: Step) -> Option<PageAsk> {
        let target = match (&self.mode, step) {
            (
                Mode::Offset {
                    keyset_capable: true,
                    ..
                },
                Step::First,
            ) => Target::Keyset(Seek::First),
            (
                Mode::Offset {
                    keyset_capable: true,
                    ..
                },
                Step::Last,
            ) => Target::Keyset(Seek::Last),
            (
                Mode::Offset {
                    ordered: true,
                    offset,
                    ..
                },
                Step::First,
            ) if *offset > 0 => Target::Offset(0),
            (Mode::Offset { .. }, Step::First | Step::Last) => return None,
            (Mode::Offset { offset, .. }, Step::Refresh) => Target::Offset(*offset),
            (
                Mode::Offset {
                    offset,
                    limit,
                    ordered: true,
                    ..
                },
                Step::Previous,
            ) if *offset > 0 => Target::Offset(offset.saturating_sub(*limit)),
            (
                Mode::Offset {
                    offset,
                    limit,
                    has_more: true,
                    ..
                },
                Step::Next,
            ) => Target::Offset(offset + limit),
            (Mode::Offset { .. }, _) => return None,

            (Mode::Keyset { .. }, Step::First) => Target::Keyset(Seek::First),
            (Mode::Keyset { .. }, Step::Last) => Target::Keyset(Seek::Last),
            (
                Mode::Keyset {
                    first,
                    landed,
                    position,
                    ..
                },
                Step::Refresh,
            ) => match first {
                Some(Ok(cursor)) => Target::Keyset(Seek::AtOrAfter(cursor.clone())),
                // An empty table: read it again from the start.
                None => Target::Keyset(Seek::First),
                // No cursor for the first row (over 8 KiB): by position
                // when it is known, else from the end it was reached from.
                Some(Err(_)) => match position {
                    Some(position) => Target::Offset(*position),
                    None if *landed == Landed::Last => Target::Keyset(Seek::Last),
                    None => Target::Keyset(Seek::First),
                },
            },
            (
                Mode::Keyset {
                    last,
                    after: true,
                    position,
                    ..
                },
                Step::Next,
            ) => match last {
                Some(Ok(cursor)) => Target::Keyset(Seek::After(cursor.clone())),
                // The boundary row's sort values are over 8 KiB: they are
                // never cut to fit, so the next page is found by position,
                // within the preview limit, or not at all.
                Some(Err(_)) => {
                    let next = (*position)? + self.rows;
                    if next >= MAX_PREVIEW_ROWS {
                        return None;
                    }
                    Target::Offset(next)
                }
                None => return None,
            },
            (
                Mode::Keyset {
                    first,
                    before: true,
                    position,
                    limit,
                    ..
                },
                Step::Previous,
            ) => match first {
                Some(Ok(cursor)) => Target::Keyset(Seek::Before(cursor.clone())),
                Some(Err(_)) => {
                    let position = (*position)?;
                    if position > MAX_PREVIEW_ROWS {
                        return None;
                    }
                    Target::Offset(position.saturating_sub(*limit))
                }
                None => return None,
            },
            (Mode::Keyset { .. }, Step::Next | Step::Previous) => return None,
        };
        Some(PageAsk::new(target, self.view.clone()))
    }

    /// What the work area says about a page that is empty: an empty table,
    /// or an OFFSET page past the end.
    pub fn empty_reason(&self) -> (&'static str, &'static str) {
        if self.at_start() {
            (
                "No rows in this table",
                "The read succeeded. There are no rows to display.",
            )
        } else {
            (
                "No rows on this page",
                "The read succeeded. Go back to see earlier rows.",
            )
        }
    }
}

/// The new page's place, from the page before and what the read did.
fn position(previous: Option<&Paging>, keyset: &KeysetPage, rows: usize) -> Option<usize> {
    if !keyset.before {
        return Some(0);
    }
    let (before, before_rows) = match previous {
        Some(paging) => (paging.position(), paging.rows),
        None => (None, 0),
    };
    match keyset.landed {
        Landed::First => Some(0),
        Landed::Last => None,
        Landed::After => before.map(|position| position + before_rows),
        Landed::AtOrAfter => before,
        Landed::Before => before.and_then(|position| position.checked_sub(rows)),
    }
}
