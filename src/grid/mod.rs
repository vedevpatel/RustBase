//! Table grid: a small data interface and the view that renders it.

mod presentation;
mod scroll;
mod synthetic;
mod view;

pub use presentation::{CellKind, initial_width};
pub use synthetic::{ROWS, Synthetic, Workload};
pub use view::{GridPane, GridStatus, first_cell_at, run_check, thousands};

/// What the grid shows at launch; set from the command line.
#[derive(Clone, Copy, Debug)]
pub struct GridConfig {
    pub workload: Workload,
    pub seed: u64,
    pub rows: usize,
    /// Select this row's first cell and scroll it into view.
    pub start_row: Option<usize>,
}

impl Default for GridConfig {
    fn default() -> Self {
        Self {
            workload: Workload::Narrow,
            seed: 42,
            rows: ROWS,
            start_row: None,
        }
    }
}

/// One cell value as the grid draws it.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    /// The bounded prefix of a PostgreSQL value whose full text was unavailable.
    Preview(String),
    /// A JSON document shown as a bounded preview of its full size.
    Json {
        preview: String,
        bytes: usize,
    },
}

/// Where the grid gets its rows. Implementations produce a cell only when the
/// grid asks for it, so rows outside the viewport are never materialized.
/// Where a column stands in the view's sort, for its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortMark {
    pub descending: bool,
    /// 1-based priority among the sorted columns.
    pub priority: usize,
    /// How many columns are sorted.
    pub of: usize,
}

impl SortMark {
    /// Read aloud with the column's name.
    pub fn spoken(self) -> String {
        let direction = if self.descending {
            "descending"
        } else {
            "ascending"
        };
        if self.of > 1 {
            format!("sorted {direction}, {} of {}", self.priority, self.of)
        } else {
            format!("sorted {direction}")
        }
    }
}

pub trait GridSource: 'static {
    fn row_count(&self) -> usize;
    fn column_count(&self) -> usize;
    fn column_name(&self, col: usize) -> &str;
    fn column_type(&self, col: usize) -> &str;
    fn column_kind(&self, col: usize) -> CellKind;
    fn primary_key(&self, _col: usize) -> bool {
        false
    }
    fn row_offset(&self) -> usize {
        0
    }
    /// The column's place in the view's sort, if it is sorted.
    fn sort_mark(&self, _col: usize) -> Option<SortMark> {
        None
    }
    /// Whether rows have absolute numbers (`row_offset` + row + 1). A page
    /// whose place in the table is unknown has none: its gutter is blank,
    /// and labels name the row within the page instead.
    fn numbered(&self) -> bool {
        true
    }
    /// Initial column width in pixels.
    fn column_width(&self, _col: usize) -> f32 {
        180.
    }
    fn cell(&self, row: usize, col: usize) -> Cell;
    fn cell_view(&self, row: usize, col: usize) -> std::borrow::Cow<'_, Cell> {
        std::borrow::Cow::Owned(self.cell(row, col))
    }
}
