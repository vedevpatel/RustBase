//! Compile-time negative controls (P2.1d; cursors, P2.1b.1). Built only with one of the
//! `negative-control-*` features, each of which must fail to compile:
//! `scripts/check-negative-controls.sh` requires the errors below. They
//! show the type system keeps display previews from becoming keys or
//! values, so no code could ever pass one off as either. Two features,
//! because the compiler stops after type errors, before checking privacy.

#[cfg(feature = "negative-control-preview-as-key")]
mod preview_as_key {
    use crate::grid::Cell;
    use crate::postgres::value::TypedText;

    /// E0308: there is no conversion from a cell to typed text.
    pub(in crate::postgres) fn preview_into_typed_text(cell: Cell) -> TypedText {
        TypedText::from(cell)
    }

    /// E0624: typed text is made only from the server's rows, inside `value`.
    pub(in crate::postgres) fn preview_text_as_server_text(cell: &Cell) -> TypedText {
        TypedText::from_server(25, &cell.raw())
    }

    /// E0624: a keyset cursor (P2.1b.1) is made only from a server row.
    pub(in crate::postgres) fn preview_as_cursor(
        cell: &Cell,
    ) -> crate::postgres::value::CursorValues {
        let text = cell.raw();
        crate::postgres::value::CursorValues::from_server(
            [(25, Some(&*text))].into_iter(),
            Some("0"),
        )
        .unwrap()
    }
}

#[cfg(feature = "negative-control-key-from-parts")]
mod key_from_parts {
    use crate::postgres::value::{RowKey, TypedText};

    /// E0451: a key is assembled only inside `value`, from a page's keys.
    pub(in crate::postgres) fn key_from_previews(parts: Vec<TypedText>) -> RowKey {
        RowKey {
            parts: parts.into(),
        }
    }
}
