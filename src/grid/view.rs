use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Instant;

use gpui_kit::assets::IconName;
#[cfg(feature = "trace")]
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unicode_segmentation::GraphemeCursor;

use crate::theme::{space, text};
use crate::ui::tabular_figures;

use super::presentation::shorten_uuid;
use super::scroll::Accumulator;
use super::{Cell, CellKind, GridConfig, GridSource, SortMark, Synthetic, Workload};

mod check;
pub use check::run as run_check;

/// When the first grid cell was built, for launch timing: the first presented
/// frame can come before the table knows its width and so has no cells.
static FIRST_CELL: OnceLock<Instant> = OnceLock::new();

pub fn first_cell_at() -> Option<Instant> {
    FIRST_CELL.get().copied()
}

/// Feeds the stock table from a [`GridSource`], one visible cell at a time.
pub struct GridDelegate {
    source: Box<dyn GridSource>,
    /// Cells requested from the source since this delegate was created,
    /// split by caller: drawing, and labels for assistive technology.
    drawn: std::cell::Cell<u64>,
    #[cfg(feature = "trace")]
    trace_first_cell: bool,
    labelled: std::cell::Cell<u64>,
    visible_rows: Range<usize>,
    visible_cols: Range<usize>,
    /// Columns reported to the table. Fewer than the source has only until
    /// the table's first frame is drawn; see `GridPane::new`.
    columns_shown: usize,
    /// Current column widths in pixels, to bound the text handed to GPUI.
    widths: Vec<f32>,
    diagnostics: Option<WeakEntity<GridPane>>,
    /// What a click on a column's header asks for: the column, and whether
    /// shift was held. `None` for a grid that cannot sort.
    on_sort: Option<OnSort>,
}

/// Called with a header's column and whether shift was held (P2.1c.2).
pub type OnSort = Rc<dyn Fn(usize, bool, &mut Window, &mut App)>;

impl GridDelegate {
    fn new(source: Box<dyn GridSource>, diagnostics: Option<WeakEntity<GridPane>>) -> Self {
        let columns_shown = source.column_count();
        let widths = (0..source.column_count())
            .map(|col| source.column_width(col))
            .collect();
        Self {
            widths,
            source,
            drawn: Default::default(),
            #[cfg(feature = "trace")]
            trace_first_cell: false,
            labelled: Default::default(),
            visible_rows: 0..0,
            visible_cols: 0..0,
            columns_shown,
            diagnostics,
            on_sort: None,
        }
    }

    fn cell(&self, row: usize, col: usize, counter: &std::cell::Cell<u64>) -> Cow<'_, Cell> {
        counter.set(counter.get() + 1);
        self.source.cell_view(row, col)
    }

    fn header_label(&self, col: usize) -> SharedString {
        let key = if self.source.primary_key(col) {
            ", primary key"
        } else {
            ""
        };
        let sort = self
            .source
            .sort_mark(col)
            .map_or_else(String::new, |mark| format!(", {}", mark.spoken()));
        format!(
            "{}, {}{key}{sort}",
            self.source.column_name(col),
            self.source.column_type(col)
        )
        .into()
    }

    /// Redraws the status bar after the table settles.
    fn notify_pane(&self, cx: &mut App) {
        if let Some(pane) = self.diagnostics.clone() {
            cx.defer(move |cx| {
                let _ = pane.update(cx, |_, cx| cx.notify());
            });
        }
    }
}

/// The arrow, and the priority when several columns are sorted.
fn sort_indicator(mark: SortMark, cx: &App) -> impl IntoElement {
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(1.))
        .text_color(cx.theme().accent_foreground)
        .child(
            crate::ui::icon(if mark.descending {
                IconName::ArrowDown
            } else {
                IconName::ArrowUp
            })
            .size(px(12.)),
        )
        .when(mark.of > 1, |indicator| {
            indicator.child(
                div()
                    .text_size(px(text::META))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(mark.priority.to_string()),
            )
        })
}

impl TableDelegate for GridDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.columns_shown
    }

    fn rows_count(&self, _: &App) -> usize {
        self.source.row_count()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        Column::new(
            SharedString::from(format!("c{col}")),
            self.header_label(col),
        )
        .width(px(self.widths[col]))
        .paddings(Edges::all(px(0.)))
    }

    fn render_header(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id("header").child(gutter(
            "#",
            self.source.row_offset() + self.source.row_count(),
            cx,
        ))
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        // Without a known place in the table, a number would be invented.
        let label = if self.source.numbered() {
            (self.source.row_offset() + row + 1).to_string()
        } else {
            String::new()
        };
        div().id(("row", row)).child(gutter(
            label,
            self.source.row_offset() + self.source.row_count(),
            cx,
        ))
    }

    fn render_th(
        &mut self,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let name = self.source.column_name(col).to_owned();
        let type_name = self.source.column_type(col).to_owned();
        let label = self.header_label(col);
        let mark = self.source.sort_mark(col);
        let on_sort = self.on_sort.clone();
        let header = h_flex().relative();
        #[cfg(feature = "trace")]
        let header = header.when_some(crate::app::sort_probe("header", col), |header, probe| {
            header.on_prepaint(probe)
        });
        header
            .id(("column-title", col))
            .size_full()
            .min_w_0()
            .items_center()
            .gap(px(space::XS))
            .px(px(space::S))
            .text_size(px(text::BODY))
            .when(on_sort.is_some(), |header| {
                let hover = cx.theme().secondary_hover;
                header
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .role(Role::Button)
                    .aria_label(label.clone())
            })
            .when_some(on_sort, |header, on_sort| {
                header.on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    on_sort(col, event.modifiers().shift, window, cx);
                })
            })
            .child(
                // The name keeps its room; the type gives way first.
                div()
                    .flex_shrink_0()
                    .max_w(relative(0.8))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(text::META))
                    .text_color(cx.theme().muted_foreground)
                    .child(type_name),
            )
            .when(self.source.primary_key(col), |header| {
                header.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.))
                        .text_color(cx.theme().muted_foreground)
                        .child("PK"),
                )
            })
            .when_some(mark, |header, mark| header.child(sort_indicator(mark, cx)))
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        FIRST_CELL.get_or_init(Instant::now);
        #[cfg(feature = "trace")]
        if std::mem::take(&mut self.trace_first_cell) {
            crate::metrics::mark("postgres page first cell drawn");
        }
        let kind = self.source.column_kind(col);
        let width = (self.widths[col] - 2. * space::S - 1.).max(1.);
        let cell = self.cell(row, col, &self.drawn);
        let (mut shown, muted) = cell_display(&cell, kind, width);
        if cell.is_preview() && !shown.ends_with('…') {
            shown.push('…');
        }
        let cell = div().relative();
        #[cfg(feature = "trace")]
        let cell = cell.when_some(
            (col == 0 && row == 2)
                .then(|| crate::app::sort_probe("cell", 0))
                .flatten(),
            |cell, probe| cell.on_prepaint(probe),
        );
        cell.size_full()
            .px(px(space::S))
            .border_r_1()
            .border_color(cx.theme().border)
            .line_height(px(29.))
            .text_size(px(text::BODY))
            .truncate()
            .when(muted, |el| {
                el.italic().text_color(cx.theme().muted_foreground)
            })
            .when(kind == CellKind::Numeric, |el| {
                el.text_right().font_features(tabular_figures())
            })
            .when(kind == CellKind::Uuid && !muted, |el| {
                el.font_family(cx.theme().mono_font_family.clone())
            })
            .child(shown)
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        let cell = self.cell(row, col, &self.labelled);
        Some(format!("{}, {}", self.header_label(col), cell.label()).into())
    }

    fn row_label(&self, row: usize, _: &App) -> Option<SharedString> {
        // Each virtualized cell supplies its own name when the tree is active.
        Some(row_name(self.source.as_ref(), row).into())
    }

    fn cell_text(&self, row: usize, col: usize, _: &App) -> String {
        self.source
            .cell_view(row, col)
            .clipboard_text()
            .unwrap_or_default()
    }

    fn visible_rows_changed(
        &mut self,
        visible_range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        crate::metrics::counter("first visible row", visible_range.start as f64);
        self.visible_rows = visible_range;
        self.notify_pane(cx);
    }

    fn visible_columns_changed(
        &mut self,
        visible_range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        crate::metrics::counter("first visible column", visible_range.start as f64);
        self.visible_cols = visible_range;
        self.notify_pane(cx);
    }
}

/// The table view: workload switcher, grid and status bar.
pub struct GridPane {
    table: Entity<TableState<GridDelegate>>,
    config: Option<GridConfig>,
    /// Toolbar button bounds from the last frame, so `--script check` can
    /// click them like a pointer would.
    toolbar: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// Set until the table has drawn its first frame (see `new`).
    restore_columns: bool,
    /// The exact vertical scroll position (see `grid::scroll`).
    scroll: Rc<RefCell<Accumulator>>,
    _events: Subscription,
    status: Option<Entity<GridStatus>>,
}

impl GridPane {
    pub fn new(config: GridConfig, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source = Synthetic::with_rows(config.workload, config.rows, config.seed);
        Self::with_source(Box::new(source), Some(config), window, cx)
    }

    pub fn from_source(
        source: impl GridSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_source(Box::new(source), None, window, cx)
    }

    fn with_source(
        source: Box<dyn GridSource>,
        config: Option<GridConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut delegate = GridDelegate::new(source, config.map(|_| cx.entity().downgrade()));
        #[cfg(feature = "trace")]
        {
            delegate.trace_first_cell = config.is_none();
        }
        // The stock table (gpui-component 0.13 and 1.0) treats every column
        // as visible until its first prepaint records its width, so its first
        // frame built all 500 header cells of the wide grid, and GPUI keeps
        // the buffer capacity that frame needed (about 14 MB). Until then,
        // report only the columns the window can show; `render` restores the
        // rest on the next frame. Remove once the table bounds that case.
        delegate.columns_shown =
            columns_filling(&*delegate.source, window.viewport_size().width.as_f32());
        let restore_columns = delegate.columns_shown < delegate.source.column_count();
        let table = cx.new(|cx| {
            TableState::new(delegate, window, cx)
                .cell_selectable(true)
                .row_header(false)
                .select_on_modifier_click(true)
                .col_selectable(false)
                .loop_selection(false)
                .sortable(false)
                .col_movable(false)
        });
        let _events = cx.subscribe(&table, move |_, table, event: &TableEvent, cx| {
            if let TableEvent::ColumnWidthsChanged(widths) = event {
                table.update(cx, |table, _| {
                    for (width, current) in table.delegate_mut().widths.iter_mut().zip(widths) {
                        *width = current.as_f32();
                    }
                });
            }
            if config.is_some() {
                cx.notify();
            }
        });
        // Start with an active cell, so arrow keys move between cells from
        // the first key press.
        let row = config.and_then(|config| config.start_row).unwrap_or(0);
        table.update(cx, |table, cx| {
            let source = &table.delegate().source;
            if source.row_count() > 0 && source.column_count() > 0 {
                let row = row.min(source.row_count() - 1);
                table.set_selected_cell(row, 0, cx);
                table.scroll_to_row(row, cx);
            }
        });
        let status = config
            .is_none()
            .then(|| cx.new(|cx| GridStatus::new(table.clone(), cx)));
        Self {
            table,
            status,
            config,
            toolbar: Default::default(),
            restore_columns,
            scroll: Default::default(),
            _events,
        }
    }

    /// Reports every column once the table has drawn a frame and knows its
    /// width (see `new`).
    fn restore_columns_after_first_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.restore_columns) {
            return;
        }
        cx.on_next_frame(window, |this, _, cx| {
            this.table.update(cx, |table, cx| {
                let delegate = table.delegate_mut();
                delegate.columns_shown = delegate.source.column_count();
                table.refresh(cx);
                cx.notify();
            });
        });
    }

    /// Makes the column headers sort controls (P2.1c.2): a click asks for
    /// the column, shift-click for a secondary sort.
    pub fn set_on_sort(&mut self, on_sort: OnSort, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().on_sort = Some(on_sort);
            cx.notify();
        });
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }

    pub fn selected_value(&self) -> Option<Entity<GridStatus>> {
        self.status.clone()
    }

    /// Reuse the table entity for pagination so its focus and horizontal
    /// position survive. A changed projection gets fresh column metadata.
    pub fn replace_page(&mut self, source: impl GridSource, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let selected = table.selected_cell();
            let delegate = table.delegate_mut();
            let same_columns = delegate.source.column_count() == source.column_count()
                && (0..source.column_count()).all(|col| {
                    delegate.source.column_name(col) == source.column_name(col)
                        && delegate.source.column_type(col) == source.column_type(col)
                        && delegate.source.column_kind(col) == source.column_kind(col)
                        && delegate.source.primary_key(col) == source.primary_key(col)
                });
            if same_columns {
                delegate.source = Box::new(source);
                delegate.drawn.set(0);
            } else {
                let on_sort = delegate.on_sort.take();
                *delegate = GridDelegate::new(Box::new(source), None);
                delegate.on_sort = on_sort;
                table.refresh(cx);
                table.scroll_to_col(0, cx);
            }
            #[cfg(feature = "trace")]
            {
                table.delegate_mut().trace_first_cell = true;
            }
            let source = &table.delegate().source;
            if source.row_count() == 0 {
                table.clear_selection(cx);
            } else {
                let (row, col) = selected.filter(|_| same_columns).unwrap_or((0, 0));
                let row = row.min(source.row_count() - 1);
                table.set_selected_cell(row, col, cx);
                table.scroll_to_row(row, cx);
            }
        });
    }

    fn copy_cell(&self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        let modifiers = keys.modifiers;
        if keys.key != "c"
            || modifiers != Modifiers::secondary_key(cx)
            || !self.focus_handle(cx).is_focused(window)
        {
            return;
        }
        if let Some(copy) = self.selected_copy(cx) {
            if let Some(text) = copy {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            cx.stop_propagation();
        }
    }

    /// What the copy shortcut would put on the clipboard: `None` without a
    /// selected cell, `Some(None)` when the cell has nothing to copy.
    fn selected_copy(&self, cx: &App) -> Option<Option<String>> {
        let table = self.table.read(cx);
        let (row, col) = table.selected_cell()?;
        let source = &table.delegate().source;
        (row < source.row_count() && col < source.column_count())
            .then(|| source.cell_view(row, col).clipboard_text())
    }

    #[cfg(feature = "trace")]
    pub(crate) fn fixture_cell(&self, cx: &App) -> Option<(usize, usize)> {
        self.table.read(cx).selected_cell()
    }

    #[cfg(feature = "trace")]
    pub(crate) fn fixture_copy(&self, cx: &App) -> Option<Option<String>> {
        self.selected_copy(cx)
    }

    /// Selects a cell the way a click does, without touching column widths.
    #[cfg(feature = "trace")]
    pub(crate) fn fixture_pick(&self, row: usize, col: usize, cx: &mut App) {
        self.table.update(cx, |table, cx| {
            table.set_selected_cell(row, col, cx);
            table.scroll_to_row(row, cx);
        });
    }

    #[cfg(feature = "trace")]
    pub(crate) fn fixture_select(&self, row: usize, col: usize, width: f32, cx: &mut App) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().widths[col] = width;
            table.refresh(cx);
            table.set_selected_cell(row, col, cx);
            table.scroll_to_col(col, cx);
        });
    }

    #[cfg(feature = "trace")]
    pub(crate) fn fixture_selection(&self, cx: &App) -> Option<(usize, usize, f32)> {
        let table = self.table.read(cx);
        let (row, col) = table.selected_cell()?;
        Some((row, col, table.col_width(col)?.as_f32()))
    }

    #[cfg(feature = "trace")]
    pub(crate) fn first_rendered_cell(&self, column: usize, cx: &App) -> Option<Cell> {
        let delegate = self.table.read(cx).delegate();
        (delegate.drawn.get() > 0 && column < delegate.source.column_count())
            .then(|| delegate.source.cell(0, column))
    }

    /// Swaps the data and returns focus to the grid, so arrow keys work
    /// straight after clicking a workload button.
    fn set_workload(&mut self, workload: Workload, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle(cx), cx);
        let Some(config) = &mut self.config else {
            return;
        };
        if workload == config.workload {
            return;
        }
        config.workload = workload;
        crate::metrics::mark(workload.label());
        let source = Box::new(Synthetic::with_rows(workload, config.rows, config.seed));
        self.table.update(cx, |table, cx| {
            let diagnostics = table.delegate().diagnostics.clone();
            *table.delegate_mut() = GridDelegate::new(source, diagnostics);
            table.refresh(cx);
            // `clear_selection` would drop the table into row selection, so
            // arrow keys would select whole rows; restart on the first cell.
            table.set_selected_cell(0, 0, cx);
            table.scroll_to_row(0, cx);
            table.scroll_to_col(0, cx);
        });
        cx.notify();
    }

    fn go_to_last_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let last = table.delegate().source.row_count().saturating_sub(1);
            let col = table.selected_cell().map_or(0, |(_, col)| col);
            table.set_selected_cell(last, col, cx);
            table.scroll_to_row(last, cx);
        });
        window.focus(&self.focus_handle(cx), cx);
    }

    fn status(&self, cx: &App) -> String {
        let table = self.table.read(cx);
        let delegate = table.delegate();
        let source = &delegate.source;
        let selected = match table.selected_cell() {
            Some((row, col)) => format!("Row {} · {}", thousands(row + 1), source.column_name(col)),
            None => "No selection".into(),
        };
        let rows = &delegate.visible_rows;
        let cols = &delegate.visible_cols;
        if source.row_count() == 0 {
            return format!("0 rows · {} columns", source.column_count());
        }
        format!(
            "{selected} · {} rows × {} columns · visible rows {}–{}, columns {}–{} · cells drawn {}, labelled {}",
            thousands(source.row_count()),
            source.column_count(),
            thousands(rows.start + 1),
            thousands(rows.end),
            cols.start + 1,
            cols.end,
            thousands(delegate.drawn.get() as usize),
            thousands(delegate.labelled.get() as usize),
        )
    }
    fn render_workloads(
        &self,
        config: GridConfig,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let workload_button = |workload: Workload, id: &'static str| {
            Button::new(id)
                .small()
                .label(workload.label())
                .selected(config.workload == workload)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.set_workload(workload, window, cx)),
                )
        };

        let toolbar = self.toolbar.clone();
        h_flex()
            .on_children_prepainted(move |bounds, _, _| *toolbar.borrow_mut() = bounds)
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(border)
            .child(workload_button(Workload::Narrow, "narrow"))
            .child(workload_button(Workload::Wide, "wide"))
            .child(
                Button::new("last-row")
                    .small()
                    .ghost()
                    .label("Last row")
                    .on_click(cx.listener(|this, _, window, cx| this.go_to_last_row(window, cx))),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(format!("Synthetic data · seed {}", config.seed)),
            )
    }
}

impl Render for GridPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.restore_columns_after_first_frame(window, cx);
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        v_flex()
            .size_full()
            .children(self.config.map(|config| self.render_workloads(config, cx)))
            .child(
                div()
                    .id("grid-body")
                    .on_key_down(
                        cx.listener(|this, event, window, cx| this.copy_cell(event, window, cx)),
                    )
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    // Before the table: capture-phase listeners run in paint
                    // order, and the table's scroll mask stops propagation.
                    .child(scroll_observer(self.table.clone(), self.scroll.clone()))
                    .child(
                        DataTable::new(&self.table)
                            .small()
                            .bordered(false)
                            .header_row_height(px(36.)),
                    ),
            )
            .children(self.config.map(|_| {
                div()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .truncate()
                    .child(self.status(cx))
            }))
    }
}

pub struct GridStatus {
    table: Table,
    /// How many times the footer was drawn, and what it said the last time.
    #[cfg(feature = "trace")]
    draws: u64,
    #[cfg(feature = "trace")]
    drawn: Option<(String, String)>,
    _events: Subscription,
}

impl GridStatus {
    fn new(table: Table, cx: &mut Context<Self>) -> Self {
        let _events = cx.subscribe(&table, |_, _, event, cx| {
            if matches!(
                event,
                TableEvent::SelectCell(..)
                    | TableEvent::SelectRow(_)
                    | TableEvent::SelectColumn(_)
                    | TableEvent::ClearSelection
            ) {
                cx.notify();
            }
        });
        Self {
            table,
            #[cfg(feature = "trace")]
            draws: 0,
            #[cfg(feature = "trace")]
            drawn: None,
            _events,
        }
    }

    /// The footer's draw count and its last (shown value, tooltip); `None`
    /// text means the footer was drawn empty.
    #[cfg(feature = "trace")]
    pub(crate) fn fixture_drawn(&self) -> (u64, Option<(String, String)>) {
        (self.draws, self.drawn.clone())
    }
}

/// How a row is named to the reader: its place in the table when known,
/// else its place on the page, so no absolute number is ever invented.
fn row_name(source: &dyn GridSource, row: usize) -> String {
    if source.numbered() {
        format!("Row {}", thousands(source.row_offset() + row + 1))
    } else {
        format!("Row {} on this page", thousands(row + 1))
    }
}

/// The shown value and the tooltip for the selected cell of `source`.
fn footer_text(source: &dyn GridSource, row: usize, col: usize) -> (String, String) {
    let cell = source.cell_view(row, col);
    let label = cell.label();
    let value = if cell.is_preview() {
        format!("{}…", single_line(&label))
    } else {
        single_line(&label).into_owned()
    };
    let tooltip = if cell.is_preview() {
        format!(
            "{} · {}
Preview only · full value unavailable for copy
{}",
            source.column_name(col),
            row_name(source, row),
            cell.raw()
        )
    } else {
        format!(
            "{} · {}
{label}",
            source.column_name(col),
            row_name(source, row)
        )
    };
    (value, tooltip)
}

impl Render for GridStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let table = self.table.read(cx);
        let source = &table.delegate().source;
        let Some((row, col)) = table
            .selected_cell()
            .filter(|&(row, col)| row < source.row_count() && col < source.column_count())
        else {
            #[cfg(feature = "trace")]
            {
                self.draws += 1;
                self.drawn = None;
            }
            return div().id("selected-cell");
        };
        let (value, tooltip) = footer_text(source.as_ref(), row, col);
        let uuid = source.column_kind(col) == CellKind::Uuid;
        #[cfg(feature = "trace")]
        {
            self.draws += 1;
            self.drawn = Some((value.clone(), tooltip.clone()));
        }
        div()
            .id("selected-cell")
            .role(Role::Status)
            .aria_label(tooltip.clone())
            .min_w_0()
            .max_w_full()
            .truncate()
            .when(uuid, |el| {
                el.font_family(cx.theme().mono_font_family.clone())
            })
            .child(value)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
    }
}

fn gutter(label: impl Into<SharedString>, last_row: usize, cx: &App) -> Div {
    let width = if last_row >= 100_000 {
        68.
    } else if last_row >= 10_000 {
        54.
    } else {
        48.
    };
    h_flex()
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_end()
        .px(px(space::S))
        .border_r_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .text_color(cx.theme().muted_foreground)
        .text_size(px(text::META))
        .font_features(tabular_figures())
        .child(label.into())
}

fn single_line(text: &str) -> Cow<'_, str> {
    if text.contains(['\n', '\r', '\t', '\u{2028}', '\u{2029}']) {
        text.replace(['\n', '\r', '\t', '\u{2028}', '\u{2029}'], " ")
            .into()
    } else {
        text.into()
    }
}

fn cell_display(cell: &Cell, kind: CellKind, width: f32) -> (String, bool) {
    match cell {
        Cell::Null => return ("NULL".into(), true),
        Cell::Text(value) if value.is_empty() => return ("EMPTY".into(), true),
        Cell::Text(value) if value == "NULL" => return ("“NULL”".into(), false),
        _ => {}
    }
    let raw = cell.raw();
    let text: Cow<'_, str> = match kind {
        CellKind::Uuid => shorten_uuid(&raw, (width / 8.).floor() as usize),
        CellKind::Binary => {
            let end = raw.floor_char_boundary(raw.len().min(14));
            format!(
                "Binary {}{}",
                &raw[..end],
                if raw.len() > end && !cell.is_preview() {
                    "…"
                } else {
                    ""
                }
            )
            .into()
        }
        _ => display_text(&raw, width),
    };
    let shown = match single_line(&text) {
        Cow::Owned(line) => line,
        Cow::Borrowed(_) => text.into_owned(),
    };
    (shown, false)
}

/// How many leading columns it takes to fill `width` pixels, plus one.
fn columns_filling(source: &dyn GridSource, width: f32) -> usize {
    let count = source.column_count();
    let mut filled = 0.;
    for col in 0..count {
        filled += source.column_width(col);
        if filled >= width {
            return (col + 2).min(count);
        }
    }
    count
}

type Table = Entity<TableState<GridDelegate>>;

/// The table's vertical and horizontal scroll offsets.
fn scroll_offsets(table: &Table, cx: &App) -> (f32, f32) {
    let table = table.read(cx);
    let y = table
        .vertical_scroll_handle
        .0
        .borrow()
        .base_handle
        .offset()
        .y;
    let x = table.horizontal_scroll_handle.offset().x;
    (y.as_f32(), x.as_f32())
}

/// An invisible layer over the table that sees each wheel event before GPUI
/// applies it and, on the next frame, corrects the stored offset to the exact
/// position (see `grid::scroll`). Its hitbox does not block the table, and it
/// ignores wheel input while something covers the grid.
fn scroll_observer(table: Table, acc: Rc<RefCell<Accumulator>>) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if !phase.capture() || !hitbox.should_handle_scroll(window) {
                    return;
                }
                let delta = event.delta.pixel_delta(window.line_height());
                let (y, x) = scroll_offsets(&table, cx);
                if acc.borrow_mut().observe(
                    y,
                    x,
                    delta,
                    event.delta.precise().then_some(event.touch_phase),
                ) {
                    let (table, acc) = (table.clone(), acc.clone());
                    window.on_next_frame(move |_, cx| reconcile_scroll(&table, &acc, cx));
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Runs before the frame after wheel input, once GPUI has applied it.
fn reconcile_scroll(table: &Table, acc: &RefCell<Accumulator>, cx: &mut App) {
    let (y, x) = scroll_offsets(table, cx);
    let handle = table
        .read(cx)
        .vertical_scroll_handle
        .0
        .borrow()
        .base_handle
        .clone();
    let max = handle.max_offset().y.as_f32();
    if let Some(exact) = acc.borrow_mut().reconcile(y, x, max) {
        let mut offset = handle.offset();
        offset.y = px(exact);
        handle.set_offset(offset);
        table.update(cx, |_, cx| cx.notify());
    }
}

/// Narrower than any glyph a cell draws, so a cell never needs more
/// characters than its width divided by this.
const MIN_CHAR_WIDTH: f32 = 2.;

/// Cuts text to what a cell `width` pixels wide could show, marked with an
/// ellipsis. GPUI shapes the whole string before truncating it, so a long
/// value (hundreds of characters here, megabytes from a real database) would
/// otherwise be shaped in full for every row that scrolls into view. If the
/// cut text still overflows, GPUI truncates it as before, so what is drawn
/// does not change. Copy and screen readers use the full value.
///
/// The cut never splits a grapheme cluster (an emoji sequence, a flag, a
/// letter and its combining marks): it moves back to the start of the
/// cluster it falls in. Work stays proportional to `width`, not to the text.
fn display_text(text: &str, width: f32) -> Cow<'_, str> {
    let max_chars = (width / MIN_CHAR_WIDTH).ceil().max(1.) as usize + 1;
    // Bounded scan: at most `max_chars` characters, however long the text.
    let Some((cut, _)) = text.char_indices().nth(max_chars) else {
        return text.into();
    };
    let cut = cluster_start(text, cut);
    format!("{}…", &text[..cut]).into()
}

/// A first grapheme cluster longer than this is degenerate input (thousands
/// of stacked combining marks) and is cut inside rather than kept whole.
const MAX_CLUSTER_BYTES: usize = 256;

/// Where to cut `text` near byte offset `at` (a char boundary) without
/// splitting a grapheme cluster: the start of the cluster containing `at`.
/// If that is the first cluster, so moving back would leave nothing, keep it
/// whole when it ends within `MAX_CLUSTER_BYTES`, and otherwise cut at `at`.
/// Reads no further back than `at` and no further ahead than that limit.
fn cluster_start(text: &str, at: usize) -> usize {
    let mut cursor = GraphemeCursor::new(at, text.len(), true);
    // The whole prefix is one chunk, so the cursor never asks for more context.
    if cursor.is_boundary(text, 0).unwrap_or(true) {
        return at;
    }
    match cursor.prev_boundary(text, 0) {
        Ok(Some(start)) if start > 0 => start,
        _ => {
            // Give the cursor a bounded window: if the cluster does not end
            // inside it, it asks for the next chunk and we cut at `at`.
            let window = &text[..text.floor_char_boundary(at + MAX_CLUSTER_BYTES)];
            let mut cursor = GraphemeCursor::new(at, text.len(), true);
            match cursor.next_boundary(window, 0) {
                Ok(Some(end)) => end,
                _ => at,
            }
        }
    }
}

pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{cell_display, columns_filling, display_text, thousands};
    use crate::grid::{Cell, CellKind, GridSource, Synthetic, Workload};
    use unicode_segmentation::UnicodeSegmentation as _;

    #[test]
    fn first_frame_columns_cover_the_window() {
        let wide = Synthetic::with_rows(Workload::Wide, 10, 1);
        let shown = columns_filling(&wide, 1280.);
        let width: f32 = (0..shown - 1).map(|c| wide.column_width(c)).sum();
        assert!(width >= 1280., "{shown} columns span only {width} px");
        assert!(shown < 20, "{shown} columns for a 1280 px window");
        // Never more than the source has, and at least one.
        let narrow = Synthetic::with_rows(Workload::Narrow, 10, 1);
        assert_eq!(columns_filling(&narrow, 100_000.), 12);
        assert!(columns_filling(&narrow, 0.) >= 1);
    }

    #[test]
    fn display_text_is_bounded_by_width() {
        // 100 px holds at most 51 characters at 2 px each.
        assert_eq!(display_text("short", 100.), "short");
        let long = "x".repeat(500);
        let shown = display_text(&long, 100.);
        assert_eq!(shown.chars().count(), 52);
        assert!(shown.ends_with('…'));
        // Cuts on a character boundary in multibyte text.
        let arabic = "مرحبا ".repeat(100);
        let shown = display_text(&arabic, 40.);
        assert!(arabic.starts_with(shown.trim_end_matches('…')));
        // Exactly at the limit stays whole.
        let edge = "y".repeat(51);
        assert_eq!(display_text(&edge, 100.), edge);
    }

    /// Every cut lands on a grapheme cluster boundary, for every width.
    #[test]
    fn display_text_never_splits_a_grapheme_cluster() {
        let samples = [
            // ZWJ family sequence: 7 chars, one cluster.
            "👨‍👩‍👧‍👦".repeat(40),
            // Regional-indicator flags: 2 chars each.
            "🇯🇵🇺🇸🇧🇷".repeat(40),
            // Skin-tone modifier and variation selector.
            "👍🏽❤️".repeat(40),
            // Combining acute accent and a stack of three marks.
            "e\u{301}a\u{300}\u{316}\u{35c}".repeat(60),
            // Hangul jamo forming one syllable, Devanagari conjuncts.
            "\u{1100}\u{1161}\u{11a8}क्षि".repeat(60),
            // Mixed with ASCII and Arabic with harakat.
            "ab 👩🏽‍💻 مَرْحَبًا ".repeat(40),
        ];
        for text in &samples {
            let boundaries: Vec<usize> = text
                .grapheme_indices(true)
                .map(|(ix, _)| ix)
                .chain([text.len()])
                .collect();
            for width in 1..160 {
                let shown = display_text(text, width as f32);
                let kept = shown.strip_suffix('…').unwrap_or(&shown);
                assert!(text.starts_with(kept));
                assert!(
                    boundaries.binary_search(&kept.len()).is_ok(),
                    "width {width} split a cluster at byte {} of {text:?}",
                    kept.len()
                );
            }
        }
    }

    /// One pathological cluster longer than the budget is still cut, so a
    /// huge value cannot make every row shape it in full.
    #[test]
    fn display_text_stays_bounded_on_one_huge_cluster() {
        let zalgo = format!("a{}", "\u{301}".repeat(100_000));
        let shown = display_text(&zalgo, 100.);
        assert!(
            shown.chars().count() <= 53,
            "{} chars",
            shown.chars().count()
        );
        // A normal first cluster wider than a tiny budget is kept whole.
        let family = "👨‍👩‍👧‍👦";
        assert_eq!(display_text(&family.repeat(3), 1.), format!("{family}…"));
        // A megabyte of emoji sequences is cut to the same budget.
        let families = "👨‍👩‍👧‍👦".repeat(40_000);
        let shown = display_text(&families, 100.);
        assert!(shown.chars().count() <= 53);
    }

    #[test]
    fn visible_text_keeps_values_distinct_and_single_line() {
        let show = |cell, kind| cell_display(&cell, kind, 240.).0;
        assert_eq!(show(Cell::Null, CellKind::Text), "NULL");
        assert_eq!(show(Cell::Text("NULL".into()), CellKind::Text), "“NULL”");
        assert_eq!(show(Cell::Text(String::new()), CellKind::Text), "EMPTY");
        assert_eq!(show(Cell::Bool(false), CellKind::Boolean), "false");
        assert_eq!(show(Cell::Int(0), CellKind::Numeric), "0");
        assert_eq!(show(Cell::Text("[]".into()), CellKind::Json), "[]");
        assert_eq!(show(Cell::Text("{}".into()), CellKind::Text), "{}");
        assert_eq!(
            show(Cell::Text("שלום\n👩🏽‍💻\r\ne\u{301}".into()), CellKind::Text),
            "שלום 👩🏽‍💻  e\u{301}"
        );
        let binary = Cell::Preview(format!("\\x{}", "ab".repeat(255)));
        assert_eq!(show(binary, CellKind::Binary), "Binary \\xabababababab");
    }

    #[test]
    fn formats_counts() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000_000), "1,000,000");
    }
}
