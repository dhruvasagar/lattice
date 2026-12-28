//! `:layout-save`: a tab as a layout file, written so that reading it back
//! (`files::parse`) gives the same tree.
//!
//! Pure, so the capture is tested without a host: the caller reads the
//! snapshot and writes the file.

use crate::lattice::plugin_host::layout::PaneInfo;
use crate::lattice::plugin_host::types::{
    LayoutNode, LayoutNodeKind, PaneContent, Size as WitSize, SplitOrientation,
};

/// The longest name a saved layout may have.
const MAX_NAME: usize = 64;

/// Whether `name` can name a layout file: letters, digits, `-`, `_` and
/// `.`, not starting with a `.` (a hidden file) and not `rules` (the
/// placement rules' file).
pub fn check_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.starts_with('.')
        && name != "rules"
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "layout: `{name}` cannot name a layout: use letters, digits, `-`, `_` and `.` \
             (at most {MAX_NAME}, not starting with `.`, and not `rules`)"
        ))
    }
}

/// A tab as a layout file's text, and the panes saved empty, each with
/// why.
#[derive(Debug)]
pub struct Captured {
    pub text: String,
    pub left_empty: Vec<String>,
}

/// What capture makes of a pane: whether it is waiting with a project's
/// command, and if so whether that command is saved.
pub enum Holding {
    /// Not waiting: saved as what it shows.
    Not,
    /// Waiting, and saved as the command it holds.
    Keep(String),
    /// Waiting, and saved empty: never as its buffer's name, which names a
    /// placeholder that is gone the next time.
    Drop,
}

/// What a pane shows, as a layout file says it.
enum Shown {
    File(String),
    Buffer(String),
    Command(String),
    Empty,
}

/// `nodes` (a snapshot's tree, root first) as a layout file.
///
/// A pane is saved as what it shows: its file (relative to `base`, the
/// project it is in, when it is under it, so the layout is the project's
/// shape wherever it is used), else what `held` makes of a pane waiting
/// with a command, else its buffer's name; a pane with none of these is
/// empty. A value that a layout file cannot hold (one with a control
/// character) leaves its pane empty and says so.
pub fn capture(
    nodes: &[LayoutNode],
    panes: &[PaneInfo],
    label: Option<&str>,
    base: Option<&str>,
    held: &dyn Fn(&PaneInfo) -> Holding,
) -> Result<Captured, String> {
    if nodes.is_empty() {
        return Err("layout: the tab has no panes to save".to_string());
    }
    let mut left_empty = Vec::new();
    let mut shown = |pane: u32| -> Shown {
        let Some(info) = panes.iter().find(|p| p.id == pane) else {
            return Shown::Empty;
        };
        let what = match (&info.path, held(info), &info.name) {
            (Some(path), _, _) => Shown::File(relative(path, base)),
            (None, Holding::Keep(line), _) => Shown::Command(line),
            (None, Holding::Drop, _) => Shown::Empty,
            (None, Holding::Not, Some(name)) => Shown::Buffer(name.clone()),
            (None, Holding::Not, None) => Shown::Empty,
        };
        let value = match &what {
            Shown::File(v) | Shown::Buffer(v) | Shown::Command(v) => v,
            Shown::Empty => return what,
        };
        if value.chars().any(char::is_control) {
            left_empty.push(format!(
                "a pane showing `{}` is saved empty: a layout file cannot hold its name",
                value.escape_debug()
            ));
            return Shown::Empty;
        }
        what
    };
    let mut fields = Vec::new();
    node_fields(nodes, 0, 0, &mut shown, &mut fields)?;
    let mut text = match label {
        Some(label) => format!("[[tab]]\nlabel = {}\n\n[tab.root]\n", quote(label)),
        None => "[root]\n".to_string(),
    };
    for (key, value) in fields {
        text.push_str(&format!("{key} = {value}\n"));
    }
    Ok(Captured { text, left_empty })
}

/// `path` under `base` as relative to it, otherwise as it is.
fn relative(path: &str, base: Option<&str>) -> String {
    let Some(base) = base.filter(|b| !b.is_empty()) else {
        return path.to_string();
    };
    let base = base.trim_end_matches(['/', '\\']);
    path.strip_prefix(base)
        .and_then(|rest| rest.strip_prefix(['/', '\\']))
        .filter(|rest| !rest.is_empty())
        .map_or_else(|| path.to_string(), str::to_string)
}

/// The deepest a tree is followed: the parser's own limit.
const MAX_DEPTH: usize = 32;

/// Node `at`'s fields, as `key = value` pairs: a pane's content and focus,
/// or a split's orientation and its children (an array of inline tables,
/// each with its share).
fn node_fields(
    nodes: &[LayoutNode],
    at: usize,
    depth: usize,
    shown: &mut dyn FnMut(u32) -> Shown,
    out: &mut Vec<(String, String)>,
) -> Result<(), String> {
    let node = nodes
        .get(at)
        .ok_or("layout: the tab's layout names a pane it does not have")?;
    match &node.kind {
        LayoutNodeKind::Pane(pane) => {
            if pane.focus {
                out.push(("focus".to_string(), "true".to_string()));
            }
            if let PaneContent::Existing(id) = pane.content {
                match shown(id) {
                    Shown::File(v) => out.push(("file".to_string(), quote(&v))),
                    Shown::Buffer(v) => out.push(("buffer".to_string(), quote(&v))),
                    Shown::Command(v) => out.push(("command".to_string(), quote(&v))),
                    Shown::Empty => {}
                }
            }
        }
        LayoutNodeKind::Split(split) => {
            // The parser's own limit, counted the same way: a file this
            // writes always reads back.
            if depth >= MAX_DEPTH {
                return Err("layout: the tab's splits nest too deep to save".to_string());
            }
            let across = matches!(split.orientation, SplitOrientation::Vertical);
            out.push((
                "split".to_string(),
                quote(if across { "vertical" } else { "horizontal" }),
            ));
            let sizes = shares(
                &split
                    .children
                    .iter()
                    .map(|c| nodes.get(*c as usize).and_then(|n| n.size))
                    .collect::<Vec<_>>(),
            );
            let indent = "    ".repeat(depth + 1);
            let mut children = String::from("[\n");
            for (child, size) in split.children.iter().zip(sizes) {
                let mut fields = Vec::new();
                if let Some(size) = size {
                    fields.push(("size".to_string(), size));
                }
                node_fields(nodes, *child as usize, depth + 1, shown, &mut fields)?;
                let inner = fields
                    .iter()
                    .map(|(k, v)| format!("{k} = {v}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                if inner.is_empty() {
                    children.push_str(&format!("{indent}{{}},\n"));
                } else {
                    children.push_str(&format!("{indent}{{ {inner} }},\n"));
                }
            }
            children.push_str(&"    ".repeat(depth));
            children.push(']');
            out.push(("children".to_string(), children));
        }
    }
    Ok(())
}

/// A split's children's shares as a layout file writes them.
///
/// Equal shares are left out: children without one share the split
/// equally. Otherwise every share is written but the last fractional one,
/// which takes what is left, so rounding can never make the shares add up
/// to more than the whole. A share in cells (a pinned pane) is written as
/// it is.
fn shares(sizes: &[Option<WitSize>]) -> Vec<Option<String>> {
    let fractions: Vec<f32> = sizes
        .iter()
        .filter_map(|s| match s {
            Some(WitSize::Fraction(f)) => Some(*f),
            _ => None,
        })
        .collect();
    let all_fractions = fractions.len() == sizes.len();
    let even = 1.0 / sizes.len().max(1) as f32;
    if all_fractions && fractions.iter().all(|f| (f - even).abs() < 0.005) {
        return vec![None; sizes.len()];
    }
    let last_fraction = sizes
        .iter()
        .rposition(|s| matches!(s, Some(WitSize::Fraction(_))));
    let written: f32 = sizes
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != last_fraction)
        .filter_map(|(_, s)| match s {
            Some(WitSize::Fraction(f)) => Some(percent(*f)),
            _ => None,
        })
        .sum();
    if written >= 99.9 {
        // A share rounded up past the room left: equal is closer than a
        // file that does not read.
        return vec![None; sizes.len()];
    }
    sizes
        .iter()
        .enumerate()
        .map(|(i, s)| match s {
            Some(WitSize::Fraction(_)) if Some(i) == last_fraction => None,
            Some(WitSize::Fraction(f)) => {
                let p = percent(*f);
                Some(if p.fract() == 0.0 {
                    format!("\"{p:.0}%\"")
                } else {
                    format!("\"{p:.1}%\"")
                })
            }
            Some(WitSize::Cells(c)) => Some(c.to_string()),
            None => None,
        })
        .collect()
}

/// `f` as a percentage to one decimal, inside the (0, 100) a file takes.
fn percent(f: f32) -> f32 {
    ((f * 1000.0).round() / 10.0).clamp(0.1, 99.9)
}

/// `s` as a TOML basic string: a quote, a backslash and every control
/// character escaped, so whatever a label holds, the file reads.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{self, Content};
    use crate::lattice::plugin_host::types::{LayoutPane, LayoutSplit};
    use crate::presets::{Node, Size};

    fn pane(id: u32, focus: bool, size: Option<WitSize>) -> LayoutNode {
        LayoutNode {
            kind: LayoutNodeKind::Pane(LayoutPane {
                content: PaneContent::Existing(id),
                focus,
            }),
            size,
        }
    }

    fn split(vertical: bool, children: Vec<u32>, size: Option<WitSize>) -> LayoutNode {
        LayoutNode {
            kind: LayoutNodeKind::Split(LayoutSplit {
                orientation: if vertical {
                    SplitOrientation::Vertical
                } else {
                    SplitOrientation::Horizontal
                },
                children,
            }),
            size,
        }
    }

    fn info(id: u32, name: Option<&str>, path: Option<&str>, major: Option<&str>) -> PaneInfo {
        PaneInfo {
            id,
            buffer: id,
            name: name.map(str::to_string),
            path: path.map(str::to_string),
            major: major.map(str::to_string),
            active: false,
        }
    }

    fn no_held(_: &PaneInfo) -> Holding {
        Holding::Not
    }

    fn leaf(pane: Content, focus: bool) -> Node<Content> {
        Node::Pane { pane, focus }
    }

    /// A tree with a file under the project, one outside it, a named
    /// buffer, a held command and an empty pane reads back as the same
    /// tree, with its shares and focus.
    #[test]
    fn a_saved_tab_reads_back_as_the_same_tree() {
        // vertical [ 30% p1, 70% horizontal [ p2 (focus), p3, p4, p5 ] ]
        let nodes = vec![
            split(true, vec![1, 2], None),
            pane(1, false, Some(WitSize::Fraction(0.3))),
            split(false, vec![3, 4, 5, 6], Some(WitSize::Fraction(0.7))),
            pane(2, true, Some(WitSize::Fraction(0.25))),
            pane(3, false, Some(WitSize::Fraction(0.25))),
            pane(4, false, Some(WitSize::Fraction(0.25))),
            pane(5, false, Some(WitSize::Fraction(0.25))),
        ];
        let panes = vec![
            info(1, None, Some("/p/src/main.rs"), None),
            info(2, Some("*compilation*"), None, None),
            info(3, None, Some("/elsewhere/notes \"q\".txt"), None),
            info(4, Some("*layout: Tree*"), None, Some("layout-pending-mode")),
            info(5, None, None, None),
        ];
        let held = |p: &PaneInfo| {
            if p.major.as_deref() == Some("layout-pending-mode") {
                Holding::Keep("Tree".to_string())
            } else {
                Holding::Not
            }
        };
        let saved = capture(&nodes, &panes, None, Some("/p/"), &held).unwrap();
        assert!(saved.left_empty.is_empty());
        let file = files::parse(&saved.text).unwrap_or_else(|e| panic!("{e}\n{}", saved.text));
        assert_eq!(file.tabs.len(), 1);
        let Node::Split {
            across: true,
            children,
        } = &file.tabs[0].root
        else {
            panic!("a vertical split:\n{}", saved.text);
        };
        assert_eq!(children.len(), 2);
        // The first share written, the last taking the rest.
        assert!(matches!(children[0].0, Some(Size::Fraction(f)) if (f - 0.3).abs() < 1e-4));
        assert_eq!(
            children[0].1,
            leaf(Content::File("src/main.rs".into()), false)
        );
        assert_eq!(children[1].0, None);
        let Node::Split {
            across: false,
            children,
        } = &children[1].1
        else {
            panic!("a horizontal split:\n{}", saved.text);
        };
        let shown: Vec<_> = children
            .iter()
            .map(|(size, n)| (size.is_none(), n.clone()))
            .collect();
        assert_eq!(
            shown,
            vec![
                (true, leaf(Content::Buffer("*compilation*".into()), true)),
                (
                    true,
                    leaf(Content::File("/elsewhere/notes \"q\".txt".into()), false)
                ),
                (true, leaf(Content::Command("Tree".into()), false)),
                (true, leaf(Content::Empty, false)),
            ]
        );
    }

    /// A pinned pane keeps its cells; a label makes it a `[[tab]]`; a
    /// single pane is a root of its own.
    #[test]
    fn cells_a_label_and_a_single_pane() {
        let nodes = vec![
            split(true, vec![1, 2], None),
            pane(1, false, Some(WitSize::Cells(30))),
            pane(2, true, None),
        ];
        let panes = vec![
            info(1, Some("*tree*"), None, None),
            info(2, None, None, None),
        ];
        let saved = capture(&nodes, &panes, Some("dev"), None, &no_held).unwrap();
        let file = files::parse(&saved.text).unwrap_or_else(|e| panic!("{e}\n{}", saved.text));
        assert_eq!(file.tabs[0].label.as_deref(), Some("dev"));
        let Node::Split { children, .. } = &file.tabs[0].root else {
            panic!("{}", saved.text);
        };
        assert_eq!(children[0].0, Some(Size::Cells(30)));
        assert_eq!(children[1].0, None);

        let one = capture(
            &[pane(7, true, None)],
            &[info(7, None, Some("/a/b"), None)],
            None,
            None,
            &no_held,
        )
        .unwrap();
        assert_eq!(one.text, "[root]\nfocus = true\nfile = \"/a/b\"\n");
        assert!(files::parse(&one.text).is_ok());
    }

    /// A waiting pane whose command is not kept is saved empty, not as the
    /// placeholder buffer it shows.
    #[test]
    fn a_dropped_command_is_saved_empty() {
        let panes = vec![info(
            1,
            Some("*layout: Tree*"),
            None,
            Some("layout-pending-mode"),
        )];
        let saved = capture(&[pane(1, true, None)], &panes, None, None, &|_| {
            Holding::Drop
        })
        .unwrap();
        assert_eq!(saved.text, "[root]\nfocus = true\n");
    }

    /// The deepest tree capture writes is the deepest the parser reads: one
    /// split deeper is refused rather than written unreadable.
    #[test]
    fn the_depth_limit_is_the_parsers() {
        // `splits` nested splits: split `d` at index `2d` holds the next
        // one (`2d + 2`) and a pane (`2d + 1`); the last holds two panes.
        let chain = |splits: usize| {
            let mut nodes = Vec::new();
            let mut panes = Vec::new();
            for d in 0..splits {
                let i = 2 * d as u32;
                nodes.push(split(d % 2 == 0, vec![i + 2, i + 1], None));
                nodes.push(pane(i + 1, false, None));
                panes.push(info(i + 1, None, None, None));
            }
            let last = 2 * splits as u32;
            nodes.push(pane(last, true, None));
            panes.push(info(last, None, None, None));
            (nodes, panes)
        };
        let (nodes, panes) = chain(MAX_DEPTH);
        let saved = capture(&nodes, &panes, None, None, &no_held).expect("the deepest allowed");
        files::parse(&saved.text).unwrap_or_else(|e| panic!("reads back: {e}"));
        let (nodes, panes) = chain(MAX_DEPTH + 1);
        assert!(capture(&nodes, &panes, None, None, &no_held).is_err());
    }

    /// A label holding what a basic string must escape reads back as it was.
    #[test]
    fn any_label_reads_back() {
        let label = "a\"b\\c\nd\te\r\u{7f}\u{1}\u{85}é";
        let saved = capture(
            &[pane(1, true, None)],
            &[info(1, None, None, None)],
            Some(label),
            None,
            &no_held,
        )
        .unwrap();
        let file = files::parse(&saved.text).unwrap_or_else(|e| panic!("{e}\n{}", saved.text));
        assert_eq!(file.tabs[0].label.as_deref(), Some(label));
    }

    /// A name with a control character leaves its pane empty, and says so.
    #[test]
    fn a_name_a_file_cannot_hold_is_saved_empty() {
        let panes = vec![info(1, Some("bad\tname"), None, None)];
        let saved = capture(&[pane(1, true, None)], &panes, None, None, &no_held).unwrap();
        assert_eq!(saved.left_empty.len(), 1);
        assert!(files::parse(&saved.text).is_ok());
        assert!(!saved.text.contains("bad"));
    }

    /// Uneven shares that round past the room left fall back to equal; a
    /// share is written to one decimal.
    #[test]
    fn shares_never_add_up_past_the_whole() {
        let s = shares(&[
            Some(WitSize::Fraction(0.4996)),
            Some(WitSize::Fraction(0.4996)),
            Some(WitSize::Fraction(0.0008)),
        ]);
        assert_eq!(s, vec![None, None, None]);
        let s = shares(&[
            Some(WitSize::Fraction(0.333)),
            Some(WitSize::Fraction(0.667)),
        ]);
        assert_eq!(s, vec![Some("\"33.3%\"".to_string()), None]);
    }

    #[test]
    fn names() {
        for ok in ["dev", "my-layout", "a_b.c", "x1"] {
            assert!(check_name(ok).is_ok(), "{ok}");
        }
        let long = "x".repeat(65);
        for bad in [
            "",
            ".hidden",
            "rules",
            "a/b",
            "a b",
            "..",
            "é",
            long.as_str(),
        ] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }
}
