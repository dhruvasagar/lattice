//! The folds and code-block lines in a parse tree.
//!
//! The syntax worker works these out after it publishes each parse, so the
//! search never runs on the editor thread (`fold-architecture.md` §4.4).
//! The search stops as soon as a newer edit is waiting: its answer would be
//! for text the buffer no longer holds.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::ControlFlow;
use std::sync::Arc;

use lattice_core::Fold;
use streaming_iterator::StreamingIterator;
use tree_sitter::{QueryCursor, QueryCursorOptions};

use crate::syntax::SyntaxSnapshot;

/// What the worker found in one parse.
#[derive(Debug, Clone)]
pub struct TreeFolds {
    /// The text version of the parse these come from.
    pub text_version: u64,
    /// The `@fold` captures, sorted parents first. `None` when folds were
    /// not wanted for this buffer, or its language has no fold query.
    pub folds: Option<Arc<Vec<Fold>>>,
    /// The lines inside a `@codeblock` capture, sorted, for the code-block
    /// background. Empty when the language captures none.
    pub code_block_lines: Arc<Vec<u32>>,
}

/// A search given up because a newer edit is waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Superseded;

/// How many nodes the walk visits between checks for a newer edit. A check
/// is one atomic load; this keeps it far below the walk's own cost.
const NODES_PER_CHECK: u32 = 4096;

/// The stable identity of a fold found in the tree: the node's kind and
/// the trimmed text of its first line. The kind tells an `impl` block from
/// a `fn` that starts with the same text. Lines are left out, so a block
/// keeps its identity, and its open or closed state, when lines are added
/// above it.
pub fn syntax_fold_identity(node_kind: &str, start_line_text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    node_kind.hash(&mut h);
    start_line_text.trim().hash(&mut h);
    h.finish()
}

/// One fold per `@fold` capture in the language's fold query that covers
/// more than one line.
///
/// `None` when the language has no fold query, or there is no tree yet; the
/// caller then falls back to the markdown or indent folds. `Some` of an
/// empty list when there is a query and nothing to fold, so the caller does
/// not fall back.
pub fn compute_syntax_folds(syntax: &SyntaxSnapshot) -> Option<Vec<Fold>> {
    let kinds = syntax.registry().fold_kinds(syntax.lang().name());
    syntax_folds(syntax, kinds)
}

/// [`compute_syntax_folds`], finding the nodes by `kinds`
/// ([`crate::registry::LangRegistry::fold_kinds`]), or by the query if there
/// are none. Both give the same folds. They differ only in time: most of a
/// file's nodes are inside a single line, where the query still looks and a
/// search by kind does not.
pub fn syntax_folds(syntax: &SyntaxSnapshot, kinds: Option<&[bool]>) -> Option<Vec<Fold>> {
    search_folds(syntax, kinds, &|| false).unwrap_or(None)
}

/// [`syntax_folds`], giving up when `superseded` says a newer edit is
/// waiting.
pub(crate) fn search_folds(
    syntax: &SyntaxSnapshot,
    kinds: Option<&[bool]>,
    superseded: &dyn Fn() -> bool,
) -> Result<Option<Vec<Fold>>, Superseded> {
    let Some(tree) = syntax.tree() else {
        return Ok(None);
    };
    let source = syntax.source();
    let registry = syntax.registry();
    let Some(query) = registry.folds_query(syntax.lang().name()) else {
        return Ok(None);
    };
    // Only `@fold` captures fold. The same query may carry `@codeblock`
    // captures for the code-block background, and a region captured only
    // for that must not fold. A query with no `@fold` capture folds
    // nothing.
    let fold_cap = query.capture_index_for_name("fold");
    let line_starts = syntax.line_starts();

    let mut folds: Vec<Fold> = Vec::new();
    let mut seen: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();

    let mut add = |node: tree_sitter::Node<'_>| {
        let start_line = node.start_position().row as u32;
        let end_line = last_line(node, source);
        // A capture on one line has nothing to hide.
        if end_line <= start_line {
            return;
        }
        // Tree-sitter can report the same range under several patterns,
        // and nested nodes can cover the same lines. The first one found
        // gives the fold its identity.
        if !seen.insert((start_line, end_line)) {
            return;
        }
        let identity =
            syntax_fold_identity(node.kind(), line_text(source, line_starts, start_line));
        folds.push(Fold {
            start_line,
            end_line,
            closed: false,
            identity: Some(identity),
        });
    };

    if let Some(kinds) = kinds {
        let mut visited = 0u32;
        let walked = for_each_multiline_node(tree, |node| {
            visited += 1;
            if visited.is_multiple_of(NODES_PER_CHECK) && superseded() {
                return ControlFlow::Break(());
            }
            // `get`: an error node's id is past the end.
            if kinds.get(node.kind_id() as usize) == Some(&true) {
                add(node);
            }
            ControlFlow::Continue(())
        });
        if walked.is_break() {
            return Err(Superseded);
        }
    } else {
        let mut stopped = false;
        let mut give_up = |_: &tree_sitter::QueryCursorState| {
            if superseded() {
                stopped = true;
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches_with_options(
            query,
            tree.root_node(),
            source,
            QueryCursorOptions::new().progress_callback(&mut give_up),
        );
        while let Some(m) = matches.next() {
            for cap in m.captures {
                if Some(cap.index) == fold_cap {
                    add(cap.node);
                }
            }
        }
        drop(matches);
        if stopped {
            return Err(Superseded);
        }
    }
    folds.sort_by(|a, b| {
        a.start_line
            .cmp(&b.start_line)
            .then_with(|| b.end_line.cmp(&a.end_line))
    });
    Ok(Some(folds))
}

/// The source lines inside a fenced or indented code block, for the
/// full-width code-block background.
///
/// A grammar marks these regions with a `@codeblock` capture in its fold
/// query, so the editor knows no language's node kinds: markdown captures
/// its fenced and indented blocks, and a plugin grammar such as org its
/// source blocks. `None` when the language captures none, or there is no
/// tree yet. Sorted, without repeats.
pub fn compute_code_block_lines(syntax: &SyntaxSnapshot) -> Option<Vec<u32>> {
    search_code_block_lines(syntax, &|| false).unwrap_or(None)
}

/// [`compute_code_block_lines`], giving up when `superseded` says a newer
/// edit is waiting.
pub(crate) fn search_code_block_lines(
    syntax: &SyntaxSnapshot,
    superseded: &dyn Fn() -> bool,
) -> Result<Option<Vec<u32>>, Superseded> {
    let Some(tree) = syntax.tree() else {
        return Ok(None);
    };
    let source = syntax.source();
    let registry = syntax.registry();
    let Some(query) = registry.folds_query(syntax.lang().name()) else {
        return Ok(None);
    };
    let Some(codeblock_cap) = query.capture_index_for_name("codeblock") else {
        return Ok(None);
    };

    let mut stopped = false;
    let mut give_up = |_: &tree_sitter::QueryCursorState| {
        if superseded() {
            stopped = true;
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches_with_options(
        query,
        tree.root_node(),
        source,
        QueryCursorOptions::new().progress_callback(&mut give_up),
    );
    let mut lines: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    while let Some(m) = matches.next() {
        for cap in m.captures {
            if cap.index == codeblock_cap {
                let start_line = cap.node.start_position().row as u32;
                lines.extend(start_line..=last_line(cap.node, source).max(start_line));
            }
        }
    }
    drop(matches);
    if stopped {
        return Err(Superseded);
    }
    Ok(Some(lines.into_iter().collect()))
}

/// The last line holding `node`'s content. A node that ends with a newline,
/// such as a block comment or a fenced code block, ends on the line after
/// its content, and folding or tinting that line would take in one too
/// many.
fn last_line(node: tree_sitter::Node<'_>, source: &[u8]) -> u32 {
    let start_line = node.start_position().row as u32;
    let end_line = node.end_position().row as u32;
    if end_line > start_line
        && node.end_byte() > 0
        && source.get(node.end_byte() - 1) == Some(&b'\n')
    {
        end_line - 1
    } else {
        end_line
    }
}

/// The text of `line`, without its newline, from the snapshot's line starts
/// (one entry per line, then the length of the source).
fn line_text<'s>(source: &'s [u8], line_starts: &[usize], line: u32) -> &'s str {
    let line = line as usize;
    let (Some(&start), Some(&next)) = (line_starts.get(line), line_starts.get(line + 1)) else {
        return "";
    };
    let end = if next > start && source.get(next - 1) == Some(&b'\n') {
        next - 1
    } else {
        next
    };
    std::str::from_utf8(source.get(start..end).unwrap_or(&[])).unwrap_or("")
}

/// Call `visit` with each node of `tree` that covers more than one line,
/// parents before their children, as a query finds them. A node on one line
/// is skipped with everything inside it, because a child is never larger
/// than its parent. Stops when `visit` breaks.
fn for_each_multiline_node<'t>(
    tree: &'t tree_sitter::Tree,
    mut visit: impl FnMut(tree_sitter::Node<'t>) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        let multiline = node.end_position().row > node.start_position().row;
        if multiline {
            visit(node)?;
        }
        if multiline && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return ControlFlow::Continue(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Lang;
    use crate::syntax::Syntax;

    fn parsed(lang: Lang, text: &str) -> Syntax {
        let mut syntax = Syntax::for_language(lang)
            .expect("a grammar")
            .expect("a grammar");
        syntax.parse(text);
        syntax
    }

    const RUST: &str =
        "fn a() {\n    let x = 1;\n}\n\nimpl B {\n    fn c() {\n        d();\n    }\n}\n";

    /// Both searches give up when a newer edit is waiting, and give an
    /// answer only when none is.
    #[test]
    fn a_search_stops_for_a_newer_edit() {
        // Many nodes, so the walk reaches a check.
        let text = RUST.repeat(800);
        let syntax = parsed(Lang::Rust, &text);
        let snapshot = syntax.snapshot();
        let kinds = snapshot.registry().fold_kinds(snapshot.lang().name());
        assert!(kinds.is_some());
        for kinds in [kinds, None] {
            assert!(matches!(
                search_folds(snapshot, kinds, &|| true),
                Err(Superseded)
            ));
            let folds = search_folds(snapshot, kinds, &|| false)
                .expect("not superseded")
                .expect("a fold query");
            assert_eq!(folds.len(), 800 * 3);
        }
        let md = parsed(Lang::Markdown, &"# a\n\n```\ncode\n```\n".repeat(500));
        assert!(matches!(
            search_code_block_lines(md.snapshot(), &|| true),
            Err(Superseded)
        ));
    }

    /// The identity reads the fold's first line through the snapshot's
    /// line starts, including the last line with no newline after it.
    #[test]
    fn a_folds_identity_is_its_kind_and_first_line() {
        let syntax = parsed(Lang::Rust, "fn a() {\n}\nimpl B {\n    fn c() {}\n}");
        let folds = compute_syntax_folds(syntax.snapshot()).expect("a fold query");
        let identities: Vec<_> = folds.iter().map(|f| f.identity).collect();
        assert_eq!(identities.len(), 2);
        assert_eq!(
            identities[1],
            Some(syntax_fold_identity("impl_item", "impl B {"))
        );
        let source = syntax.source();
        let starts = syntax.snapshot().line_starts();
        assert_eq!(line_text(source, starts, 4), "}");
        assert_eq!(line_text(source, starts, 5), "");
    }
}
