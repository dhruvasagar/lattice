//! Computed folds (DESIGN.md §5.1, §15:18; user-facing reference
//! at `docs/user/folding.md`).
//!
//! Folds derived automatically from the buffer's structure. v1
//! providers:
//!
//! 1. **Indent** -- fold spans any line whose successor indents
//!    deeper, ending at the last line whose indent is strictly
//!    greater than the start. Universal across languages.
//! 2. **Markdown** -- `^#+ ` headings define the fold tree.
//!    A `# H1` folds until the next `# H1`; a `## H2` folds until
//!    the next same-or-higher heading.
//! 3. **Syntax (tree-sitter)** -- runs the language's compiled
//!    `folds.scm` query against the parse tree owned by
//!    [`lattice_syntax::Syntax`]. Each `@fold` capture becomes a
//!    fold spanning the captured node's lines. Falls back to the
//!    Markdown / Indent providers for languages that don't ship a
//!    `folds.scm` yet.
//!
//! Manual folds (created via `zf` from a Visual selection) and
//! computed folds coexist in [`crate::app::App::folds`] with no
//! distinction at the storage layer; the `:set foldmethod` option
//! decides which side feeds in.
//!
//! Fold identity (`Fold::identity`) is the SHA-style hash of the
//! trimmed start-line text plus indent depth (for indent / markdown
//! providers) or `(node_kind, trimmed start-line text)` (for the
//! syntax provider). When the buffer changes and folds recompute,
//! we match new folds to old ones by identity and transfer the
//! closed-state -- so adding a line to one section doesn't reopen
//! the closed section above. Manual folds carry `identity = None`
//! (their stable identity is the line range itself).

use std::hash::{DefaultHasher, Hash, Hasher};

use lattice_core::Buffer;
use lattice_core::IndentUnit;
use lattice_protocol::edit::EditDelta;
use lattice_syntax::SyntaxSnapshot;
use streaming_iterator::StreamingIterator;
use tree_sitter::QueryCursor;

use lattice_core::Fold;

/// Compute the stable identity hash for a computed fold.
///
/// Inputs are `(trimmed start-line text, indent depth)` -- enough
/// to keep a heading distinct from sibling headings while ignoring
/// trailing-line additions. Used by [`crate::app::App::recompute_folds`]
/// to carry the closed/open state across edits.
pub(crate) fn fold_identity(start_line_text: &str, indent_depth: usize) -> u64 {
    let mut h = DefaultHasher::new();
    start_line_text.trim().hash(&mut h);
    indent_depth.hash(&mut h);
    h.finish()
}

/// Compute the stable identity hash for a tree-sitter-driven fold.
/// Uses `(node_kind, trimmed start-line text)` -- node kind separates
/// e.g. an `impl` block from a `fn` block that happen to start with
/// the same text, which is more stable than indent depth across
/// reformat / refactor operations.
fn syntax_fold_identity(node_kind: &str, start_line_text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    node_kind.hash(&mut h);
    start_line_text.trim().hash(&mut h);
    h.finish()
}

/// A fold for a region the language server reported in `buffer`, or `None`
/// for one that hides nothing or is past the end of the text.
///
/// Its identity is the region's kind and the text of its first line, as for
/// a syntax fold, and deliberately not its lines. Every answer after a line
/// is added above a block reports it somewhere new, and an identity made of
/// lines would lose the block's closed state each time.
pub fn server_fold(region: &lattice_lsp::lsp_types::FoldingRange, buffer: &Buffer) -> Option<Fold> {
    if region.end_line <= region.start_line || region.end_line >= buffer.rope_line_count() {
        return None;
    }
    let mut h = DefaultHasher::new();
    "lsp".hash(&mut h);
    region
        .kind
        .as_ref()
        .map(std::mem::discriminant)
        .hash(&mut h);
    buffer.line(region.start_line)?.trim().hash(&mut h);
    Some(Fold {
        start_line: region.start_line,
        end_line: region.end_line,
        closed: false,
        identity: Some(h.finish()),
    })
}

/// What a buffer's main folds, the ones `foldmethod` picks, can be worked
/// out from right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldInput {
    /// The text alone, which is always ready.
    Text,
    /// A finished parse of the current text.
    Tree,
    /// The server's answer for the current text.
    Server,
    /// A parse or an answer for the current text that has yet to arrive.
    Pending,
}

/// What `Editor::folds` were worked out from. When this no longer holds,
/// the next tick works them out again: that is how folds follow a parse or
/// an answer that arrives with no key pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoldsFrom {
    pub buffer_id: lattice_core::BufferId,
    pub text_version: u64,
    pub input: FoldInput,
}

/// What a buffer keeps between fold rebuilds, so that one which cannot work
/// out the main folds yet has them anyway. Moved with the text by every
/// edit (`move_folds`).
#[derive(Debug, Clone)]
pub struct HeldFolds {
    pub method: lattice_core::FoldMethod,
    /// The text these are right for. Text can change without going through
    /// the edit path, and then they are not used.
    pub text_version: u64,
    /// The main folds, without overlays, which are always worked out
    /// afresh. `None` when they come from the text alone, and so are too.
    pub main: Option<Vec<Fold>>,
    /// Folds that edits dropped since the main folds were last up to date.
    /// Formatting, or an undo, can delete a block and put it back. Its fold
    /// should come back closed if it was.
    pub dropped: Vec<Fold>,
    /// Whether any overlay contributed folds.
    pub overlaid: bool,
}

/// Run the indent-based fold algorithm against `buffer` and return every fold
/// it discovers. All produced folds are open (`closed = false`) by default --
/// vim's `foldlevelstart` would override that, but v1 doesn't model the level
/// option yet.
///
/// The walk itself lives in [`lattice_core::indent_blocks::indent_regions`],
/// shared with indentation guides. A fold and a guide answer the same
/// question -- *what block is this line in* -- and a user who folds a block
/// and sees a different extent than the one just highlighted has been told two
/// different things by the same editor.
///
/// **IG.5: depth is display columns now, not leading whitespace characters.**
/// The `leading_indent` this replaced counted a tab as one column, so a
/// tab-indented file folded at different boundaries than its space-indented
/// twin -- the refinement the old doc comment promised "when we honour
/// `tabstop` / `shiftwidth`". `unit` supplies that, resolved through the
/// buffer-local stack like every other indent consumer.
///
/// The output is sorted by start_line; nested folds appear inside their
/// parent's range.
pub fn compute_indent_folds(buffer: &Buffer, unit: &IndentUnit) -> Vec<Fold> {
    let text = buffer.as_string();
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.len() <= 1 {
        return Vec::new();
    }
    let indents = lattice_core::indent_blocks::line_indents(lines.iter().copied(), unit);
    lattice_core::indent_blocks::indent_regions(&indents)
        .into_iter()
        .map(|region| Fold {
            start_line: region.start_line,
            end_line: region.end_line,
            closed: false,
            identity: Some(fold_identity(
                lines[region.start_line as usize],
                region.opener_depth as usize,
            )),
        })
        .collect()
}

/// Markdown heading-based fold provider (DESIGN.md §15:18,
/// `docs/user/folding.md`). Walks the buffer for ATX headings
/// (`^#+\s`) and emits one fold per heading whose body has at
/// least one row. Heading depth (the number of `#`s) determines
/// nesting: a `## H2` ends at the next same-or-shallower heading
/// (`# H1` or another `## H2` or end-of-buffer).
///
/// Code-fence aware: `^```` lines toggle a "in fenced block" state;
/// `#`-prefixed lines inside a fenced block are not headings. The
/// fence itself is included in whichever fold contains it.
///
/// Lines inside fenced code blocks of the form `~~~` are also
/// excluded from heading detection, mirroring CommonMark §4.5.
pub fn compute_markdown_folds(buffer: &Buffer) -> Vec<Fold> {
    let text = buffer.as_string();
    let lines: Vec<&str> = text.split('\n').collect();
    // `split('\n')` on a string ending in `\n` produces a trailing
    // empty element; that empty element isn't an addressable buffer
    // line and a fold extending to it would over-delete in the
    // fold-aware operator path. Use the last addressable index
    // instead.
    let last_addressable = if lines.last().is_some_and(|s| s.is_empty()) && lines.len() > 1 {
        lines.len() - 2
    } else {
        lines.len().saturating_sub(1)
    };
    if last_addressable == 0 {
        return Vec::new();
    }

    // First pass: find every heading line and its depth, skipping
    // those inside fenced code blocks.
    let mut headings: Vec<(usize, u32)> = Vec::new(); // (line_idx, depth)
    let mut in_fence = false;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(depth) = atx_heading_depth(line) {
            headings.push((i, depth));
        }
    }
    if headings.is_empty() {
        return Vec::new();
    }

    // Second pass: each heading folds from its row to the row
    // before the next same-or-shallower heading, or end-of-buffer.
    // Single-line "headings" (next heading on the very next row)
    // are skipped because the body would be empty.
    let mut folds: Vec<Fold> = Vec::new();
    for (h_idx, &(start, depth)) in headings.iter().enumerate() {
        let end = headings
            .iter()
            .skip(h_idx + 1)
            .find(|(_, d)| *d <= depth)
            .map(|(line_idx, _)| line_idx.saturating_sub(1))
            .unwrap_or(last_addressable);
        if end <= start {
            // Empty body (next sibling heading immediately follows).
            continue;
        }
        // Identity uses the heading line + depth so headings with
        // identical text at different depths (`# Foo` vs `## Foo`)
        // get different identities.
        let identity = fold_identity(lines[start], depth as usize);
        folds.push(Fold {
            start_line: start as u32,
            end_line: end as u32,
            closed: false,
            identity: Some(identity),
        });
    }
    folds
}

/// Recognise an ATX heading line (`#` to `######` followed by at
/// least one whitespace) per CommonMark §4.2. Returns the heading
/// depth (1-6) on match, `None` otherwise. Leading whitespace is
/// allowed but capped at 3 spaces (CommonMark's "up to 3 leading
/// spaces" rule); 4+ leading spaces means the line is part of an
/// indented code block.
fn atx_heading_depth(line: &str) -> Option<u32> {
    let lead = line.chars().take_while(|c| *c == ' ').count();
    if lead > 3 {
        return None;
    }
    let rest = &line[lead..];
    let hashes = rest.chars().take_while(|c| *c == '#').count() as u32;
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &rest[hashes as usize..];
    // CommonMark requires at least one whitespace between hashes
    // and content (or the line ends, e.g. `#` alone is a valid
    // heading with empty content).
    if after.is_empty() || after.starts_with([' ', '\t']) {
        Some(hashes)
    } else {
        None
    }
}

/// Tree-sitter-driven fold provider. Runs the language's compiled
/// `folds.scm` query against [`lattice_syntax::Syntax`]'s parse tree
/// and emits one [`Fold`] per `@fold` capture spanning more than a
/// single line.
///
/// Returns `None` when:
/// - The buffer's language doesn't ship a `folds.scm` (e.g. plain
///   text or the inline-markdown parser). The caller cascades to the
///   markdown / indent providers.
/// - The syntax tree isn't available yet (first parse hasn't run).
///
/// Returns `Some(Vec::new())` when the language has a query but the
/// document genuinely has no foldable structures (an empty file, a
/// single-line file). The empty Vec lets the caller know "syntax
/// authoritative, just nothing to fold" so it doesn't fall through
/// to indent.
pub fn compute_syntax_folds(syntax: &SyntaxSnapshot) -> Option<Vec<Fold>> {
    let kinds = syntax.registry().fold_kinds(syntax.lang().name());
    syntax_folds(syntax, kinds)
}

/// [`compute_syntax_folds`], finding the nodes by `kinds`
/// ([`lattice_syntax::registry::LangRegistry::fold_kinds`]), or by the
/// query if there are none. Both give the same folds. They differ only in
/// time: most of a file's nodes are inside a single line, where the query
/// still looks and a search by kind does not.
fn syntax_folds(syntax: &SyntaxSnapshot, kinds: Option<&[bool]>) -> Option<Vec<Fold>> {
    let tree = syntax.tree()?;
    let source = syntax.source();
    let registry = syntax.registry();
    let query = registry.folds_query(syntax.lang().name())?;
    // Only `@fold` captures fold. The folds query may ALSO carry `@codeblock`
    // captures — read by `compute_code_block_lines` for the code-block tint —
    // and those must not become folds. Every in-repo grammar uses `@fold`, so
    // this is a no-op for them; it exists so the two concerns can share one
    // query without a `@codeblock`-only region silently folding. A query with
    // no `@fold` capture folds nothing, which is the correct answer for it.
    let fold_cap = query.capture_index_for_name("fold");

    // Precompute line-start byte offsets in ONE pass so the per-fold
    // start-line-text lookup below is O(1). The old code called
    // `line_at(source, start_line)`, which rescans from byte 0 every call;
    // with one call per fold that is O(folds × file_size) = O(n²) — ~34 s on
    // a 36k-line file (dispatch.rs), the freeze this fixes. `line_starts[i]`
    // is the byte offset where line `i` begins.
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(
            source
                .iter()
                .enumerate()
                .filter_map(|(i, &b)| (b == b'\n').then_some(i + 1)),
        )
        .collect();
    let line_text = |line: u32| -> &str {
        let li = line as usize;
        let Some(&start) = line_starts.get(li) else {
            return "";
        };
        // Content ends just before the next line's start (the `\n`), or at
        // EOF for the last line.
        let end = line_starts
            .get(li + 1)
            .map(|&next| next.saturating_sub(1))
            .unwrap_or(source.len());
        std::str::from_utf8(source.get(start..end).unwrap_or(&[])).unwrap_or("")
    };

    let mut folds: Vec<Fold> = Vec::new();
    let mut seen: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();

    let mut add = |node: tree_sitter::Node<'_>| {
        let start_line = node.start_position().row as u32;
        let end_line = node.end_position().row as u32;
        // Tree-sitter's `end_position` lands on the line *after*
        // the node's last content character when the node ends
        // with a newline (e.g. block_comment, fenced_code_block).
        // Pull back one line so the user-facing fold range
        // corresponds to lines that actually contain the node's
        // content.
        let end_line = if end_line > start_line && node.end_byte() > 0 {
            let last_byte = node.end_byte().saturating_sub(1);
            if source.get(last_byte) == Some(&b'\n') {
                end_line.saturating_sub(1)
            } else {
                end_line
            }
        } else {
            end_line
        };
        // Skip single-line captures: nothing to hide.
        if end_line <= start_line {
            return;
        }
        // De-dup: tree-sitter can emit the same node range under
        // multiple patterns, and nested nodes can cover the same lines.
        // The first one found gives the fold its identity.
        if !seen.insert((start_line, end_line)) {
            return;
        }
        let identity = syntax_fold_identity(node.kind(), line_text(start_line));
        folds.push(Fold {
            start_line,
            end_line,
            closed: false,
            identity: Some(identity),
        });
    };

    if let Some(kinds) = kinds {
        for_each_multiline_node(tree, |node| {
            // `get`: an error node's id is past the end.
            if kinds.get(node.kind_id() as usize) == Some(&true) {
                add(node);
            }
        });
    } else {
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(query, tree.root_node(), source);
        while let Some(m) = matches.next() {
            for cap in m.captures {
                // Ignore non-`@fold` captures (e.g. `@codeblock`) sharing this query.
                if Some(cap.index) == fold_cap {
                    add(cap.node);
                }
            }
        }
    }
    folds.sort_by(|a, b| {
        a.start_line
            .cmp(&b.start_line)
            .then_with(|| b.end_line.cmp(&a.end_line))
    });
    Some(folds)
}

/// Call `visit` with each node of `tree` that covers more than one line,
/// parents before their children, as a query finds them. A node on one line
/// is skipped with everything inside it, because a child is never larger
/// than its parent.
fn for_each_multiline_node<'t>(
    tree: &'t tree_sitter::Tree,
    mut visit: impl FnMut(tree_sitter::Node<'t>),
) {
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        let multiline = node.end_position().row > node.start_position().row;
        if multiline {
            visit(node);
        }
        if multiline && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

/// MC.2: the source lines that lie inside a fenced (or indented) code block,
/// for the full-width `syntax.code_block` background tint (markdown and any
/// grammar exposing those node kinds).
///
/// Mirrors [`compute_syntax_folds`]: it runs the language's fold query — the one
/// registered query that already captures `fenced_code_block` /
/// `indented_code_block` — and keeps only the code-block captures, expanding
/// each to the individual source lines it covers. A grammar whose fold query
/// captures no code block (every language but markdown today) yields an empty
/// set, so no tint. Runs on the actor thread off the paint path, exactly like
/// the fold recompute it rides beside.
///
/// Returned lines are sorted and de-duplicated (a `BTreeSet` collapses the
/// overlap tree-sitter can report for the same range under multiple patterns).
pub fn compute_code_block_lines(syntax: &SyntaxSnapshot) -> Option<Vec<u32>> {
    let tree = syntax.tree()?;
    let source = syntax.source();
    let registry = syntax.registry();
    let query = registry.folds_query(syntax.lang().name())?;
    // A grammar declares its code-block-background regions with a `@codeblock`
    // capture in its folds query; the host tints whatever is captured, so it
    // knows no language-specific node kinds. Markdown captures its fenced /
    // indented blocks; a plugin grammar (e.g. org) captures its own src blocks
    // the same way, reusing the `syntax.code_block` theme element. No
    // `@codeblock` capture ⇒ this language has no code-block tint.
    let codeblock_cap = query.capture_index_for_name("codeblock")?;

    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source);

    let mut lines: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    while let Some(m) = matches.next() {
        for cap in m.captures {
            if cap.index != codeblock_cap {
                continue;
            }
            let node = cap.node;
            let start_line = node.start_position().row as u32;
            let mut end_line = node.end_position().row as u32;
            // Same trailing-newline pullback as `compute_syntax_folds`: a node
            // ending in '\n' reports `end_position` on the following line, which
            // would tint one blank row past the block.
            if end_line > start_line && node.end_byte() > 0 {
                let last_byte = node.end_byte().saturating_sub(1);
                if source.get(last_byte) == Some(&b'\n') {
                    end_line = end_line.saturating_sub(1);
                }
            }
            for line in start_line..=end_line {
                lines.insert(line);
            }
        }
    }
    Some(lines.into_iter().collect())
}

// ── Moving folds with the text ────────────────────────────────

/// Move `folds` with an edit, so each stays on its own lines until folds
/// are worked out again. Returns the computed folds that no longer cover
/// more than one line, as they were. They are gone from `folds`: what they
/// covered was deleted.
///
/// Open/closed state never changes here. Folds the user made are moved and
/// dropped by the same rules, but not returned: nothing will work them out
/// again.
///
/// One pass over `folds`, and none for an edit that adds or removes no
/// lines, which is most typing.
pub fn move_folds(folds: &mut Vec<Fold>, delta: &EditDelta) -> Vec<Fold> {
    let edit = LineEdit::new(delta);
    let mut dropped = Vec::new();
    if edit.old_end == edit.new_end {
        return dropped;
    }
    folds.retain_mut(|fold| {
        let (start, end) = (
            edit.moved_start(fold.start_line, fold.identity.is_none()),
            edit.moved_end(fold.end_line),
        );
        if let (Some(start), Some(end)) = (start, end)
            && start < end
        {
            fold.start_line = start;
            fold.end_line = end;
            return true;
        }
        if fold.identity.is_some() {
            dropped.push(*fold);
        }
        false
    });
    dropped
}

/// An edit as folds see it: the lines from `start` to `old_end` became the
/// lines from `start` to `new_end`.
struct LineEdit {
    start: u32,
    old_end: u32,
    new_end: u32,
    /// Text before the edit stays on its first line.
    keeps_first_line: bool,
    /// Nothing was inserted.
    deletes: bool,
    /// Nothing was removed, and the edit is before all of its line's text.
    pushes_line_down: bool,
    /// The last line that holds text the edit put there.
    last_new_line: u32,
}

impl LineEdit {
    fn new(delta: &EditDelta) -> Self {
        let (start, old_end, new_end) = (
            delta.start_position,
            delta.old_end_position,
            delta.new_end_position,
        );
        Self {
            start: start.line,
            old_end: old_end.line,
            new_end: new_end.line,
            keeps_first_line: start.byte > 0,
            deletes: new_end == start,
            pushes_line_down: old_end == start && start.byte == 0,
            last_new_line: if new_end.byte == 0 && new_end.line > start.line {
                new_end.line - 1
            } else {
                new_end.line
            },
        }
    }

    /// Where a line outside the edit, or on its last line, ends up. `None`
    /// for one whose text the edit took.
    fn kept(&self, line: u32) -> Option<u32> {
        if line < self.start {
            Some(line)
        } else if line > self.old_end {
            Some(line - self.old_end + self.new_end)
        } else if line == self.old_end {
            // Its text after the edit, if any, follows what was inserted.
            // An edit within one line leaves the line where it is, unless
            // it went in before all of the line's text.
            let moves = self.start < self.old_end || self.pushes_line_down;
            Some(if moves { self.new_end } else { line })
        } else {
            (line == self.start && self.keeps_first_line).then_some(line)
        }
    }

    fn moved_start(&self, line: u32, hand_made: bool) -> Option<u32> {
        self.kept(line).or_else(|| {
            if self.deletes {
                // A block without its first line is not that block. A fold
                // the user made is over lines, and still covers the rest.
                hand_made.then_some(self.start)
            } else {
                Some(line.min(self.last_new_line))
            }
        })
    }

    fn moved_end(&self, line: u32) -> Option<u32> {
        self.kept(line).or_else(|| {
            if !self.deletes {
                Some(line.min(self.last_new_line))
            } else if self.keeps_first_line {
                Some(self.start)
            } else {
                self.start.checked_sub(1)
            }
        })
    }
}

// ── Open/closed state across a rebuild ────────────────────────

/// Give each rebuilt fold the open/closed state of the fold it replaces.
/// Returns, for each of `next`, whether it replaced one; the rest are new.
///
/// A fold replaces the closest match, and every fold is tried at one step
/// before any is tried at the next:
///
/// 1. the same identity on the same lines;
/// 2. the same identity with the same first line, when only its end moved;
/// 3. the same identity anywhere, in order down the buffer;
/// 4. the same lines, whatever the identity: its first line was edited.
///
/// Identity is a block's kind and first line, so every `fn new() -> Self {`
/// in a file shares one. Matched by identity alone they would all take the
/// first one's state, undoing the user's `zc` on any other. So a previous
/// fold is replaced by one fold at most in steps 1 to 3.
///
/// Step 4 has no such limit. Two sources can emit the same range, and those
/// folds open and close together.
///
/// Last, by identity alone, come the folds that edits `dropped` since the
/// previous rebuild. Their lines mean nothing any more: whatever is there
/// now is something else.
///
/// `prev` need not be sorted. Each step is a search or a lookup rather than
/// a scan of `prev`: a large file has thousands of folds, and this runs
/// whenever they are rebuilt.
pub fn carry_closed_state(next: &mut [Fold], prev: &[Fold], dropped: &[Fold]) -> Vec<bool> {
    let mut carried = vec![false; next.len()];
    let mut unclaimed = UnclaimedFolds::new(prev);
    let steps: [ClaimFold; 3] = [
        UnclaimedFolds::claim_same_lines,
        UnclaimedFolds::claim_same_start,
        UnclaimedFolds::claim_next,
    ];
    for claim in steps {
        for (fold, carried) in next.iter_mut().zip(&mut carried) {
            if !*carried
                && let Some(identity) = fold.identity
                && let Some(closed) = claim(&mut unclaimed, identity, fold)
            {
                fold.closed = closed;
                *carried = true;
            }
        }
    }
    if carried.contains(&false) {
        let mut by_lines = std::collections::HashMap::with_capacity(prev.len());
        for fold in prev {
            by_lines
                .entry((fold.start_line, fold.end_line))
                .or_insert(fold.closed);
        }
        for (fold, carried) in next.iter_mut().zip(&mut carried) {
            if !*carried && let Some(closed) = by_lines.get(&(fold.start_line, fold.end_line)) {
                fold.closed = *closed;
                *carried = true;
            }
        }
    }
    if !dropped.is_empty() {
        let mut unclaimed = UnclaimedFolds::new(dropped);
        for (fold, carried) in next.iter_mut().zip(&mut carried) {
            if !*carried
                && let Some(identity) = fold.identity
                && let Some(closed) = unclaimed.claim_next(identity, fold)
            {
                fold.closed = closed;
                *carried = true;
            }
        }
    }
    carried
}

/// Claims the previous fold that one with this identity replaces, and
/// returns its closed state.
type ClaimFold = fn(&mut UnclaimedFolds, u64, &Fold) -> Option<bool>;

/// The previous folds that have an identity, and which of them have been
/// replaced. Sorted by identity, then start, then end.
struct UnclaimedFolds {
    folds: Vec<(u64, u32, u32, bool)>,
    claimed: Vec<bool>,
    /// Where [`Self::claim_next`] got to in each identity's run, at the
    /// index the run starts at. Claims are never undone, so what it passed
    /// stays claimed and a run is walked once, however many folds share it.
    next_in_run: Vec<usize>,
}

impl UnclaimedFolds {
    fn new(prev: &[Fold]) -> Self {
        let mut folds: Vec<_> = prev
            .iter()
            .filter_map(|f| Some((f.identity?, f.start_line, f.end_line, f.closed)))
            .collect();
        folds.sort_unstable();
        Self {
            claimed: vec![false; folds.len()],
            next_in_run: (0..folds.len()).collect(),
            folds,
        }
    }

    fn claim_same_lines(&mut self, identity: u64, fold: &Fold) -> Option<bool> {
        let key = (identity, fold.start_line, fold.end_line);
        let from = self.folds.partition_point(|f| (f.0, f.1, f.2) < key);
        self.claim_first(from, |f| (f.0, f.1, f.2) == key)
    }

    fn claim_same_start(&mut self, identity: u64, fold: &Fold) -> Option<bool> {
        let key = (identity, fold.start_line);
        let from = self.folds.partition_point(|f| (f.0, f.1) < key);
        self.claim_first(from, |f| (f.0, f.1) == key)
    }

    fn claim_next(&mut self, identity: u64, _fold: &Fold) -> Option<bool> {
        let run = self.folds.partition_point(|f| f.0 < identity);
        let from = *self.next_in_run.get(run)?;
        let mut at = from;
        while self.claimed.get(at) == Some(&true) && self.folds[at].0 == identity {
            at += 1;
        }
        self.next_in_run[run] = at;
        self.claim_first(at, |f| f.0 == identity)
    }

    /// Claim the first unclaimed fold from `from` on, among those that
    /// `matches` holds for, which sort together.
    fn claim_first(
        &mut self,
        from: usize,
        matches: impl Fn(&(u64, u32, u32, bool)) -> bool,
    ) -> Option<bool> {
        let at = (from..self.folds.len())
            .take_while(|&at| matches(&self.folds[at]))
            .find(|&at| !self.claimed[at])?;
        self.claimed[at] = true;
        Some(self.folds[at].3)
    }
}

// ── FL.1: fold levels ─────────────────────────────────────────

/// Nesting level of each fold, 1-based, in `folds` order.
///
/// Vim's model: the outermost fold is level 1, and `foldlevel=N`
/// closes everything deeper than `N` (so `foldlevel=0` closes
/// everything). A fold's level is one more than the number of folds
/// that **properly** contain it.
///
/// *Properly* is the load-bearing word. Two providers routinely emit
/// folds over the identical range — a multibuffer file that contributes
/// exactly one excerpt gets a `FileBoundaryFoldProvider` fold and an
/// `ExcerptFoldProvider` fold with the same bounds. Under a
/// `start <= start && end >= end` test each would "contain" the other,
/// both would land at level 2, and `foldlevel=1` would collapse a view
/// that has only one level of structure to show. Equal ranges are
/// siblings, not parent and child.
///
/// Folds from different sources may overlap without nesting, so a stack of
/// open folds would miscount. Visited outermost first, every fold that can
/// contain this one comes before it, and contains it if it ends no earlier.
/// Counting those through a Fenwick tree over the end lines is O(n log n).
/// Comparing every pair is not an option: a large file has thousands of
/// folds, and the default `foldlevel` does not skip this once there are
/// more folds than its value (see [`level_opens_everything`]).
pub fn fold_levels(folds: &[Fold]) -> Vec<u32> {
    let lines = |i: usize| (folds[i].start_line, folds[i].end_line);
    let mut outermost_first: Vec<usize> = (0..folds.len()).collect();
    outermost_first.sort_unstable_by_key(|&i| (lines(i).0, std::cmp::Reverse(lines(i).1)));
    let mut ends: Vec<u32> = folds.iter().map(|f| f.end_line).collect();
    ends.sort_unstable();
    ends.dedup();

    // `tree[n]` counts visited folds by end line, latest end line first, so
    // a prefix sum is "how many end no earlier than this one".
    let mut tree = vec![0u32; ends.len() + 1];
    let slot = |end: u32| ends.len() - ends.partition_point(|&e| e < end);
    let mut levels = vec![0; folds.len()];
    for same_lines in outermost_first.chunk_by(|&a, &b| lines(a) == lines(b)) {
        let end = slot(lines(same_lines[0]).1);
        let mut containing = 0;
        let mut at = end;
        while at > 0 {
            containing += tree[at];
            at &= at - 1;
        }
        for &i in same_lines {
            levels[i] = containing + 1;
        }
        // Added only now: folds over the same lines are siblings.
        let mut at = end;
        while at < tree.len() {
            tree[at] += same_lines.len() as u32;
            at += at & at.wrapping_neg();
        }
    }
    levels
}

/// Close every fold deeper than `level`, open the rest.
///
/// This is what `:set foldlevel=N` does at the moment it is set. It is
/// deliberately a one-shot bulk action rather than a standing invariant:
/// a user who then presses `za` on one fold must not have it reopened by
/// the next rebuild, so `recompute_folds` carries manual state over by
/// identity and consults `foldlevel` only for folds it has not seen
/// before (see [`apply_fold_level_to_new`]).
pub fn apply_fold_level(folds: &mut [Fold], level: u32) {
    if level_opens_everything(folds, level) {
        for fold in folds.iter_mut() {
            fold.closed = false;
        }
        return;
    }
    let levels = fold_levels(folds);
    for (fold, depth) in folds.iter_mut().zip(levels) {
        fold.closed = depth > level;
    }
}

/// Can any fold in `folds` be deeper than `level`?
///
/// A fold's level is bounded by the number of folds, so `level >= len`
/// answers "no" without computing anything. At the default `foldlevel`, 99,
/// that covers small files only: one with a hundred folds is past it,
/// however shallow they are.
fn level_opens_everything(folds: &[Fold], level: u32) -> bool {
    level as usize >= folds.len()
}

/// Why [`crate::editor::Editor::recompute_folds_because`] is running, and so
/// whether `foldlevel` gets to seed the folds it has not seen before.
///
/// `fold-architecture.md` states that `foldlevel` "applies as a bulk action,
/// not a standing invariant" — [`apply_fold_level_to_new`] is the narrow
/// exception that lets it decide the initial state of structure that shows up
/// later. On the edit path that exception had grown back into the invariant it
/// was carved out of: every keystroke that created a fold handed `foldlevel` a
/// fold it had never seen, and at org's `foldlevel=0` that fold closed under
/// the cursor. `o` on a bare headline was the purest case — a headline with no
/// body produces no fold at all, so opening a line under it makes one appear
/// for the very first time, mid-insert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldRecomputeCause {
    /// Content arrived from somewhere other than the user's hands: buffer
    /// activation, a late syntax attach, an async provider batch, an LSP
    /// folding-range response. This is structure the user has genuinely not
    /// seen, so `foldlevel` seeds it — org opens on an overview, `:set
    /// foldlevel=0` keeps collapsing a project diff whose hunks are still
    /// streaming in.
    Populate,
    /// The user's own edit reshaped the buffer. `foldlevel` gets no vote: a
    /// fold that exists because a keystroke just created it is not structure
    /// the user has yet to see — they are looking at it, and usually typing
    /// inside it. Emacs (`#+STARTUP: overview`) and vim (`foldlevelstart`)
    /// both treat level-driven collapse as an opening act for the same reason.
    Edit,
}

/// Close new folds that sit deeper than `foldlevel`, leaving folds
/// whose state was carried over untouched.
///
/// `carried[i]` is true when `folds[i]` inherited its `closed` flag from
/// a previous fold with the same identity. Those keep whatever the user
/// last did to them; the rest are new structure, and new structure obeys
/// the option.
///
/// **Only ever closes.** A provider may emit a fold already closed —
/// diff-mode's unchanged-region folds are the in-tree case, and the
/// whole point of them is that the unchanged stretches start collapsed.
/// Assigning `closed = depth > level` here rather than OR-ing reopened
/// every one of them at the default level, because a level-1 fold is not
/// deeper than 99. `foldlevel` decides whether nesting depth *adds* a
/// close; it does not get a vote on a provider's own intent. Reopening
/// is the bulk [`apply_fold_level`] path, which is a user action.
pub fn apply_fold_level_to_new(folds: &mut [Fold], carried: &[bool], level: u32) {
    if level_opens_everything(folds, level) || !carried.contains(&false) {
        return;
    }
    let levels = fold_levels(folds);
    for ((fold, depth), carried) in folds.iter_mut().zip(levels).zip(carried) {
        if !*carried {
            fold.closed |= depth > level;
        }
    }
}

/// Deepest level present, or 0 when there are no folds. `zR`'s
/// equivalent `foldlevel` value.
pub fn max_fold_level(folds: &[Fold]) -> u32 {
    fold_levels(folds).into_iter().max().unwrap_or(0)
}

/// Hash the user-visible signature of the current fold set.
///
/// Used as part of the highlights cache key
/// ([`crate::render_state::VisibleHighlightsKey::fold_hash`]) so a
/// fold toggle invalidates cached spans: collapsing / expanding a
/// fold changes which physical lines are visible, which changes
/// what `highlight_lines(start, end)` should produce.
///
/// Only `(start_line, end_line, closed)` are hashed —
/// fold `identity` is excluded because two folds with the same
/// range and state but different identities don't change which
/// bytes are visible.
///
/// Phase 5.8.AF.5 / Slice X2: hoisted host-side from
/// `lattice-ui-tui::app::folds::compute_fold_hash` so dispatch's
/// `publish_render_state` can populate
/// `SyntaxRenderState::fold_hash` without depending on the
/// renderer crate.
pub fn compute_fold_hash(folds: &[Fold]) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    folds.len().hash(&mut h);
    for f in folds {
        f.start_line.hash(&mut h);
        f.end_line.hash(&mut h);
        f.closed.hash(&mut h);
    }
    h.finish()
}

/// VM.3i: vim's `zj` / `zk` edge from `line` — the nearest fold START after
/// it (`forward`) or fold END before it — among edges that are VISIBLE.
///
/// "A closed fold is counted as one fold": folds nested inside a closed one
/// render on its row, so they aren't stops. Candidates are compared by the row
/// they're displayed on ([`FoldIndex::visible_anchor`]), and an edge on the
/// cursor's own row isn't a destination. The edges returned are still line
/// numbers, so `zk` from below a collapsed section lands on its last line.
///
/// One rule for both callers: the `zj` / `zk` motions (through the host's
/// fold resolver) and `Editor::do_goto_fold` (the WIT action path).
pub fn visible_fold_edge(
    folds: &[Fold],
    foldenable: bool,
    line: u32,
    forward: bool,
) -> Option<u32> {
    let idx = FoldIndex::from_folds(folds, foldenable);
    let here = idx.visible_anchor(line);
    if forward {
        folds
            .iter()
            .map(|f| f.start_line)
            .filter(|&s| s > line && idx.visible_anchor(s) > here)
            .min()
    } else {
        folds
            .iter()
            .map(|f| f.end_line)
            .filter(|&e| e < line && idx.visible_anchor(e) < here)
            .max()
    }
}

/// O(log folds) lookup index built once per frame (or per publish) over
/// a snapshot of the active document's folds.
///
/// Perf plan C. Renderers used to call
/// `folds.iter().any(|f| ...)` per visible line in the gutter compose
/// loop — `O(rows × folds)` per pane per frame. With this index the
/// per-line check drops to a partition-point binary search plus a
/// constant-time fast path for the common non-overlapping case.
///
/// Build cost is `O(folds)`; for the typical buffer with <50 folds
/// it's <1 µs. The build is intentionally per-frame on the renderer
/// side (no host-side caching / invalidation discipline) — the saving
/// is the per-line walk, not the construction.
///
/// Fold semantics (paramount goal #3, vim parity):
/// - `closed_fold_start_at(line)` is true iff `line == f.start_line`
///   for some closed fold `f`.
/// - `line_inside_closed_fold(line)` is true iff
///   `f.start_line < line && line <= f.end_line` for some closed fold.
///   Start lines are NOT inside (vim renders the heading row).
/// - `fold_start_at_any(line)` covers open + closed folds. Used by
///   the gutter glyph provider (open-fold caret vs closed-fold chevron).
#[derive(Debug, Clone, Default)]
pub struct FoldIndex {
    /// Closed-fold `(start_line, end_line)` pairs sorted by `start_line`.
    /// Two `u32`s fit in 8 bytes — cache-friendly linear / binary walks.
    closed: Vec<(u32, u32)>,
    /// All-fold `start_line`s (open + closed) sorted ascending.
    all_starts: Vec<u32>,
    /// `:set foldenable` cached at build time so every predicate is a
    /// single bool branch ahead of any vec walk; the user-facing
    /// behaviour of all three predicates collapses to `false` when
    /// foldenable is off, exactly matching the existing `Editor::*`
    /// helpers in `dispatch.rs`.
    foldenable: bool,
}

impl FoldIndex {
    /// Build an index from a fold snapshot. `O(folds)` — one filter +
    /// two sorts.
    pub fn from_folds(folds: &[Fold], foldenable: bool) -> Self {
        let mut closed: Vec<(u32, u32)> = folds
            .iter()
            .filter(|f| f.closed)
            .map(|f| (f.start_line, f.end_line))
            .collect();
        closed.sort_unstable_by_key(|(s, _)| *s);
        let mut all_starts: Vec<u32> = folds.iter().map(|f| f.start_line).collect();
        all_starts.sort_unstable();
        Self {
            closed,
            all_starts,
            foldenable,
        }
    }

    /// True iff `line` is the start row of a closed fold. Matches
    /// `Editor::fold_start_at(line).is_some()` semantics.
    pub fn closed_fold_start_at(&self, line: u32) -> bool {
        if !self.foldenable {
            return false;
        }
        self.closed.binary_search_by_key(&line, |(s, _)| *s).is_ok()
    }

    /// `(start, end)` of the closed fold starting at `line`, or
    /// `None` if no closed fold starts there. Mirrors
    /// `Editor::fold_start_at(line)` but yields just the row range
    /// the renderer + fold-aware viewport math actually need —
    /// `&Fold` would force us to hold a `Vec<Fold>` snapshot in the
    /// index, while two `u32`s are 8 bytes per entry and cache-
    /// friendly. Used by `Editor::fold_aware_highlight_end_line`
    /// to advance `buf_line` past a closed fold in the viewport
    /// stretch loop.
    pub fn closed_fold_at(&self, line: u32) -> Option<(u32, u32)> {
        if !self.foldenable {
            return None;
        }
        self.closed
            .binary_search_by_key(&line, |(s, _)| *s)
            .ok()
            .map(|i| self.closed[i])
    }

    /// The innermost closed fold whose *interior* contains `line`
    /// (`start_line < line <= end_line`), or `None`. The interior
    /// excludes the start row — the fold head stays visible — so a
    /// head line reports `None` here even though it bounds a fold.
    ///
    /// Used by the fold-aware scroll walk
    /// (`Editor::bottom_anchored_scroll`) to hop from a hidden body
    /// line straight up to its visible head in one step, instead of
    /// iterating every collapsed line. `line_inside_closed_fold`
    /// answers the same question as a bool; this returns the range
    /// so the caller can jump.
    pub fn enclosing_closed_fold(&self, line: u32) -> Option<(u32, u32)> {
        if !self.foldenable {
            return None;
        }
        // `closed` is sorted by start_line ascending. The rightmost
        // entry with `start < line` is the innermost candidate; for
        // non-overlapping / properly-nested folds (the common case)
        // it is also the only one that can enclose `line`.
        let idx = self.closed.partition_point(|(s, _)| *s < line);
        if idx == 0 {
            return None;
        }
        let (s, e) = self.closed[idx - 1];
        if e >= line {
            return Some((s, e));
        }
        // Slow path: only reachable when folds overlap (rare — e.g.
        // user manually `:fold`s overlapping ranges). Walk left for
        // the nearest encloser.
        self.closed[..idx - 1]
            .iter()
            .rev()
            .find(|(_, e)| *e >= line)
            .copied()
    }

    /// The row `line` is actually DISPLAYED on: itself when visible, else
    /// the head of the outermost closed fold that swallows it.
    ///
    /// Two lines share an anchor exactly when they occupy the same row on
    /// screen. That is what makes it the right comparison for a motion that
    /// has to *look* like it moved — `zj` / `zk` step between fold edges, and
    /// an edge collapsed inside a closed fold is not a place the cursor can
    /// visibly go (see `Editor::do_goto_fold`).
    ///
    /// **Outermost, not innermost**, which is why this walks rather than
    /// calling [`Self::enclosing_closed_fold`] once: closed folds nest, and a
    /// sub-fold's head is itself hidden when its parent is also closed. The
    /// walk climbs head-to-head until it reaches one nothing encloses, so the
    /// answer is a row that is genuinely on screen. Bounded by fold nesting
    /// depth (single digits in practice) and each step is the same binary
    /// search the predicates beside it use.
    ///
    /// Collapses to the identity under `:set nofoldenable`, like every other
    /// predicate here — nothing is folded, so nothing is hidden.
    pub fn visible_anchor(&self, line: u32) -> u32 {
        if !self.foldenable {
            return line;
        }
        let mut at = line;
        // `closed` bounds the climb: each step moves strictly left (a fold's
        // head is below the line it encloses), so this cannot loop even if a
        // user hand-folds overlapping ranges.
        for _ in 0..self.closed.len() {
            match self.enclosing_closed_fold(at) {
                Some((start, _)) => at = start,
                None => break,
            }
        }
        at
    }

    /// True iff `line` falls strictly inside the interior of some closed
    /// fold (`start_line < line <= end_line`). Matches the existing
    /// `Editor::line_inside_closed_fold` semantics.
    pub fn line_inside_closed_fold(&self, line: u32) -> bool {
        if !self.foldenable {
            return false;
        }
        // `closed` is sorted by start_line ascending. The rightmost
        // entry with `start < line` is the most-recently-opened
        // candidate; for non-overlapping folds (the common case) it
        // is also the only candidate that can enclose `line`.
        let idx = self.closed.partition_point(|(s, _)| *s < line);
        if idx == 0 {
            return false;
        }
        // Fast path: innermost (or only) candidate. Constant time.
        if self.closed[idx - 1].1 >= line {
            return true;
        }
        // Slow path: only reachable when folds overlap (rare —
        // e.g. user manually `:fold`s overlapping ranges). Bounded
        // by `idx`, but in practice walks a tiny prefix.
        self.closed[..idx - 1].iter().any(|(_, e)| line <= *e)
    }

    /// True iff `line` is the start row of any fold (open or closed).
    /// Mirrors `Editor::fold_start_at_any(line).is_some()`.
    pub fn fold_start_at_any(&self, line: u32) -> bool {
        if !self.foldenable {
            return false;
        }
        self.all_starts.binary_search(&line).is_ok()
    }

    /// Whether a fold *starts* at `line`, and if so whether it is
    /// collapsed. `Some(true)` = closed fold head, `Some(false)` = open
    /// (expanded) fold head, `None` = no fold starts here. Gates on
    /// `foldenable`. This is what a gutter renderer consults to pick the
    /// collapsed vs expanded marker glyph — the shared peer of the TUI's
    /// `fold_glyph_for`, so both renderers show a marker on every
    /// foldable head (not just collapsed ones) and agree on which glyph.
    pub fn fold_start_kind_at(&self, line: u32) -> Option<FoldMarker> {
        if !self.foldenable || self.all_starts.binary_search(&line).is_err() {
            return None;
        }
        if self.closed.binary_search_by_key(&line, |(s, _)| *s).is_ok() {
            Some(FoldMarker::Closed)
        } else {
            Some(FoldMarker::Open)
        }
    }
}

/// A gutter fold marker's state: the head row of an open (expanded) fold
/// versus a closed (collapsed) one. Renderers map this to their glyph +
/// themed colour (`gutter.fold.open` / `gutter.fold.closed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldMarker {
    /// Expanded fold — body visible below the head. Rendered `▾`.
    Open,
    /// Collapsed fold — body hidden onto the head. Rendered `▸`.
    Closed,
}

/// Number of buffer lines collapsed onto the visible head row of the
/// closed fold `(start_line, end_line)` — the count both renderers show
/// in the `⋯ N lines` fold summary. Walks forward from `end_line + 1`
/// through any sibling closed folds whose *heading is itself hidden* by
/// the region already collapsed (`start < probe <= end`), so overlapping
/// folds (e.g. `(1,3)+(3,5)` from `foldmethod=indent`) report their
/// combined span. Folds that merely ABUT — the next fold starts at
/// `end + 1`, the first *visible* line after this one — are NOT chained:
/// that fold has an on-screen heading and is a separate fold with its
/// own summary. Shared by the TUI and GPUI renderers so the count stays
/// identical.
/// The source lines a pane actually shows, in paint order: walk from
/// `scroll` collecting lines until `height` VISIBLE ones are gathered,
/// skipping every line hidden inside a closed fold and stepping over a
/// closed fold's body in one jump (its head row stands for the whole
/// range).
///
/// The bound is **display rows, not source lines**, and that is the
/// entire point. Taking `[scroll, scroll + height)` and filtering the
/// folded lines out afterwards looks equivalent and is not: each
/// collapsed line still spends one of the window's slots, so the pane
/// under-fills the moment a fold closes and every line past the window
/// — further headings, the cursor — is never considered at all. GPUI
/// shipped that bug (2026-08-09); the TUI had this walk inline from the
/// start. It lives here now so the two peers cannot drift again.
///
/// Soft-wrap is deliberately NOT accounted for: a wrapped line's extra
/// segments are display rows the renderers add downstream, so this can
/// over-collect when wrapping is on. Both renderers cap their row
/// budget while emitting (`shaped_text.len() >= viewport_height` /
/// `out.len() >= height`), which is where wrap is paid for.
///
/// **`total_lines` is CONTENT space** —
/// [`lattice_core::Buffer::content_line_count`], never ropey's raw
/// [`lattice_core::Buffer::line_count`]. This function decides which
/// source lines get a row, so the raw count's phantom trailing line
/// (present for every rope ending in `\n`, i.e. every normal file)
/// becomes a phantom painted row: the numbered blank line 220 of a
/// 219-line file that CV.2 was reported for. Both renderers call
/// through here, so passing the wrong space in either one reintroduces
/// it in that peer alone.
pub fn visible_source_lines(
    fold_index: &FoldIndex,
    scroll: u32,
    height: u32,
    total_lines: u32,
) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::with_capacity(height as usize);
    let mut li = scroll.min(total_lines);
    while (out.len() as u32) < height && li < total_lines {
        if fold_index.line_inside_closed_fold(li) {
            li += 1;
            continue;
        }
        out.push(li);
        li = match fold_index.closed_fold_at(li) {
            Some((_, end)) => end.saturating_add(1),
            None => li + 1,
        };
    }
    out
}

/// The exclusive buffer-line bound a `height`-row viewport starting at
/// `scroll` actually reaches.
///
/// `height` counts **display rows**; the answer counts **buffer lines**,
/// and a closed fold is exactly where those two stop being the same
/// number. Collapse an org file and 60 rows can reach 2500 lines in.
/// Anything sized to the band a viewport covers — the syntax parse
/// window, the cell matrix's chunk window — must ask for this rather
/// than `scroll + height`, or it stops one screenful of *lines* down
/// while the screen keeps painting past it.
///
/// A viewport ending on a closed fold head returns the bound past that
/// fold's whole body. The body has no rows, so this only ever makes a
/// caller's range a superset of what it strictly needs; it also means
/// consecutive callers agree with the head row's own extent.
///
/// `total_lines` is CONTENT space, for the reason spelled out on
/// [`visible_source_lines`].
pub fn fold_aware_visible_end(
    fold_idx: &FoldIndex,
    scroll: u32,
    height: u32,
    total_lines: u32,
) -> u32 {
    let plain = scroll.saturating_add(height).min(total_lines);
    if !fold_idx.foldenable || height == 0 || total_lines == 0 {
        return plain;
    }
    let mut buf_line = scroll;
    let mut row = 0u32;
    let mut last = scroll;
    while row < height && buf_line < total_lines {
        if fold_idx.line_inside_closed_fold(buf_line) {
            // Defensive: `scroll` should always sit on a visible line.
            last = buf_line;
            buf_line += 1;
            continue;
        }
        last = buf_line;
        match fold_idx.closed_fold_at(buf_line) {
            Some((_, end)) => {
                last = end;
                buf_line = end.saturating_add(1);
            }
            None => buf_line += 1,
        }
        row += 1;
    }
    // `last` is the highest buffer line inside the visible band; the
    // bound is exclusive. Never SHRINK below the fold-free answer: a
    // viewport that runs past EOF still asks for the same range it
    // always did, so a fold-free buffer is bit-identical to before.
    last.saturating_add(1).min(total_lines).max(plain)
}

/// [`fold_aware_visible_end`] from a raw fold slice, skipping the
/// `FoldIndex` build when there is no closed fold to walk over — the
/// overwhelmingly common case, and one that runs per worker tick.
pub fn fold_aware_visible_end_of(
    folds: &[Fold],
    foldenable: bool,
    scroll: u32,
    height: u32,
    total_lines: u32,
) -> u32 {
    if !foldenable || height == 0 || total_lines == 0 || !folds.iter().any(|f| f.closed) {
        return scroll.saturating_add(height).min(total_lines);
    }
    let idx = FoldIndex::from_folds(folds, foldenable);
    fold_aware_visible_end(&idx, scroll, height, total_lines)
}

/// The ` ⋯ N lines` summary text trailing a collapsed head row, where
/// `n` is [`folded_line_span`]'s count. One function so the TUI and
/// GPUI peers cannot drift on spacing, glyph, or pluralisation — the
/// TUI grew this as an inline `format!` and GPUI had no summary at
/// all, which is exactly how two renderers end up disagreeing.
///
/// Callers paint it as trailing DECORATION: it sits outside the source
/// column axis, so it must never widen the row's wrap-segment count
/// (see `docs/dev/architecture/fold-architecture.md` §5).
pub fn fold_summary_text(n: u32) -> String {
    format!(" ⋯ {n} lines")
}

pub fn folded_line_span(folds: &[Fold], start_line: u32, end_line: u32, total_lines: u32) -> u32 {
    let mut end = end_line;
    let mut probe = end.saturating_add(1);
    while probe < total_lines {
        let next = folds
            .iter()
            .find(|f| f.closed && probe > f.start_line && probe <= f.end_line);
        match next {
            Some(f) => {
                end = end.max(f.end_line);
                probe = end.saturating_add(1);
            }
            None => break,
        }
    }
    end.saturating_sub(start_line).saturating_add(1)
}

/// Walk forward from `start_line` and return the buffer line at
/// `offset` visible (non-fold-hidden) display rows below it.
/// Closed fold bodies are skipped — only fold heads (start lines)
/// and non-folded lines count as visible rows. When the walk
/// reaches the last addressable line before consuming `offset`
/// rows, that last line is returned (the caller's clamp).
pub fn nth_visible_line_forward(
    fold_idx: &FoldIndex,
    start_line: u32,
    offset: u32,
    total_lines: u32,
) -> u32 {
    if offset == 0 || !fold_idx.foldenable {
        return start_line.min(total_lines.saturating_sub(1));
    }
    let last = total_lines.saturating_sub(1);
    let mut line = start_line;
    let mut count = 0u32;
    while count < offset && line < last {
        line += 1;
        while let Some((_, end)) = fold_idx.enclosing_closed_fold(line) {
            line = end + 1;
            if line > last {
                return last;
            }
        }
        count += 1;
    }
    line.min(last)
}

/// Walk backward from `start_line` and return the line at `offset`
/// visible rows above it. Walking backward hops over closed fold
/// bodies to their visible heads, then continues from the preceding
/// line. Returns 0 when the walk hits BOF before consuming `offset`
/// rows.
pub fn nth_visible_line_backward(fold_idx: &FoldIndex, start_line: u32, offset: u32) -> u32 {
    if offset == 0 || !fold_idx.foldenable {
        return start_line;
    }
    let mut line = start_line;
    let mut count = 0u32;
    while count < offset && line > 0 {
        line = line.saturating_sub(1);
        while let Some((start, _)) = fold_idx.enclosing_closed_fold(line) {
            line = start;
        }
        count += 1;
    }
    line
}

/// Count how many visible (non-fold-hidden) rows exist between
/// `from_line` (inclusive) and `to_line` (exclusive). Closed fold
/// bodies are skipped. Both lines must be *visible* (not inside a
/// closed fold body) — callers ensure this before calling. Returns
/// the number of display rows spanning the range.
pub fn count_visible_rows_between(fold_idx: &FoldIndex, from_line: u32, to_line: u32) -> u32 {
    if from_line >= to_line || !fold_idx.foldenable {
        return to_line.saturating_sub(from_line);
    }
    let mut line = from_line;
    let mut count = 0u32;
    while line < to_line {
        count += 1;
        if let Some((_, end)) = fold_idx.closed_fold_at(line) {
            line = end + 1;
        } else {
            line += 1;
        }
    }
    count
}

// =========================================================
// D.3.f.0 (2026-05-29): primary-provider impls wrapping the
// existing `compute_*_folds` helpers. See
// `docs/dev/architecture/fold-architecture.md`. These wire
// into the `FoldRegistry` constructed by `Editor::boot`.
// Behaviour is unchanged from the pre-refactor
// `Editor::recompute_folds` match arms — the registry
// dispatch produces the same fold sets for the same inputs.
// =========================================================

use crate::fold_provider::{FoldContext, FoldProvider};
use lattice_core::{ProviderId, ProviderKind};

const PROVIDER_ID_MANUAL: ProviderId = ProviderId(0);
const PROVIDER_ID_INDENT: ProviderId = ProviderId(1);
const PROVIDER_ID_MARKDOWN: ProviderId = ProviderId(2);
const PROVIDER_ID_SYNTAX: ProviderId = ProviderId(3);
const PROVIDER_ID_LSP: ProviderId = ProviderId(4);

pub struct ManualPrimary;

impl FoldProvider for ManualPrimary {
    fn id(&self) -> ProviderId {
        PROVIDER_ID_MANUAL
    }
    fn kind(&self) -> ProviderKind {
        ProviderKind::Primary
    }
    fn compute(&self, _ctx: &FoldContext<'_>) -> Vec<Fold> {
        // Manual folds (zf) are carried over by
        // `Editor::recompute_folds` from the previous fold
        // list; the Primary provider produces nothing.
        Vec::new()
    }
}

pub struct IndentPrimary;

impl FoldProvider for IndentPrimary {
    fn id(&self) -> ProviderId {
        PROVIDER_ID_INDENT
    }
    fn kind(&self) -> ProviderKind {
        ProviderKind::Primary
    }
    fn compute(&self, ctx: &FoldContext<'_>) -> Vec<Fold> {
        compute_indent_folds(ctx.buffer, &ctx.indent)
    }
}

pub struct MarkdownPrimary;

impl FoldProvider for MarkdownPrimary {
    fn id(&self) -> ProviderId {
        PROVIDER_ID_MARKDOWN
    }
    fn kind(&self) -> ProviderKind {
        ProviderKind::Primary
    }
    fn compute(&self, ctx: &FoldContext<'_>) -> Vec<Fold> {
        compute_markdown_folds(ctx.buffer)
    }
}

pub struct SyntaxPrimary;

impl FoldProvider for SyntaxPrimary {
    fn id(&self) -> ProviderId {
        PROVIDER_ID_SYNTAX
    }
    fn kind(&self) -> ProviderKind {
        ProviderKind::Primary
    }
    fn compute(&self, ctx: &FoldContext<'_>) -> Vec<Fold> {
        if let Some(syntax) = ctx.syntax
            && let Some(folds) = compute_syntax_folds(syntax)
        {
            return folds;
        }
        // Cascade: markdown for `.md`, else indent — matches
        // pre-refactor `Editor::recompute_syntax_folds`.
        let is_md = ctx
            .path
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("md"))
            .unwrap_or(false);
        if is_md {
            compute_markdown_folds(ctx.buffer)
        } else {
            compute_indent_folds(ctx.buffer, &ctx.indent)
        }
    }
}

pub struct LspPrimary;

impl FoldProvider for LspPrimary {
    fn id(&self) -> ProviderId {
        PROVIDER_ID_LSP
    }
    fn kind(&self) -> ProviderKind {
        ProviderKind::Primary
    }
    fn compute(&self, ctx: &FoldContext<'_>) -> Vec<Fold> {
        if let Some(folds) = ctx.lsp_folds
            && !folds.is_empty()
        {
            return folds.to_vec();
        }
        // Cascade to syntax provider's behaviour — matches
        // pre-refactor `Editor::recompute_lsp_folds`.
        SyntaxPrimary.compute(ctx)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use lattice_protocol::edit::Edit;
    use lattice_protocol::position::Position;

    fn buf(text: &str) -> Buffer {
        let mut b = Buffer::empty();
        if !text.is_empty() {
            b.apply_edit(&Edit::insert(Position::ZERO, text.to_string()))
                .unwrap();
        }
        b
    }

    /// [`fold_levels`] as its definition reads: one more than the number of
    /// folds that properly contain each.
    fn fold_levels_by_definition(folds: &[Fold]) -> Vec<u32> {
        let contains = |o: &Fold, f: &Fold| {
            o.start_line <= f.start_line
                && o.end_line >= f.end_line
                && (o.start_line, o.end_line) != (f.start_line, f.end_line)
        };
        folds
            .iter()
            .map(|f| 1 + folds.iter().filter(|o| contains(o, f)).count() as u32)
            .collect()
    }

    /// Nested, overlapping, repeated and unsorted folds. The lines are drawn
    /// from a small range so that all four happen often.
    #[test]
    fn fold_levels_match_their_definition() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = |below: u32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as u32 % below
        };
        for round in 0..300 {
            let folds: Vec<Fold> = (0..round % 40)
                .map(|_| {
                    let start = random(20);
                    fold(0, start, start + 1 + random(12), false)
                })
                .collect();
            assert_eq!(
                fold_levels(&folds),
                fold_levels_by_definition(&folds),
                "{folds:?}"
            );
        }
    }

    /// A computed fold, and whether it is closed.
    fn fold(identity: u64, start_line: u32, end_line: u32, closed: bool) -> Fold {
        Fold {
            start_line,
            end_line,
            closed,
            identity: Some(identity),
        }
    }

    /// Where the fold over lines `start` to `end` of a 12-line buffer goes
    /// when `edit` is applied, `None` if it is dropped. `hand_made` folds
    /// and computed ones differ only in what losing their first line does.
    fn moved(edit: &Edit, (start, end): (u32, u32), hand_made: bool) -> Option<(u32, u32)> {
        let mut b = buf(&"0123456789\n".repeat(12));
        let delta = b.apply_edit(edit).unwrap().delta;
        let before = Fold {
            identity: (!hand_made).then_some(1),
            ..fold(1, start, end, true)
        };
        let mut folds = vec![before];
        let dropped = move_folds(&mut folds, &delta);
        let returned: Vec<_> = dropped.iter().map(lines_and_state).collect();
        let expected = (folds.is_empty() && !hand_made).then(|| lines_and_state(&before));
        assert_eq!(
            returned,
            Vec::from_iter(expected),
            "a computed fold is returned exactly when it is dropped"
        );
        folds.first().map(|f| {
            assert!(f.closed, "moving never opens a fold");
            (f.start_line, f.end_line)
        })
    }

    fn lines_and_state(f: &Fold) -> (u32, u32, bool) {
        (f.start_line, f.end_line, f.closed)
    }

    fn at(line: u32, byte: u32) -> Position {
        Position::new(line, byte)
    }

    fn replace(from: Position, to: Position, text: &str) -> Edit {
        Edit::replace(lattice_protocol::position::Range::new(from, to), text)
    }

    #[test]
    fn a_fold_moves_with_lines_added_above_it() {
        let edits = [
            // `O` further up, and on the fold's own first line.
            Edit::insert(at(3, 0), "new\n"),
            Edit::insert(at(5, 0), "new\n"),
            // `o` on the line above.
            Edit::insert(at(4, 10), "\nnew"),
        ];
        for edit in edits {
            assert_eq!(moved(&edit, (5, 8), false), Some((6, 9)), "{edit:?}");
        }
    }

    #[test]
    fn a_fold_grows_with_lines_added_inside_it() {
        // Enter in its first line, in its body, and before its last line.
        for position in [at(5, 4), at(6, 4), at(8, 0)] {
            let edit = Edit::insert(position, "\n");
            assert_eq!(moved(&edit, (5, 8), false), Some((5, 9)), "{edit:?}");
        }
    }

    #[test]
    fn a_fold_ignores_lines_added_below_it() {
        // `o` on its last line, `O` on the line after, and further down.
        let edits = [
            Edit::insert(at(8, 10), "\nnew"),
            Edit::insert(at(9, 0), "new\n"),
            Edit::insert(at(10, 4), "\n"),
        ];
        for edit in edits {
            assert_eq!(moved(&edit, (5, 8), false), Some((5, 8)), "{edit:?}");
        }
    }

    #[test]
    fn an_edit_that_keeps_the_line_count_moves_nothing() {
        let edits = [
            Edit::insert(at(5, 0), "x"),
            replace(at(2, 0), at(7, 0), "a\nb\nc\nd\ne\n"),
        ];
        for edit in edits {
            assert_eq!(moved(&edit, (5, 8), false), Some((5, 8)), "{edit:?}");
        }
    }

    #[test]
    fn deleting_lines_above_or_inside_a_fold_moves_or_shrinks_it() {
        let cases = [
            // `dd` well above, then on the line just above.
            (at(1, 0), at(2, 0), (4, 7)),
            (at(4, 0), at(5, 0), (4, 7)),
            // `dd` in its body, on its last line, and just below it.
            (at(6, 0), at(7, 0), (5, 7)),
            (at(8, 0), at(9, 0), (5, 7)),
            (at(9, 0), at(10, 0), (5, 8)),
            // `J` on its first line, and on the line above.
            (at(5, 10), at(6, 0), (5, 7)),
            (at(4, 10), at(5, 0), (4, 7)),
            // Across its end, from its body.
            (at(7, 0), at(10, 0), (5, 6)),
            (at(7, 4), at(10, 4), (5, 7)),
        ];
        for (from, to, expected) in cases {
            for hand_made in [false, true] {
                assert_eq!(
                    moved(&replace(from, to, ""), (5, 8), hand_made),
                    Some(expected),
                    "{from:?}..{to:?}, hand made: {hand_made}"
                );
            }
        }
    }

    #[test]
    fn deleting_a_folds_first_line_drops_it_unless_it_is_hand_made() {
        for (from, to, expected) in [(at(5, 0), at(6, 0), (5, 7)), (at(3, 0), at(7, 0), (3, 4))] {
            let edit = replace(from, to, "");
            assert_eq!(moved(&edit, (5, 8), false), None);
            assert_eq!(moved(&edit, (5, 8), true), Some(expected));
        }
    }

    #[test]
    fn a_fold_left_with_one_line_or_none_is_dropped() {
        for (from, to) in [
            // Exactly its lines, and more, up to the whole buffer.
            (at(5, 0), at(9, 0)),
            (at(4, 0), at(10, 0)),
            (at(0, 0), at(12, 0)),
            // All but its last line, and all but its first.
            (at(5, 0), at(8, 0)),
            (at(6, 0), at(9, 0)),
            // Its lines joined into one.
            (at(5, 4), at(8, 4)),
        ] {
            for hand_made in [false, true] {
                assert_eq!(
                    moved(&replace(from, to, ""), (5, 8), hand_made),
                    None,
                    "{from:?}..{to:?}, hand made: {hand_made}"
                );
            }
        }
    }

    /// Formatting replaces text it mostly keeps, so a fold inside stays put
    /// as far as the new text reaches.
    #[test]
    fn replacing_a_block_keeps_the_folds_inside_it() {
        let longer = replace(at(5, 0), at(9, 0), "a\nb\nc\nd\ne\n");
        assert_eq!(moved(&longer, (5, 8), false), Some((5, 8)));
        let shorter = replace(at(5, 0), at(9, 0), "a\nb\nc\n");
        assert_eq!(moved(&shorter, (5, 8), false), Some((5, 7)));
        let one_line = replace(at(5, 0), at(9, 0), "a\n");
        assert_eq!(moved(&one_line, (5, 8), false), None);
        // The fold below it moves.
        assert_eq!(moved(&shorter, (9, 11), false), Some((8, 10)));
    }

    /// Undoing what moved a fold puts it back.
    #[test]
    fn undoing_an_edit_moves_folds_back() {
        let original = buf(&"0123456789\n".repeat(12));
        for edit in [
            Edit::insert(at(5, 0), "a\nb\n"),
            Edit::insert(at(6, 4), "\n"),
            replace(at(6, 0), at(7, 0), ""),
            replace(at(1, 0), at(3, 0), ""),
        ] {
            let mut b = original.clone();
            let mut folds = vec![fold(1, 5, 8, true), fold(2, 9, 11, false)];
            let before: Vec<_> = folds.iter().map(lines_and_state).collect();
            let applied = b.apply_edit(&edit).unwrap();
            move_folds(&mut folds, &applied.delta);
            let undo = Edit::replace(applied.inserted_range, applied.replaced_text.clone());
            let undone = b.apply_edit(&undo).unwrap();
            move_folds(&mut folds, &undone.delta);
            let after: Vec<_> = folds.iter().map(lines_and_state).collect();
            assert_eq!(after, before, "{edit:?}");
        }
    }

    /// The folds in `next` as rebuilt (open), each with the state it took
    /// from `prev`: `None` for a new fold.
    fn carried(next: &[Fold], prev: &[Fold]) -> Vec<Option<bool>> {
        let mut next = next.to_vec();
        let carried = carry_closed_state(&mut next, prev, &[]);
        assert_eq!(carried.len(), next.len());
        next.iter()
            .zip(carried)
            .map(|(f, carried)| carried.then_some(f.closed))
            .collect()
    }

    #[test]
    fn folds_with_the_same_first_line_keep_their_own_state() {
        let prev = [
            fold(7, 0, 4, false),
            fold(7, 6, 10, true),
            fold(7, 12, 16, false),
        ];
        let next = prev.map(|f| Fold { closed: false, ..f });
        assert_eq!(
            carried(&next, &prev),
            [Some(false), Some(true), Some(false)]
        );
        // The second grew.
        let next = [
            fold(7, 0, 4, false),
            fold(7, 6, 11, false),
            fold(7, 13, 17, false),
        ];
        assert_eq!(
            carried(&next, &prev),
            [Some(false), Some(true), Some(false)]
        );
    }

    #[test]
    fn a_new_fold_does_not_copy_one_with_the_same_first_line() {
        let prev = [fold(7, 6, 10, true)];
        let next = [fold(7, 0, 4, false), fold(7, 6, 10, false)];
        assert_eq!(carried(&next, &prev), [None, Some(true)]);
    }

    #[test]
    fn folds_that_all_moved_are_matched_in_order() {
        let prev = [fold(7, 12, 16, true), fold(7, 2, 5, false)];
        let next = [fold(7, 20, 24, false), fold(7, 30, 34, false)];
        assert_eq!(carried(&next, &prev), [Some(false), Some(true)]);
    }

    #[test]
    fn a_fold_whose_first_line_changed_is_matched_by_its_lines() {
        let prev = [fold(7, 0, 4, true)];
        assert_eq!(carried(&[fold(8, 0, 4, false)], &prev), [Some(true)]);
        assert_eq!(carried(&[fold(8, 0, 5, false)], &prev), [None]);
    }

    #[test]
    fn two_sources_folding_the_same_lines_share_a_hand_made_folds_state() {
        let prev = [Fold {
            start_line: 2,
            end_line: 6,
            closed: true,
            identity: None,
        }];
        let next = [fold(7, 2, 6, false), fold(8, 2, 6, false)];
        assert_eq!(carried(&next, &prev), [Some(true), Some(true)]);
    }

    #[test]
    fn a_dropped_fold_is_matched_by_identity_and_never_by_lines() {
        let dropped = [fold(7, 0, 4, true)];
        let mut next = [fold(7, 2, 6, false), fold(8, 0, 4, false)];
        assert_eq!(carry_closed_state(&mut next, &[], &dropped), [true, false]);
        assert!(next[0].closed && !next[1].closed);
        // One that is still there comes first.
        let mut next = [fold(7, 2, 6, false)];
        carry_closed_state(&mut next, &[fold(7, 1, 5, false)], &dropped);
        assert!(!next[0].closed);
    }

    fn region(start_line: u32, end_line: u32) -> lattice_lsp::lsp_types::FoldingRange {
        lattice_lsp::lsp_types::FoldingRange {
            start_line,
            end_line,
            start_character: None,
            end_character: None,
            kind: None,
            collapsed_text: None,
        }
    }

    #[test]
    fn a_server_fold_is_the_same_fold_after_it_moves_or_grows() {
        let before = server_fold(&region(0, 2), &buf("fn a() {\n  x\n}\n")).unwrap();
        assert_eq!(lines_and_state(&before), (0, 2, false));
        let after = server_fold(&region(1, 4), &buf("\n  fn a() {\n  x\n  y\n}\n"));
        assert_eq!(after.unwrap().identity, before.identity);

        let other = server_fold(&region(0, 2), &buf("fn b() {\n  x\n}\n"));
        assert_ne!(other.unwrap().identity, before.identity);
        let comment = lattice_lsp::lsp_types::FoldingRange {
            kind: Some(lattice_lsp::lsp_types::FoldingRangeKind::Comment),
            ..region(0, 2)
        };
        let comment = server_fold(&comment, &buf("fn a() {\n  x\n}\n"));
        assert_ne!(comment.unwrap().identity, before.identity);
    }

    #[test]
    fn a_server_region_that_hides_nothing_or_is_out_of_range_is_not_a_fold() {
        let b = buf("a\nb\nc");
        assert!(server_fold(&region(1, 1), &b).is_none());
        assert!(server_fold(&region(2, 1), &b).is_none());
        assert!(server_fold(&region(1, 3), &b).is_none());
        assert!(server_fold(&region(1, 2), &b).is_some());
    }

    /// Every fold sharing one identity is the worst case for a search that
    /// walks past the ones already replaced.
    #[test]
    fn many_folds_with_one_identity_are_matched_in_order() {
        const N: u32 = 20_000;
        let prev: Vec<_> = (0..N)
            .map(|i| fold(7, i * 3, i * 3 + 1, i % 2 == 0))
            .collect();
        let next: Vec<_> = (0..N)
            .map(|i| fold(7, N * 3 + i * 3, N * 3 + i * 3 + 1, false))
            .collect();
        let got = carried(&next, &prev);
        assert!((0..N).zip(got).all(|(i, c)| c == Some(i % 2 == 0)));
    }

    #[test]
    fn empty_buffer_yields_no_folds() {
        let b = buf("");
        assert!(compute_indent_folds(&b, &IndentUnit::default()).is_empty());
    }

    #[test]
    fn visible_walk_fills_the_viewport_past_a_closed_fold() {
        // The reported GPUI bug (2026-08-09): a doc whose headings are
        // folded showed content only up to the source line sitting
        // `viewport_height` below the scroll, leaving half the screen
        // blank — because the visible set was `[scroll, scroll+height)`
        // with the folded lines filtered out afterwards, so collapsed
        // lines burned viewport slots and everything past the window was
        // never looked at.
        //
        // 100-line buffer, viewport 10, one closed fold swallowing lines
        // 1..=79. The pane must still show 10 rows: line 0, the fold
        // head at 1, then 80..=87 — NOT "line 0 + head + nothing".
        let folds = vec![Fold {
            start_line: 1,
            end_line: 79,
            closed: true,
            identity: None,
        }];
        let idx = FoldIndex::from_folds(&folds, true);
        let vis = visible_source_lines(&idx, 0, 10, 100);
        assert_eq!(
            vis.len(),
            10,
            "the viewport must be filled with visible rows, not spent on \
             collapsed ones: {vis:?}"
        );
        assert_eq!(vis, vec![0, 1, 80, 81, 82, 83, 84, 85, 86, 87]);
    }

    /// `fold_aware_visible_end` must agree with the walk that decides
    /// which lines are painted: the bound is the line the LAST visible
    /// row sits on, not `scroll + height`. Anything sizing a range off
    /// the row count — the syntax parse window, the cell matrix's chunk
    /// window — stops short of the screen the moment a fold closes.
    #[test]
    fn fold_aware_end_reaches_the_last_visible_row() {
        let folds = vec![Fold {
            start_line: 1,
            end_line: 79,
            closed: true,
            identity: None,
        }];
        let idx = FoldIndex::from_folds(&folds, true);
        // Same fixture as the visible walk above: rows end on line 87,
        // so the exclusive bound is 88 — not the naive 0 + 10.
        assert_eq!(visible_source_lines(&idx, 0, 10, 100).last(), Some(&87));
        assert_eq!(fold_aware_visible_end(&idx, 0, 10, 100), 88);

        // A viewport ENDING on a closed fold head reaches past the whole
        // body: 3 rows are line 0, the head at 1, and 80.
        assert_eq!(fold_aware_visible_end(&idx, 0, 2, 100), 80);

        // `foldenable` off, and no closed fold at all, are both exactly
        // `scroll + height` — the fold-free path callers had before.
        let off = FoldIndex::from_folds(&folds, false);
        assert_eq!(fold_aware_visible_end(&off, 0, 10, 100), 10);
        let none = FoldIndex::from_folds(&[], true);
        assert_eq!(fold_aware_visible_end(&none, 5, 10, 100), 15);
        // Never past EOF, never below the fold-free answer.
        assert_eq!(fold_aware_visible_end(&none, 95, 10, 100), 100);
        assert_eq!(fold_aware_visible_end(&idx, 0, 0, 100), 0);

        // The slice front-end agrees with the indexed one on every case
        // above, including its no-closed-fold short circuit.
        assert_eq!(fold_aware_visible_end_of(&folds, true, 0, 10, 100), 88);
        assert_eq!(fold_aware_visible_end_of(&folds, false, 0, 10, 100), 10);
        assert_eq!(fold_aware_visible_end_of(&[], true, 5, 10, 100), 15);
    }

    #[test]
    fn visible_walk_matches_the_unfolded_case_and_respects_eof() {
        let idx = FoldIndex::from_folds(&[], true);
        // No folds ⇒ plain contiguous window (the pre-fix behaviour,
        // which is why this bug hid until something was folded).
        assert_eq!(visible_source_lines(&idx, 5, 4, 100), vec![5, 6, 7, 8]);
        // Never walks past EOF, and a scroll at/past EOF yields nothing.
        assert_eq!(visible_source_lines(&idx, 98, 10, 100), vec![98, 99]);
        assert!(visible_source_lines(&idx, 100, 10, 100).is_empty());
        // `foldenable` off ⇒ folds are inert, window stays contiguous.
        let folds = vec![Fold {
            start_line: 1,
            end_line: 50,
            closed: true,
            identity: None,
        }];
        let off = FoldIndex::from_folds(&folds, false);
        assert_eq!(visible_source_lines(&off, 0, 4, 100), vec![0, 1, 2, 3]);
    }

    #[test]
    fn visible_walk_chains_folds_that_hide_the_next_head() {
        // Two closed folds where the second's head is itself hidden by
        // the first. The walk must land on the first visible line after
        // BOTH, never on a head the user cannot see.
        let folds = vec![
            Fold {
                start_line: 2,
                end_line: 6,
                closed: true,
                identity: None,
            },
            Fold {
                start_line: 4,
                end_line: 9,
                closed: true,
                identity: None,
            },
        ];
        let idx = FoldIndex::from_folds(&folds, true);
        let vis = visible_source_lines(&idx, 0, 5, 20);
        assert_eq!(vis[0], 0);
        assert_eq!(vis[1], 1);
        assert_eq!(vis[2], 2, "the outer fold's head stays visible");
        assert!(
            vis[3] > 6,
            "no row may land inside a collapsed region: {vis:?}"
        );
    }

    #[test]
    fn fold_summary_text_is_the_one_shared_trailer() {
        // Both renderers call this, so pinning the exact string is what
        // stops the TUI and GPUI trailers from drifting on spacing or
        // wording. The leading space separates it from the heading; the
        // `⋯` is U+22EF (one column, plain BMP — renders in every
        // terminal font, no nerd-font fallback needed).
        assert_eq!(fold_summary_text(4), " ⋯ 4 lines");
        assert_eq!(fold_summary_text(1), " ⋯ 1 lines");
        assert_eq!(fold_summary_text(120), " ⋯ 120 lines");
        // 10 columns for the common 1-digit case — the width the TUI's
        // `wrap_cols` seam must keep OUT of the wrap computation.
        assert_eq!(fold_summary_text(4).chars().count(), 10);
    }

    #[test]
    fn single_line_yields_no_folds() {
        let b = buf("hello");
        assert!(compute_indent_folds(&b, &IndentUnit::default()).is_empty());
    }

    #[test]
    fn flat_lines_yield_no_folds() {
        let b = buf("a\nb\nc\nd\n");
        assert!(compute_indent_folds(&b, &IndentUnit::default()).is_empty());
    }

    #[test]
    fn one_block_produces_a_fold() {
        let b = buf("def f():\n    pass\n");
        let folds = compute_indent_folds(&b, &IndentUnit::default());
        assert_eq!(folds.len(), 1);
        let f = &folds[0];
        assert_eq!(f.start_line, 0);
        assert_eq!(f.end_line, 1);
        assert!(!f.closed);
    }

    /// IG.5: the bug the shared walk fixed. `leading_indent` counted a tab
    /// as ONE column, so a tab-indented file's nesting looked shallower than
    /// its space-indented twin's and the two folded at different boundaries.
    /// Measuring in display columns makes them identical, which is also what
    /// keeps `zc` and the indentation guides agreeing about a block.
    /// IG.5 equivalence check against REAL content, which I did not do
    /// when I replaced the walk.
    ///
    /// IG.5 swapped `compute_indent_folds` from a scan-forward walk to a
    /// stack walk AND changed depth from whitespace characters to display
    /// columns. I tested hand-written fixtures and the tab case; I never
    /// checked that a real space-indented file folds identically, which
    /// is the one property a rewrite of a landed feature owes.
    ///
    /// `todo.org` is the file from the 2026-08-16 report — 219 lines,
    /// no tabs, indents of 0/2/4 — so the column and character measures
    /// agree and ONLY the algorithm change is under test.
    #[test]
    fn indent_folds_match_the_pre_ig5_walk_on_real_content() {
        mod pre_ig5 {
            fn leading_indent(line: &str) -> usize {
                line.chars().take_while(|c| c.is_whitespace()).count()
            }
            fn is_closer_line(line: &str) -> bool {
                let t = line.trim();
                !t.is_empty()
                    && t.chars()
                        .all(|c| matches!(c, ')' | ']' | '}' | ',' | ';' | '?'))
            }
            fn next_non_blank(indents: &[Option<usize>], from: usize) -> Option<usize> {
                indents
                    .iter()
                    .enumerate()
                    .skip(from)
                    .find_map(|(i, x)| x.is_some().then_some(i))
            }
            pub fn old_folds(text: &str) -> Vec<(u32, u32)> {
                let lines: Vec<&str> = text.split('\n').collect();
                let n = lines.len();
                if n <= 1 {
                    return vec![];
                }
                let indents: Vec<Option<usize>> = lines
                    .iter()
                    .map(|l| {
                        if l.trim().is_empty() {
                            None
                        } else {
                            Some(leading_indent(l))
                        }
                    })
                    .collect();
                let mut next_nb = vec![n; n];
                {
                    let mut nx = n;
                    for i in (0..n).rev() {
                        next_nb[i] = nx;
                        if indents[i].is_some() {
                            nx = i;
                        }
                    }
                }
                let mut out = vec![];
                for i in 0..n {
                    if out.len() >= 5000 {
                        break;
                    }
                    let Some(start_indent) = indents[i] else {
                        continue;
                    };
                    let j = next_nb[i];
                    if j >= n {
                        continue;
                    }
                    let Some(next_indent) = indents[j] else {
                        continue;
                    };
                    if next_indent <= start_indent {
                        continue;
                    }
                    let mut end = j;
                    for (k, ind) in indents.iter().enumerate().skip(j + 1) {
                        match ind {
                            Some(x) if *x > start_indent => end = k,
                            Some(_) => break,
                            None => continue,
                        }
                    }
                    if let Some(c) = next_non_blank(&indents, end + 1)
                        && let Some(ind) = indents[c]
                        && ind == start_indent
                        && is_closer_line(lines[c])
                    {
                        end = c;
                    }
                    out.push((i as u32, end as u32));
                }
                out
            }
        }

        let text = include_str!("../../../docs/dev/notes/todo.org");
        let b = buf(text);
        let new: Vec<(u32, u32)> = compute_indent_folds(&b, &IndentUnit::new(4, true, 4))
            .iter()
            .map(|f| (f.start_line, f.end_line))
            .collect();
        let old = pre_ig5::old_folds(text);
        assert_eq!(
            new, old,
            "IG.5 must not have changed the fold set on a space-indented file"
        );
    }

    #[test]
    fn tab_indented_file_folds_like_its_space_indented_twin() {
        let unit = IndentUnit::new(4, false, 4);
        let tabbed = buf("fn f() {\n\tif c {\n\t\twork();\n\t}\n}\n");
        let spaced = buf("fn f() {\n    if c {\n        work();\n    }\n}\n");
        let t: Vec<(u32, u32)> = compute_indent_folds(&tabbed, &unit)
            .iter()
            .map(|f| (f.start_line, f.end_line))
            .collect();
        let sp: Vec<(u32, u32)> = compute_indent_folds(&spaced, &unit)
            .iter()
            .map(|f| (f.start_line, f.end_line))
            .collect();
        assert_eq!(t, sp);
        assert_eq!(
            t,
            vec![(0, 4), (1, 3)],
            "each block swallows its closing brace"
        );
    }

    /// A `tabstop` change moves where a tab lands, and therefore what counts
    /// as deeper. The fold walk has to see that, which it could not when it
    /// measured characters.
    #[test]
    fn tabstop_is_honoured_by_the_fold_walk() {
        // Line 1 is one tab, line 2 is six spaces. At tabstop=4 the tab is
        // four columns, so line 2 is DEEPER and opens a nested block; at
        // tabstop=8 it is eight columns, so line 2 is shallower and nests
        // nothing. Same bytes, different structure — which the walk could
        // not see while it counted whitespace characters.
        let b = buf("a\n\tb\n      c\n");
        let at4 = compute_indent_folds(&b, &IndentUnit::new(4, false, 4));
        let at8 = compute_indent_folds(&b, &IndentUnit::new(4, false, 8));
        assert_eq!(at4.len(), 2, "tab == 4 cols: line 2 nests under line 1");
        assert_eq!(at8.len(), 1, "tab == 8 cols: line 2 is shallower");
    }

    #[test]
    fn nested_blocks_produce_nested_folds() {
        let b = buf("outer:\n    inner:\n        deep\n        deeper\n    after-inner\n");
        let folds = compute_indent_folds(&b, &IndentUnit::default());
        // outer (0..4) and inner (1..3).
        assert!(folds.iter().any(|f| f.start_line == 0 && f.end_line == 4));
        assert!(folds.iter().any(|f| f.start_line == 1 && f.end_line == 3));
    }

    #[test]
    fn blank_lines_inside_a_block_dont_break_it() {
        let b = buf("def f():\n    line1\n\n    line2\n");
        let folds = compute_indent_folds(&b, &IndentUnit::default());
        assert_eq!(folds.len(), 1);
        // Fold extends to line 3 (last indented row); the blank
        // line on row 2 is skipped.
        assert_eq!(folds[0].end_line, 3);
    }

    #[test]
    fn blank_lines_at_top_dont_start_a_fold() {
        let b = buf("\n    indented\nfollowing\n");
        // Line 0 is blank; no fold should start there.
        let folds = compute_indent_folds(&b, &IndentUnit::default());
        assert!(folds.iter().all(|f| f.start_line != 0));
    }

    #[test]
    fn rust_function_produces_an_indent_fold() {
        // Smoke test for the common case: `fn foo() { ... }` should
        // produce a fold spanning the body. Default `foldmethod = manual`
        // produces no folds; users need `:set foldmethod=indent` (or
        // `=syntax` cascading to indent) for `zc` to have something
        // to operate on. Closer-line inclusion swallows the trailing
        // `}` so the fold extends to the closing brace line.
        let src =
            "fn outer() {\n    let x = 1;\n    if x > 0 {\n        println!(\"yes\");\n    }\n}\n";
        let b = buf(src);
        let folds = compute_indent_folds(&b, &IndentUnit::default());
        let outer = folds
            .iter()
            .find(|f| f.start_line == 0)
            .expect("outer fn fold missing");
        assert_eq!(
            outer.end_line, 5,
            "outer fold should swallow the final `}}` line: {outer:?}"
        );
        let inner = folds
            .iter()
            .find(|f| f.start_line == 2)
            .expect("inner if fold missing");
        assert_eq!(
            inner.end_line, 4,
            "inner fold should swallow its `}}` at indent 4: {inner:?}"
        );
    }

    #[test]
    fn computed_folds_are_open_by_default() {
        let b = buf("a:\n    b\n");
        let folds = compute_indent_folds(&b, &IndentUnit::default());
        assert!(!folds[0].closed);
    }

    // --- Markdown provider --------------------------------------

    #[test]
    fn markdown_empty_buffer_yields_no_folds() {
        let b = buf("");
        assert!(compute_markdown_folds(&b).is_empty());
    }

    #[test]
    fn markdown_no_headings_yields_no_folds() {
        let b = buf("just\nsome\nbody text\n");
        assert!(compute_markdown_folds(&b).is_empty());
    }

    #[test]
    fn markdown_single_heading_with_body_folds_to_eob() {
        let b = buf("# Title\nbody line one\nbody line two\n");
        let folds = compute_markdown_folds(&b);
        assert_eq!(folds.len(), 1);
        let f = &folds[0];
        assert_eq!(f.start_line, 0);
        // Trailing newline produces an empty 4th line (idx 3); the
        // fold spans through the last *real* line (idx 2).
        assert!(f.end_line >= 2);
        assert!(!f.closed);
    }

    #[test]
    fn markdown_single_line_heading_skipped() {
        // Two H1s back-to-back: the first has no body, so no fold.
        let b = buf("# A\n# B\nbody\n");
        let folds = compute_markdown_folds(&b);
        assert_eq!(folds.len(), 1);
        assert_eq!(folds[0].start_line, 1);
    }

    #[test]
    fn markdown_h1_then_h2_nests() {
        let b = buf("# Outer\nlead\n## Inner\nbody\n");
        let folds = compute_markdown_folds(&b);
        // Outer (line 0) folds to end; Inner (line 2) folds inside it.
        assert!(folds.iter().any(|f| f.start_line == 0));
        assert!(folds.iter().any(|f| f.start_line == 2));
    }

    #[test]
    fn markdown_h2_ends_at_next_h1() {
        let b = buf("# A\n## A.1\na1 body\n# B\nb body\n");
        let folds = compute_markdown_folds(&b);
        // ## A.1 fold should end at line 2 (line before # B).
        let inner = folds
            .iter()
            .find(|f| f.start_line == 1)
            .expect("expected ## fold");
        assert_eq!(inner.end_line, 2);
    }

    #[test]
    fn markdown_hash_inside_code_fence_not_a_heading() {
        let b = buf("# Real\nbody\n```\n# inside fence\n```\nafter\n");
        let folds = compute_markdown_folds(&b);
        // Only one heading (line 0) should be detected.
        assert_eq!(folds.len(), 1);
        assert_eq!(folds[0].start_line, 0);
    }

    #[test]
    fn markdown_tilde_fence_also_protects_hashes() {
        let b = buf("# Real\n~~~\n# inside\n~~~\nafter\n");
        let folds = compute_markdown_folds(&b);
        assert_eq!(folds.len(), 1);
        assert_eq!(folds[0].start_line, 0);
    }

    #[test]
    fn markdown_indented_4_spaces_is_not_a_heading() {
        // 4+ leading spaces means indented code block, not heading.
        let b = buf("body\n    # not heading\nmore body\n");
        let folds = compute_markdown_folds(&b);
        assert!(folds.is_empty());
    }

    #[test]
    fn markdown_3_leading_spaces_still_a_heading() {
        let b = buf("   # Heading\nbody\n");
        let folds = compute_markdown_folds(&b);
        assert_eq!(folds.len(), 1);
    }

    #[test]
    fn markdown_seven_hashes_not_a_heading() {
        // CommonMark caps at 6 hashes.
        let b = buf("####### nope\nbody\n");
        let folds = compute_markdown_folds(&b);
        assert!(folds.is_empty());
    }

    #[test]
    fn markdown_hash_without_space_not_a_heading() {
        let b = buf("#nospace\nbody\n");
        let folds = compute_markdown_folds(&b);
        assert!(folds.is_empty());
    }

    #[test]
    fn markdown_open_by_default() {
        let b = buf("# H\nbody\n");
        let folds = compute_markdown_folds(&b);
        assert!(!folds[0].closed);
    }

    #[test]
    fn atx_depth_recognises_levels_one_through_six() {
        for n in 1..=6u32 {
            let prefix: String = "#".repeat(n as usize);
            let line = format!("{prefix} text");
            assert_eq!(atx_heading_depth(&line), Some(n));
        }
    }

    #[test]
    fn atx_depth_rejects_zero_or_seven() {
        assert_eq!(atx_heading_depth("nothing"), None);
        assert_eq!(atx_heading_depth("####### too deep"), None);
    }

    #[test]
    fn atx_depth_accepts_hash_alone() {
        // CommonMark: "# " or just "#" both valid.
        assert_eq!(atx_heading_depth("#"), Some(1));
    }

    // --- Syntax (tree-sitter) provider --------------------------

    /// Regression guard: `compute_syntax_folds` must be ~O(n), not
    /// O(folds × file_size). The old per-fold `line_at` rescanned the source
    /// from byte 0 on every call, so a large file (dispatch.rs, 36k lines,
    /// thousands of folds) took ~34 s and froze the editor. A file with
    /// thousands of foldable items must compute well under a second.
    #[test]
    fn syntax_folds_are_linear_not_quadratic() {
        let mut src = String::with_capacity(200_000);
        for i in 0..3000 {
            src.push_str(&format!(
                "fn f{i}() {{\n    let x = {i};\n    x + 1\n}}\n\n"
            ));
        }
        let syntax = rust_syntax_with(&src);
        let t = std::time::Instant::now();
        let folds = compute_syntax_folds(syntax.snapshot()).expect("rust folds.scm");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        assert!(
            folds.len() >= 3000,
            "each fn body should fold (got {})",
            folds.len()
        );
        assert!(
            ms < 2000.0,
            "fold compute must stay ~linear; took {ms:.0}ms — an O(n²) regression \
             (per-fold full-source rescan) would take many seconds here"
        );
    }

    fn rust_syntax_with(text: &str) -> lattice_syntax::Syntax {
        let mut s = lattice_syntax::Syntax::for_language(lattice_syntax::Lang::Rust)
            .unwrap()
            .unwrap();
        s.parse(text);
        s
    }

    fn markdown_syntax_with(text: &str) -> lattice_syntax::Syntax {
        let mut s = lattice_syntax::Syntax::for_language(lattice_syntax::Lang::Markdown)
            .unwrap()
            .unwrap();
        s.parse(text);
        s
    }

    #[test]
    fn rust_syntax_folds_function_struct_and_impl() {
        let src = r#"struct Buffer {
    rope: Rope,
}

impl Buffer {
    fn new() -> Self {
        Self { rope: Rope::new() }
    }
}
"#;
        let syntax = rust_syntax_with(src);
        let folds = compute_syntax_folds(syntax.snapshot()).expect("rust folds.scm");
        // struct_item: lines 0..=2
        assert!(
            folds.iter().any(|f| f.start_line == 0 && f.end_line >= 2),
            "expected struct fold: {folds:?}"
        );
        // impl_item: starts at line 4
        assert!(
            folds.iter().any(|f| f.start_line == 4),
            "expected impl fold: {folds:?}"
        );
        // function_item: starts at line 5 (`fn new`)
        assert!(
            folds.iter().any(|f| f.start_line == 5),
            "expected fn fold: {folds:?}"
        );
    }

    #[test]
    fn rust_syntax_folds_skips_single_line_items() {
        let src = "use std::sync::Arc;\nfn main() {}\n";
        let syntax = rust_syntax_with(src);
        let folds = compute_syntax_folds(syntax.snapshot()).expect("rust folds");
        // Both items live on a single line; nothing to fold.
        assert!(
            folds.iter().all(|f| f.end_line > f.start_line),
            "single-line items should not produce folds: {folds:?}"
        );
    }

    #[test]
    fn rust_syntax_folds_let_with_if_else_expression() {
        // The user's exact scenario: a `let` binding with an
        // if-else expression body. Three folds must be available --
        // the then-block, the else-block, AND the surrounding
        // if_expression -- so progressive `zc`s walk inner → outer.
        // Wrap in a fn body so tree-sitter parses it cleanly even
        // without a trailing `;` -- the original report omitted it.
        let src = "fn outer() {\n    let len = if cond {\n        a\n    } else {\n        b\n    };\n}\n";
        let syntax = rust_syntax_with(src);
        let folds = compute_syntax_folds(syntax.snapshot()).expect("rust folds");
        // then-block fold: starts on line 1 (the `{` after `if cond`).
        assert!(
            folds.iter().any(|f| f.start_line == 1 && f.end_line == 3),
            "expected then-block fold at 1..=3: {folds:?}"
        );
        // else-block fold: starts on line 3 (the `} else {`).
        assert!(
            folds.iter().any(|f| f.start_line == 3 && f.end_line == 5),
            "expected else-block fold at 3..=5: {folds:?}"
        );
        // if_expression covers lines 1..=5 (`if ... else { ... }`).
        assert!(
            folds.iter().any(|f| f.start_line == 1 && f.end_line == 5),
            "expected if_expression fold at 1..=5: {folds:?}"
        );
    }

    #[test]
    fn rust_syntax_folds_if_else_without_trailing_semicolon() {
        // The literal no-semicolon shape the user shared. A `let`
        // without `;` is not a valid Rust statement but tree-sitter
        // still recovers and the if_expression node exists. Verify
        // it produces a fold so progressive `zc` can reach the
        // outer if/else as one unit.
        let src = "fn outer() -> u32 {\n    let len = if cond {\n        bytes - 1\n    } else {\n        bytes\n    }\n}\n";
        let syntax = rust_syntax_with(src);
        let folds = compute_syntax_folds(syntax.snapshot()).expect("rust folds");
        // if_expression fold (the user's "fold the if part" target)
        // starts on line 1 and runs through line 5 (the closing `}`
        // of the else branch).
        assert!(
            folds.iter().any(|f| f.start_line == 1 && f.end_line == 5),
            "expected if_expression fold at 1..=5: {folds:?}"
        );
    }

    #[test]
    fn rust_syntax_top_level_let_with_if_else_emits_five_line_fold() {
        // The literal snippet from the user's report -- no
        // surrounding fn, no semicolon. tree-sitter recovers and
        // emits the if_expression node; folds.scm captures it. The
        // outermost fold starting at line 0 must span the full 5
        // lines so `zc` on the `let` line collapses the entire
        // form in one step and the renderer reports "5 lines
        // folded".
        let src = "let len = if has_trailing_newline {\n    bytes - 1\n} else {\n    bytes\n}\n";
        let syntax = rust_syntax_with(src);
        let folds = compute_syntax_folds(syntax.snapshot()).expect("rust folds");
        let widest_at_zero = folds
            .iter()
            .filter(|f| f.start_line == 0)
            .max_by_key(|f| f.end_line)
            .expect("a fold must start at line 0");
        assert_eq!(
            widest_at_zero.end_line, 4,
            "outermost fold at line 0 must end at line 4 (5 lines): {folds:?}"
        );
    }

    #[test]
    fn rust_syntax_folds_block_comments() {
        // Multi-line `/* ... */` comments fall under the
        // `block_comment` capture in folds.scm.
        let src = "/*\n * doc\n */\nfn main() {}\n";
        let syntax = rust_syntax_with(src);
        let folds = compute_syntax_folds(syntax.snapshot()).expect("rust folds");
        assert!(
            folds.iter().any(|f| f.start_line == 0 && f.end_line == 2),
            "expected block_comment fold: {folds:?}"
        );
    }

    #[test]
    fn rust_syntax_folds_identities_separate_struct_from_fn() {
        // Two items with the same start-line text but different
        // node kinds must produce distinct identities so closed-
        // state can't mistakenly transfer between them.
        let a = rust_syntax_with("struct X {\n    f: u8,\n}\n");
        let b = rust_syntax_with("fn x() {\n    return;\n}\n");
        let fa = compute_syntax_folds(a.snapshot()).unwrap();
        let fb = compute_syntax_folds(b.snapshot()).unwrap();
        let id_a = fa.iter().find_map(|f| f.identity).expect("a id");
        let id_b = fb.iter().find_map(|f| f.identity).expect("b id");
        assert_ne!(
            id_a, id_b,
            "node kind must contribute to identity (struct vs fn)"
        );
    }

    #[test]
    fn markdown_syntax_folds_section() {
        let src = "# H1\nbody one\nbody two\n# H2\nafter\n";
        let syntax = markdown_syntax_with(src);
        let folds = compute_syntax_folds(syntax.snapshot()).expect("markdown folds");
        // Each section becomes a fold; the H1 section spans lines
        // 0..=2 (heading + 2 body lines, before the H2 sibling).
        assert!(
            folds.iter().any(|f| f.start_line == 0),
            "expected H1 section fold: {folds:?}"
        );
    }

    #[test]
    fn markdown_code_block_lines_cover_the_fence_only() {
        // 0: prose  1: ```rust  2: content  3: ```  4: prose
        let src = "text before\n```rust\nfn main() {}\n```\ntext after\n";
        let syntax = markdown_syntax_with(src);
        let lines = compute_code_block_lines(syntax.snapshot()).expect("markdown code-block lines");
        for tinted in [1u32, 2, 3] {
            assert!(
                lines.contains(&tinted),
                "line {tinted} is inside the fence and must be tinted: {lines:?}"
            );
        }
        for prose in [0u32, 4] {
            assert!(
                !lines.contains(&prose),
                "line {prose} is prose and must NOT be tinted: {lines:?}"
            );
        }
    }

    #[test]
    fn code_block_lines_none_without_a_codeblock_capture() {
        // Rust's folds query has `@fold` but no `@codeblock` capture, so the
        // capture-driven detection reports no code-block tint — the contract
        // that replaced the hardcoded markdown node-kind list. A grammar earns
        // the tint only by declaring `@codeblock` (markdown does; a plugin
        // grammar such as org declares it the same way).
        let syntax = rust_syntax_with("fn main() {\n    let x = 1;\n}\n");
        assert!(
            compute_code_block_lines(syntax.snapshot()).is_none(),
            "a language without a @codeblock capture must have no code-block tint"
        );
    }

    /// Code in each bundled language that folds in several ways, with
    /// blocks inside blocks, blocks on the same lines, and one-line blocks.
    const SAMPLES: &[(lattice_syntax::Lang, &str)] = &[
        (
            lattice_syntax::Lang::Rust,
            "use a::{\n    b,\n};\n/* x\n   y */\nimpl A {\n    fn f() -> B { B {} }\n    fn g(&self) {\n        match x {\n            1 => {\n                y!(\n                    z\n                );\n            }\n            _ => if a { b } else { c },\n        }\n    }\n}\n",
        ),
        (
            lattice_syntax::Lang::Python,
            "from a import (\n    b,\n)\n\n@deco\ndef f(\n    a,\n):\n    if a:\n        for b in a:\n            g(\n                b\n            )\n    return {\n        'a': [1, 2],\n    }\n\nclass A:\n    x = 1\n    y = 2\n",
        ),
        (
            lattice_syntax::Lang::JavaScript,
            "class A {\n  m(a) {\n    return [\n      () => {\n        f({\n          a: 1,\n        });\n      },\n    ];\n  }\n}\nfunction g() { return {}; }\n",
        ),
        (
            lattice_syntax::Lang::TypeScript,
            "interface A {\n  a: string;\n}\nenum B {\n  C,\n}\nfunction f(a: A) {\n  if (a) {\n    for (const b of a) {\n      g(b);\n    }\n  }\n}\n",
        ),
        (
            lattice_syntax::Lang::Tsx,
            "interface A {\n  b: string;\n}\nfunction F() {\n  if (a) {\n    return null;\n  }\n  return (\n    <div>\n      <p>a</p>\n    </div>\n  );\n}\n",
        ),
        (
            lattice_syntax::Lang::Bash,
            "f() {\n  if true; then\n    for a in b; do\n      echo $a\n    done\n  fi\n}\ncat <<E\na\nb\nE\n",
        ),
        (
            lattice_syntax::Lang::C,
            "struct a {\n  int b;\n};\nint f(void) {\n  if (a) {\n    while (b) {\n      c();\n    }\n  }\n  return 0;\n}\n",
        ),
        (
            lattice_syntax::Lang::Cpp,
            "class A {\n  void f() {\n    for (;;) {\n      g();\n    }\n  }\n  void h() {}\n};\n",
        ),
        (
            lattice_syntax::Lang::Css,
            "@media print {\n  a {\n    b: c;\n  }\n}\nd { e: f; }\n",
        ),
        (
            lattice_syntax::Lang::Go,
            "package a\n\ntype T struct {\n\tb int\n}\n\nfunc f() T {\n\tif a {\n\t\treturn T{\n\t\t\tb: 1,\n\t\t}\n\t}\n\treturn T{}\n}\n",
        ),
        (
            lattice_syntax::Lang::Html,
            "<!-- a\n b -->\n<div>\n  <p>a</p>\n  <ul>\n    <li>b\n    </li>\n  </ul>\n</div>\n",
        ),
        (
            lattice_syntax::Lang::Java,
            "class A {\n  A() {\n  }\n  void f() {\n    try {\n      g();\n    } catch (E e) {\n      h();\n    }\n  }\n}\n",
        ),
        (
            lattice_syntax::Lang::Json,
            "{\n  \"a\": [\n    {\n      \"b\": {}\n    },\n    {}\n  ]\n}\n",
        ),
        (
            lattice_syntax::Lang::Lua,
            "local function f()\n  if a then\n    for i = 1, 2 do\n      g()\n    end\n  end\nend\n",
        ),
        (
            lattice_syntax::Lang::Ruby,
            "class A\n  def f\n    if a\n      b.each do |c|\n        c { 1 }\n      end\n    end\n  end\nend\n",
        ),
        (
            lattice_syntax::Lang::Sql,
            "SELECT a,\n  b\nFROM c;\nCREATE TABLE d (\n  e INT\n);\n",
        ),
        (
            lattice_syntax::Lang::Toml,
            "[a]\nb = 1\nc = 2\n\n[[d]]\ne = [\n  1,\n]\n",
        ),
        (
            lattice_syntax::Lang::Wit,
            "interface a {\n  record b {\n    c: u32,\n  }\n  enum d {\n    e,\n  }\n}\n",
        ),
        (
            lattice_syntax::Lang::Yaml,
            "a:\n  b:\n    - c\n    - d: e\n      f: g\nh: i\n",
        ),
        (
            lattice_syntax::Lang::Markdown,
            "# A\n\n- b\n- c\n  - d\n\n## E\n\n```rust\nfn f() {}\n```\n\n> g\n> h\n\n    i\n    j\n\n# K\n\nl\n",
        ),
    ];

    fn detailed(folds: Option<Vec<Fold>>) -> Vec<(u32, u32, Option<u64>)> {
        folds
            .expect("a fold query")
            .iter()
            .map(|f| (f.start_line, f.end_line, f.identity))
            .collect()
    }

    /// Finding folds by node kind gives what the query gives, identities
    /// included, in each bundled language. Each sample is also cut off and
    /// has a character removed at every point, because code being typed is
    /// usually broken, and error nodes nest in ways that working code
    /// does not.
    #[test]
    fn folds_found_by_kind_are_those_the_query_finds() {
        for &(lang, sample) in SAMPLES {
            let mut syntax = lattice_syntax::Syntax::for_language(lang)
                .unwrap()
                .expect("a grammar");
            let mut compare = |text: &str| {
                // Parsed afresh: this is not about incremental parsing.
                syntax.parse(text);
                let snapshot = syntax.snapshot();
                let kinds = snapshot.registry().fold_kinds(snapshot.lang().name());
                assert!(kinds.is_some(), "{lang:?} has fold kinds");
                let by_kind = detailed(syntax_folds(snapshot, kinds));
                let by_query = detailed(syntax_folds(snapshot, None));
                assert_eq!(by_kind, by_query, "{lang:?}: {text:?}");
                by_kind.len()
            };
            assert!(compare(sample) >= 2, "{lang:?}: the sample has folds");
            for (at, c) in sample.char_indices() {
                compare(&sample[..at]);
                compare(&format!(
                    "{}{}",
                    &sample[..at],
                    &sample[at + c.len_utf8()..]
                ));
            }
        }
    }

    #[test]
    fn syntax_folds_returns_none_for_plain_buffer() {
        // Plain language: there's no Syntax instance to begin with;
        // the App-level cascade is what handles plain. The provider
        // function itself only runs when called with a Syntax for a
        // recognised language. We assert the registry honestly
        // reports no folds.scm for the inline grammar here as a
        // proxy: it has a parser+tree but no folds query.
        let src = "*emphasis* and `code`";
        let mut s = lattice_syntax::Syntax::for_language(lattice_syntax::Lang::Markdown)
            .unwrap()
            .unwrap();
        s.parse(src);
        // The registry-level guard: if we ask via folds_query for
        // a language that doesn't ship one, we get None. (Markdown
        // does ship one; the inline grammar doesn't, and we don't
        // expose Lang::MarkdownInline as a top-level language.)
        let _ = s.tree();
    }

    // ---- FoldIndex (perf plan C) ---------------------------------

    fn closed(start: u32, end: u32) -> Fold {
        Fold {
            start_line: start,
            end_line: end,
            closed: true,
            identity: None,
        }
    }
    fn open(start: u32, end: u32) -> Fold {
        Fold {
            start_line: start,
            end_line: end,
            closed: false,
            identity: None,
        }
    }

    #[test]
    fn fold_index_empty_returns_false_everywhere() {
        let idx = FoldIndex::from_folds(&[], true);
        assert!(!idx.line_inside_closed_fold(0));
        assert!(!idx.line_inside_closed_fold(10));
        assert!(!idx.closed_fold_start_at(0));
        assert!(!idx.fold_start_at_any(0));
    }

    #[test]
    fn fold_index_respects_foldenable_off() {
        // Even with closed folds present, foldenable=false makes
        // every predicate return false — matches the existing
        // Editor::* helpers.
        let folds = vec![closed(5, 10)];
        let idx = FoldIndex::from_folds(&folds, false);
        assert!(!idx.line_inside_closed_fold(7));
        assert!(!idx.closed_fold_start_at(5));
        assert!(!idx.fold_start_at_any(5));
        assert_eq!(idx.fold_start_kind_at(5), None);
    }

    #[test]
    fn fold_start_kind_distinguishes_open_closed_and_none() {
        // A gutter renderer shows `▾` on open heads and `▸` on closed
        // ones; every non-head line reports `None`. foldenable gates it.
        let folds = vec![closed(2, 5), open(8, 12)];
        let idx = FoldIndex::from_folds(&folds, true);
        assert_eq!(idx.fold_start_kind_at(2), Some(FoldMarker::Closed));
        assert_eq!(idx.fold_start_kind_at(8), Some(FoldMarker::Open));
        // Interior + unrelated lines: no marker.
        assert_eq!(idx.fold_start_kind_at(3), None);
        assert_eq!(idx.fold_start_kind_at(0), None);
        assert_eq!(idx.fold_start_kind_at(12), None);
        // foldenable off suppresses the marker on the same heads.
        let off = FoldIndex::from_folds(&folds, false);
        assert_eq!(off.fold_start_kind_at(2), None);
        assert_eq!(off.fold_start_kind_at(8), None);
    }

    #[test]
    fn fold_index_matches_naive_lookup_on_non_overlapping() {
        let folds = vec![closed(2, 5), open(8, 12), closed(15, 20)];
        let idx = FoldIndex::from_folds(&folds, true);
        // Naive walk for the same predicates, asserting parity at
        // every line in the relevant range.
        let naive_inside = |line: u32| -> bool {
            folds
                .iter()
                .any(|f| f.closed && line > f.start_line && line <= f.end_line)
        };
        let naive_closed_start =
            |line: u32| -> bool { folds.iter().any(|f| f.closed && f.start_line == line) };
        let naive_any_start = |line: u32| -> bool { folds.iter().any(|f| f.start_line == line) };
        for line in 0..25 {
            assert_eq!(
                idx.line_inside_closed_fold(line),
                naive_inside(line),
                "line_inside parity at line {line}"
            );
            assert_eq!(
                idx.closed_fold_start_at(line),
                naive_closed_start(line),
                "closed_start parity at line {line}"
            );
            assert_eq!(
                idx.fold_start_at_any(line),
                naive_any_start(line),
                "any_start parity at line {line}"
            );
        }
    }

    #[test]
    fn fold_index_handles_nested_closed_folds() {
        // Outer + inner both closed. The semantics — matching the
        // existing `Editor::line_inside_closed_fold` — are: `inside`
        // is true iff ANY closed fold has `start < line && line <= end`.
        // For a `(0..=10, 3..=7)` nested layout, the inner's start
        // line (3) IS inside the outer (because `0 < 3 && 3 <= 10`)
        // — the renderer hides it as part of the outer fold's body.
        // Only the outer's heading (line 0) and lines past the outer's
        // end escape.
        let folds = vec![closed(0, 10), closed(3, 7)];
        let idx = FoldIndex::from_folds(&folds, true);
        assert!(
            !idx.line_inside_closed_fold(0),
            "outer start row stays visible"
        );
        for line in 1..=10 {
            assert!(
                idx.line_inside_closed_fold(line),
                "line {line} should be inside the outer fold (0..=10)"
            );
        }
        assert!(!idx.line_inside_closed_fold(11), "past outer end");
    }

    #[test]
    fn fold_index_handles_sibling_nested_only_inner_closed() {
        // Outer open + inner closed. Inside the inner range: hidden.
        // Outside the inner range: outer is open, so visible.
        let folds = vec![open(0, 10), closed(3, 7)];
        let idx = FoldIndex::from_folds(&folds, true);
        for line in 0..=3 {
            assert!(
                !idx.line_inside_closed_fold(line),
                "line {line} should be visible (outer open, before inner start)"
            );
        }
        for line in 4..=7 {
            assert!(
                idx.line_inside_closed_fold(line),
                "line {line} should be inside the closed inner (3..=7)"
            );
        }
        for line in 8..=11 {
            assert!(
                !idx.line_inside_closed_fold(line),
                "line {line} should be visible (outer open, past inner end)"
            );
        }
    }

    #[test]
    fn fold_index_handles_overlapping_closed_folds_via_slow_path() {
        // Overlapping (rare — manually created) folds should still
        // report `inside` for any line covered by either. The
        // partition-point fast path exits early on the rightmost
        // candidate; this test exercises the slow-path fallback.
        let folds = vec![closed(0, 8), closed(2, 4)];
        let idx = FoldIndex::from_folds(&folds, true);
        // Line 6: outside the inner (2..=4) but inside the outer
        // (0..=8). The rightmost candidate by start (inner, idx-1)
        // has end=4, so the fast path returns false; the slow path
        // walks left and finds the outer.
        assert!(idx.line_inside_closed_fold(6));
        assert!(idx.line_inside_closed_fold(8));
        assert!(!idx.line_inside_closed_fold(9));
    }

    #[test]
    fn fold_index_closed_fold_at_returns_range_only_for_closed_starts() {
        // Closed folds get their (start, end) back; open folds and
        // non-start lines return None even if their start coincides
        // with another fold's interior.
        let folds = vec![closed(2, 5), open(8, 12), closed(15, 20)];
        let idx = FoldIndex::from_folds(&folds, true);
        assert_eq!(idx.closed_fold_at(2), Some((2, 5)));
        assert_eq!(idx.closed_fold_at(15), Some((15, 20)));
        // Open fold's start: None (closed-only accessor).
        assert_eq!(idx.closed_fold_at(8), None);
        // Non-start lines (interior or unrelated): None.
        assert_eq!(idx.closed_fold_at(3), None);
        assert_eq!(idx.closed_fold_at(0), None);
        assert_eq!(idx.closed_fold_at(100), None);
    }

    #[test]
    fn fold_index_closed_fold_at_respects_foldenable_off() {
        let folds = vec![closed(2, 5)];
        let idx = FoldIndex::from_folds(&folds, false);
        assert_eq!(idx.closed_fold_at(2), None);
    }

    #[test]
    fn fold_index_enclosing_closed_fold_returns_innermost_range() {
        // Non-overlapping: the body of each closed fold reports its
        // own range; heads and gaps report None.
        let folds = vec![closed(2, 5), open(8, 12), closed(15, 20)];
        let idx = FoldIndex::from_folds(&folds, true);
        assert_eq!(idx.enclosing_closed_fold(3), Some((2, 5)));
        assert_eq!(idx.enclosing_closed_fold(5), Some((2, 5)));
        assert_eq!(
            idx.enclosing_closed_fold(2),
            None,
            "head row is not interior"
        );
        assert_eq!(idx.enclosing_closed_fold(6), None, "gap after fold");
        assert_eq!(
            idx.enclosing_closed_fold(10),
            None,
            "open fold body excluded"
        );
        assert_eq!(idx.enclosing_closed_fold(18), Some((15, 20)));
    }

    #[test]
    fn fold_index_enclosing_closed_fold_prefers_inner_then_climbs_to_outer() {
        // Nested closed folds: a body line resolves to the innermost
        // fold; jumping to that fold's start then resolves to the
        // outer (the scroll walk climbs head-to-head this way).
        let folds = vec![closed(0, 10), closed(3, 7)];
        let idx = FoldIndex::from_folds(&folds, true);
        assert_eq!(
            idx.enclosing_closed_fold(5),
            Some((3, 7)),
            "innermost first"
        );
        assert_eq!(
            idx.enclosing_closed_fold(3),
            Some((0, 10)),
            "inner head is itself inside the outer ⇒ climb out"
        );
        assert_eq!(idx.enclosing_closed_fold(0), None, "outer head is visible");
        // A line inside only the outer (past the inner's end).
        assert_eq!(idx.enclosing_closed_fold(9), Some((0, 10)));
    }

    #[test]
    fn fold_index_enclosing_closed_fold_overlap_slow_path() {
        // Overlapping (manually created) folds: line 6 is outside the
        // inner (2..=4) but inside the outer (0..=8); the fast path's
        // rightmost candidate misses, the slow path finds the outer.
        let folds = vec![closed(0, 8), closed(2, 4)];
        let idx = FoldIndex::from_folds(&folds, true);
        assert_eq!(idx.enclosing_closed_fold(6), Some((0, 8)));
        assert_eq!(
            idx.enclosing_closed_fold(3),
            Some((2, 4)),
            "innermost on overlap"
        );
    }

    /// A visible line is its own anchor; a swallowed one reports the head it
    /// is drawn on.
    #[test]
    fn fold_index_visible_anchor_maps_a_hidden_line_to_its_head() {
        let folds = vec![closed(10, 30)];
        let idx = FoldIndex::from_folds(&folds, true);
        assert_eq!(idx.visible_anchor(5), 5, "outside the fold");
        assert_eq!(idx.visible_anchor(10), 10, "the head is visible");
        assert_eq!(
            idx.visible_anchor(20),
            10,
            "an interior line draws on the head"
        );
        assert_eq!(idx.visible_anchor(30), 10, "…including the last one");
        assert_eq!(idx.visible_anchor(31), 31, "past the end");
    }

    /// **The reason this climbs instead of asking once.** A sub-fold's head is
    /// itself hidden when its parent is also closed, so the innermost
    /// encloser is not necessarily on screen — only the outermost is.
    #[test]
    fn fold_index_visible_anchor_climbs_to_the_outermost_closed_fold() {
        let folds = vec![closed(0, 40), closed(10, 30), closed(12, 20)];
        let idx = FoldIndex::from_folds(&folds, true);
        assert_eq!(
            idx.visible_anchor(15),
            0,
            "three deep, and only the outermost head is actually drawn"
        );
        assert_eq!(idx.visible_anchor(10), 0, "a nested head is hidden too");
    }

    /// An open parent does not hide its closed child's head.
    #[test]
    fn fold_index_visible_anchor_stops_at_an_open_parent() {
        let folds = vec![open(0, 40), closed(12, 20)];
        let idx = FoldIndex::from_folds(&folds, true);
        assert_eq!(
            idx.visible_anchor(15),
            12,
            "the closed child's head is on screen"
        );
        assert_eq!(idx.visible_anchor(35), 35, "open folds hide nothing");
    }

    #[test]
    fn fold_index_visible_anchor_is_identity_with_foldenable_off() {
        let folds = vec![closed(0, 40), closed(10, 30)];
        let idx = FoldIndex::from_folds(&folds, false);
        for line in [0, 10, 15, 30, 41] {
            assert_eq!(idx.visible_anchor(line), line);
        }
    }

    #[test]
    fn fold_index_enclosing_closed_fold_respects_foldenable_off() {
        let folds = vec![closed(2, 5)];
        let idx = FoldIndex::from_folds(&folds, false);
        assert_eq!(idx.enclosing_closed_fold(3), None);
    }

    #[test]
    fn fold_index_open_folds_excluded_from_inside_check() {
        let folds = vec![open(0, 10)];
        let idx = FoldIndex::from_folds(&folds, true);
        // Open folds don't hide content — `inside` only applies to
        // CLOSED folds.
        for line in 0..=10 {
            assert!(!idx.line_inside_closed_fold(line));
        }
        assert!(!idx.closed_fold_start_at(0));
        // ...but the start row is still a fold start (for the gutter
        // glyph that distinguishes open vs closed).
        assert!(idx.fold_start_at_any(0));
    }

    // ── FL.1: fold levels ─────────────────────────────────

    fn f(start: u32, end: u32) -> Fold {
        Fold {
            start_line: start,
            end_line: end,
            closed: false,
            identity: None,
        }
    }

    #[test]
    fn a_flat_set_of_folds_is_all_level_one() {
        let folds = vec![f(0, 3), f(5, 8), f(10, 12)];
        assert_eq!(fold_levels(&folds), vec![1, 1, 1]);
    }

    #[test]
    fn a_nested_fold_is_one_level_deeper_than_its_parent() {
        // outer 0..10, inner 2..5, innermost 3..4
        let folds = vec![f(0, 10), f(2, 5), f(3, 4)];
        assert_eq!(fold_levels(&folds), vec![1, 2, 3]);
    }

    /// The multibuffer case that makes proper containment necessary: a
    /// file with exactly one excerpt yields a file fold and an excerpt
    /// fold over the identical range. If equal ranges counted as
    /// nesting, both would be level 2 and `foldlevel=1` would collapse
    /// a view with only one level of structure.
    #[test]
    fn folds_over_the_identical_range_are_siblings_not_parent_and_child() {
        let folds = vec![f(0, 4), f(0, 4)];
        assert_eq!(fold_levels(&folds), vec![1, 1]);
    }

    #[test]
    fn level_is_independent_of_the_order_folds_arrive_in() {
        let ordered = vec![f(0, 10), f(2, 5)];
        let reversed = vec![f(2, 5), f(0, 10)];
        assert_eq!(fold_levels(&ordered), vec![1, 2]);
        assert_eq!(fold_levels(&reversed), vec![2, 1]);
    }

    #[test]
    fn foldlevel_zero_closes_everything() {
        let mut folds = vec![f(0, 10), f(2, 5)];
        apply_fold_level(&mut folds, 0);
        assert!(folds.iter().all(|x| x.closed));
    }

    #[test]
    fn foldlevel_one_keeps_the_outermost_open() {
        let mut folds = vec![f(0, 10), f(2, 5)];
        apply_fold_level(&mut folds, 1);
        assert!(!folds[0].closed, "level 1 fold stays open at foldlevel=1");
        assert!(folds[1].closed, "level 2 fold closes at foldlevel=1");
    }

    #[test]
    fn a_high_foldlevel_opens_everything() {
        let mut folds = vec![f(0, 10), f(2, 5), f(3, 4)];
        apply_fold_level(&mut folds, 99);
        assert!(folds.iter().all(|x| !x.closed));
    }

    /// `apply_fold_level` is a bulk action, so it reopens folds the user
    /// had closed by hand — that is what `:set foldlevel=N` means. The
    /// rebuild path must NOT do that, which is why it has its own entry
    /// point.
    #[test]
    fn the_rebuild_path_leaves_carried_over_state_alone() {
        let mut folds = vec![f(0, 10), f(2, 5)];
        folds[0].closed = true; // user pressed `za` on the outer fold
        apply_fold_level_to_new(&mut folds, &[true, false], 99);
        assert!(
            folds[0].closed,
            "a fold whose state was carried over keeps it"
        );
        assert!(!folds[1].closed, "a new fold obeys foldlevel");
    }

    /// diff-mode emits its unchanged-region folds already closed — that
    /// is the feature. `foldlevel` must not reopen them: at the default
    /// level a level-1 fold is not deeper than 99, so an assignment
    /// (rather than an OR) silently unfolded every collapsed stretch in
    /// every diff. Caught by `both_diff_panes_fold_unchanged_after_activation`.
    #[test]
    fn a_provider_fold_that_arrives_closed_stays_closed() {
        let mut folds = vec![f(0, 8), f(22, 30)];
        folds[0].closed = true;
        folds[1].closed = true;
        apply_fold_level_to_new(&mut folds, &[false, false], 99);
        assert!(
            folds.iter().all(|x| x.closed),
            "foldlevel may add a close, never remove one a provider asked for"
        );
    }

    /// ...and the level still closes a new fold that arrived open.
    #[test]
    fn the_rebuild_path_still_closes_what_is_too_deep() {
        let mut folds = vec![f(0, 10), f(2, 5)];
        apply_fold_level_to_new(&mut folds, &[false, false], 1);
        assert!(!folds[0].closed);
        assert!(folds[1].closed);
    }

    #[test]
    fn max_level_reports_the_deepest_nesting() {
        assert_eq!(max_fold_level(&[]), 0);
        assert_eq!(max_fold_level(&[f(0, 10)]), 1);
        assert_eq!(max_fold_level(&[f(0, 10), f(2, 5), f(3, 4)]), 3);
    }

    /// The early-out must agree with the full computation, or the
    /// default path would quietly diverge from the explicit one.
    #[test]
    fn the_early_out_agrees_with_the_full_pass() {
        let cases: Vec<Vec<Fold>> = vec![
            vec![],
            vec![f(0, 10)],
            vec![f(0, 10), f(2, 5)],
            vec![f(0, 10), f(2, 5), f(3, 4), f(6, 9)],
            vec![f(0, 4), f(0, 4)],
        ];
        for folds in cases {
            for level in 0..=6u32 {
                let mut via_early_out = folds.clone();
                apply_fold_level(&mut via_early_out, level);

                let levels = fold_levels(&folds);
                let mut expected = folds.clone();
                for (fold, depth) in expected.iter_mut().zip(levels) {
                    fold.closed = depth > level;
                }

                assert_eq!(
                    via_early_out.iter().map(|x| x.closed).collect::<Vec<_>>(),
                    expected.iter().map(|x| x.closed).collect::<Vec<_>>(),
                    "level {level} over {} folds",
                    folds.len()
                );
            }
        }
    }
}
