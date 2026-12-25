//! Placement rules files: `rules.toml` in the user's or a project's layouts
//! directory, read into the rules the plugin publishes for the host to
//! match on every open. Format: `docs/dev/architecture/layout.md` §8.3.
//!
//! Pure, so every form and every error is tested without a host. A file
//! with a rule that does not read is refused whole, naming the rule's line:
//! the host keeps the set it had from that file, and half a file placing
//! buffers would be harder to follow than the file before the edit.

use serde::Deserialize;
use toml::Spanned;

use crate::presets::{self, Size};

/// The file's name in a layouts directory. Reserved: no layout takes it.
pub const FILE_NAME: &str = "rules.toml";

/// More rules than anyone writes by hand, so a file past it is a mistake
/// rather than a configuration, and a bound on what one open may try.
const MAX_RULES: usize = 256;

/// Which way a split divides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    /// Stacked, as `<C-w>s` makes them.
    Horizontal,
    /// Side by side, as `<C-w>v` makes them.
    Vertical,
}

/// An edge of the whole tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

/// Where a rule puts what it matches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    ActivePane,
    Split(Orientation),
    Side { edge: Edge, size: Option<Size> },
    Tab,
}

/// One rule, read.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// Its line in the file, for `:layout-rules`.
    pub line: usize,
    pub source: Option<String>,
    pub major: Option<String>,
    pub name: Option<String>,
    pub path: Option<String>,
    pub place: Place,
    pub focus: Option<bool>,
    pub reuse: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Doc {
    rule: Option<Vec<Spanned<RuleDoc>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleDoc {
    source: Option<String>,
    major: Option<String>,
    name: Option<String>,
    path: Option<String>,
    place: String,
    orientation: Option<String>,
    edge: Option<String>,
    size: Option<SizeDoc>,
    focus: Option<bool>,
    reuse: Option<bool>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SizeDoc {
    Cells(i64),
    Text(String),
}

/// The 1-based line `offset` falls on.
fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

/// Read a rules file, its rules in the order they are tried. `Err` is one
/// line naming where and what, for the user: `line 4: a side rule needs an
/// `edge``. A file with no `[[rule]]` holds none.
pub fn parse(text: &str) -> Result<Vec<Rule>, String> {
    let doc: Doc = toml::from_str(text).map_err(|e| match e.span() {
        Some(span) => format!("line {}: {}", line_of(text, span.start), e.message()),
        None => e.message().to_string(),
    })?;
    let rules = doc.rule.unwrap_or_default();
    if let Some(past) = rules.get(MAX_RULES) {
        return Err(format!(
            "line {}: a rules file holds at most {MAX_RULES} rules",
            line_of(text, past.span().start)
        ));
    }
    rules
        .into_iter()
        .map(|spanned| {
            let line = line_of(text, spanned.span().start);
            rule(spanned.into_inner(), line).map_err(|why| format!("line {line}: {why}"))
        })
        .collect()
}

fn rule(doc: RuleDoc, line: usize) -> Result<Rule, String> {
    let field = |value: Option<String>, key: &str| -> Result<Option<String>, String> {
        match value {
            Some(v) if v.trim().is_empty() => Err(format!("`{key}` is empty")),
            Some(v) if v.chars().any(char::is_control) => Err(format!(
                "`{key}` holds a control character (a newline or a tab, say)"
            )),
            other => Ok(other),
        }
    };
    let source = field(doc.source, "source")?;
    let major = field(doc.major, "major")?;
    let name = field(doc.name, "name")?;
    let path = field(doc.path, "path")?;
    if source.is_none() && major.is_none() && name.is_none() && path.is_none() {
        return Err(
            "a rule matches on `source`, `major`, `name` or `path`; with none it would \
             place every open"
                .to_string(),
        );
    }
    let only = |given: bool, key: &str, place: &str| {
        if given {
            Err(format!("`{key}` is for a `{place}` rule"))
        } else {
            Ok(())
        }
    };
    let place = match doc.place.as_str() {
        "active-pane" | "tab" => {
            only(doc.orientation.is_some(), "orientation", "split")?;
            only(doc.edge.is_some(), "edge", "side")?;
            only(doc.size.is_some(), "size", "side")?;
            if doc.place == "tab" {
                Place::Tab
            } else {
                Place::ActivePane
            }
        }
        "split" => {
            only(doc.edge.is_some(), "edge", "side")?;
            only(doc.size.is_some(), "size", "side")?;
            let orientation = match doc.orientation.as_deref() {
                Some("horizontal") => Orientation::Horizontal,
                Some("vertical") => Orientation::Vertical,
                Some(other) => {
                    return Err(format!(
                        "orientation {other:?} is not `horizontal` or `vertical`"
                    ));
                }
                None => {
                    return Err(
                        "a split rule needs an `orientation`: `horizontal` (stacked, as \
                         <C-w>s) or `vertical` (side by side, as <C-w>v)"
                            .to_string(),
                    );
                }
            };
            Place::Split(orientation)
        }
        "side" => {
            only(doc.orientation.is_some(), "orientation", "split")?;
            let edge = match doc.edge.as_deref() {
                Some("left") => Edge::Left,
                Some("right") => Edge::Right,
                Some("top") => Edge::Top,
                Some("bottom") => Edge::Bottom,
                Some(other) => {
                    return Err(format!(
                        "edge {other:?} is not `left`, `right`, `top` or `bottom`"
                    ));
                }
                None => {
                    return Err(
                        "a side rule needs an `edge`: `left`, `right`, `top` or `bottom`"
                            .to_string(),
                    );
                }
            };
            let size = match &doc.size {
                None => None,
                Some(size) => Some(size_of(size).ok_or_else(|| {
                    "`size` is a number of cells (`30`) or a percentage under 100 (`30%`)"
                        .to_string()
                })?),
            };
            Place::Side { edge, size }
        }
        other => {
            return Err(format!(
                "place {other:?} is not `active-pane`, `split`, `side` or `tab`"
            ));
        }
    };
    Ok(Rule {
        line,
        source,
        major,
        name,
        path,
        place,
        focus: doc.focus,
        reuse: doc.reuse.unwrap_or(false),
    })
}

fn size_of(size: &SizeDoc) -> Option<Size> {
    match size {
        SizeDoc::Cells(n) => u16::try_from(*n).ok().filter(|n| *n > 0).map(Size::Cells),
        SizeDoc::Text(text) => presets::parse_main_size(text),
    }
}

/// One rule as `:layout-rules` lists it: its line, what it matches, and
/// where it places, `line 3    major = "file-tree-mode"  ->  side left, 30
/// cells, reuse`.
pub fn describe(rule: &Rule) -> String {
    let matches = [
        ("source", &rule.source),
        ("major", &rule.major),
        ("name", &rule.name),
        ("path", &rule.path),
    ]
    .into_iter()
    .filter_map(|(key, value)| value.as_ref().map(|v| format!("{key} = {v:?}")))
    .collect::<Vec<_>>()
    .join(", ");
    let mut place = match rule.place {
        Place::ActivePane => "the active pane".to_string(),
        Place::Tab => "a new tab".to_string(),
        Place::Split(Orientation::Horizontal) => "a split below".to_string(),
        Place::Split(Orientation::Vertical) => "a split beside".to_string(),
        Place::Side { edge, size } => {
            let edge = match edge {
                Edge::Left => "left",
                Edge::Right => "right",
                Edge::Top => "top",
                Edge::Bottom => "bottom",
            };
            match size {
                None => format!("side {edge}"),
                Some(Size::Cells(n)) => format!("side {edge}, {n} cells"),
                Some(Size::Fraction(f)) => format!("side {edge}, {:.0}%", f * 100.0),
            }
        }
    };
    if rule.reuse {
        place.push_str(", reuse");
    }
    match rule.focus {
        Some(true) => place.push_str(", focus"),
        Some(false) => place.push_str(", no focus"),
        None => {}
    }
    format!("line {:<4} {matches}  ->  {place}", rule.line)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The design's example, every rule as written there.
    #[test]
    fn the_design_example_reads() {
        let text = r#"
[[rule]]
major = "file-tree-mode"
place = "side"
edge = "left"
size = 30
reuse = true

[[rule]]
source = "help.describe"
place = "split"
orientation = "vertical"

[[rule]]
name = "*compilation*"
place = "side"
edge = "bottom"
size = "30%"
focus = false

[[rule]]
path = "**/*_test.go"
place = "split"
orientation = "vertical"
"#;
        let rules = parse(text).unwrap();
        assert_eq!(rules.len(), 4);
        assert_eq!(rules[0].line, 2);
        assert_eq!(rules[0].major.as_deref(), Some("file-tree-mode"));
        assert_eq!(
            rules[0].place,
            Place::Side {
                edge: Edge::Left,
                size: Some(Size::Cells(30))
            }
        );
        assert!(rules[0].reuse);
        assert_eq!(rules[1].place, Place::Split(Orientation::Vertical));
        assert_eq!(
            rules[2].place,
            Place::Side {
                edge: Edge::Bottom,
                size: Some(Size::Fraction(0.3))
            }
        );
        assert_eq!(rules[2].focus, Some(false));
        assert!(!rules[2].reuse);
        assert_eq!(rules[3].path.as_deref(), Some("**/*_test.go"));
    }

    #[test]
    fn a_file_with_no_rules_holds_none() {
        assert_eq!(parse("").unwrap(), Vec::new());
        assert_eq!(parse("# nothing yet\n").unwrap(), Vec::new());
    }

    /// Each mistake names the rule's line, so the user can find it; one
    /// bad rule refuses the file.
    #[test]
    fn each_error_names_its_line() {
        let cases = [
            ("[[rule]]\nplace = \"tab\"\n", "line 1: a rule matches on"),
            (
                "[[rule]]\nsource = \"x\"\nplace = \"split\"\n",
                "line 1: a split rule needs an `orientation`",
            ),
            (
                "[[rule]]\nsource = \"x\"\nplace = \"side\"\n",
                "line 1: a side rule needs an `edge`",
            ),
            (
                "[[rule]]\nsource = \"x\"\nplace = \"float\"\n",
                "line 1: place \"float\" is not",
            ),
            (
                "[[rule]]\nsource = \"x\"\nplace = \"tab\"\nedge = \"left\"\n",
                "line 1: `edge` is for a `side` rule",
            ),
            (
                "[[rule]]\nsource = \"x\"\nplace = \"side\"\nedge = \"left\"\nsize = \"100%\"\n",
                "line 1: `size` is a number of cells",
            ),
            (
                "[[rule]]\nsource = \"x\"\nplace = \"side\"\nedge = \"middle\"\n",
                "line 1: edge \"middle\" is not",
            ),
            ("[[rule]]\nname = \"\"\nplace = \"tab\"\n", "line 1: `name` is empty"),
            (
                "[[rule]]\nsource = \"a\"\nplace = \"tab\"\n\n[[rule]]\nsource = \"b\"\nplace = \"tab\"\ncolour = 1\n",
                "line 8",
            ),
        ];
        for (text, want) in cases {
            let err = parse(text).unwrap_err();
            assert!(err.starts_with(want), "{text:?}: {err}");
        }
    }

    #[test]
    fn a_file_past_the_cap_names_its_line() {
        let text = "[[rule]]\nsource = \"x\"\nplace = \"tab\"\n".repeat(MAX_RULES + 1);
        let err = parse(&text).unwrap_err();
        assert!(
            err.starts_with(&format!("line {}:", MAX_RULES * 3 + 1)),
            "{err}"
        );
    }

    #[test]
    fn a_rule_describes_what_it_matches_and_where_it_places() {
        let rules = parse(
            "[[rule]]\nmajor = \"file-tree-mode\"\nplace = \"side\"\nedge = \"left\"\nsize = 30\nreuse = true\n\n\
             [[rule]]\nname = \"*compilation*\"\nsource = \"compilation\"\nplace = \"side\"\nedge = \"bottom\"\nsize = \"30%\"\nfocus = false\n",
        )
        .unwrap();
        assert_eq!(
            describe(&rules[0]),
            "line 1    major = \"file-tree-mode\"  ->  side left, 30 cells, reuse"
        );
        assert_eq!(
            describe(&rules[1]),
            "line 8    source = \"compilation\", name = \"*compilation*\"  ->  side bottom, 30%, no focus"
        );
    }
}
