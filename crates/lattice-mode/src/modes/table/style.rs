//! Table styling: `table-mode` colours the pipe tables of every buffer it is
//! on in, whatever the major, behind `table.highlight`.
//!
//! Four things are styled, each from what the line itself says:
//!
//! - a cell row's `|` borders (`table.border`);
//! - a rule row, `|---|---|` or org's `|---+---|` (`table.rule`), and its
//!   alignment colons (`table.align`);
//! - the header: the cells of a table's first row when a rule row follows it
//!   (`table.header`), as markdown and org both write it.
//!
//! A line is styled from itself and its two neighbours, never from a scan of
//! the table: the source runs for the rows an edit rebuilds, on the edit path,
//! so its cost must be the lines asked for. Code is left alone through the
//! code-block lines the syntax tree marks, rather than by counting fences from
//! the top of the file, which would cost the file on every keystroke.
//!
//! A `\|` is cell text, not a border, as the aligner reads it.

use std::ops::Range;
use std::sync::Arc;

use lattice_config::ConfigRegistry;
use lattice_theme::{ElementId, ElementName, ThemeRegistry};

use super::model::{is_table_line, separator_join};
use crate::style_source::{LineStyle, StyleContext, StyleSource, StyleSpan};

lattice_config::groups! {
    /// Pipe tables, in every buffer `table-mode` is on in.
    pub Table = "table";
}

lattice_config::options! {
    group = Table;

    /// Colour pipe tables: their borders, rule rows and header row. Off
    /// leaves them as the major writes them; aligning and moving between
    /// cells work either way.
    #[name("table.highlight")]
    pub TableHighlight: bool = true;
}

/// The elements a table takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableElements {
    /// A cell row's `|` borders.
    pub border: ElementId,
    /// A rule row, the colons apart.
    pub rule: ElementId,
    /// A rule row's alignment colons.
    pub align: ElementId,
    /// The header row's cell text.
    pub header: ElementId,
}

impl TableElements {
    /// The four `table.*` elements from the theme registry, which registers
    /// them at boot. `None` if any is missing.
    pub fn from_registry(theme: &dyn ThemeRegistry) -> Option<Self> {
        let id = |name: &'static str| theme.id(&ElementName::from_static(name));
        Some(Self {
            border: id("table.border")?,
            rule: id("table.rule")?,
            align: id("table.align")?,
            header: id("table.header")?,
        })
    }
}

/// Styles one buffer's pipe tables.
#[derive(Debug)]
pub struct TableStyles {
    elements: TableElements,
    /// Read on every call, so `:set notable.highlight` takes effect at once.
    config: Option<Arc<ConfigRegistry>>,
}

impl TableStyles {
    /// Styles with `elements`, gated on `table.highlight` from `config`. With
    /// no config the tables are styled.
    pub fn new(elements: TableElements, config: Option<Arc<ConfigRegistry>>) -> Self {
        Self { elements, config }
    }

    fn enabled(&self) -> bool {
        self.config
            .as_ref()
            .and_then(|c| c.get_typed::<TableHighlight>())
            .is_none_or(|on| *on)
    }
}

impl StyleSource for TableStyles {
    /// Moves when `table.highlight` is switched, which restyles every table.
    fn version(&self) -> u64 {
        u64::from(self.enabled())
    }

    fn styles(&self, cx: &StyleContext<'_>, lines: Range<u32>) -> Vec<LineStyle> {
        if !self.enabled() {
            return Vec::new();
        }
        let line = |n: u32| cx.snapshot.buffer.line(n);
        let is_table = |n: u32| !cx.in_code_block(n) && line(n).is_some_and(|t| is_table_line(&t));
        lines
            .filter(|&n| !cx.in_code_block(n))
            .filter_map(|n| {
                let text = line(n)?;
                if !is_table_line(&text) {
                    return None;
                }
                let spans = if separator_join(&text).is_some() {
                    rule_spans(&text, &self.elements)
                } else {
                    let header = (n == 0 || !is_table(n - 1))
                        && line(n + 1).is_some_and(|next| separator_join(&next).is_some());
                    cell_spans(&text, &self.elements, header)
                };
                Some(LineStyle {
                    line: n,
                    spans,
                    row: None,
                })
            })
            .collect()
    }
}

/// A rule row: the whole row dim, its alignment colons apart.
fn rule_spans(text: &str, el: &TableElements) -> Vec<StyleSpan> {
    let start = (text.len() - text.trim_start().len()) as u32;
    let end = text.trim_end().len() as u32;
    let mut spans = Vec::new();
    let mut from = start;
    for (i, _) in text.match_indices(':') {
        let i = i as u32;
        if from < i {
            spans.push(span(from..i, el.rule));
        }
        spans.push(span(i..i + 1, el.align));
        from = i + 1;
    }
    if from < end {
        spans.push(span(from..end, el.rule));
    }
    spans
}

/// A cell row: each unescaped `|` a border, and in a header row each cell's
/// text, trimmed of its padding, the header.
fn cell_spans(text: &str, el: &TableElements, header: bool) -> Vec<StyleSpan> {
    let mut spans = Vec::new();
    let mut cell_start: Option<u32> = None;
    let mut escaped = false;
    for (i, ch) in text.char_indices() {
        let i = i as u32;
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '|' => {
                if header && let Some(start) = cell_start {
                    push_trimmed(&mut spans, text, start..i, el.header);
                }
                spans.push(span(i..i + 1, el.border));
                cell_start = Some(i + 1);
            }
            _ => {}
        }
    }
    spans
}

fn push_trimmed(spans: &mut Vec<StyleSpan>, text: &str, range: Range<u32>, element: ElementId) {
    let cell = &text[range.start as usize..range.end as usize];
    let lead = (cell.len() - cell.trim_start().len()) as u32;
    let trimmed = cell.trim().len() as u32;
    if trimmed > 0 {
        let start = range.start + lead;
        spans.push(span(start..start + trimmed, element));
    }
}

fn span(bytes: Range<u32>, element: ElementId) -> StyleSpan {
    StyleSpan { bytes, element }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use lattice_runtime::DocumentSnapshot;

    const EL: TableElements = TableElements {
        border: ElementId(1),
        rule: ElementId(2),
        align: ElementId(3),
        header: ElementId(4),
    };

    fn snapshot(text: &str) -> DocumentSnapshot {
        DocumentSnapshot::__bench_from_document(&lattice_core::Document::from_text(text))
    }

    fn styled(text: &str, code: &[u32]) -> Vec<LineStyle> {
        let snap = snapshot(text);
        let cx = StyleContext {
            snapshot: &snap,
            code_block_lines: code,
        };
        TableStyles::new(EL, None).styles(&cx, 0..snap.buffer.rope_line_count())
    }

    /// What each span of `line` covers, as `(text, element)`.
    fn covered<'a>(line: &'a str, style: &LineStyle) -> Vec<(&'a str, ElementId)> {
        style
            .spans
            .iter()
            .map(|s| {
                (
                    &line[s.bytes.start as usize..s.bytes.end as usize],
                    s.element,
                )
            })
            .collect()
    }

    const TABLE: &str = "| name | kind |\n|:-----|-----:|\n| a    | b    |\n";

    #[test]
    fn the_first_row_above_a_rule_is_the_header() {
        let got = styled(TABLE, &[]);
        assert_eq!(
            covered("| name | kind |", &got[0]),
            vec![
                ("|", EL.border),
                ("name", EL.header),
                ("|", EL.border),
                ("kind", EL.header),
                ("|", EL.border),
            ]
        );
    }

    #[test]
    fn a_rule_row_is_dim_with_its_colons_marked() {
        let got = styled(TABLE, &[]);
        let rule = "|:-----|-----:|";
        assert_eq!(
            covered(rule, &got[1]),
            vec![
                ("|", EL.rule),
                (":", EL.align),
                ("-----|-----", EL.rule),
                (":", EL.align),
                ("|", EL.rule),
            ]
        );
    }

    #[test]
    fn a_body_row_has_borders_only() {
        let got = styled(TABLE, &[]);
        let body = "| a    | b    |";
        assert!(
            covered(body, &got[2])
                .iter()
                .all(|(t, e)| *t == "|" && *e == EL.border)
        );
        assert_eq!(got[2].row, None);
    }

    #[test]
    fn org_tables_are_styled_the_same() {
        let got = styled("| a | b |\n|---+---|\n| 1 | 2 |\n", &[]);
        assert_eq!(got.len(), 3);
        assert_eq!(covered("| a | b |", &got[0])[1], ("a", EL.header));
        assert!(got[1].spans.iter().all(|s| s.element == EL.rule));
    }

    #[test]
    fn a_table_without_a_rule_has_no_header() {
        let got = styled("| a | b |\n| 1 | 2 |\n", &[]);
        assert!(
            got.iter()
                .flat_map(|s| &s.spans)
                .all(|s| s.element == EL.border)
        );
    }

    #[test]
    fn an_escaped_pipe_is_cell_text() {
        let line = r"| a \| b | c |";
        let got = styled(&format!("{line}\n"), &[]);
        let borders = covered(line, &got[0])
            .iter()
            .filter(|(_, e)| *e == EL.border)
            .count();
        assert_eq!(borders, 3);
    }

    #[test]
    fn lines_inside_a_code_block_are_left_alone() {
        let text = "```\n| a | b |\n|---|---|\n```\n| x | y |\n";
        let got = styled(text, &[0, 1, 2, 3]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].line, 4);
    }

    #[test]
    fn a_row_below_code_is_not_read_as_a_header_from_the_code() {
        // The line above is inside a block, so the table starts here.
        let got = styled("|---|\n| h |\n|---|\n", &[0]);
        let header = got.iter().find(|s| s.line == 1).unwrap();
        assert!(header.spans.iter().any(|s| s.element == EL.header));
    }

    #[test]
    fn prose_is_not_styled() {
        assert!(styled("a | b\n`x | y`\n", &[]).is_empty());
    }

    #[test]
    fn only_the_lines_asked_for_are_answered() {
        let snap = snapshot(TABLE);
        let cx = StyleContext {
            snapshot: &snap,
            code_block_lines: &[],
        };
        let got = TableStyles::new(EL, None).styles(&cx, 1..2);
        assert_eq!(got.iter().map(|s| s.line).collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn switching_the_option_off_styles_nothing_and_moves_the_version() {
        let config = Arc::new(ConfigRegistry::new());
        config.init_from_linkme();
        let source = TableStyles::new(EL, Some(config.clone()));
        let on = source.version();
        config.set_typed::<TableHighlight>(false).unwrap();
        assert_ne!(source.version(), on);
        let snap = snapshot(TABLE);
        let cx = StyleContext {
            snapshot: &snap,
            code_block_lines: &[],
        };
        assert!(source.styles(&cx, 0..3).is_empty());
    }
}
