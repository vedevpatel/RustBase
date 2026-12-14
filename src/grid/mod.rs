//! Table grid: a small data interface and the view that renders it.

mod scroll;
mod synthetic;
mod view;

pub use synthetic::{ROWS, Synthetic, Workload};
pub use view::{GridPane, first_cell_at, run_check};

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
    /// A JSON document shown as a bounded preview of its full size.
    Json {
        preview: String,
        bytes: usize,
    },
}

impl Cell {
    /// Plain text for copying, export and screen readers.
    pub fn text(&self) -> String {
        match self {
            Cell::Null => "NULL".into(),
            Cell::Bool(b) => b.to_string(),
            Cell::Int(n) => n.to_string(),
            Cell::Float(f) => format!("{f:.2}"),
            Cell::Text(s) if s.is_empty() => "EMPTY".into(),
            Cell::Text(s) => s.clone(),
            Cell::Json { preview, .. } => preview.clone(),
        }
    }
}

/// Where the grid gets its rows. Implementations produce a cell only when the
/// grid asks for it, so rows outside the viewport are never materialized.
pub trait GridSource: 'static {
    fn row_count(&self) -> usize;
    fn column_count(&self) -> usize;
    fn column_name(&self, col: usize) -> &str;
    /// Whether the column holds numbers, which the grid right-aligns.
    fn numeric(&self, col: usize) -> bool;
    /// Initial column width in pixels.
    fn column_width(&self, _col: usize) -> f32 {
        180.
    }
    fn cell(&self, row: usize, col: usize) -> Cell;
}
