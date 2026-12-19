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

use super::super::connection::TablePage;
use super::super::keyset::{Cursor, KeysetPage, Landed, PageAsk, Reset, Seek, Target, ViewRequest};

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
    /// The view the page was read for (its filter and ordering): every step
    /// from it asks for the same view. Taken from the page, never from the
    /// page before, so a page of a new view never steps in the old one.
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
        /// The cursors nearest the page's ends, with their rows' indexes
        /// (see `KeysetPage::front`): normally the first and last rows'.
        front: Option<(usize, Cursor)>,
        back: Option<(usize, Cursor)>,
        before: bool,
        after: bool,
        position: Option<usize>,
    },
}

impl Paging {
    /// The state after `page` arrived, read from `previous` (the page on
    /// screen before, for the same table and view; `None` when the table
    /// was just opened).
    #[cfg(test)]
    pub fn after_read(previous: Option<&Paging>, page: &TablePage) -> Self {
        Self::after_read_as(previous, page, None)
    }

    /// [`Self::after_read`], for a page the cache found under a key next to
    /// the one it was read by (P2.1b.2's adjacency): `landed` is what a read
    /// of that key would have reported, so the place is counted the same.
    pub fn after_read_as(
        previous: Option<&Paging>,
        page: &TablePage,
        landed: Option<Landed>,
    ) -> Self {
        // A page of another view starts its own count: nothing of the
        // previous view's place carries over.
        let previous = previous.filter(|paging| paging.view == page.view);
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
                let position = position(previous, landed.unwrap_or(keyset.landed), keyset, rows);
                Mode::Keyset {
                    front: keyset.front.clone(),
                    back: keyset.back.clone(),
                    before: keyset.before,
                    after: keyset.after,
                    position,
                }
            }
        };
        Self {
            view: page.view.clone(),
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

    /// Said above the grid: why the last read was reset, or what this page
    /// cannot do because its rows' sort values are too large for cursors.
    pub fn note(&self) -> Option<&'static str> {
        self.note.or_else(|| {
            let Mode::Keyset { before, after, .. } = self.mode else {
                return None;
            };
            let stuck = (self.rows > 0 && !self.can(Step::Refresh))
                || (before && !self.can(Step::Previous))
                || (after && !self.can(Step::Next));
            stuck.then_some(
                "The rows at this page's edges have sort values over 8 KiB, too large to mark \
                 its place, so it cannot be refreshed or left from here. First and Last still \
                 work.",
            )
        })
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
            // Refresh keeps the page where it is, anchored at its first row;
            // when that row has no cursor (over 8 KiB), at its last, reading
            // as many rows as the page has. With neither, it is not offered:
            // a read by position could land on another page.
            (Mode::Keyset { front, back, .. }, Step::Refresh) => {
                let last = self.rows.saturating_sub(1);
                match (front, back) {
                    (None, None) if self.rows == 0 => Target::Keyset(Seek::First),
                    (Some((0, cursor)), _) => Target::Keyset(Seek::AtOrAfter(cursor.clone())),
                    (_, Some((index, cursor))) if *index == last => {
                        let mut ask = PageAsk::new(
                            Target::Keyset(Seek::AtOrBefore(cursor.clone())),
                            self.view.clone(),
                        );
                        ask.rows = Some(self.rows);
                        return Some(ask);
                    }
                    _ => return None,
                }
            }
            // Next and Previous go from the cursor nearest that edge, passing
            // over the page's rows beyond it: at most a page, at any depth,
            // and the page they reach has cursors of its own.
            (
                Mode::Keyset {
                    back: Some((index, cursor)),
                    after: true,
                    ..
                },
                Step::Next,
            ) => {
                let skip = self.rows.saturating_sub(1) - index;
                Target::Keyset(if skip == 0 {
                    Seek::After(cursor.clone())
                } else {
                    Seek::AfterSkipping(cursor.clone(), skip)
                })
            }
            (
                Mode::Keyset {
                    front: Some((index, cursor)),
                    before: true,
                    ..
                },
                Step::Previous,
            ) => Target::Keyset(if *index == 0 {
                Seek::Before(cursor.clone())
            } else {
                Seek::BeforeSkipping(cursor.clone(), *index)
            }),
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
fn position(
    previous: Option<&Paging>,
    landed: Landed,
    keyset: &KeysetPage,
    rows: usize,
) -> Option<usize> {
    if !keyset.before {
        return Some(0);
    }
    let (before, before_rows) = match previous {
        Some(paging) => (paging.position(), paging.rows),
        None => (None, 0),
    };
    match landed {
        Landed::First => Some(0),
        Landed::Last => None,
        Landed::After => before.map(|position| position + before_rows),
        Landed::AtOrAfter => before,
        Landed::Before => before.and_then(|position| position.checked_sub(rows)),
        // Refresh from the last row: the page still ends where it did.
        Landed::AtOrBefore => {
            before.and_then(|position| (position + before_rows).checked_sub(rows))
        }
    }
}
