//! Seeded, lazy test data. Every cell is a pure function of
//! (seed, row, column), so the source stores nothing per row and the same seed
//! always reproduces the same grid.

use super::{Cell, CellKind, GridSource};

pub const ROWS: usize = 1_000_000;

/// The two benchmark shapes from the performance plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Workload {
    /// 1M × 12
    Narrow,
    /// 1M × 500
    Wide,
}

impl Workload {
    pub fn columns(self) -> usize {
        match self {
            Workload::Narrow => 12,
            Workload::Wide => 500,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Workload::Narrow => "Narrow 1M × 12",
            Workload::Wide => "Wide 1M × 500",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "narrow" => Some(Workload::Narrow),
            "wide" => Some(Workload::Wide),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Id,
    Uuid,
    Name,
    Int,
    Float,
    Bool,
    Long,
    Emoji,
    Bidi,
    Json,
    Status,
    Timestamp,
}

impl Kind {
    /// The narrow grid uses each kind once; wide grids cycle through them.
    const ALL: [Kind; 12] = [
        Kind::Id,
        Kind::Uuid,
        Kind::Name,
        Kind::Int,
        Kind::Float,
        Kind::Bool,
        Kind::Long,
        Kind::Emoji,
        Kind::Bidi,
        Kind::Json,
        Kind::Status,
        Kind::Timestamp,
    ];

    fn name(self) -> &'static str {
        match self {
            Kind::Id => "id",
            Kind::Uuid => "uuid",
            Kind::Name => "name",
            Kind::Int => "quantity",
            Kind::Float => "amount",
            Kind::Bool => "active",
            Kind::Long => "notes",
            Kind::Emoji => "reaction",
            Kind::Bidi => "title",
            Kind::Json => "metadata",
            Kind::Status => "status",
            Kind::Timestamp => "created_at",
        }
    }

    fn width(self) -> f32 {
        match self {
            Kind::Id | Kind::Bool | Kind::Emoji => 90.,
            Kind::Int | Kind::Float | Kind::Status => 110.,
            Kind::Name | Kind::Timestamp => 170.,
            Kind::Bidi => 200.,
            Kind::Long => 280.,
            Kind::Uuid => 300.,
            Kind::Json => 340.,
        }
    }

    fn nullable(self) -> bool {
        !matches!(self, Kind::Id | Kind::Uuid)
    }
}

struct Column {
    name: String,
    kind: Kind,
}

pub struct Synthetic {
    seed: u64,
    rows: usize,
    columns: Vec<Column>,
}

impl Synthetic {
    #[cfg(test)]
    pub fn new(workload: Workload, seed: u64) -> Self {
        Self::with_shape(ROWS, workload.columns(), seed)
    }

    pub fn with_rows(workload: Workload, rows: usize, seed: u64) -> Self {
        Self::with_shape(rows, workload.columns(), seed)
    }

    pub fn with_shape(rows: usize, columns: usize, seed: u64) -> Self {
        let columns = (0..columns)
            .map(|ix| {
                let kind = if ix == 0 {
                    Kind::Id
                } else {
                    Kind::ALL[ix % Kind::ALL.len()]
                };
                let name = if ix < Kind::ALL.len() {
                    kind.name().to_string()
                } else {
                    format!("{}_{ix}", kind.name())
                };
                Column { name, kind }
            })
            .collect();
        Self {
            seed,
            rows,
            columns,
        }
    }

    fn hash(&self, row: usize, col: usize) -> u64 {
        mix(self.seed ^ mix(row as u64) ^ mix((col as u64) << 32 | 0x9e37))
    }
}

impl GridSource for Synthetic {
    fn row_count(&self) -> usize {
        self.rows
    }

    fn column_count(&self) -> usize {
        self.columns.len()
    }

    fn column_name(&self, col: usize) -> &str {
        &self.columns[col].name
    }

    fn column_type(&self, col: usize) -> &str {
        match self.columns[col].kind {
            Kind::Id | Kind::Int => "int8",
            Kind::Float => "float8",
            Kind::Uuid => "uuid",
            Kind::Timestamp => "timestamp",
            Kind::Bool => "bool",
            Kind::Json => "jsonb",
            _ => "text",
        }
    }

    fn column_kind(&self, col: usize) -> CellKind {
        CellKind::postgres(
            Some(self.column_type(col)),
            matches!(self.columns[col].kind, Kind::Id | Kind::Int | Kind::Float),
        )
    }

    fn column_width(&self, col: usize) -> f32 {
        self.columns[col].kind.width()
    }

    fn cell(&self, row: usize, col: usize) -> Cell {
        let kind = self.columns[col].kind;
        let h = self.hash(row, col);
        // About 5% nulls in nullable columns.
        if kind.nullable() && h.is_multiple_of(20) {
            return Cell::Null;
        }
        let pick = |list: &[&str], shift: u32| list[(h >> shift) as usize % list.len()].to_string();
        match kind {
            Kind::Id => Cell::Int(row as i64 + 1),
            Kind::Uuid => {
                let lo = mix(h);
                Cell::Text(format!(
                    "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
                    h >> 32,
                    (h >> 16) & 0xffff,
                    h & 0xfff,
                    (lo >> 48) & 0x3fff | 0x8000,
                    lo & 0xffff_ffff_ffff
                ))
            }
            Kind::Name => Cell::Text(format!("{} {}", pick(FIRST, 8), pick(LAST, 24))),
            Kind::Int => Cell::Int((h % 2_000_001) as i64 - 1_000_000),
            Kind::Float => Cell::Float((h >> 11) as f64 / (1u64 << 53) as f64 * 10_000.0),
            Kind::Bool => Cell::Bool(h & 2 == 2),
            Kind::Long => {
                // About 2% empty strings, kept distinct from NULL.
                if h % 50 == 1 {
                    return Cell::Text(String::new());
                }
                let words = 30 + (h >> 8) as usize % 50;
                let mut s = String::new();
                for i in 0..words {
                    if i > 0 {
                        s.push(' ');
                    }
                    s.push_str(LOREM[(mix(h + i as u64) as usize) % LOREM.len()]);
                }
                Cell::Text(s)
            }
            Kind::Emoji => Cell::Text(pick(EMOJI, 8)),
            Kind::Bidi => Cell::Text(format!("{} #{}", pick(BIDI, 8), row + 1)),
            Kind::Json => {
                let bytes = 2_000 + (h >> 16) as usize % 60_000;
                Cell::Json {
                    preview: format!(
                        r#"{{"id":{},"tags":["{}","{}"],"score":{},"payload":{{"items":[…]}}}}"#,
                        row + 1,
                        pick(STATUS, 8),
                        pick(LAST, 16),
                        h % 1000
                    ),
                    bytes,
                }
            }
            Kind::Status => Cell::Text(pick(STATUS, 8)),
            Kind::Timestamp => {
                // Seconds across 2020–2026, formatted without a date crate.
                let secs = 1_577_836_800 + h % 220_000_000;
                Cell::Text(format_timestamp(secs))
            }
        }
    }
}

/// SplitMix64 finalizer: a fast, well-distributed 64-bit mix.
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// UTC `YYYY-MM-DD HH:MM:SS` from Unix seconds.
fn format_timestamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

const FIRST: &[&str] = &[
    "Ada", "Grace", "Linus", "Margaret", "Ken", "Barbara", "Dennis", "Frances", "Edsger", "Radia",
    "Yukihiro", "Anders", "Sophie", "José", "Zoë", "Øystein",
];
const LAST: &[&str] = &[
    "Lovelace",
    "Hopper",
    "Torvalds",
    "Hamilton",
    "Thompson",
    "Liskov",
    "Ritchie",
    "Allen",
    "Dijkstra",
    "Perlman",
    "Matsumoto",
    "Hejlsberg",
    "Wilson",
    "Müller",
    "O'Brien",
    "Nakamura",
];
const STATUS: &[&str] = &[
    "pending", "active", "archived", "failed", "draft", "shipped",
];
const EMOJI: &[&str] = &[
    "👍",
    "🎉",
    "🚀",
    "❤️",
    "👩‍💻",
    "🇯🇵",
    "👍🏽",
    "🧑‍🤝‍🧑",
    "🐛",
    "✅",
    "🔥",
    "🤔",
];
const BIDI: &[&str] = &[
    "Order طلب جديد",
    "שלום world",
    "مرحبا 2026 hello",
    "Invoice חשבונית",
    "Plain English title",
    "Ticket تذكرة دعم",
];
const LOREM: &[&str] = &[
    "lorem",
    "ipsum",
    "dolor",
    "sit",
    "amet",
    "consectetur",
    "adipiscing",
    "elit",
    "sed",
    "do",
    "eiusmod",
    "tempor",
    "incididunt",
    "ut",
    "labore",
    "et",
    "dolore",
    "magna",
    "aliqua",
];

#[cfg(test)]
mod tests {
    use super::{Cell, GridSource, Synthetic, Workload, format_timestamp};

    /// Cost of producing one viewport of cells, to separate data generation
    /// from rendering in frame profiles. Run with
    /// `cargo test --release -- --ignored --nocapture viewport_cost`.
    #[test]
    #[ignore]
    fn viewport_cost() {
        let source = Synthetic::new(Workload::Wide, 42);
        let start = std::time::Instant::now();
        let frames = 2_000;
        let mut bytes = 0;
        for frame in 0..frames {
            for row in frame..frame + 22 {
                for col in 0..8 {
                    bytes += source.cell(row * 997, col).raw().len();
                }
            }
        }
        let per_cell = start.elapsed() / (frames * 22 * 8) as u32;
        println!("viewport_cost: {per_cell:?} per cell, {bytes} bytes");
    }

    #[test]
    fn same_seed_same_cells() {
        let a = Synthetic::new(Workload::Narrow, 7);
        let b = Synthetic::new(Workload::Narrow, 7);
        for (row, col) in [(0, 0), (12_345, 3), (999_999, 11)] {
            assert_eq!(a.cell(row, col), b.cell(row, col));
        }
    }

    #[test]
    fn different_seed_different_cells() {
        let a = Synthetic::new(Workload::Narrow, 1);
        let b = Synthetic::new(Workload::Narrow, 2);
        let differs = (0..100).any(|row| a.cell(row, 2) != b.cell(row, 2));
        assert!(differs);
    }

    #[test]
    fn shapes_match_the_plan() {
        let narrow = Synthetic::new(Workload::Narrow, 0);
        let wide = Synthetic::new(Workload::Wide, 0);
        assert_eq!((narrow.row_count(), narrow.column_count()), (1_000_000, 12));
        assert_eq!((wide.row_count(), wide.column_count()), (1_000_000, 500));
        assert_eq!(wide.column_name(499), "reaction_499");
    }

    #[test]
    fn last_row_is_reachable() {
        let wide = Synthetic::new(Workload::Wide, 42);
        assert_eq!(wide.cell(999_999, 0), Cell::Int(1_000_000));
        for col in 0..wide.column_count() {
            let _ = wide.cell(999_999, col);
        }
    }

    #[test]
    fn mixes_the_awkward_values() {
        let grid = Synthetic::new(Workload::Narrow, 42);
        let cells: Vec<Cell> = (0..2_000)
            .flat_map(|row| (0..12).map(move |col| (row, col)))
            .map(|(row, col)| grid.cell(row, col))
            .collect();
        let has = |f: fn(&Cell) -> bool| cells.iter().any(f);
        assert!(has(|c| *c == Cell::Null));
        assert!(has(|c| *c == Cell::Text(String::new())));
        assert!(has(|c| matches!(c, Cell::Text(s) if s.len() > 200)));
        assert!(has(|c| matches!(c, Cell::Text(s) if s.contains('‍'))));
        assert!(has(
            |c| matches!(c, Cell::Text(s) if s.contains('ש') || s.contains('ط'))
        ));
        assert!(has(
            |c| matches!(c, Cell::Json { bytes, .. } if *bytes > 10_000)
        ));
    }

    #[test]
    fn null_and_empty_read_differently() {
        assert_eq!(Cell::Null.label(), "SQL NULL");
        assert_eq!(Cell::Text(String::new()).label(), "Empty string");
    }

    #[test]
    fn timestamps_format_as_utc() {
        assert_eq!(format_timestamp(0), "1970-01-01 00:00:00");
        assert_eq!(format_timestamp(1_709_210_096), "2024-02-29 12:34:56");
    }
}
