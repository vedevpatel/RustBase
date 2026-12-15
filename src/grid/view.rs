use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Instant;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use unicode_segmentation::GraphemeCursor;

use super::scroll::Accumulator;
use super::{Cell, GridConfig, GridSource, Synthetic, Workload};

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
    pane: WeakEntity<GridPane>,
}

impl GridDelegate {
    fn new(source: Box<dyn GridSource>, pane: WeakEntity<GridPane>) -> Self {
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
            pane,
        }
    }

    fn cell(&self, row: usize, col: usize, counter: &std::cell::Cell<u64>) -> Cell {
        counter.set(counter.get() + 1);
        self.source.cell(row, col)
    }

    /// Redraws the status bar after the table settles.
    fn notify_pane(&self, cx: &mut App) {
        let pane = self.pane.clone();
        cx.defer(move |cx| {
            let _ = pane.update(cx, |_, cx| cx.notify());
        });
    }
}

impl TableDelegate for GridDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.columns_shown
    }

    fn rows_count(&self, _: &App) -> usize {
        self.source.row_count()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = Column::new(
            SharedString::from(format!("c{col_ix}")),
            self.source.column_name(col_ix).to_string(),
        )
        .width(px(self.source.column_width(col_ix)));
        if self.source.numeric(col_ix) {
            column.text_right()
        } else {
            column
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        FIRST_CELL.get_or_init(Instant::now);
        #[cfg(feature = "trace")]
        if std::mem::take(&mut self.trace_first_cell) {
            crate::metrics::mark("postgres page first cell drawn");
        }
        let muted = cx.theme().muted_foreground;
        let width = self.widths.get(col_ix).copied().unwrap_or(f32::MAX);
        match self.cell(row_ix, col_ix, &self.drawn) {
            Cell::Null => div().italic().text_color(muted).child("NULL"),
            Cell::Text(s) if s.is_empty() => div().italic().text_color(muted).child("EMPTY"),
            Cell::Json { preview, bytes } => h_flex()
                .gap_2()
                .overflow_hidden()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(display_text(preview, width)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(muted)
                        .child(format_bytes(bytes)),
                ),
            cell => div().truncate().child(display_text(cell.text(), width)),
        }
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        Some(self.cell(row_ix, col_ix, &self.labelled).text().into())
    }

    /// The default joins every column's label, so with assistive technology
    /// connected each visible row of the wide grid built 500 labels a frame.
    /// Name the row by the columns on screen instead, as a sighted reader
    /// sees it; the focused cell is still announced on its own.
    fn row_label(&self, row_ix: usize, _: &App) -> Option<SharedString> {
        let mut label = format!("Row {}", thousands(row_ix + 1));
        for col in self.visible_cols.clone() {
            let text = self.cell(row_ix, col, &self.labelled).text();
            if !text.is_empty() {
                label.push_str(", ");
                label.push_str(&text);
            }
        }
        Some(label.into())
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        match self.cell(row_ix, col_ix, &self.labelled) {
            Cell::Null => String::new(),
            cell => cell.text(),
        }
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
        let mut delegate = GridDelegate::new(source, cx.entity().downgrade());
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
                .loop_selection(false)
                .sortable(false)
                .col_movable(false)
        });
        let _events = cx.subscribe(&table, |_, table, event: &TableEvent, cx| {
            if let TableEvent::ColumnWidthsChanged(widths) = event {
                let widths = widths.iter().map(|w| w.as_f32()).collect();
                table.update(cx, |table, _| table.delegate_mut().widths = widths);
            }
            cx.notify();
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
        Self {
            table,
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

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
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
            let pane = table.delegate().pane.clone();
            *table.delegate_mut() = GridDelegate::new(source, pane);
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
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    // Before the table: capture-phase listeners run in paint
                    // order, and the table's scroll mask stops propagation.
                    .child(scroll_observer(self.table.clone(), self.scroll.clone()))
                    .child(DataTable::new(&self.table).stripe(true)),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .child(self.status(cx)),
            )
    }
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
fn display_text(text: String, width: f32) -> String {
    let max_chars = (width / MIN_CHAR_WIDTH).ceil().max(1.) as usize + 1;
    // Bounded scan: at most `max_chars` characters, however long the text.
    let Some((cut, _)) = text.char_indices().nth(max_chars) else {
        return text;
    };
    let cut = cluster_start(&text, cut);
    let mut text = text;
    text.truncate(cut);
    text.push('…');
    text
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

fn thousands(n: usize) -> String {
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

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{columns_filling, display_text, format_bytes, thousands};
    use crate::grid::{GridSource, Synthetic, Workload};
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
        assert_eq!(display_text("short".into(), 100.), "short");
        let long = "x".repeat(500);
        let shown = display_text(long, 100.);
        assert_eq!(shown.chars().count(), 52);
        assert!(shown.ends_with('…'));
        // Cuts on a character boundary in multibyte text.
        let arabic = "مرحبا ".repeat(100);
        let shown = display_text(arabic.clone(), 40.);
        assert!(arabic.starts_with(shown.trim_end_matches('…')));
        // Exactly at the limit stays whole.
        let edge = "y".repeat(51);
        assert_eq!(display_text(edge.clone(), 100.), edge);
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
                let shown = display_text(text.clone(), width as f32);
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
        let shown = display_text(zalgo, 100.);
        assert!(
            shown.chars().count() <= 53,
            "{} chars",
            shown.chars().count()
        );
        // A normal first cluster wider than a tiny budget is kept whole.
        let family = "👨‍👩‍👧‍👦";
        assert_eq!(display_text(family.repeat(3), 1.), format!("{family}…"));
        // A megabyte of emoji sequences is cut to the same budget.
        let families = "👨‍👩‍👧‍👦".repeat(40_000);
        let shown = display_text(families, 100.);
        assert!(shown.chars().count() <= 53);
    }

    #[test]
    fn formats_counts() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000_000), "1,000,000");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(8_400), "8.2 KB");
    }
}
