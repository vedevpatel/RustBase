//! The catalog sidebar of one project: a search field over a single virtualized
//! list of schema headers and tables.
//!
//! The list draws `CatalogView::rows`, which is already flat, so only the rows
//! in view (plus GPUI's small overscan) are ever built, with a query or
//! without one. Focus stays in the search field for typing and arrows, or sits
//! on the list for Left, Right and Enter on a schema; both feed the same
//! highlight, which is separate from the table that is open.

use std::ops::Range;

use gpui_kit::component::input::{Escape, InputEvent, MoveDown, MoveUp};
use gpui_kit::component::kbd::Kbd;

use super::*;
use crate::catalog::{Activation, Catalog, CatalogView, Row, RowKey};
use crate::ui::tabular_figures;

gpui_kit::actions!(catalog, [CatalogActivate, CatalogCollapse, CatalogExpand]);

/// Key context of the whole sidebar: search field, notes and list.
pub const CONTEXT: &str = "Catalog";
/// Key context of the list while it, not the search field, holds focus.
pub const LIST_CONTEXT: &str = "CatalogList";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", MoveUp, Some(CONTEXT)),
        KeyBinding::new("down", MoveDown, Some(CONTEXT)),
        KeyBinding::new("ctrl-p", MoveUp, Some(CONTEXT)),
        KeyBinding::new("ctrl-n", MoveDown, Some(CONTEXT)),
        KeyBinding::new("escape", Escape, Some(LIST_CONTEXT)),
        KeyBinding::new("left", CatalogCollapse, Some(LIST_CONTEXT)),
        KeyBinding::new("right", CatalogExpand, Some(LIST_CONTEXT)),
        KeyBinding::new("enter", CatalogActivate, Some(LIST_CONTEXT)),
    ]);
}

/// What the sidebar owns for one project. Built with the pane, dropped with it.
pub struct Sidebar {
    pub view: CatalogView,
    pub search: Entity<InputState>,
    /// Holds focus while the list, not the search field, is the target.
    pub list_focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
    /// What a table chosen here tells the window. Set while drawing, so the
    /// keyboard acts exactly as a click does.
    pub on_open: Option<OnOpen>,
    /// The rows built for the last frame.
    #[cfg(feature = "trace")]
    pub built: Range<usize>,
    /// Tables this sidebar asked to open, and a catalog standing in for a live
    /// session, for the native fixture.
    #[cfg(feature = "trace")]
    pub opened: Vec<u32>,
    #[cfg(feature = "trace")]
    pub pretend_live: bool,
    pub _subscription: Subscription,
}

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<PostgresPane>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a table"));
        let subscription = cx.subscribe_in(
            &search,
            window,
            |pane, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    pane.query_changed(&query, cx);
                }
                InputEvent::PressEnter { .. } => pane.activate_highlight(window, cx),
                _ => {}
            },
        );
        Self {
            view: CatalogView::new(Arc::new(Catalog::default())),
            search,
            list_focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            on_open: None,
            #[cfg(feature = "trace")]
            built: 0..0,
            #[cfg(feature = "trace")]
            opened: Vec::new(),
            #[cfg(feature = "trace")]
            pretend_live: false,
            _subscription: subscription,
        }
    }
}

fn catalog_of(tables: &[CachedTable]) -> Catalog {
    Catalog::new(tables.iter().map(|t| (t.schema.as_str(), t.name.as_str())))
}

impl PostgresPane {
    // ---- the catalog behind the list ----------------------------------------

    /// Shows the tables of a saved snapshot, or of a session just opened.
    pub(super) fn adopt_catalog(&mut self, tables: &[CachedTable]) {
        self.sidebar
            .view
            .replace_catalog(Arc::new(catalog_of(tables)));
    }

    /// Whether rows can be opened: a session is live. Saved tables are only
    /// shown.
    fn catalog_live(&self) -> bool {
        #[cfg(feature = "trace")]
        if self.sidebar.pretend_live {
            return true;
        }
        self.session.is_some()
    }

    // ---- search and highlight ------------------------------------------------

    fn query_changed(&mut self, query: &str, cx: &mut Context<Self>) {
        let was_searching = self.sidebar.view.searching();
        if !self.sidebar.view.set_query(query) {
            return;
        }
        match self.open_row() {
            // Clearing a search brings the open table back into view.
            Some(row) if !self.sidebar.view.searching() && was_searching => self
                .sidebar
                .scroll
                .scroll_to_item(row, ScrollStrategy::Center),
            _ => {
                if let Some(row) = self.sidebar.view.cursor_position() {
                    self.sidebar
                        .scroll
                        .scroll_to_item(row, ScrollStrategy::Nearest);
                } else {
                    self.sidebar.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
            }
        }
        cx.notify();
    }

    /// Row of the open table in the list as it is now, if it is listed.
    fn open_row(&self) -> Option<usize> {
        let source = self.selected_table? as u32;
        let entry = self.sidebar.view.catalog().entry_for_source(source)?;
        self.sidebar.view.position_of(RowKey::Table(entry))
    }

    fn move_highlight(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(row) = self.sidebar.view.move_cursor(delta) {
            self.sidebar
                .scroll
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn activate_highlight(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.sidebar.view.activation() {
            Some(Activation::Open(source)) => self.open_source(source, window, cx),
            Some(Activation::Toggle(group)) => {
                let expanded = !self.sidebar.view.is_expanded(group);
                self.set_expanded(group, expanded, cx);
            }
            None => {}
        }
    }

    fn set_expanded(&mut self, group: u32, expanded: bool, cx: &mut Context<Self>) {
        if self.sidebar.view.set_expanded(group, expanded) {
            cx.notify();
        }
    }

    /// Opens table `source` of the list, if a session can read it, and makes
    /// sure its schema is open so the table stays visible once the search is
    /// cleared.
    fn open_source(&mut self, source: u32, window: &mut Window, cx: &mut Context<Self>) {
        if !self.catalog_live() || self.pending.is_some() {
            return;
        }
        if let Some(entry) = self.sidebar.view.catalog().entry_for_source(source) {
            self.sidebar.view.reveal(entry);
        }
        #[cfg(feature = "trace")]
        self.sidebar.opened.push(source);
        let on_open = self.sidebar.on_open.clone();
        self.open_from_catalog(source as usize, on_open.as_ref(), window, cx);
        cx.notify();
    }

    /// Escape: first clears the search, then asks the window to let go.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.view.searching() {
            self.clear_search(window, cx);
        } else {
            cx.emit(PaneEvent::CatalogDismissed);
        }
    }

    /// Empties the search field and the filter it drives.
    pub fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.search.read(cx).value().is_empty() && !self.sidebar.view.searching() {
            return;
        }
        self.sidebar
            .search
            .update(cx, |input, cx| input.set_value("", window, cx));
        // Whether or not the field announced the change, the filter follows it.
        self.query_changed("", cx);
    }

    /// Puts the cursor in the search field.
    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.sidebar.search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// Whether the search field or the list holds focus.
    pub fn sidebar_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.sidebar.list_focus.contains_focused(window, cx)
            || self
                .sidebar
                .search
                .read(cx)
                .focus_handle(cx)
                .contains_focused(window, cx)
    }

    /// The open table's grid, where focus goes when the user leaves the sidebar.
    pub fn grid_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.page
            .as_ref()
            .map(|page| page.grid.read(cx).focus_handle(cx))
    }

    /// A project on screen shows only its own search: leaving it empties the
    /// field, so nothing typed here can be filtering another project's list.
    pub(super) fn drop_search_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_search(window, cx);
        self.sidebar.view.set_cursor(None);
    }

    // ---- drawing ------------------------------------------------------------

    /// What to say above the list about where its tables came from.
    fn cached_note(&self) -> Option<String> {
        if self.catalog_live() {
            return None;
        }
        let saved = self.saved.as_ref()?;
        let when = crate::supabase::accounts::ago(now(), saved.at);
        Some(match self.link {
            Link::Connecting { .. } => format!("Connecting. Saved list from {when}."),
            Link::Offline { .. } => format!("Offline. Saved list from {when}."),
            _ => format!("Not connected. Saved list from {when}."),
        })
    }

    /// The table list for the sidebar. Live tables open on click or Enter; the
    /// saved list from the last session is for reading only.
    pub fn catalog(&mut self, on_open: Option<OnOpen>, cx: &mut Context<Self>) -> AnyElement {
        self.sidebar.on_open = on_open;
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let truncated = match &self.session {
            Some(session) => session.catalog_truncated,
            None => self.saved.as_ref().is_some_and(|s| s.snapshot.truncated),
        };
        let note = |message: String| {
            div()
                .id("catalog-note")
                .role(Role::Status)
                .aria_label(message.clone())
                .px(px(space::M))
                .py(px(space::XS))
                .text_size(px(text::META))
                .text_color(muted)
                .child(message)
        };

        if self.sidebar.view.total() == 0 && !self.sidebar.view.searching() {
            let message = if self.session.is_some() || self.saved.is_some() {
                "No readable tables"
            } else {
                "No tables yet"
            };
            return div()
                .size_full()
                .child(note(message.to_owned()).py(px(space::S)))
                .into_any_element();
        }

        // Names the project and the state of its list, for the benchmark.
        #[cfg(feature = "trace")]
        crate::metrics::drawn(|| {
            format!(
                "catalog|{}|{}",
                self.profile_id.as_deref().unwrap_or(""),
                self.sidebar.view.state_key()
            )
        });

        let searching = self.sidebar.view.searching();
        let query_empty = self.sidebar.view.query().is_empty();
        let search = Input::new(&self.sidebar.search)
            .aria_label("Find a table")
            .prefix(icon(IconName::Search).text_color(muted))
            .cleanable(true)
            .when(query_empty, |input| input.suffix(Kbd::label("/")));

        // With no results the empty view below says it, once.
        let no_results = self.sidebar.view.rows().is_empty();
        let status = if no_results && searching {
            None
        } else if searching {
            Some(self.sidebar.view.summary())
        } else {
            self.cached_note()
        };

        let body = if self.sidebar.view.rows().is_empty() {
            // A search with no results.
            v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap(px(space::M))
                .p(px(space::L))
                .child(
                    div()
                        .id("catalog-empty")
                        .role(Role::Status)
                        .aria_label(self.sidebar.view.summary())
                        .text_center()
                        .text_size(px(text::BODY))
                        .text_color(muted)
                        .child(self.sidebar.view.summary()),
                )
                .child(
                    Button::new("clear-table-search")
                        .label("Clear search")
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.clear_search(window, cx);
                            pane.focus_search(window, cx);
                        })),
                )
                .into_any_element()
        } else {
            let rows = self.sidebar.view.rows().len();
            let list = uniform_list(
                "catalog-rows",
                rows,
                cx.processor(|pane, range: Range<usize>, window, cx| {
                    #[cfg(feature = "trace")]
                    {
                        pane.sidebar.built = range.clone();
                    }
                    pane.render_rows(range, window, cx)
                }),
            )
            .track_scroll(&self.sidebar.scroll)
            .size_full();
            div()
                .id("catalog-tree")
                .role(Role::Tree)
                .aria_label("Tables")
                .key_context(LIST_CONTEXT)
                .track_focus(&self.sidebar.list_focus)
                .on_action(cx.listener(|pane, _: &CatalogActivate, window, cx| {
                    pane.activate_highlight(window, cx)
                }))
                .on_action(cx.listener(|pane, _: &CatalogCollapse, _, cx| {
                    if let Some(group) = pane.sidebar.view.cursor_schema() {
                        pane.set_expanded(group, false, cx);
                    }
                }))
                .on_action(cx.listener(|pane, _: &CatalogExpand, _, cx| {
                    if let Some(group) = pane.sidebar.view.cursor_schema() {
                        pane.set_expanded(group, true, cx);
                    }
                }))
                .flex_1()
                .min_h_0()
                .child(list)
                .into_any_element()
        };

        v_flex()
            .id("catalog")
            .key_context(CONTEXT)
            .capture_action(cx.listener(|pane, _: &MoveDown, _, cx| {
                pane.move_highlight(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|pane, _: &MoveUp, _, cx| {
                pane.move_highlight(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|pane, _: &Escape, window, cx| {
                pane.escape(window, cx);
                cx.stop_propagation();
            }))
            .size_full()
            .min_h_0()
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(space::S))
                    .pt(px(space::S))
                    .pb(px(space::XS))
                    .child(search),
            )
            .children(status.map(note))
            .child(body)
            .when(truncated, |column| {
                column.child(note("Showing the first 1,000 tables".to_owned()))
            })
            .into_any_element()
    }

    /// The rows in `range`. Only these exist: the list asks for the ones in
    /// view, however many tables there are.
    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let live = self.catalog_live();
        let open = self.selected_table.map(|index| index as u32);
        let focused = self.sidebar_has_focus(window, cx);
        let cursor = self.sidebar.view.cursor();
        let view = &self.sidebar.view;
        let muted = theme.muted_foreground;
        let wash = theme.primary.opacity(0.16);
        let marked = |text: &str| -> AnyElement {
            match view.match_range(text) {
                None => SharedString::from(text.to_owned()).into_any_element(),
                Some(found) => StyledText::new(text.to_owned())
                    .with_highlights([(
                        found,
                        HighlightStyle {
                            font_weight: Some(FontWeight::BOLD),
                            background_color: Some(wash),
                            ..Default::default()
                        },
                    )])
                    .into_any_element(),
            }
        };

        range
            .filter_map(|position| view.row(position))
            .map(|row| {
                let key = row.key();
                let ring = focused && cursor == Some(key);
                match row {
                    Row::Schema {
                        group,
                        shown,
                        total,
                        expanded,
                        nth,
                        of,
                    } => {
                        let name = view.catalog().schema(group).name.clone();
                        let label = view.schema_label(group, shown, total, expanded);
                        h_flex()
                            .id(("catalog-schema", group as usize))
                            .role(Role::TreeItem)
                            .aria_label(label)
                            .aria_level(1)
                            .aria_position_in_set(nth as usize)
                            .aria_size_of_set(of as usize)
                            .aria_expanded(expanded)
                            .when(cursor == Some(key), |row| row.aria_active_descendant())
                            .size_full()
                            .px(px(space::S))
                            .gap(px(space::S))
                            .items_center()
                            .rounded(px(size::RADIUS))
                            .border_1()
                            .border_color(if ring {
                                theme.primary
                            } else {
                                transparent_black()
                            })
                            .cursor_pointer()
                            .hover(|row| row.bg(theme.list_hover))
                            .when(cursor == Some(key) && !ring, |row| row.bg(theme.list_hover))
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.click_schema(group, window, cx)
                            }))
                            .child(
                                icon(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(12.))
                                .text_color(muted),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(text::BODY))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(marked(&name)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_features(tabular_figures())
                                    .text_size(px(text::META))
                                    .text_color(muted)
                                    .child(shown.to_string()),
                            )
                            .into_any_element()
                    }
                    Row::Table { entry, nth, of } => {
                        let item = view.catalog().entry(entry);
                        let source = item.source;
                        let is_open = live && open == Some(source);
                        let label = view.table_label(entry);
                        let name = item.name.clone();
                        h_flex()
                            .id(("catalog-table", source as usize))
                            .role(Role::TreeItem)
                            .aria_label(label)
                            .aria_description(if live {
                                "Press Enter to open"
                            } else {
                                "Saved list. Connect to open"
                            })
                            .aria_level(2)
                            .aria_position_in_set(nth as usize)
                            .aria_size_of_set(of as usize)
                            .aria_selected(is_open)
                            .when(cursor == Some(key), |row| row.aria_active_descendant())
                            .size_full()
                            .pl(px(space::XL))
                            .pr(px(space::S))
                            .gap(px(space::S))
                            .items_center()
                            .rounded(px(size::RADIUS))
                            .border_1()
                            .border_color(if ring {
                                theme.primary
                            } else {
                                transparent_black()
                            })
                            .when(live, |row| row.cursor_pointer())
                            .when(is_open, |row| row.bg(theme.list_active))
                            .when(!is_open, |row| {
                                row.hover(|row| row.bg(theme.list_hover))
                                    .when(cursor == Some(key) && !ring, |row| {
                                        row.bg(theme.list_hover)
                                    })
                            })
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.click_table(source, window, cx)
                            }))
                            .child(icon(IconName::Table).text_color(if is_open {
                                theme.primary
                            } else {
                                muted
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(text::BODY))
                                    .text_left()
                                    .text_color(if is_open {
                                        theme.primary
                                    } else if live {
                                        theme.foreground
                                    } else {
                                        muted
                                    })
                                    .when(is_open, |name| name.font_weight(FontWeight::MEDIUM))
                                    .child(marked(&name)),
                            )
                            .into_any_element()
                    }
                }
            })
            // A list row is laid out at its content's width, so the frame gives
            // it the list's, and the inset the selection and focus ring sit in.
            .map(|row| {
                div()
                    .w_full()
                    .h(px(size::ROW))
                    .px(px(space::S))
                    .child(row)
                    .into_any_element()
            })
            .collect()
    }

    fn click_schema(&mut self, group: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.view.set_cursor(Some(RowKey::Schema(group)));
        window.focus(&self.sidebar.list_focus, cx);
        let expanded = !self.sidebar.view.is_expanded(group);
        self.set_expanded(group, expanded, cx);
        cx.notify();
    }

    fn click_table(&mut self, source: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.sidebar.view.catalog().entry_for_source(source) {
            self.sidebar.view.set_cursor(Some(RowKey::Table(entry)));
        }
        // From the drawer the window decides where focus goes once the table
        // opens; docked, the list keeps it so the keyboard carries on.
        if self.sidebar.on_open.is_none() {
            window.focus(&self.sidebar.list_focus, cx);
        }
        self.open_source(source, window, cx);
        cx.notify();
    }
}

/// Reads and drives for the native fixtures. None of this exists in a normal
/// build.
#[cfg(feature = "trace")]
impl PostgresPane {
    /// How many tables the list holds, the rows it built for the last frame and
    /// the label of the last table among them.
    pub fn cached_list(&self) -> (usize, Range<usize>, String) {
        let view = &self.sidebar.view;
        let built = self.sidebar.built.clone();
        let last = built
            .clone()
            .rev()
            .find_map(|position| match view.row(position)? {
                Row::Table { entry, .. } => Some(self.fixture_label(entry)),
                Row::Schema { .. } => None,
            })
            .unwrap_or_default();
        (view.total(), built, last)
    }

    fn fixture_label(&self, entry: u32) -> String {
        let catalog = self.sidebar.view.catalog();
        let item = catalog.entry(entry);
        format!("{}.{}", catalog.schema(item.schema).name, item.name)
    }

    /// Label of table `source` of the list.
    pub fn cached_label(&self, source: usize) -> Option<String> {
        let entry = self
            .sidebar
            .view
            .catalog()
            .entry_for_source(source as u32)?;
        Some(self.fixture_label(entry))
    }

    /// Row of table `source` in the list as it is now.
    pub fn cached_row_of(&self, source: usize) -> Option<usize> {
        let entry = self
            .sidebar
            .view
            .catalog()
            .entry_for_source(source as u32)?;
        self.sidebar.view.position_of(RowKey::Table(entry))
    }

    /// Scrolls the list so the row of table `source` is at the bottom.
    pub fn scroll_cached_to(&mut self, source: usize, cx: &mut Context<Self>) {
        let row = self.cached_row_of(source).unwrap_or(0);
        self.sidebar
            .scroll
            .scroll_to_item(row, ScrollStrategy::Bottom);
        cx.notify();
    }

    /// Stands in for a live session: shows `tables` as readable and records
    /// which ones are asked to open, with no server behind them.
    pub fn fixture_install_catalog(
        &mut self,
        tables: &[(String, String)],
        live: bool,
        cx: &mut Context<Self>,
    ) {
        let tables: Vec<CachedTable> = tables
            .iter()
            .map(|(schema, name)| CachedTable {
                schema: schema.clone(),
                name: name.clone(),
            })
            .collect();
        self.adopt_catalog(&tables);
        self.sidebar.pretend_live = live;
        self.sidebar.opened.clear();
        cx.notify();
    }

    /// Connects with the endpoint the project already carries, typing only the
    /// password, as a person opening a saved project would.
    pub fn fixture_connect(&mut self, password: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.form
            .password
            .update(cx, |state, cx| state.set_value(password, window, cx));
        self.connect(window, cx);
    }

    /// Opens the table named `schema.name` of the live session.
    pub fn fixture_open_table(
        &mut self,
        schema: &str,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.session.as_ref().and_then(|session| {
            session
                .tables
                .iter()
                .position(|t| t.schema() == schema && t.name() == name)
        });
        if let Some(source) = source {
            self.open_source(source as u32, window, cx);
            self.sidebar
                .scroll
                .scroll_to_item(self.open_row().unwrap_or(0), ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn fixture_group(&self, schema: &str) -> Option<u32> {
        let catalog = self.sidebar.view.catalog();
        (0..catalog.schema_count() as u32).find(|&g| &*catalog.schema(g).name == schema)
    }

    /// Scrolls the list so the header of `schema` is at the top.
    pub fn fixture_scroll_to_schema(&mut self, schema: &str, cx: &mut Context<Self>) {
        if let Some(group) = self.fixture_group(schema)
            && let Some(row) = self.sidebar.view.position_of(RowKey::Schema(group))
        {
            self.sidebar.scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// Puts the highlight on the header of schema `group`.
    pub fn fixture_cursor_header(&mut self, group: u32, cx: &mut Context<Self>) {
        self.sidebar.view.set_cursor(Some(RowKey::Schema(group)));
        cx.notify();
    }

    pub fn fixture_collapse(&mut self, schema: &str, cx: &mut Context<Self>) {
        if let Some(group) = self.fixture_group(schema) {
            self.set_expanded(group, false, cx);
        }
    }

    pub fn fixture_expand(&mut self, schema: &str, cx: &mut Context<Self>) {
        if let Some(group) = self.fixture_group(schema) {
            self.set_expanded(group, true, cx);
        }
    }

    pub fn fixture_view(&self) -> &CatalogView {
        &self.sidebar.view
    }

    pub fn fixture_built(&self) -> Range<usize> {
        self.sidebar.built.clone()
    }

    pub fn fixture_opened(&self) -> &[u32] {
        &self.sidebar.opened
    }

    /// The note above a saved list, which a live list never has.
    pub fn fixture_cached_note(&self) -> Option<String> {
        self.cached_note()
    }

    pub fn fixture_search_value(&self, cx: &App) -> String {
        self.sidebar.search.read(cx).value().to_string()
    }

    /// Sets the search text exactly as typing it would.
    pub fn fixture_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar
            .search
            .update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
        self.query_changed(text, cx);
    }

    pub fn fixture_search_focused(&self, window: &Window, cx: &App) -> bool {
        self.sidebar
            .search
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
    }

    /// Forgets the highlight, as a fresh list has none.
    pub fn fixture_clear_highlight(&mut self) {
        self.sidebar.view.set_cursor(None);
    }

    pub fn fixture_focus_list(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.sidebar.list_focus, cx);
    }

    /// Whether anything in the sidebar holds focus.
    pub fn fixture_sidebar_focused(&self, window: &Window, cx: &App) -> bool {
        self.sidebar_has_focus(window, cx)
    }
}
