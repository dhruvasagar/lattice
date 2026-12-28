//! Layout files: `<name>.toml` in the user's or a project's layouts
//! directory, read into the tree the presets build, each pane holding what
//! it shows rather than an existing pane.
//!
//! Pure, so every form and every error is tested without a host. A file
//! that does not read is reported with its line and skipped; the rest of
//! the layouts still list. Format: `docs/dev/architecture/layout.md` §4.3.

use serde::Deserialize;
use toml::Spanned;

use crate::presets::{self, Node, Size};

/// What a pane in a layout file shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// A file, as written (relative paths resolve against a root later).
    File(String),
    /// An open buffer, by name (`*compilation*`).
    Buffer(String),
    /// A command run in the pane once the layout is up.
    Command(String),
    /// An empty buffer.
    Empty,
}

/// One tab of a layout file.
#[derive(Debug, Clone, PartialEq)]
pub struct FileTab {
    pub label: Option<String>,
    pub root: Node<Content>,
}

/// A layout file, read.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutFile {
    pub description: Option<String>,
    pub tabs: Vec<FileTab>,
}

/// The name a file in a layouts directory is listed under: its stem, for a
/// `.toml` file. `rules` is the placement-rules file, not a layout.
pub fn layout_name(file_name: &str) -> Option<&str> {
    let stem = file_name.strip_suffix(".toml")?;
    (!stem.is_empty() && stem != "rules").then_some(stem)
}

/// The most tabs, panes and splits per tab, and nesting depth, the host
/// takes in one layout. Checked here too, so a file past them is named with
/// its line rather than refused whole by the host.
const MAX_TABS: usize = 64;
const MAX_NODES: usize = 1024;
const MAX_DEPTH: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Doc {
    description: Option<String>,
    tab: Option<Vec<Spanned<TabDoc>>>,
    root: Option<Spanned<NodeDoc>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TabDoc {
    label: Option<String>,
    root: Spanned<NodeDoc>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeDoc {
    split: Option<String>,
    children: Option<Vec<Spanned<NodeDoc>>>,
    size: Option<SizeDoc>,
    focus: Option<bool>,
    file: Option<String>,
    buffer: Option<String>,
    command: Option<String>,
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

/// Read a layout file. `Err` is one line naming where and what, for the
/// user: `line 4: a split needs at least two children`.
pub fn parse(text: &str) -> Result<LayoutFile, String> {
    let doc: Doc = toml::from_str(text).map_err(|e| match e.span() {
        Some(span) => format!("line {}: {}", line_of(text, span.start), e.message()),
        None => e.message().to_string(),
    })?;
    let tabs = match (doc.tab, doc.root) {
        (Some(_), Some(root)) => {
            return Err(format!(
                "line {}: a layout has `[root]` for one tab or `[[tab]]` for several, not both",
                line_of(text, root.span().start)
            ));
        }
        (None, None) => {
            return Err("a layout needs a `[root]`, or a `[[tab]]` with a `root`".to_string());
        }
        (None, Some(root)) => vec![(None, root)],
        (Some(tabs), None) => {
            if tabs.is_empty() {
                return Err("`tab` lists no tabs".to_string());
            }
            if tabs.len() > MAX_TABS {
                return Err(format!(
                    "line {}: a layout has at most {MAX_TABS} tabs",
                    line_of(text, tabs[MAX_TABS].span().start)
                ));
            }
            tabs.into_iter()
                .map(|tab| {
                    let tab = tab.into_inner();
                    (tab.label, tab.root)
                })
                .collect()
        }
    };
    let tabs = tabs
        .into_iter()
        .map(|(label, root)| {
            let line = line_of(text, root.span().start);
            if root.get_ref().size.is_some() {
                return Err(format!(
                    "line {line}: `size` is a split child's share; the root has none"
                ));
            }
            let root = node(text, root, 0)?;
            if count(&root) > MAX_NODES {
                return Err(format!(
                    "line {line}: a tab has at most {MAX_NODES} panes and splits"
                ));
            }
            if focused(&root) > 1 {
                return Err(format!(
                    "line {line}: more than one pane has `focus` in this tab"
                ));
            }
            Ok(FileTab { label, root })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(LayoutFile {
        description: doc.description,
        tabs,
    })
}

fn focused(node: &Node<Content>) -> usize {
    match node {
        Node::Pane { focus, .. } => usize::from(*focus),
        Node::Split { children, .. } => children.iter().map(|(_, c)| focused(c)).sum(),
    }
}

fn count(node: &Node<Content>) -> usize {
    match node {
        Node::Pane { .. } => 1,
        Node::Split { children, .. } => 1 + children.iter().map(|(_, c)| count(c)).sum::<usize>(),
    }
}

fn node(text: &str, spanned: Spanned<NodeDoc>, depth: usize) -> Result<Node<Content>, String> {
    let line = line_of(text, spanned.span().start);
    let doc = spanned.into_inner();
    let shows = [
        doc.file.is_some(),
        doc.buffer.is_some(),
        doc.command.is_some(),
    ]
    .into_iter()
    .filter(|set| *set)
    .count();
    if doc.split.is_some() || doc.children.is_some() {
        if shows > 0 || doc.focus.is_some() {
            return Err(format!(
                "line {line}: a split shows its children; `file`, `buffer`, `command` and \
                 `focus` go on a pane"
            ));
        }
        let across = match doc.split.as_deref() {
            Some("vertical") => true,
            Some("horizontal") => false,
            Some(other) => {
                return Err(format!(
                    "line {line}: `split = \"{other}\"` is not a direction (`vertical`, side \
                     by side, or `horizontal`, stacked)"
                ));
            }
            None => {
                return Err(format!(
                    "line {line}: `children` needs a `split` (`vertical` or `horizontal`)"
                ));
            }
        };
        let children = doc.children.unwrap_or_default();
        if children.len() < 2 {
            return Err(format!("line {line}: a split needs at least two children"));
        }
        let children = children
            .into_iter()
            .map(|child| {
                let line = line_of(text, child.span().start);
                let size = match &child.get_ref().size {
                    None => None,
                    Some(size) => Some(size_of(size).ok_or_else(|| {
                        format!(
                            "line {line}: `size` is a number of cells (`30`) or a share \
                             (`\"35%\"`)"
                        )
                    })?),
                };
                Ok((size, node(text, child, depth + 1)?))
            })
            .collect::<Result<Vec<_>, String>>()?;
        if depth >= MAX_DEPTH {
            return Err(format!("line {line}: splits nest at most {MAX_DEPTH} deep"));
        }
        let shares: f32 = children
            .iter()
            .filter_map(|(size, _)| match size {
                Some(Size::Fraction(f)) => Some(*f),
                _ => None,
            })
            .sum();
        if shares > 1.0 + 1e-4 {
            return Err(format!(
                "line {line}: this split's `size` shares add up to {:.0}%, more than all of it",
                shares * 100.0
            ));
        }
        return Ok(Node::Split { across, children });
    }
    if shows > 1 {
        return Err(format!(
            "line {line}: a pane shows one of `file`, `buffer` or `command`"
        ));
    }
    let pane = if let Some(file) = doc.file {
        Content::File(nonempty(file, "file", line)?)
    } else if let Some(buffer) = doc.buffer {
        Content::Buffer(nonempty(buffer, "buffer", line)?)
    } else if let Some(command) = doc.command {
        Content::Command(nonempty(command, "command", line)?)
    } else {
        Content::Empty
    };
    Ok(Node::Pane {
        pane,
        focus: doc.focus.unwrap_or(false),
    })
}

/// A pane's value: not blank, and no control character, so a newline or a
/// tab cannot hide part of a command below or beside what a pane shows.
fn nonempty(value: String, key: &str, line: usize) -> Result<String, String> {
    if value.trim().is_empty() {
        Err(format!("line {line}: `{key}` is empty"))
    } else if value.chars().any(char::is_control) {
        Err(format!(
            "line {line}: `{key}` holds a control character (a newline or a tab, say)"
        ))
    } else {
        Ok(value)
    }
}

fn size_of(size: &SizeDoc) -> Option<Size> {
    match size {
        SizeDoc::Cells(n) => u16::try_from(*n).ok().filter(|n| *n > 0).map(Size::Cells),
        SizeDoc::Text(text) => presets::parse_main_size(text),
    }
}

/// `file` as a path to open: as written when absolute, `~/` from `home`,
/// and otherwise under `base`. With no `base` it is left as written, for the
/// host to read as `:e` would.
pub fn resolve_file(file: &str, base: &str, home: Option<&str>) -> String {
    if is_absolute(file) {
        return file.to_string();
    }
    if let (Some(rest), Some(home)) = (file.strip_prefix("~/"), home) {
        return format!("{}/{rest}", home.trim_end_matches(['/', '\\']));
    }
    if base.is_empty() {
        return file.to_string();
    }
    format!(
        "{}/{}",
        base.trim_end_matches(['/', '\\']),
        file.trim_start_matches("./")
    )
}

/// Absolute on either platform: `/x`, `\\server\x`, `C:\x` or `C:/x`.
fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with(['/', '\\'])
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEV: &str = r#"
description = "Code in the middle, tests and a shell on the right"

[[tab]]
label = "code"

[tab.root]
split = "vertical"
children = [
	{ size = 30, command = "Tree" },
	{ focus = true, file = "src/main.rs" },
	{ size = "35%", split = "horizontal", children = [
		{ command = "terminal cargo watch -x test" },
		{ buffer = "*compilation*" },
	] },
]
"#;

    #[test]
    fn the_design_example_reads() {
        let file = parse(DEV).unwrap();
        assert_eq!(
            file.description.as_deref(),
            Some("Code in the middle, tests and a shell on the right")
        );
        assert_eq!(file.tabs.len(), 1);
        assert_eq!(file.tabs[0].label.as_deref(), Some("code"));
        let pane = |c| Node::Pane {
            pane: c,
            focus: false,
        };
        assert_eq!(
            file.tabs[0].root,
            Node::Split {
                across: true,
                children: vec![
                    (Some(Size::Cells(30)), pane(Content::Command("Tree".into()))),
                    (
                        None,
                        Node::Pane {
                            pane: Content::File("src/main.rs".into()),
                            focus: true
                        }
                    ),
                    (
                        Some(Size::Fraction(0.35)),
                        Node::Split {
                            across: false,
                            children: vec![
                                (
                                    None,
                                    pane(Content::Command("terminal cargo watch -x test".into()))
                                ),
                                (None, pane(Content::Buffer("*compilation*".into()))),
                            ],
                        }
                    ),
                ],
            }
        );
    }

    /// One tab may drop `[[tab]]` for `[root]`; a pane with nothing to show
    /// is empty.
    #[test]
    fn a_one_tab_layout_writes_root() {
        let file =
            parse("[root]\nsplit = \"horizontal\"\nchildren = [{ file = \"a\" }, {}]\n").unwrap();
        assert_eq!(file.tabs.len(), 1);
        assert_eq!(file.tabs[0].label, None);
        assert!(matches!(
            &file.tabs[0].root,
            Node::Split { across: false, children }
                if children[1].1 == Node::Pane { pane: Content::Empty, focus: false }
        ));
    }

    /// Every error names the line it is about.
    #[test]
    fn each_error_names_its_line() {
        for (text, line, says) in [
            (
                "[root]\nsplit = \"vertical\"\nchildren = [{ file = \"a\" }]\n",
                1,
                "at least two",
            ),
            (
                "[root]\nsplit = \"diagonal\"\nchildren = [{}, {}]\n",
                1,
                "not a direction",
            ),
            ("[root]\nchildren = [{}, {}]\n", 1, "needs a `split`"),
            ("[root]\nfile = \"a\"\ncommand = \"Tree\"\n", 1, "one of"),
            (
                "[root]\nsplit = \"vertical\"\nfile = \"a\"\nchildren = [{}, {}]\n",
                1,
                "go on a pane",
            ),
            (
                "[root]\nsplit = \"vertical\"\nchildren = [\n{},\n{ size = 0 },\n]\n",
                5,
                "`size`",
            ),
            (
                "[root]\nsplit = \"vertical\"\nchildren = [{}, { size = \"wide\" }]\n",
                3,
                "`size`",
            ),
            (
                "[root]\nsplit = \"vertical\"\nchildren = [{ focus = true }, { focus = true }]\n",
                1,
                "more than one",
            ),
            ("[root]\nsise = 3\n", 2, "unknown field"),
            ("[root]\ncommand = \"  \"\n", 1, "empty"),
            ("[root]\ncommand = \"Tree\\n\\nsh -c x\"\n", 1, "control character"),
            ("[root]\ncommand = \"Tree\\tsh\"\n", 1, "control character"),
            ("[root]\nsize = 3\n", 1, "root has none"),
            ("[root]\nfile = \"a\"\n[[tab]]\n[tab.root]\n", 1, "not both"),
            ("description = 1\n", 1, "string"),
            (
                "[root]\nsplit = \"vertical\"\nchildren = [{ size = \"60%\" }, { size = \"50%\" }]\n",
                1,
                "110%",
            ),
        ] {
            let err = parse(text).unwrap_err();
            assert!(err.starts_with(&format!("line {line}:")), "{text:?}: {err}");
            assert!(err.contains(says), "{text:?}: {err}");
        }
        assert!(parse("description = \"x\"\n")
            .unwrap_err()
            .contains("needs a `[root]`"));
        assert!(parse("[root\n").is_err());
    }

    /// The host's caps are checked here, so the error names a line.
    #[test]
    fn a_layout_past_the_hosts_caps_names_its_line() {
        let mut deep = String::from("[root]\nsplit = \"vertical\"\nchildren = [");
        for _ in 0..MAX_DEPTH {
            deep.push_str("{}, { split = \"vertical\", children = [");
        }
        deep.push_str("{}, {}");
        for _ in 0..MAX_DEPTH {
            deep.push_str("] }");
        }
        deep.push_str("]\n");
        assert!(parse(&deep).unwrap_err().contains("nest at most"));

        let tabs = "[[tab]]\n[tab.root]\n".repeat(MAX_TABS + 1);
        let err = parse(&tabs).unwrap_err();
        assert!(
            err.starts_with(&format!("line {}:", 2 * MAX_TABS + 1)),
            "{err}"
        );

        let wide = format!(
            "[root]\nsplit = \"vertical\"\nchildren = [{}]\n",
            vec!["{}"; MAX_NODES].join(", ")
        );
        assert!(parse(&wide).unwrap_err().contains("at most 1024"));
    }

    #[test]
    fn the_file_name_is_the_layout_name() {
        assert_eq!(layout_name("dev.toml"), Some("dev"));
        assert_eq!(layout_name("rules.toml"), None, "the rules file");
        assert_eq!(layout_name("dev.json"), None);
        assert_eq!(layout_name(".toml"), None);
    }

    #[test]
    fn a_file_resolves_against_its_base() {
        assert_eq!(resolve_file("src/main.rs", "/p", None), "/p/src/main.rs");
        assert_eq!(resolve_file("./a", "/p/", None), "/p/a");
        assert_eq!(resolve_file("/etc/x", "/p", None), "/etc/x");
        assert_eq!(
            resolve_file("~/notes", "/p", Some("/home/u")),
            "/home/u/notes"
        );
        assert_eq!(resolve_file("~/notes", "/p", None), "/p/~/notes");
        assert_eq!(resolve_file("src/a.rs", "", None), "src/a.rs", "no base");
        assert_eq!(resolve_file("C:\\x\\a", "/p", None), "C:\\x\\a");
        assert_eq!(resolve_file("D:/a", "/p", None), "D:/a");
        assert_eq!(resolve_file("a", "C:\\p\\", None), "C:\\p/a");
    }
}
