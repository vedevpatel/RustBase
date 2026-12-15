//! Presentation rules for the PostgreSQL text wire format and synthetic values.

use std::borrow::Cow;

use super::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    Text,
    Numeric,
    Uuid,
    Temporal,
    Boolean,
    Json,
    Binary,
}

impl CellKind {
    pub fn postgres(system_type: Option<&str>, numeric: bool) -> Self {
        match system_type {
            Some("uuid") => Self::Uuid,
            Some("date" | "time" | "timetz" | "timestamp" | "timestamptz") => Self::Temporal,
            Some("bool") => Self::Boolean,
            Some("json" | "jsonb") => Self::Json,
            Some("bytea") => Self::Binary,
            _ if numeric => Self::Numeric,
            _ => Self::Text,
        }
    }
}

impl Cell {
    /// The server's available text (including whitespace), or the synthetic equivalent.
    pub fn raw(&self) -> Cow<'_, str> {
        match self {
            Self::Null => "".into(),
            Self::Bool(b) => if *b { "true" } else { "false" }.into(),
            Self::Int(n) => n.to_string().into(),
            Self::Float(n) => n.to_string().into(),
            Self::Text(s) | Self::Preview(s) | Self::Json { preview: s, .. } => s.as_str().into(),
        }
    }

    pub fn is_preview(&self) -> bool {
        match self {
            Self::Preview(_) => true,
            Self::Json { preview, bytes } => preview.len() < *bytes,
            _ => false,
        }
    }

    /// SQL NULL leaves the clipboard untouched. Empty text copies zero characters.
    pub fn clipboard_text(&self) -> Option<String> {
        (!matches!(self, Self::Null) && !self.is_preview()).then(|| self.raw().into_owned())
    }

    pub fn label(&self) -> String {
        match self {
            Self::Null => "SQL NULL".into(),
            Self::Text(s) if s.is_empty() => "Empty string".into(),
            Self::Text(s) if s == "NULL" => "Text: NULL".into(),
            cell if cell.is_preview() => format!("Preview only: {}", cell.raw()),
            cell => cell.raw().into_owned(),
        }
    }
}

/// Use the monospace character budget. Only canonical, ASCII UUIDs are
/// shortened from both ends.
pub fn shorten_uuid(text: &str, chars: usize) -> Cow<'_, str> {
    if text.len() != 36 || !text.is_ascii() || chars >= text.len() {
        return text.into();
    }
    let keep = chars.saturating_sub(1);
    if keep < 2 {
        return "…".into();
    }
    let tail = keep / 2;
    format!("{}…{}", &text[..keep - tail], &text[text.len() - tail..]).into()
}

/// An approximate initial width using type and the first few already loaded
/// values. The type supplies bounds so one long value cannot take over the grid.
pub fn initial_width<'a>(
    kind: CellKind,
    name: &str,
    type_name: &str,
    key: bool,
    sample: impl Iterator<Item = &'a Cell>,
) -> f32 {
    let (min, max, glyph) = match kind {
        CellKind::Numeric => (88., 228., 7.5),
        CellKind::Uuid => (180., 212., 7.8),
        CellKind::Temporal => (176., 252., 7.5),
        CellKind::Boolean => (84., 148., 7.),
        CellKind::Binary => (104., 176., 7.),
        CellKind::Json => (128., 220., 7.),
        CellKind::Text => (112., 240., 7.),
    };
    let header = (name.chars().count() as f32 * 7.)
        + (type_name.chars().count() as f32 * 6.)
        + if key { 37. } else { 24. };
    let values = match kind {
        CellKind::Uuid | CellKind::Binary | CellKind::Boolean => 0.,
        _ => {
            sample
                .take(12)
                .map(|cell| {
                    cell.raw()
                        .chars()
                        .take(36)
                        .take_while(|&c| !matches!(c, '\n' | '\r'))
                        .count()
                })
                .max()
                .unwrap_or(0) as f32
                * glyph
                + 20.
        }
    };
    header.max(values).clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_shortening_preserves_both_ends_and_copy() {
        let first = "550e8400-e29b-41d4-a716-446655440000";
        let second = "550e8400-e29b-41d4-a716-446655440001";
        assert_eq!(shorten_uuid(first, 15), "550e840…5440000");
        assert_eq!(shorten_uuid(first, 21), "550e8400-e…6655440000");
        assert_eq!(shorten_uuid(first, 36), first);
        assert_eq!(shorten_uuid(first, 4), "55…0");
        assert_ne!(shorten_uuid(first, 15), shorten_uuid(second, 15));
        assert_eq!(shorten_uuid("not a uuid", 4), "not a uuid");
        let cell = Cell::Text(first.into());
        assert_eq!(cell.clipboard_text().as_deref(), Some(first));
    }

    #[test]
    fn copy_only_complete_values_and_keep_meaningful_empty_values() {
        assert_eq!(Cell::Null.clipboard_text(), None);
        assert_eq!(
            Cell::Text(String::new()).clipboard_text().as_deref(),
            Some("")
        );
        for value in [
            "NULL",
            "0",
            "false",
            "{}",
            "[]",
            "complete…",
            "9223372036854775807",
            "-9223372036854775808",
            "-12345678901234567890.00000000000000000001",
            "+0.00000000000000000001",
            "2026-12-15",
            "2026-12-15 00:07:08.123456",
            "2026-12-15 00:07:08.123456-08",
            "\\x00ff",
            "مَرْحَبًا 👩🏽‍💻 e\u{301}\nאבג",
        ] {
            let cell = Cell::Text(value.into());
            assert_eq!(cell.clipboard_text().as_deref(), Some(value));
            let partial = Cell::Preview(value.into());
            assert_eq!(partial.clipboard_text(), None);
            assert!(partial.label().starts_with("Preview only"));
        }
        assert_eq!(
            Cell::Json {
                preview: "[]".into(),
                bytes: 2
            }
            .clipboard_text()
            .as_deref(),
            Some("[]")
        );
        assert_eq!(
            Cell::Json {
                preview: "[]".into(),
                bytes: 3
            }
            .clipboard_text(),
            None
        );
    }

    #[test]
    fn sizing_samples_at_most_twelve_values_and_bounds_outliers() {
        use CellKind::*;
        let short = Cell::Text("42".into());
        let long = Cell::Text("1".repeat(512));
        let name = "col";
        let baseline = initial_width(Numeric, name, "int8", false, [&short].into_iter());
        let untaken_outlier = std::iter::repeat_n(&short, 12).chain([&long]);
        assert_eq!(
            initial_width(Numeric, name, "int8", false, untaken_outlier),
            baseline
        );
        assert!(initial_width(Numeric, name, "int8", false, [&long].into_iter()) > baseline);
        assert_eq!(
            initial_width(
                Json,
                &"name".repeat(100),
                "json",
                false,
                [&long].into_iter()
            ),
            220.
        );
        assert!(
            initial_width(Temporal, name, "timestamptz", false, [&short].into_iter()) > baseline
        );
        assert_eq!(CellKind::postgres(Some("bytea"), false), Binary);
        assert_eq!(CellKind::postgres(None, false), Text);
    }
}
