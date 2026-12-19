//! What a click on a column header, and the sort popover, ask for
//! (P2.1c.2). No rendering and no connection: the key lists in, the key
//! list out, so every rule here is tested without a window.
//!
//! **Header click.** A plain click makes the column the only sort: ascending,
//! then descending, then none. A shift-click keeps the other sorts: it adds
//! the column last, turns it descending, then removes it. NULLs follow the
//! direction (PostgreSQL's default: last when ascending, first when
//! descending) until a person places them; a placement they chose stays when
//! the direction turns.
//!
//! The primary key's tie-breakers are never listed here. The engine appends
//! them to every read (`keyset::Selection`), so a sort is a few keys a person
//! chose, however many columns the key has.

use crate::grid::SortMark;

use super::super::keyset::{MAX_SORT_KEYS, SortKey};
use super::super::metadata::TableMeta;

/// Why a sort cannot be changed as asked. Says what to do instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SortNote {
    /// The column's type has no order the keyset engine can page by.
    Unorderable { column: String, type_name: String },
    /// Every sort slot is taken.
    TooMany,
}

impl SortNote {
    pub fn message(&self) -> String {
        match self {
            Self::Unorderable { column, type_name } => {
                format!("Column \"{column}\" ({type_name}) cannot be sorted.")
            }
            Self::TooMany => format!(
                "A view can sort by at most {MAX_SORT_KEYS} columns. Remove one to add another."
            ),
        }
    }
}

/// `key` turned to `descending`. NULLs follow the direction unless the key
/// places them against it, which a person chose and keeps.
pub fn turned(key: SortKey, descending: bool) -> SortKey {
    let placed_by_hand = key.nulls_first != key.descending;
    let turned = if descending {
        SortKey::descending(key.attnum)
    } else {
        SortKey::ascending(key.attnum)
    };
    if placed_by_hand {
        turned.nulls_first(key.nulls_first)
    } else {
        turned
    }
}

/// The keys after a click on column `column` of `meta`'s header.
pub fn clicked(
    keys: &[SortKey],
    meta: &TableMeta,
    column: usize,
    shift: bool,
) -> Result<Vec<SortKey>, SortNote> {
    let target = &meta.columns[column];
    let at = keys.iter().position(|key| key.attnum == target.attnum);
    // Taking a column out is always allowed, even if its type has since
    // become unsortable.
    let removing = at.is_some_and(|at| keys[at].descending);
    if !target.orderable && !removing {
        return Err(SortNote::Unorderable {
            column: target.name.clone(),
            type_name: target.type_name.clone(),
        });
    }
    let mut next = Vec::with_capacity(keys.len() + 1);
    match (shift, at) {
        (false, None) => next.push(SortKey::ascending(target.attnum)),
        (false, Some(at)) if !keys[at].descending => next.push(turned(keys[at], true)),
        (false, Some(_)) => {}
        (true, None) => {
            if keys.len() >= MAX_SORT_KEYS {
                return Err(SortNote::TooMany);
            }
            next.extend_from_slice(keys);
            next.push(SortKey::ascending(target.attnum));
        }
        (true, Some(at)) => {
            next.extend_from_slice(keys);
            if next[at].descending {
                next.remove(at);
            } else {
                next[at] = turned(next[at], true);
            }
        }
    }
    Ok(next)
}

/// Where column `attnum` stands in `keys`.
pub fn mark(keys: &[SortKey], attnum: i16) -> Option<SortMark> {
    let at = keys.iter().position(|key| key.attnum == attnum)?;
    Some(SortMark {
        descending: keys[at].descending,
        priority: at + 1,
        of: keys.len(),
    })
}

pub fn default_order(primary_key_order: bool) -> &'static str {
    if primary_key_order {
        "Rows follow the primary key."
    } else {
        "Rows have no guaranteed order."
    }
}

/// What a screen reader hears after the sort changes.
pub fn announcement(keys: &[SortKey], meta: &TableMeta, ordered: bool) -> String {
    if keys.is_empty() {
        return format!("Sorting cleared. {}", default_order(ordered));
    }
    let parts: Vec<String> = keys
        .iter()
        .map(|key| {
            let name = meta
                .columns
                .iter()
                .find(|column| column.attnum == key.attnum)
                .map_or("a column removed since", |column| column.name.as_str());
            format!(
                "{name} {}",
                if key.descending {
                    "descending"
                } else {
                    "ascending"
                }
            )
        })
        .collect();
    format!("Sorted by {}.", parts.join(", then "))
}

/// The first column no key sorts by yet that can be sorted: what "add a
/// sort column" starts with.
pub fn next_free(keys: &[SortKey], meta: &TableMeta) -> Option<usize> {
    meta.columns
        .iter()
        .position(|column| column.orderable && !keys.iter().any(|key| key.attnum == column.attnum))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> TableMeta {
        TableMeta::for_test(&[
            ("id", "int4", 23, "N", Some(1), true, true),
            ("name", "text", 25, "S", None, false, true),
            ("doc", "json", 114, "U", None, false, false),
            ("total", "numeric", 1700, "N", None, false, true),
        ])
    }

    const ID: i16 = 1;
    const NAME: i16 = 2;
    const TOTAL: i16 = 4;

    #[test]
    fn a_plain_click_cycles_ascending_descending_none() {
        let meta = meta();
        let one = clicked(&[], &meta, 1, false).unwrap();
        assert_eq!(one, [SortKey::ascending(NAME)]);
        let two = clicked(&one, &meta, 1, false).unwrap();
        assert_eq!(two, [SortKey::descending(NAME)]);
        assert!(clicked(&two, &meta, 1, false).unwrap().is_empty());
    }

    #[test]
    fn a_plain_click_replaces_the_other_sorts() {
        let meta = meta();
        let keys = [SortKey::ascending(NAME), SortKey::descending(TOTAL)];
        assert_eq!(
            clicked(&keys, &meta, 0, false).unwrap(),
            [SortKey::ascending(ID)]
        );
        // On a column already in the sort it turns it and drops the rest.
        assert_eq!(
            clicked(&keys, &meta, 1, false).unwrap(),
            [SortKey::descending(NAME)]
        );
        // Clicking past descending clears everything, secondary sorts too.
        assert!(
            clicked(
                &[SortKey::descending(NAME), SortKey::ascending(ID)],
                &meta,
                1,
                false
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn a_shift_click_adds_turns_and_removes_one_column() {
        let meta = meta();
        let keys = vec![SortKey::ascending(NAME)];
        let added = clicked(&keys, &meta, 3, true).unwrap();
        assert_eq!(added, [SortKey::ascending(NAME), SortKey::ascending(TOTAL)]);
        let turned_key = clicked(&added, &meta, 3, true).unwrap();
        assert_eq!(
            turned_key,
            [SortKey::ascending(NAME), SortKey::descending(TOTAL)]
        );
        let removed = clicked(&turned_key, &meta, 3, true).unwrap();
        assert_eq!(removed, [SortKey::ascending(NAME)]);
        // Turning keeps the priority.
        let first = clicked(&added, &meta, 1, true).unwrap();
        assert_eq!(
            first,
            [SortKey::descending(NAME), SortKey::ascending(TOTAL)]
        );
    }

    #[test]
    fn a_shift_click_on_a_full_sort_is_refused() {
        let meta = meta();
        let keys: Vec<SortKey> = (0..MAX_SORT_KEYS as i16)
            .map(|n| SortKey::ascending(100 + n))
            .collect();
        assert_eq!(clicked(&keys, &meta, 0, true), Err(SortNote::TooMany));
    }

    #[test]
    fn a_column_without_an_order_is_refused_with_its_name() {
        let meta = meta();
        let note = clicked(&[], &meta, 2, false).unwrap_err();
        assert_eq!(note.message(), "Column \"doc\" (json) cannot be sorted.");
        assert!(clicked(&[], &meta, 2, true).is_err());
    }

    #[test]
    fn nulls_follow_the_direction_until_placed_by_hand() {
        let ascending = SortKey::ascending(NAME);
        let descending = turned(ascending, true);
        assert!(descending.nulls_first, "descending puts NULLs first");
        assert!(!turned(descending, false).nulls_first);
        // A person's placement stays through a turn.
        let by_hand = SortKey::ascending(NAME).nulls_first(true);
        assert!(turned(by_hand, true).nulls_first);
        let by_hand = SortKey::descending(NAME).nulls_first(false);
        assert!(!turned(by_hand, false).nulls_first);
    }

    #[test]
    fn places_and_announcements_name_direction_and_priority() {
        let meta = meta();
        let keys = [SortKey::ascending(NAME), SortKey::descending(TOTAL)];
        assert_eq!(mark(&keys, ID), None);
        assert_eq!(
            mark(&keys, TOTAL).unwrap().spoken(),
            "sorted descending, 2 of 2"
        );
        assert_eq!(mark(&keys[..1], NAME).unwrap().spoken(), "sorted ascending");
        assert_eq!(
            announcement(&keys, &meta, true),
            "Sorted by name ascending, then total descending."
        );
        assert_eq!(
            announcement(&[], &meta, true),
            "Sorting cleared. Rows follow the primary key."
        );
        assert_eq!(
            announcement(&[], &meta, false),
            "Sorting cleared. Rows have no guaranteed order."
        );
    }

    #[test]
    fn the_next_free_column_skips_sorted_and_unsortable_ones() {
        let meta = meta();
        assert_eq!(next_free(&[], &meta), Some(0));
        let keys = [SortKey::ascending(ID), SortKey::ascending(NAME)];
        assert_eq!(next_free(&keys, &meta), Some(3));
        let all = [
            SortKey::ascending(ID),
            SortKey::ascending(NAME),
            SortKey::ascending(TOTAL),
        ];
        assert_eq!(next_free(&all, &meta), None);
    }
}
