//! `--script catalog-fixture`: drives the table catalog through the real
//! window with real key events and checks what it holds, builds and does.
//!
//! No server is involved. A pane is given a synthetic catalog and told to
//! behave as if a session were live, so Enter can be seen to ask for the right
//! table; a second project keeps its saved list, which can only be read.
//! Run it in a `trace` build.

use super::*;
use crate::catalog::{Row, RowKey, synthetic};
use crate::postgres::PostgresPane;
use std::ops::Range;

const TABLES: usize = 1_000;
const SCHEMAS: usize = 12;
const BIG: usize = 10_000;

pub fn run_catalog(view: WeakEntity<RustBase>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture {
        view,
        window,
        stray: Default::default(),
    };
    cx.spawn(async move |cx| {
        match fixture.catalog(cx).await {
            Ok(()) => eprintln!(
                "catalog fixture: grouped list, search, keyboard, schemas, drawer, projects, cached list and 10,000 tables"
            ),
            Err(error) => {
                eprintln!("catalog fixture failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Whether a list built few enough rows to be virtualized: a screenful and
/// a little more, and far fewer than the list holds.
fn virtualized(built: &Range<usize>, rows: usize) -> bool {
    !built.is_empty() && built.len() <= 60 && built.len() * 10 < rows
}

impl Fixture {
    pub(super) fn pane_entity(
        &self,
        id: &str,
        cx: &mut AsyncApp,
    ) -> Result<Entity<PostgresPane>, String> {
        self.read(cx, |view, _, _| view.project_pane(id))?
            .ok_or_else(|| format!("project {id} has no pane"))
    }

    /// Reads one pane.
    pub(super) fn with_pane<T>(
        &self,
        id: &str,
        cx: &mut AsyncApp,
        read: impl FnOnce(&PostgresPane, &Window, &App) -> T,
    ) -> Result<T, String> {
        let pane = self.pane_entity(id, cx)?;
        cx.update_window(self.window, |_, window, cx| read(pane.read(cx), window, cx))
            .map_err(|_| "The window closed.".to_string())
    }

    /// Changes one pane.
    pub(super) fn change_pane<T>(
        &self,
        id: &str,
        cx: &mut AsyncApp,
        change: impl FnOnce(&mut PostgresPane, &mut Window, &mut Context<PostgresPane>) -> T,
    ) -> Result<T, String> {
        let pane = self.pane_entity(id, cx)?;
        cx.update_window(self.window, |_, window, cx| {
            pane.update(cx, |pane, cx| change(pane, window, cx))
        })
        .map_err(|_| "The window closed.".to_string())
    }

    /// A key as a person would press it, with the text it types if any.
    pub(super) fn press(&self, key: &'static str, cx: &mut AsyncApp) -> Result<(), String> {
        let keystroke = if key.chars().count() == 1 {
            Keystroke {
                modifiers: Modifiers::default(),
                key: key.to_owned(),
                key_char: Some(key.to_owned()),
            }
        } else {
            Keystroke::parse(key).map_err(|e| e.to_string())?
        };
        cx.update_window(self.window, |_, window, cx| {
            window.dispatch_keystroke(keystroke, cx);
        })
        .map_err(|_| "The window closed.".to_string())
    }

    pub(super) async fn type_text(&self, text: &str, cx: &mut AsyncApp) -> Result<(), String> {
        for c in text.chars() {
            let key = Keystroke {
                modifiers: Modifiers::default(),
                key: c.to_string(),
                key_char: Some(c.to_string()),
            };
            cx.update_window(self.window, |_, window, cx| {
                window.dispatch_keystroke(key, cx);
            })
            .map_err(|_| "The window closed.".to_string())?;
            self.frame(cx).await;
        }
        Ok(())
    }

    /// A key, then a frame to answer it.
    pub(super) async fn tap(&self, key: &'static str, cx: &mut AsyncApp) -> Result<(), String> {
        self.press(key, cx)?;
        self.frame(cx).await;
        Ok(())
    }

    async fn catalog(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let at = |what: &str| what.to_owned();
        self.frames(2, cx).await;
        self.resize(1280., 800., cx).await?;
        self.update(cx, |view, _, cx| view.open_switcher_fixture(cx))?;
        self.frames(2, cx).await;
        let ids: Vec<String> = self.read(cx, |view, _, cx| {
            view.workspace()
                .read(cx)
                .profiles()
                .iter()
                .map(|profile| profile.id.clone())
                .collect()
        })?;
        check(
            ids.len() >= 8,
            &at("the seed needs at least eight projects"),
        )?;
        let (a, b) = (ids[0].clone(), ids[1].clone());
        let shortcut = |key: &'static str| -> &'static str {
            match (cfg!(target_os = "macos"), key) {
                (true, "b") => "cmd-b",
                (false, "b") => "ctrl-b",
                (true, "k") => "cmd-k",
                (false, "k") => "ctrl-k",
                _ => unreachable!(),
            }
        };

        // --- A project with 1,000 readable tables, as a live session would give
        let tables = synthetic(TABLES, SCHEMAS);
        self.update(cx, |view, window, cx| {
            view.fixture_open_project(&a, window, cx);
        })?;
        self.frames(2, cx).await;
        self.change_pane(&a, cx, |pane, _, cx| {
            pane.fixture_install_catalog(&tables, true, cx)
        })?;
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        self.frames(3, cx).await;

        // The default list: schema headers and tables in one virtualized list.
        let (rows, groups, built) = self.with_pane(&a, cx, |pane, _, _| {
            let view = pane.fixture_view();
            (
                view.rows().len(),
                view.catalog().schema_count(),
                pane.fixture_built(),
            )
        })?;
        check(
            rows == TABLES + groups && groups > SCHEMAS,
            &at(&format!(
                "the list holds {rows} rows for {TABLES} tables in {groups} schemas"
            )),
        )?;
        check(
            virtualized(&built, rows),
            &at(&format!(
                "{rows} rows built {built:?}, not just those in view"
            )),
        )?;
        // The check can fail: a list that built everything is not virtualized.
        check(
            !virtualized(&(0..rows), rows),
            &at("the virtualization check cannot tell a full list from a windowed one"),
        )?;
        check(
            self.with_pane(&a, cx, |pane, _, _| pane.fixture_cached_note().is_none())?,
            &at("a live list must not carry a saved-list note"),
        )?;

        // --- `/` focuses the search, and is text inside any field -----------
        self.tap("/", cx).await?;
        let (in_search, value) = self.with_pane(&a, cx, |pane, window, cx| {
            (
                pane.fixture_search_focused(window, cx),
                pane.fixture_search_value(cx),
            )
        })?;
        check(in_search, &at("/ must focus the table search"))?;
        check(
            value.is_empty(),
            &at("/ must not be typed into the field it focuses"),
        )?;
        self.tap("/", cx).await?;
        let value = self.with_pane(&a, cx, |pane, _, cx| pane.fixture_search_value(cx))?;
        check(
            value == "/",
            &at(&format!("/ in the search field must type, found {value:?}")),
        )?;
        self.tap("backspace", cx).await?;
        // Normal editing is untouched: Left moves the caret, it does not collapse.
        self.type_text("abc", cx).await?;
        self.tap("left", cx).await?;
        self.type_text("X", cx).await?;
        let value = self.with_pane(&a, cx, |pane, _, cx| pane.fixture_search_value(cx))?;
        check(
            value == "abXc",
            &at(&format!(
                "Left in the search must move the caret, found {value:?}"
            )),
        )?;
        // The switcher's own field takes / as text too.
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        self.key(shortcut("k"), cx)?;
        self.frames(2, cx).await;
        self.tap("/", cx).await?;
        let switcher_text = self.read(cx, |view, _, cx| {
            view.switcher_panel()
                .map(|panel| panel.read(cx).input().read(cx).value().to_string())
        })?;
        check(
            switcher_text.as_deref() == Some("/"),
            &at(&format!(
                "/ in the switcher must type, found {switcher_text:?}"
            )),
        )?;
        self.key("escape", cx)?;
        self.frames(2, cx).await;
        self.change_pane(&a, cx, |pane, window, cx| pane.clear_search(window, cx))?;
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        self.frames(2, cx).await;

        // --- Search narrows the list, and Enter opens the table it shows -----
        self.tap("/", cx).await?;
        self.type_text("table_0012", cx).await?;
        let (matches, cursor, built, rows, expected) = self.with_pane(&a, cx, |pane, _, _| {
            let view = pane.fixture_view();
            let cursor = view.cursor_position();
            let expected = cursor.and_then(|at| match view.row(at)? {
                Row::Table { entry, .. } => {
                    let item = view.catalog().entry(entry);
                    Some((
                        view.catalog().schema(item.schema).name.to_string(),
                        item.name.to_string(),
                        item.source,
                    ))
                }
                Row::Schema { .. } => None,
            });
            (
                view.matches(),
                cursor,
                pane.fixture_built(),
                view.rows().len(),
                expected,
            )
        })?;
        check(
            matches == 10,
            &at(&format!(
                "table_0012 matches table_00120 to 00129, found {matches} (field {:?}, query {:?})",
                self.with_pane(&a, cx, |pane, _, cx| pane.fixture_search_value(cx))?,
                self.with_pane(&a, cx, |pane, _, _| pane.fixture_view().query().to_owned())?
            )),
        )?;
        check(
            built.end <= rows && cursor.is_some_and(|at| built.contains(&at)),
            &at("the highlighted result must be built and visible"),
        )?;
        let (schema, name, source) = expected.ok_or("no result is highlighted")?;
        check(
            tables[source as usize] == (schema.clone(), name.clone()),
            &at(&format!(
                "the highlight shows {schema}.{name} but its index {source} is {:?}",
                tables[source as usize]
            )),
        )?;
        check(
            name.starts_with("table_0012"),
            &at(&format!("the first result is {name}")),
        )?;
        // Negative control: a row position is not a table index.
        check(
            cursor.is_some_and(|at| at != source as usize),
            &at("the control needs a row position that differs from the table index"),
        )?;
        self.tap("enter", cx).await?;
        let opened = self.with_pane(&a, cx, |pane, _, _| pane.fixture_opened().to_vec())?;
        check(
            opened == [source],
            &at(&format!("Enter opened {opened:?}, not table {source}")),
        )?;

        // Navigation: arrows and Ctrl-N/P move over results, wrap, and stay built.
        let before = cursor.unwrap_or(0);
        for key in ["down", "ctrl-n"] {
            self.tap(key, cx).await?;
        }
        let after = self.with_pane(&a, cx, |pane, _, _| pane.fixture_view().cursor_position())?;
        check(
            after.is_some_and(|at| at > before),
            &at("Down and Ctrl-N must move the highlight down"),
        )?;
        for key in ["up", "ctrl-p"] {
            self.tap(key, cx).await?;
        }
        let back = self.with_pane(&a, cx, |pane, _, _| pane.fixture_view().cursor_position())?;
        check(
            back == Some(before),
            &at("Up and Ctrl-P must move the highlight back up"),
        )?;
        self.tap("up", cx).await?;
        let (wrapped, last) = self.with_pane(&a, cx, |pane, _, _| {
            let view = pane.fixture_view();
            (view.cursor_position(), view.rows().len())
        })?;
        check(
            wrapped.is_some_and(|at| at + 1 == last),
            &at("Up from the first result must wrap to the last"),
        )?;
        self.frames(2, cx).await;
        let built = self.with_pane(&a, cx, |pane, _, _| pane.fixture_built())?;
        check(
            wrapped.is_some_and(|at| built.contains(&at)),
            &at("a wrapped highlight must be scrolled into view"),
        )?;

        // --- Escape: clear first, then let go --------------------------------
        self.tap("escape", cx).await?;
        let (value, searching, in_sidebar) = self.with_pane(&a, cx, |pane, window, cx| {
            (
                pane.fixture_search_value(cx),
                pane.fixture_view().searching(),
                pane.fixture_sidebar_focused(window, cx),
            )
        })?;
        check(
            value.is_empty() && !searching,
            &at("the first Escape must clear the search"),
        )?;
        check(
            in_sidebar,
            &at("the first Escape must leave focus in the sidebar"),
        )?;
        self.tap("escape", cx).await?;
        let (in_sidebar, window_focus) = (
            self.with_pane(&a, cx, |pane, window, cx| {
                pane.fixture_sidebar_focused(window, cx)
            })?,
            self.read(cx, |view, window, _| view.focus.is_focused(window))?,
        );
        check(
            !in_sidebar && window_focus,
            &at("the second Escape must give focus back to where / found it"),
        )?;

        // --- Schemas: collapse and expand from the keyboard -------------------
        self.change_pane(&a, cx, |pane, window, cx| {
            pane.fixture_clear_highlight();
            pane.fixture_focus_list(window, cx)
        })?;
        self.tap("down", cx).await?;
        let (group, rows_open) = self.with_pane(&a, cx, |pane, _, _| {
            let view = pane.fixture_view();
            (view.cursor_schema(), view.rows().len())
        })?;
        let group = group.ok_or("Down from nothing must land on the first schema")?;
        self.tap("left", cx).await?;
        let rows_closed = self.with_pane(&a, cx, |pane, _, _| pane.fixture_view().rows().len())?;
        check(
            rows_closed < rows_open,
            &at("Left on a schema header must collapse it"),
        )?;
        self.tap("right", cx).await?;
        check(
            self.with_pane(&a, cx, |pane, _, _| pane.fixture_view().rows().len())? == rows_open,
            &at("Right on a schema header must expand it"),
        )?;
        self.tap("enter", cx).await?;
        check(
            self.with_pane(&a, cx, |pane, _, _| !pane.fixture_view().is_expanded(group))?,
            &at("Enter on a schema header must toggle it"),
        )?;
        check(
            self.with_pane(&a, cx, |pane, _, _| pane.fixture_opened().len())? == 1,
            &at("a schema header must never open a table"),
        )?;

        // --- Projects keep their own schemas and share no search --------------
        self.change_pane(&a, cx, |pane, window, cx| {
            pane.fixture_search("table_001", window, cx)
        })?;
        check(
            self.with_pane(&a, cx, |pane, _, _| pane.fixture_view().searching())?,
            &at("the control needs a search in progress before switching"),
        )?;
        self.update(cx, |view, window, cx| {
            view.fixture_open_project(&b, window, cx);
        })?;
        self.frames(3, cx).await;
        let (a_value, a_searching, b_value, b_searching, b_rows, b_note) = self
            .read(cx, |view, _, cx| {
                let a = view.project_pane_for(&a).map(|pane| {
                    let pane = pane.read(cx);
                    (
                        pane.fixture_search_value(cx),
                        pane.fixture_view().searching(),
                    )
                });
                let b = view.project_pane_for(&b).map(|pane| {
                    let pane = pane.read(cx);
                    (
                        pane.fixture_search_value(cx),
                        pane.fixture_view().searching(),
                        pane.fixture_view().rows().len(),
                        pane.fixture_cached_note(),
                    )
                });
                (a, b)
            })
            .map(|(a, b)| {
                let (a_value, a_searching) = a.unwrap_or_default();
                let (b_value, b_searching, b_rows, b_note) = b.unwrap_or_default();
                (a_value, a_searching, b_value, b_searching, b_rows, b_note)
            })?;
        check(
            a_value.is_empty() && !a_searching,
            &at("a project's search must be cleared when the project is left"),
        )?;
        check(
            b_value.is_empty() && !b_searching && b_rows > 0,
            &at("the next project must show its own, unfiltered list"),
        )?;
        check(
            b_note.is_some(),
            &at("a saved list must say it is saved, so it is not taken for a live one"),
        )?;
        // A saved list is readable and searchable, never openable.
        self.tap("/", cx).await?;
        self.type_text("table_00", cx).await?;
        self.tap("enter", cx).await?;
        let (b_matches, b_opened) = self.with_pane(&b, cx, |pane, _, _| {
            (pane.fixture_view().matches(), pane.fixture_opened().len())
        })?;
        check(b_matches > 0, &at("a saved list must be searchable"))?;
        check(
            b_opened == 0,
            &at("Enter on a saved list must not open anything"),
        )?;
        // The first project is as it was left: its schema still collapsed.
        self.change_pane(&b, cx, |pane, window, cx| pane.clear_search(window, cx))?;
        self.update(cx, |view, window, cx| {
            view.fixture_open_project(&a, window, cx);
        })?;
        self.frames(3, cx).await;
        check(
            self.with_pane(&a, cx, |pane, _, _| !pane.fixture_view().is_expanded(group))?,
            &at("a project's collapsed schemas must survive switching away and back"),
        )?;
        check(
            self.with_pane(&a, cx, |pane, _, _| pane.fixture_cached_note().is_none())?,
            &at("the live list must not carry a saved-list note"),
        )?;

        // --- A refreshed catalog while searching ------------------------------
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        self.tap("/", cx).await?;
        self.type_text("table_001", cx).await?;
        let before = self.with_pane(&a, cx, |pane, _, _| pane.fixture_view().matches())?;
        let mut refreshed = tables.clone();
        refreshed.truncate(150);
        refreshed.push(("brand_new".into(), "table_001_new".into()));
        // A refresh finishing for another project changes nothing here.
        self.change_pane(&b, cx, |pane, _, cx| {
            pane.fixture_install_catalog(&synthetic(30, 3), false, cx)
        })?;
        check(
            self.with_pane(&a, cx, |pane, _, _| pane.fixture_view().matches())? == before,
            &at("another project's catalog must not change this project's results"),
        )?;
        self.change_pane(&a, cx, |pane, _, cx| {
            pane.fixture_install_catalog(&refreshed, true, cx)
        })?;
        self.frames(2, cx).await;
        let (value, still_searching, now_matches, focused, cursor_ok) =
            self.with_pane(&a, cx, |pane, window, cx| {
                let view = pane.fixture_view();
                (
                    pane.fixture_search_value(cx),
                    view.searching(),
                    view.matches(),
                    pane.fixture_search_focused(window, cx),
                    view.cursor_position().is_some(),
                )
            })?;
        check(
            value == "table_001" && still_searching,
            &at("a refreshed catalog must keep the query"),
        )?;
        check(
            // 100..150 hold 48 tables named table_001xx (100 and 101 are users
            // and orders), and the new one makes 49.
            before == 96 && now_matches == 49,
            &at(&format!(
                "results must follow the new catalog: {before} before, {now_matches} after"
            )),
        )?;
        check(
            focused,
            &at("a catalog arriving must not take focus from the search"),
        )?;
        check(
            cursor_ok,
            &at("the highlight must land on a result after a refresh"),
        )?;
        self.change_pane(&a, cx, |pane, window, cx| pane.clear_search(window, cx))?;
        self.change_pane(&a, cx, |pane, _, cx| {
            pane.fixture_install_catalog(&tables, true, cx)
        })?;

        // --- A table beyond the first 500, found and opened -------------------
        self.change_pane(&a, cx, |pane, window, cx| {
            pane.fixture_search("table_00777", window, cx)
        })?;
        self.frames(2, cx).await;
        self.tap("enter", cx).await?;
        let opened = self.with_pane(&a, cx, |pane, _, _| pane.fixture_opened().to_vec())?;
        check(
            opened.last() == Some(&777),
            &at(&format!("table 777 must open as 777, found {opened:?}")),
        )?;
        self.change_pane(&a, cx, |pane, window, cx| pane.clear_search(window, cx))?;
        // And by browsing: scroll to it and find its row built.
        self.change_pane(&a, cx, |pane, _, cx| pane.scroll_cached_to(902, cx))?;
        self.frames(3, cx).await;
        let (row, built) = self.with_pane(&a, cx, |pane, _, _| {
            (pane.cached_row_of(902), pane.fixture_built())
        })?;
        check(
            row.is_some_and(|row| built.contains(&row) && built.len() <= 60),
            &at(&format!("table 902 (row {row:?}) was not built: {built:?}")),
        )?;

        // --- Responsive drawer ------------------------------------------------
        self.resize(900., 600., cx).await?;
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        self.tap("/", cx).await?;
        check(
            self.read(cx, |view, window, cx| {
                view.shell.sidebar.drawer(view.shell.mode)
                    && view.sidebar_focus.contains_focused(window, cx)
            })?,
            &at("/ must open the drawer and focus the search in it"),
        )?;
        self.type_text("table_00555", cx).await?;
        self.tap("enter", cx).await?;
        self.frames(2, cx).await;
        let (opened, drawer, window_focus) = (
            self.with_pane(&a, cx, |pane, _, _| pane.fixture_opened().to_vec())?,
            self.read(cx, |view, _, _| view.shell.sidebar.drawer(view.shell.mode))?,
            self.read(cx, |view, window, _| view.focus.is_focused(window))?,
        );
        check(
            opened.last() == Some(&555),
            &at(&format!("the drawer opened {opened:?}, not table 555")),
        )?;
        check(!drawer, &at("choosing a table must close the drawer"))?;
        check(
            window_focus,
            &at("choosing a table from the drawer must leave focus on the window"),
        )?;
        self.tap("/", cx).await?;
        self.type_text("zzz", cx).await?;
        let empty = self.with_pane(&a, cx, |pane, _, _| {
            let view = pane.fixture_view();
            (view.rows().is_empty(), view.summary())
        })?;
        check(
            empty.0 && empty.1.starts_with("No tables match"),
            &at("a search with no match must say so"),
        )?;
        self.tap("escape", cx).await?;
        check(
            self.read(cx, |view, _, _| view.shell.sidebar.drawer(view.shell.mode))?,
            &at("the first Escape clears the search and keeps the drawer"),
        )?;
        self.tap("escape", cx).await?;
        let (drawer, window_focus) = (
            self.read(cx, |view, _, _| view.shell.sidebar.drawer(view.shell.mode))?,
            self.read(cx, |view, window, _| view.focus.is_focused(window))?,
        );
        check(
            !drawer && window_focus,
            &at("the second Escape must close the drawer and restore focus"),
        )?;
        self.update(cx, |view, window, cx| view.close_drawer(window, cx))?;
        self.resize(1280., 800., cx).await?;

        // --- Ten thousand tables: the same few rows ---------------------------
        let big = synthetic(BIG, 40);
        self.change_pane(&a, cx, |pane, _, cx| {
            pane.fixture_install_catalog(&big, true, cx)
        })?;
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        self.frames(3, cx).await;
        let (rows, built) = self.with_pane(&a, cx, |pane, _, _| {
            (pane.fixture_view().rows().len(), pane.fixture_built())
        })?;
        check(
            // One schema is still collapsed from before: its tables are not rows.
            rows > BIG * 9 / 10 && virtualized(&built, rows),
            &at(&format!("{BIG} tables built {built:?} of {rows} rows")),
        )?;
        self.tap("/", cx).await?;
        self.type_text("table", cx).await?;
        let (rows, built) = self.with_pane(&a, cx, |pane, _, _| {
            (pane.fixture_view().rows().len(), pane.fixture_built())
        })?;
        check(
            rows > 5_000 && virtualized(&built, rows),
            &at(&format!(
                "filtering must keep the list virtualized: {built:?} of {rows} rows"
            )),
        )?;
        for _ in 0..250 {
            self.press("down", cx)?;
        }
        self.frames(3, cx).await;
        let (at_row, built) = self.with_pane(&a, cx, |pane, _, _| {
            (pane.fixture_view().cursor_position(), pane.fixture_built())
        })?;
        check(
            at_row.is_some_and(|row| row > 200 && built.contains(&row)),
            &at(&format!(
                "after 250 Downs the highlight {at_row:?} is not in {built:?}"
            )),
        )?;
        let highlighted = self.with_pane(&a, cx, |pane, _, _| {
            let view = pane.fixture_view();
            view.cursor()
                .and_then(|key| match key {
                    RowKey::Table(entry) => Some(view.catalog().entry(entry).source),
                    RowKey::Schema(_) => None,
                })
                .unwrap_or(u32::MAX)
        })?;
        self.tap("enter", cx).await?;
        let opened = self.with_pane(&a, cx, |pane, _, _| pane.fixture_opened().to_vec())?;
        check(
            opened.last() == Some(&highlighted) && highlighted != u32::MAX,
            &at(&format!(
                "Enter opened {opened:?}, not the highlighted table {highlighted}"
            )),
        )?;
        self.tap("escape", cx).await?;
        self.tap("escape", cx).await?;

        // --- Eviction and account removal drop a project's panes ---------------
        for id in ids.iter().skip(2).take(5) {
            let id = id.clone();
            self.update(cx, |view, window, cx| {
                view.fixture_open_project(&id, window, cx);
            })?;
            self.frame(cx).await;
        }
        check(
            !self.read(cx, |view, _, _| view.has_project_pane(&a))?,
            &at("opening more projects than fit must close the oldest"),
        )?;
        let last = ids[6].clone();
        self.update(cx, |view, _, cx| {
            view.fixture_remove_projects(std::slice::from_ref(&last), cx)
        })?;
        self.frames(2, cx).await;
        check(
            !self.read(cx, |view, _, _| view.has_project_pane(&last))?,
            &at("removing an account must close its projects"),
        )?;
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        self.frames(2, cx).await;
        self.focus_ownership(&ids, cx).await
    }

    /// Opens project `id` with a small live catalog and a delivered page, so
    /// it has a grid to take focus.
    async fn open_with_grid(&self, id: &str, cx: &mut AsyncApp) -> Result<(), String> {
        let list = synthetic(30, 3);
        self.update(cx, |view, window, cx| {
            view.fixture_open_project(id, window, cx);
        })?;
        self.frames(2, cx).await;
        if self.with_pane(id, cx, |pane, _, cx| pane.fixture_grid_focus(cx).is_none())? {
            self.change_pane(id, cx, |pane, _, cx| {
                pane.fixture_install_catalog(&list, true, cx)
            })?;
            self.deliver(id, cx)?;
        }
        self.frames(2, cx).await;
        Ok(())
    }

    /// Gives focus to a handle of the scenario's own, standing for wherever
    /// focus was in a project (its grid, in the app). It is not drawn, so keys
    /// do not reach it; the scenario calls the window's methods directly.
    fn place_focus(&self, cx: &mut AsyncApp) -> Result<FocusHandle, String> {
        self.update(cx, |_, window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            handle
        })
    }

    fn holds_focus(&self, handle: &FocusHandle, cx: &mut AsyncApp) -> Result<bool, String> {
        self.read(cx, |_, window, _| handle.is_focused(window))
    }

    /// What `/` does, called directly: a key reaches it only from a drawn
    /// element.
    fn slash(&self, cx: &mut AsyncApp) -> Result<(), String> {
        self.update(cx, |view, window, cx| view.focus_catalog_search(window, cx))
    }

    fn click_search(&self, id: &str, cx: &mut AsyncApp) -> Result<(), String> {
        self.change_pane(id, cx, |pane, window, cx| pane.focus_search(window, cx))
    }

    fn restore_targets(&self, cx: &mut AsyncApp) -> Result<(bool, bool), String> {
        self.read(cx, |view, _, _| {
            (view.drawer_restore.is_some(), view.search_restore.is_some())
        })
    }

    /// Where Escape and the switcher send focus must never be a place the
    /// window no longer shows. Each scenario has a positive case, where the
    /// noted place is still right and is used, and a case with a stale place
    /// put back by hand after the code that forgets it has run, so the check
    /// on the scene is what is being tested, not only the forgetting.
    async fn focus_ownership(&self, ids: &[String], cx: &mut AsyncApp) -> Result<(), String> {
        let at = |what: &str| format!("focus ownership: {what}");
        let (a, b, c, d, e) = (
            ids[3].clone(),
            ids[4].clone(),
            ids[5].clone(),
            ids[6].clone(),
            ids[7].clone(),
        );
        self.resize(1280., 800., cx).await?;
        let cmd_k = if cfg!(target_os = "macos") {
            "cmd-k"
        } else {
            "ctrl-k"
        };

        // Positive control: `/` then Escape comes back to where focus was.
        self.open_with_grid(&a, cx).await?;
        let here = self.place_focus(cx)?;
        self.slash(cx)?;
        self.frames(2, cx).await;
        check(
            !self.holds_focus(&here, cx)?,
            &at("`/` must move focus to the search"),
        )?;
        self.tap("escape", cx).await?;
        check(
            self.holds_focus(&here, cx)?,
            &at("Escape must return to where `/` came from"),
        )?;

        // Search in A, switch to B, dismiss search in B.
        let here_a = self.place_focus(cx)?;
        self.slash(cx)?;
        let stale = self.update(cx, |view, _, _| view.search_restore.take())?;
        check(stale.is_some(), &at("`/` must note where focus was"))?;
        self.open_with_grid(&b, cx).await?;
        // The code that forgets has run; put the old place back by hand.
        self.update(cx, |view, _, _| view.search_restore = stale)?;
        self.click_search(&b, cx)?;
        self.frames(2, cx).await;
        self.tap("escape", cx).await?;
        check(
            self.grid_focused(&b, cx)?,
            &at("Escape in B must land on B's grid"),
        )?;
        check(
            !self.holds_focus(&here_a, cx)?,
            &at("Escape in B must not go to where A's search was opened from"),
        )?;

        // Cmd-K while the search is focused: Escape closes the switcher and
        // the search has focus again; picking a project leaves nothing noted.
        self.open_with_grid(&c, cx).await?;
        self.place_focus(cx)?;
        self.slash(cx)?;
        self.frames(2, cx).await;
        self.key(cmd_k, cx)?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |view, _, _| view.switcher.is_some())?,
            &at("Cmd-K must open the switcher over a focused search"),
        )?;
        self.tap("escape", cx).await?;
        check(
            self.with_pane(&c, cx, |pane, window, cx| {
                pane.fixture_search_focused(window, cx)
            })?,
            &at("closing the switcher must return to the search it covered"),
        )?;
        self.key(cmd_k, cx)?;
        self.frames(2, cx).await;
        let target = d.clone();
        self.update(cx, |view, window, cx| {
            view.close_switcher(false, window, cx);
            view.switch_project(&target, window, cx);
        })?;
        self.open_with_grid(&d, cx).await?;
        check(
            self.restore_targets(cx)? == (false, false),
            &at("picking a project must leave no place noted from the one left"),
        )?;
        self.click_search(&d, cx)?;
        self.frames(2, cx).await;
        self.tap("escape", cx).await?;
        check(
            self.grid_focused(&d, cx)?,
            &at("Escape after a pick must land on the new project's grid"),
        )?;

        // Navigate away and return.
        let before = self.place_focus(cx)?;
        self.slash(cx)?;
        self.update(cx, |view, _, cx| view.show_launch(cx))?;
        self.frames(2, cx).await;
        check(
            self.restore_targets(cx)? == (false, false),
            &at("leaving the screen must forget where Escape would have gone"),
        )?;
        self.open_with_grid(&d, cx).await?;
        self.click_search(&d, cx)?;
        self.frames(2, cx).await;
        self.tap("escape", cx).await?;
        check(
            self.grid_focused(&d, cx)? && !self.holds_focus(&before, cx)?,
            &at("Escape after returning must use what is showing now"),
        )?;

        // Switch projects while the compact drawer is open.
        self.resize(900., 600., cx).await?;
        self.open_with_grid(&d, cx).await?;
        let from_d = self.place_focus(cx)?;
        self.update(cx, |view, window, cx| view.toggle_sidebar(window, cx))?;
        self.frames(2, cx).await;
        let stale = self.update(cx, |view, _, _| view.drawer_restore.take())?;
        check(stale.is_some(), &at("opening the drawer must note focus"))?;
        self.open_with_grid(&e, cx).await?;
        self.update(cx, |view, _, _| view.drawer_restore = stale)?;
        self.update(cx, |view, window, cx| view.close_drawer(window, cx))?;
        self.frames(2, cx).await;
        check(
            !self.holds_focus(&from_d, cx)?
                && self.read(cx, |view, window, _| view.focus.is_focused(window))?,
            &at("closing the drawer after a project switch must not focus the old place"),
        )?;
        // Positive control: the same close with nothing in between returns
        // to where it was opened from.
        let from_e = self.place_focus(cx)?;
        self.update(cx, |view, window, cx| view.toggle_sidebar(window, cx))?;
        self.frames(2, cx).await;
        self.update(cx, |view, window, cx| view.close_drawer(window, cx))?;
        self.frames(2, cx).await;
        check(
            self.holds_focus(&from_e, cx)?,
            &at("closing an undisturbed drawer must return to where it was opened from"),
        )?;
        self.resize(1280., 800., cx).await?;

        // Evict, then remove, the project a place was noted in.
        self.open_with_grid(&a, cx).await?;
        let from_a = self.place_focus(cx)?;
        self.slash(cx)?;
        let stale = self.update(cx, |view, _, _| view.search_restore.take())?;
        let mut others = vec![b.clone(), c.clone(), d.clone(), e.clone()];
        others.extend(ids.iter().take(3).cloned());
        for id in others {
            self.open_with_grid(&id, cx).await?;
            if !self.read(cx, |view, _, _| view.has_project_pane(&a))? {
                break;
            }
        }
        check(
            !self.read(cx, |view, _, _| view.has_project_pane(&a))?,
            &at("A must have been evicted"),
        )?;
        self.update(cx, |view, _, _| view.search_restore = stale)?;
        let current = self
            .read(cx, |view, _, cx| {
                view.workspace().read(cx).active().map(|p| p.id.clone())
            })?
            .ok_or("no active project")?;
        self.click_search(&current, cx)?;
        self.frames(2, cx).await;
        self.tap("escape", cx).await?;
        check(
            self.grid_focused(&current, cx)? && !self.holds_focus(&from_a, cx)?,
            &at("Escape after the noted project was evicted must land on the one showing"),
        )?;
        self.update(cx, |view, window, cx| {
            view.search_restore = view.note_focus(window, cx);
            view.drawer_restore = view.note_focus(window, cx);
            view.fixture_remove_projects(std::slice::from_ref(&current), cx);
        })?;
        check(
            self.restore_targets(cx)? == (false, false),
            &at("removing a project must forget the places noted in it"),
        )?;
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        self.frames(2, cx).await;
        Ok(())
    }
}
