//! What the active filter says about itself (P2.1c.2): one chip for each
//! member of its top-level group, with grouping spelled out so precedence
//! never has to be guessed. No rendering and no connection.
//!
//! A chip shows values on screen, quoted, so SQL NULL (`is null`), the empty
//! string (`""`) and the text `NULL` (`"NULL"`) look different. Nothing here
//! is logged or stored.

use super::super::filter::{Arity, Condition, Expr, Filter, FilterError, Operand};
use super::super::metadata::TableMeta;
use super::filter_draft::{Logic, operator_label};

/// Longest value, in characters, a chip shows before it is cut.
const VALUE_CHARS: usize = 24;
/// Longest nested group a chip spells out before it is cut.
const GROUP_CHARS: usize = 64;
/// List items a chip names before "+n".
const LIST_ITEMS: usize = 3;

/// One member of the filter's top-level group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::postgres) struct Chip {
    pub text: String,
    /// Whether it is a parenthesised group of conditions.
    pub group: bool,
}

/// The chips, and how they combine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::postgres) struct Summary {
    /// How the chips combine; none for a single chip.
    pub logic: Option<Logic>,
    pub chips: Vec<Chip>,
}

pub(in crate::postgres) fn summarize(filter: &Filter, meta: &TableMeta) -> Summary {
    match filter.expr() {
        Expr::Condition(condition) => Summary {
            logic: None,
            chips: vec![Chip {
                text: condition_text(condition, meta),
                group: false,
            }],
        },
        Expr::All(members) | Expr::Any(members) => Summary {
            logic: match (filter.expr(), members.len()) {
                (_, 0 | 1) => None,
                (Expr::Any(_), _) => Some(Logic::Any),
                _ => Some(Logic::All),
            },
            chips: members
                .iter()
                .map(|member| Chip {
                    text: expr_text(member, meta, false),
                    group: !matches!(member, Expr::Condition(_)),
                })
                .collect(),
        },
    }
}

/// The filter without top-level member `member`; none when nothing is left.
pub(in crate::postgres) fn without(
    filter: &Filter,
    member: usize,
) -> Result<Option<Filter>, FilterError> {
    let (all, members) = match filter.expr() {
        Expr::Condition(_) => return Ok(None),
        Expr::All(members) => (true, members),
        Expr::Any(members) => (false, members),
    };
    let mut rest: Vec<Expr> = members
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != member)
        .map(|(_, expr)| expr.clone())
        .collect();
    match rest.len() {
        0 => Ok(None),
        1 => Filter::new(rest.remove(0)).map(Some),
        _ if all => Filter::new(Expr::all(rest)).map(Some),
        _ => Filter::new(Expr::any(rest)).map(Some),
    }
}

/// How many of `chips` fit in `budget` characters: always one, so a filter
/// is never hidden entirely, and the rest are counted by the "+n" chip.
pub(in crate::postgres) fn fit(chips: &[Chip], budget: usize) -> usize {
    let mut used = 0;
    for (index, chip) in chips.iter().enumerate() {
        // The chip's text, its padding and its remove button.
        used += chip.text.chars().count() + 6;
        if used > budget && index > 0 {
            return index;
        }
    }
    chips.len()
}

fn expr_text(expr: &Expr, meta: &TableMeta, nested: bool) -> String {
    match expr {
        Expr::Condition(condition) => condition_text(condition, meta),
        Expr::All(members) | Expr::Any(members) => {
            let word = if matches!(expr, Expr::All(_)) {
                " and "
            } else {
                " or "
            };
            let inner = members
                .iter()
                .map(|member| expr_text(member, meta, true))
                .collect::<Vec<_>>()
                .join(word);
            let text = format!("({inner})");
            if nested {
                text
            } else {
                clip(&text, GROUP_CHARS)
            }
        }
    }
}

fn condition_text(condition: &Condition, meta: &TableMeta) -> String {
    let name = meta
        .columns
        .iter()
        .find(|column| column.attnum == condition.column.attnum)
        .map_or("(dropped column)", |column| column.name.as_str());
    let operator = operator_label(condition.operator);
    match (&condition.operand, condition.operator.arity()) {
        (Operand::One(value), Arity::One) => {
            format!("{name} {operator} {}", quoted(value.as_str()))
        }
        (Operand::List(values), Arity::List) => {
            let shown: Vec<_> = values
                .iter()
                .take(LIST_ITEMS)
                .map(|value| quoted(value.as_str()))
                .collect();
            let more = values.len().saturating_sub(LIST_ITEMS);
            let tail = if more > 0 {
                format!(", +{more}")
            } else {
                String::new()
            };
            format!("{name} {operator} ({}{tail})", shown.join(", "))
        }
        _ => format!("{name} {operator}"),
    }
}

/// A value in quotes, with control characters escaped and a long one cut.
pub(in crate::postgres) fn quoted(value: &str) -> String {
    let escaped: String = value.chars().flat_map(char::escape_debug).collect();
    format!("\"{}\"", clip(&escaped, VALUE_CHARS))
}

fn clip(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        text.to_owned()
    } else {
        let head: String = text.chars().take(chars.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::filter::{ColumnRef, Operator};
    use super::*;

    fn meta() -> TableMeta {
        TableMeta::for_test(&[
            ("id", "int4", 23, "N", Some(1), true, true),
            ("name", "text", 25, "S", None, false, true),
        ])
    }

    fn name(meta: &TableMeta) -> ColumnRef {
        ColumnRef::of(meta, 1)
    }

    fn filter(expr: Expr) -> Filter {
        Filter::new(expr).unwrap()
    }

    #[test]
    fn null_empty_and_the_word_null_read_differently() {
        let meta = meta();
        let column = name(&meta);
        let texts: Vec<_> = [
            Condition::unary(column, Operator::IsNull),
            Condition::value(column, Operator::Equal, ""),
            Condition::value(column, Operator::Equal, "NULL"),
        ]
        .into_iter()
        .map(|condition| {
            summarize(&filter(Expr::Condition(condition)), &meta).chips[0]
                .text
                .clone()
        })
        .collect();
        assert_eq!(texts, ["name is null", "name = \"\"", "name = \"NULL\""]);
    }

    #[test]
    fn grouping_is_spelled_out() {
        let meta = meta();
        let column = name(&meta);
        let a = Expr::Condition(Condition::value(column, Operator::Equal, "a"));
        let b = Expr::Condition(Condition::value(column, Operator::Equal, "b"));
        let c = Expr::Condition(Condition::unary(column, Operator::IsNull));
        let summary = summarize(
            &filter(Expr::all([a.clone(), Expr::any([b.clone(), c.clone()])])),
            &meta,
        );
        assert_eq!(summary.logic, Some(Logic::All));
        assert_eq!(
            summary.chips[1],
            Chip {
                text: "(name = \"b\" or name is null)".into(),
                group: true
            }
        );
        let summary = summarize(&filter(Expr::any([a, Expr::all([b, c])])), &meta);
        assert_eq!(summary.logic, Some(Logic::Any));
        assert_eq!(summary.chips[1].text, "(name = \"b\" and name is null)");
    }

    #[test]
    fn long_values_and_lists_are_cut_and_lines_are_escaped() {
        let meta = meta();
        let column = name(&meta);
        let long = "x".repeat(100);
        let text = &summarize(
            &filter(Expr::Condition(Condition::value(
                column,
                Operator::Equal,
                &long,
            ))),
            &meta,
        )
        .chips[0]
            .text;
        assert!(text.chars().count() < 40 && text.ends_with("…\""), "{text}");
        let list = summarize(
            &filter(Expr::Condition(Condition::list(
                column,
                Operator::In,
                ["a,b", "line\nbreak", "c", "d", "e"],
            ))),
            &meta,
        );
        assert_eq!(
            list.chips[0].text,
            "name in (\"a,b\", \"line\\nbreak\", \"c\", +2)"
        );
    }

    #[test]
    fn a_member_is_removed_and_the_rest_stays_one_filter() {
        let meta = meta();
        let column = name(&meta);
        let one = Expr::Condition(Condition::value(column, Operator::Equal, "1"));
        let two = Expr::Condition(Condition::value(column, Operator::Equal, "2"));
        let three = Expr::Condition(Condition::value(column, Operator::Equal, "3"));
        let all = filter(Expr::any([one.clone(), two.clone(), three.clone()]));
        let rest = without(&all, 1).unwrap().unwrap();
        assert_eq!(rest, filter(Expr::any([one.clone(), three])));
        let single = without(&rest, 0).unwrap().unwrap();
        assert_eq!(
            single,
            filter(Expr::Condition(Condition::value(
                column,
                Operator::Equal,
                "3"
            )))
        );
        assert!(without(&single, 0).unwrap().is_none());
    }

    #[test]
    fn at_least_one_chip_always_shows() {
        let chips: Vec<_> = (0..5)
            .map(|index| Chip {
                text: format!("column {index} = \"value\""),
                group: false,
            })
            .collect();
        assert_eq!(fit(&chips, 0), 1);
        assert_eq!(fit(&chips, 1000), 5);
        let two = fit(&chips, 50);
        assert!((1..5).contains(&two));
    }
}
