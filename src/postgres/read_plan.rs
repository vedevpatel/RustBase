//! How a page read goes about its request (P2.1b.1, P2.1c.1): by keyset, by
//! OFFSET in the default view or in a view keyset cannot page, or not at
//! all, decided against the table's metadata as the read finds it. No
//! connection: `connection::TablePage::load` asks for a plan before each
//! flight, and again when the flight finds the metadata changed.

use std::sync::Arc;

use super::connection::{ReadError, ReadKind};
use super::filter::FilterSql;
use super::keyset::{
    Ineligible, PageAsk, Reset, Seek, Selection, Target, ViewError, ViewRequest, ViewSpec,
};
use super::metadata::TableMeta;

/// How a read goes about its request, decided against the table's current
/// metadata.
pub(super) enum Plan {
    /// By position: the default view, or a view of a table keyset cannot
    /// page (`view`, with its filter and order).
    Offset {
        offset: usize,
        view: Option<OffsetView>,
    },
    Keyset {
        view: Arc<ViewSpec>,
        seek: Seek,
    },
}

/// A view read by OFFSET (P2.1c.1): a table keyset cannot page keeps the
/// filter and the ordering asked for, wherever it can.
pub(super) struct OffsetView {
    pub filter: Option<FilterSql>,
    pub order: Option<String>,
    /// The order is total (the key ends it), so pages by position are
    /// stable; otherwise the view has one page.
    pub ordered: bool,
}

impl OffsetView {
    /// `request` read by OFFSET from a table with `meta`; `None` for the
    /// default view, which reads as it always has.
    fn of(meta: &TableMeta, request: &ViewRequest) -> Result<Option<Self>, ReadError> {
        let selection = Selection::new(meta, request).map_err(|error| invalid_view(error, meta))?;
        if selection.is_default() {
            return Ok(None);
        }
        let (order, ordered) = selection.offset_order(meta);
        Ok(Some(Self {
            filter: selection.filter,
            order,
            ordered,
        }))
    }
}

/// A view the table cannot serve now; nothing was sent for it.
fn invalid_view(error: ViewError, meta: &TableMeta) -> ReadError {
    ReadError {
        message: error.message(meta),
        reconnect: false,
        kind: ReadKind::InvalidView,
    }
}

impl Plan {
    /// `ask` against `meta`, as read on connection `connection`. Notes in
    /// `reset` why the read cannot do what was asked: a cursor from another
    /// view, or a table that can no longer be paged by keyset. A view the
    /// table cannot serve (a filter or sort on a column gone, retyped or of
    /// the wrong type) is refused, and so is a read by position in a view
    /// keyset pages.
    pub fn decide(
        connection: u64,
        meta: &Arc<TableMeta>,
        ask: &PageAsk,
        reset: &mut Option<Reset>,
    ) -> Result<Self, ReadError> {
        if !ask.matches_meta(meta) {
            return Err(ReadError::columns_changed());
        }
        let seek = match &ask.target {
            Target::Offset(offset) => {
                let view = OffsetView::of(meta, &ask.view)?;
                if view.is_some() && ViewSpec::resolve(connection, meta, &ask.view).is_ok() {
                    return Err(ReadError::position_refused());
                }
                return Ok(Self::Offset {
                    offset: *offset,
                    view,
                });
            }
            Target::Open => None,
            Target::Keyset(seek) => Some(seek),
        };
        if let Some(cursor) = seek.and_then(Seek::cursor) {
            if cursor.view().accepts(connection, meta, &ask.view) {
                return Ok(Self::Keyset {
                    view: cursor.view().clone(),
                    seek: seek.expect("a cursor has a seek").clone(),
                });
            }
            *reset = Some(Reset::ViewChanged);
        }
        match ViewSpec::resolve(connection, meta, &ask.view) {
            Ok(view) => Ok(Self::Keyset {
                view: Arc::new(view),
                seek: match seek {
                    Some(Seek::Last) if reset.is_none() => Seek::Last,
                    _ => Seek::First,
                },
            }),
            Err(Ineligible::Invalid(error)) => Err(invalid_view(error, meta)),
            Err(why) => {
                if seek.is_some() {
                    *reset = Some(Reset::Fallback(why));
                }
                Ok(Self::Offset {
                    offset: 0,
                    view: OffsetView::of(meta, &ask.view)?,
                })
            }
        }
    }
}
