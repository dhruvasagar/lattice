//! D.3.a (2026-05-29) — `DiffOverlayVirtualRowProvider`.
//!
//! Bridges [`crate::subsystem::DiffSession`]'s published
//! `HunkIndex` to the `virtual_rows_worker`'s
//! [`lattice_cells::VirtualRowProvider`] surface. One provider
//! per active diff session; registered with
//! `Editor::virtual_row_providers` at session-open time
//! (D.3.a.1's `:diff` ex-command) and unregistered at
//! `:diffoff`.
//!
//! ## What this slice (D.3.a) emits
//!
//! For each `Remove` or `Change` hunk in the session's
//! published `HunkIndex`, one `Above`-anchored [`VirtualRow`]
//! per *baseline line* the hunk deletes / replaces. The
//! anchor is the **current side's start line** for the hunk —
//! so the deletion block appears immediately above the
//! corresponding edit position in the buffer the user is
//! looking at. `Add` hunks emit nothing (the added lines are
//! visible in the current buffer; the future gutter sign /
//! background tint passes — D.3.d / D.3.e — visualise the
//! add). `Conflict` hunks are emitted like `Change` for v1;
//! the three-way merge slice (D.6) refines the rendering.
//!
//! ## What this slice does NOT emit
//!
//! - **No cell content** in the deletion-block rows. D.3.a
//!   emits empty `cells: Arc<[Cell]>` so the virtual rows take
//!   visual space (height = 1 each) but render as blank
//!   placeholders. **D.3.b** lands the baseline-line text:
//!   the provider snapshots the descriptor's baseline rope
//!   on each revision bump, caches the rendered cells, and
//!   serves them from `collect()`.
//! - **No gutter signs** — D.3.d.
//! - **No background tints** — D.3.e.
//!
//! ## Why empty rows are still useful in D.3.a
//!
//! The user can immediately see *that* a hunk exists at the
//! right place — there's a visual gap above the current line
//! indicating "something was deleted / changed here." The
//! semantic plumbing (provider registration, revision
//! tracking, wake propagation, worker recompute on hunk
//! publish) all lights up. D.3.b adds the textual content
//! over the same wiring.
//!
//! ## Versioning
//!
//! `version()` returns the session's currently-published
//! `HunkIndex::revision`. Bumps on every successful publish
//! through [`crate::subsystem::DiffSession::try_publish_if_newer`];
//! the `virtual_rows_worker`'s fingerprint pass picks up the
//! change on its next wake and triggers a recompute.
//! D.3.a.1's `:diff` ex-command also wires a wake forwarder
//! so a hunk publish fires the worker's `VirtualRowsWake`
//! directly — without it, the worker would only notice on the
//! next `publish_render_state` tick.

use std::sync::{Arc, Mutex};

use crate::{HunkIndex, HunkKind};
use lattice_cells::{AnchorPosition, Cell, ProviderId, VirtualRow, VirtualRowProvider};

use lattice_core::BufferId;
use tokio::task::JoinHandle;
use tracing::debug;

use crate::subsystem::{ConflictLayout, DiffParticipantSource, DiffSession};

// ──────────────────────────────────────────────────────────────
// D.3.d.0 (2026-05-29): per-line sign classification.
// ──────────────────────────────────────────────────────────────

/// Per-line gutter sign kind. Renderer-facing surface for
/// D.3.d.1 (TUI) and D.3.d.2 (GPUI sprite atlas) integrations
/// — D.3.d.0 lands the data layer only. D.3.e (line tints)
/// composes on top of the same classification.
///
/// `Add` and `Remove` are emitted for the obvious cases.
/// `Change` is emitted on **both** the baseline-deleted lines
/// (covered by the deletion-block virtual rows) and the
/// current-side replaced lines (which sit in the actual
/// document rows). A row carrying a `Change` sign tells the
/// renderer "this line replaces baseline content" — useful
/// for the tint pass.
///
/// `Conflict` (D.6.f, 2026-05-31) classifies a current-side
/// row that sits inside a three-way merge Conflict hunk —
/// both `local` and `remote` mutated the same `base` region
/// differently. Renders with a distinct glyph (`?`) and tint
/// (`theme.diff_conflict_line_bg`). The variant only fires
/// for three-way sessions; two-way `compute_two_way`
/// doesn't emit `HunkKind::Conflict`, so two-way overlays
/// never produce `DiffSignKind::Conflict`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DiffSignKind {
    Add,
    Remove,
    Change,
    Conflict,
    /// Lines were deleted right after this one, which is itself unchanged.
    /// A gutter mark only ([`compute_gutter_sign_map`]): the line gets no
    /// tint.
    RemovedBelow,
    /// Lines were deleted before the first line, which is itself
    /// unchanged. The [`Self::RemovedBelow`] of a deletion at the top.
    RemovedAbove,
}

/// Sparse per-line classification of the current-side rope.
///
/// Keyed by source line index (0-based, into the current
/// rope — i.e., the line the user is looking at). Sparse
/// because most lines have no sign. `entries` is sorted by
/// line so renderer-side lookup (per-row) is `O(log n)` via
/// binary search.
///
/// Build via [`compute_diff_sign_map`], a pure function of a
/// [`HunkIndex`]. A session publishes one for each file it diffs, with
/// its hunks ([`DiffSession::publish_sign_maps`]).
#[derive(Clone, Debug, Default)]
pub struct DiffSignMap {
    entries: Vec<(u32, DiffSignKind)>,
    /// The session revision the map was computed against.
    /// Renderers can compare against the session's
    /// `current_hunks().revision` to detect staleness.
    revision: u64,
}

impl DiffSignMap {
    pub fn entries(&self) -> &[(u32, DiffSignKind)] {
        &self.entries
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Build a sign map directly from `(line, kind)` entries (revision
    /// 0), for producers that classify lines without a `HunkIndex` to
    /// walk — a buffer whose *content* is already a unified diff
    /// (magit's diff / revision / stash-show / commit views) knows each
    /// line's kind by reading it, and has no baseline to diff against.
    ///
    /// `entries` MUST be sorted ascending by line: [`Self::sign_at`] is
    /// a binary search, so an unsorted vec silently mis-reports signs
    /// rather than failing.
    pub fn from_entries(entries: Vec<(u32, DiffSignKind)>) -> Self {
        Self {
            entries,
            revision: 0,
        }
    }

    /// Lookup the sign for `line`, if any. `O(log n)` binary
    /// search over `entries`. Renderer hot path.
    pub fn sign_at(&self, line: u32) -> Option<DiffSignKind> {
        match self.entries.binary_search_by_key(&line, |(l, _)| *l) {
            Ok(idx) => Some(self.entries[idx].1),
            Err(_) => None,
        }
    }
}

/// The signs for the file in `slot`: its own lines in each hunk, read from
/// `ranges[slot]`, so they are line numbers in that file and no other.
///
/// - A `Change` or `Conflict` marks its lines in every file.
/// - An `Add` or `Remove` is relative to slot 0. An `Add` marks the files
///   after it, and a `Remove` marks slot 0.
///
/// Slot 0 is the older side of a diff, so its extra lines are removed and
/// the other files' are added. [`ConflictLayout::Resolve`] is the other way
/// round, because slot 0 is the working file, the result of the merge. A
/// line the merge brought in is missing from one copy, so it is added in
/// the working file.
///
/// A `Remove` does not mark a later file that still has the lines: nothing
/// changed there. Nor does it mark where they were; the deleted-lines rows
/// of an inline diff show that.
///
/// Entries are sorted by line, as [`DiffSignMap::sign_at`] needs.
pub fn compute_diff_sign_map(
    hunks: &HunkIndex,
    slot: usize,
    layout: ConflictLayout,
) -> DiffSignMap {
    let (only_first, only_later) = match layout {
        ConflictLayout::Merge => (DiffSignKind::Remove, DiffSignKind::Add),
        ConflictLayout::Resolve => (DiffSignKind::Add, DiffSignKind::Remove),
    };
    let mut entries: Vec<(u32, DiffSignKind)> = Vec::new();
    for hunk in &hunks.hunks {
        let Some(range) = hunk.ranges.get(slot) else {
            continue;
        };
        let kind = match hunk.kind {
            HunkKind::Change => DiffSignKind::Change,
            HunkKind::Conflict => DiffSignKind::Conflict,
            HunkKind::Remove if slot == 0 => only_first,
            HunkKind::Add if slot > 0 => only_later,
            HunkKind::Add | HunkKind::Remove => continue,
        };
        for line in range.start..range.end {
            entries.push((line, kind));
        }
    }
    entries.sort_by_key(|(l, _)| *l);
    DiffSignMap {
        entries,
        revision: hunks.revision,
    }
}

/// [`compute_diff_sign_map`], plus a mark where lines were deleted from the
/// file in `slot`: on the line before the gap (`RemovedBelow`), or on the
/// first line when the gap is at the top (`RemovedAbove`).
///
/// For a gutter with nothing else to show a deletion. A diff in panes has
/// filler rows across from the deleted lines, and an inline diff shows them
/// as rows of their own, so neither marks them.
///
/// A deletion is an `Add` or `Remove` hunk with no lines in `slot`. A line
/// that already has a sign keeps it.
pub fn compute_gutter_sign_map(
    hunks: &HunkIndex,
    slot: usize,
    layout: ConflictLayout,
) -> DiffSignMap {
    let mut map = compute_diff_sign_map(hunks, slot, layout);
    let gaps = hunks.hunks.iter().filter_map(|hunk| {
        let range = hunk.ranges.get(slot)?;
        let deleted =
            matches!(hunk.kind, HunkKind::Add | HunkKind::Remove) && range.start == range.end;
        deleted.then(|| match range.start.checked_sub(1) {
            Some(above) => (above, DiffSignKind::RemovedBelow),
            None => (0, DiffSignKind::RemovedAbove),
        })
    });
    map.entries.extend(gaps);
    let is_mark = |kind: DiffSignKind| {
        matches!(
            kind,
            DiffSignKind::RemovedBelow | DiffSignKind::RemovedAbove
        )
    };
    map.entries
        .sort_by_key(|&(line, kind)| (line, is_mark(kind)));
    map.entries.dedup_by_key(|(line, _)| *line);
    map
}

/// D.3.a.1 (2026-05-29): the [`ProviderId`] this slice uses
/// for a given session's overlay provider. Exposed as a free
/// function so `:diffoff` can unregister without holding the
/// session — the namespace prefix + buffer-id encoding makes
/// the id deterministic.
pub fn diff_overlay_provider_id(buffer_id: BufferId) -> ProviderId {
    DIFF_OVERLAY_PROVIDER_NAMESPACE | u64::from(buffer_id.0)
}

/// Namespace prefix for diff-overlay [`ProviderId`]s. We
/// OR-mix the session's `BufferId` into the low 32 bits;
/// uniqueness across the `virtual_row_providers` registry
/// holds as long as no other provider kind uses the same
/// namespace prefix. Documented here so the constant is
/// auditable.
const DIFF_OVERLAY_PROVIDER_NAMESPACE: u64 = 0xD1FF_0000_0000_0000;

/// Cached rendered virtual rows. Refreshed off the worker
/// thread by [`DiffOverlayRefreshTask`] (D.3.b) so
/// [`DiffOverlayVirtualRowProvider::collect`] returns without
/// blocking the virtual-rows worker.
///
/// `pub` so [`DiffOverlayRefreshTask::spawn`] and
/// [`DiffOverlayVirtualRowProvider::cache_handle`] can carry
/// the type through their signatures. Construction is internal
/// (use `Default::default`).
#[derive(Clone, Debug, Default)]
pub struct DiffOverlayCache {
    /// Revision the cached rows were rendered against.
    rendered_revision: u64,
    /// Monotonic cache-version counter that bumps whenever
    /// `rows` is replaced. Folded into the provider's
    /// `version()` so a cache refresh shows up in the worker's
    /// fingerprint pass.
    cache_version: u64,
    rows: Vec<VirtualRow>,
}

impl DiffOverlayCache {
    pub fn rendered_revision(&self) -> u64 {
        self.rendered_revision
    }

    pub fn cache_version(&self) -> u64 {
        self.cache_version
    }

    pub fn rows(&self) -> &[VirtualRow] {
        &self.rows
    }
}

/// One provider per active diff session.
///
/// Holds an `Arc<DiffSession>` (RCU reads of
/// `session.current_hunks()` are lock-free and stay coherent
/// even if the registry has dropped the session entry) plus a
/// shared cache of rendered rows. The cache is populated by
/// [`DiffOverlayRefreshTask`] off the worker thread; `collect()`
/// only reads.
#[derive(Debug)]
pub struct DiffOverlayVirtualRowProvider {
    session: Arc<DiffSession>,
    cache: Arc<Mutex<DiffOverlayCache>>,
}

impl DiffOverlayVirtualRowProvider {
    pub fn new(session: Arc<DiffSession>) -> Self {
        Self {
            session,
            cache: Arc::new(Mutex::new(DiffOverlayCache::default())),
        }
    }

    pub fn session(&self) -> &Arc<DiffSession> {
        &self.session
    }

    /// D.3.b (2026-05-29): pure sync render — walk the session's
    /// current `HunkIndex`, snapshot the baseline rope, render
    /// each baseline-deleted line into a `Vec<Cell>`, return
    /// the resulting `Vec<VirtualRow>` plus the revision they
    /// were rendered against. Public so tests can exercise the
    /// render path without spinning up the async refresh task.
    ///
    /// D.3.b.2 (2026-05-29): `syntax` provides a `Lang`,
    /// `LangRegistry`, and `Theme` for one-shot tree-sitter
    /// highlighting of the baseline rope. When `None`, cells
    /// emit with `fg = 0` and the renderer falls back to
    /// monochrome — backward-compatible with D.3.b's behavior.
    pub fn render_rows(
        session: &DiffSession,
        baseline: &dyn DiffParticipantSource,
        syntax: Option<&SyntaxContext>,
    ) -> (u64, Vec<VirtualRow>) {
        let hunks = session.current_hunks();
        let revision = hunks.revision;
        if hunks.hunks.is_empty() {
            return (revision, Vec::new());
        }
        let baseline_rope = baseline.snapshot();
        // D.3.b.2: run one-shot tree-sitter parse once for
        // the whole baseline, then look up spans per
        // deletion-block line during the hunk walk below.
        let per_line_spans: Option<Vec<Vec<lattice_syntax::StyledSpan>>> = syntax.and_then(|ctx| {
            let source = baseline_rope.to_string();
            let line_count = baseline_rope.len_lines() as u32;
            lattice_syntax::oneshot_highlight_lines(
                ctx.lang,
                ctx.registry.clone(),
                &source,
                0,
                line_count,
            )
        });
        let default_fg: u32 = syntax
            .map(|ctx| {
                let s = lattice_syntax::resolve_syntax_style(
                    &ctx.resolved,
                    &ctx.ids,
                    lattice_syntax::Style::Default,
                );
                s.fg.map(|c| c.to_rgb_u32(0)).unwrap_or(0)
            })
            .unwrap_or(0);
        let mut rows: Vec<VirtualRow> = Vec::new();
        for hunk in &hunks.hunks {
            let (baseline_range, current_anchor) = match hunk.kind {
                HunkKind::Remove | HunkKind::Change | HunkKind::Conflict => {
                    let b = match hunk.ranges.first() {
                        Some(r) if !r.is_empty() => *r,
                        _ => continue,
                    };
                    let anchor = hunk
                        .ranges
                        .get(1)
                        .map(|r| r.start)
                        .unwrap_or_else(|| b.start);
                    (b, anchor)
                }
                HunkKind::Add => continue,
            };
            for line_idx in baseline_range.start..baseline_range.end {
                // DR.4: this deletion-block row's refinement, computed
                // at diff time and carried on the hunk. Read, never
                // recomputed — the render path has only the baseline
                // rope, so it could not pair lines even if it wanted to.
                let refine_for_row = hunk
                    .refine
                    .removed_line((line_idx - baseline_range.start) as usize);
                let cells = render_baseline_line(
                    &baseline_rope,
                    line_idx,
                    syntax,
                    per_line_spans.as_ref(),
                    default_fg,
                    refine_for_row,
                );
                rows.push(VirtualRow {
                    media: None,
                    anchor_line: current_anchor,
                    position: AnchorPosition::Above,
                    cells: Arc::from(cells),
                    height: 1,
                    // D.6.i: deletion blocks render with the
                    // diff-deletion-block backdrop.
                    kind: lattice_cells::VirtualRowKind::DeletionBlock,
                    bg: None,
                    scales: None,
                    gutter_line: None,
                    gutter_fg: None,
                });
            }
        }
        (revision, rows)
    }
}

/// D.3.b.2 (2026-05-29): the per-session syntax context the
/// provider needs to populate `Cell.fg` with theme-resolved
/// token colours.
///
/// The refresh task threads this through from
/// `DiffOverlayRefreshTask::spawn` so the provider doesn't
/// have to plumb the host's syntax / theme types into its
/// public surface. `None` (passed as `syntax: Option<&...>`
/// in [`DiffOverlayVirtualRowProvider::render_rows`]) means
/// "don't syntax-highlight" — useful for tests and for
/// languages with no registered grammar.
#[derive(Clone, Debug)]
pub struct SyntaxContext {
    pub lang: lattice_syntax::Lang,
    pub registry: Arc<lattice_syntax::LangRegistry>,
    /// T.5.b: the resolved theme table + builtin element ids the
    /// deletion-block highlighter resolves syntax colours through
    /// (replaces the old `theme: Theme` field — the only thing it
    /// was used for was `Theme::syntax_style`, now
    /// `lattice_syntax::resolve_syntax_style`).
    pub resolved: Arc<lattice_theme::ResolvedTheme>,
    pub ids: lattice_theme::BuiltinElementIds,
}

/// D.3.b: render one source line of `rope` as a sequence of
/// `Cell`s. `line_idx` is bounds-checked; out-of-range lines
/// produce an empty cell list (defensive against revisions
/// where the baseline rope has fewer lines than the hunk
/// expects — e.g., a session whose baseline file was
/// truncated mid-edit).
///
/// D.3.b.2 (2026-05-29): when `syntax` + `per_line_spans` are
/// supplied, each cell's `fg` is set from the styled span
/// covering its byte offset (theme-resolved RGB); bytes not
/// inside any span get `default_fg`. When `syntax` is `None`,
/// cells emit with `fg = 0` so renderers fall back to the
/// terminal / pane default foreground — the pre-D.3.b.2
/// monochrome behaviour.
fn render_baseline_line(
    rope: &ropey::Rope,
    line_idx: u32,
    syntax: Option<&SyntaxContext>,
    per_line_spans: Option<&Vec<Vec<lattice_syntax::StyledSpan>>>,
    default_fg: u32,
    // DR.4: byte ranges on THIS line whose background is the refined
    // removal tint rather than the row's uniform one. Empty when the
    // pair declined refinement, which renders exactly as before.
    refine: &[std::ops::Range<usize>],
) -> Vec<Cell> {
    let idx = line_idx as usize;
    if idx >= rope.len_lines() {
        return Vec::new();
    }
    let line = rope.line(idx);
    let spans: &[lattice_syntax::StyledSpan] = per_line_spans
        .and_then(|p| p.get(idx))
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    // DR.4: resolve the refined-removal background once per line from
    // the SAME theme element the magit path uses
    // (`diff.remove.refine.bg`), rather than a local constant — one
    // colour, one place to change it. `0` (transparent) without a
    // syntax context, which is also the no-refinement value, so a
    // themeless harness renders exactly as before.
    let refine_bg: u32 = syntax
        .and_then(|ctx| {
            ctx.resolved
                .get(ctx.ids.diff_remove_refine_bg)
                .bg
                .map(|c| c.to_rgb_u32(0))
        })
        .unwrap_or(0);
    let mut out: Vec<Cell> = Vec::with_capacity(line.len_chars());
    let mut byte_idx: usize = 0;
    for ch in line.chars() {
        if ch == '\n' || ch == '\r' {
            break;
        }
        // Resolve fg from the styled span covering byte_idx,
        // or fall back to default_fg / 0 per the contract
        // above.
        let fg: u32 = if let Some(ctx) = syntax {
            let style = spans
                .iter()
                .find(|s| {
                    let start = s.start;
                    let end = s.end;
                    start <= byte_idx && byte_idx < end
                })
                .map(|s| s.style)
                .unwrap_or(lattice_syntax::Style::Default);
            let s = lattice_syntax::resolve_syntax_style(&ctx.resolved, &ctx.ids, style);
            s.fg.map(|c| c.to_rgb_u32(0)).unwrap_or(default_fg)
        } else {
            0
        };
        // DR.4: refinement is a BACKGROUND, so the syntax fg resolved
        // above survives underneath it — the same axis separation the
        // magit path uses.
        let bg: u32 = if refine
            .iter()
            .any(|r| byte_idx >= r.start && byte_idx < r.end)
        {
            refine_bg
        } else {
            0
        };
        out.push(Cell::new(ch as u32, fg, bg, 0));
        byte_idx += ch.len_utf8();
    }
    out
}

impl VirtualRowProvider for DiffOverlayVirtualRowProvider {
    fn id(&self) -> ProviderId {
        // `BufferId` is `u32`; the namespace prefix lives in
        // the high bits so the buffer id remains visible in
        // the low 32 (useful for debug logs).
        DIFF_OVERLAY_PROVIDER_NAMESPACE | u64::from(self.session.buffer_id().0)
    }

    fn version(&self) -> u64 {
        // Fold the session revision + the cache version so a
        // fresh render shows up in the worker's fingerprint
        // even if the underlying session revision hasn't
        // changed (e.g., if the refresh task runs to completion
        // after the session was already at this revision when
        // the provider was first registered).
        let cache = self.cache.lock().expect("DiffOverlayCache mutex poisoned");
        let session_rev = self.session.current_hunks().revision;
        // XOR is fine here — the cache_version is bumped on
        // every install_render, so any flip in either axis
        // flips the combined value.
        session_rev ^ cache.cache_version
    }

    fn collect(&self) -> Vec<VirtualRow> {
        // Non-blocking: return the cached rows.
        let cache = self.cache.lock().expect("DiffOverlayCache mutex poisoned");
        cache.rows.clone()
    }
}

/// D.3.b: refresh task that owns the off-worker rendering of
/// deletion-block cells.
///
/// At spawn time it does an initial render so the first
/// `collect()` from the worker returns content (rather than
/// the empty default cache). Thereafter it awaits the
/// session's `publish_notify` and re-renders whenever a new
/// `HunkIndex` is published. After each render it fires
/// `virtual_rows_wake` so the worker re-runs its fingerprint
/// pass and picks up the cache change.
///
/// Held by `:diff` via the returned [`JoinHandle`]; `:diffoff`
/// aborts it.
pub struct DiffOverlayRefreshTask;

impl DiffOverlayRefreshTask {
    pub fn spawn(
        session: Arc<DiffSession>,
        baseline: Arc<dyn DiffParticipantSource>,
        cache: Arc<Mutex<DiffOverlayCache>>,
        virtual_rows_wake: Arc<tokio::sync::Notify>,
        syntax: Option<SyntaxContext>,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            // Initial render so the first `collect()` from the
            // worker returns the populated cache.
            Self::run_once(
                &session,
                &*baseline,
                &cache,
                &virtual_rows_wake,
                syntax.as_ref(),
            );
            let publish_notify = session.publish_notify();
            loop {
                publish_notify.notified().await;
                Self::run_once(
                    &session,
                    &*baseline,
                    &cache,
                    &virtual_rows_wake,
                    syntax.as_ref(),
                );
            }
        })
    }

    fn run_once(
        session: &DiffSession,
        baseline: &dyn DiffParticipantSource,
        cache: &Mutex<DiffOverlayCache>,
        virtual_rows_wake: &Arc<tokio::sync::Notify>,
        syntax: Option<&SyntaxContext>,
    ) {
        let hunks = session.current_hunks();
        // Signs and deletion blocks come from the same hunks, and the signs
        // are published first, so a paint that reads both sees one revision.
        session.publish_sign_maps(&hunks);
        let (rendered_revision, rows) =
            DiffOverlayVirtualRowProvider::render_rows(session, baseline, syntax);
        debug!(
            target: "lattice_host::diff::overlay",
            buffer_id = ?session.buffer_id(),
            rendered_revision,
            n_rows = rows.len(),
            "diff overlay refresh"
        );
        let mut cache = cache.lock().expect("DiffOverlayCache mutex poisoned");
        cache.rendered_revision = rendered_revision;
        cache.cache_version = cache.cache_version.wrapping_add(1);
        cache.rows = rows;
        drop(cache);
        virtual_rows_wake.notify_one();
    }
}

impl DiffOverlayVirtualRowProvider {
    /// D.3.b: expose the shared cache so [`DiffOverlayRefreshTask::spawn`]
    /// can be wired to write to the same `Mutex` the provider's
    /// `collect`/`version` read from.
    pub fn cache_handle(&self) -> Arc<Mutex<DiffOverlayCache>> {
        Arc::clone(&self.cache)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;

    use crate::{DiffAlgorithm, Hunk, HunkIndex, HunkKind, LineRange};
    use lattice_core::BufferId;
    use smallvec::smallvec;

    fn bid(n: u32) -> BufferId {
        BufferId(n)
    }

    fn session_with_hunks(buffer_id: BufferId, hunks: Vec<Hunk>) -> Arc<DiffSession> {
        let s = DiffSession::new(buffer_id, DiffAlgorithm::Histogram);
        s.publish(Arc::new(HunkIndex {
            hunks,
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        }));
        Arc::new(s)
    }

    #[test]
    fn id_carries_buffer_id_in_low_bits() {
        let s = session_with_hunks(bid(0xCAFE), vec![]);
        let p = DiffOverlayVirtualRowProvider::new(s);
        let id = p.id();
        // High prefix preserved.
        assert_eq!(id & 0xFFFF_FFFF_0000_0000, DIFF_OVERLAY_PROVIDER_NAMESPACE);
        // Low 32 bits = buffer id.
        assert_eq!(id & 0xFFFF_FFFF, 0xCAFE);
    }

    #[test]
    fn version_follows_session_revision() {
        let s = session_with_hunks(bid(1), vec![]);
        let p = DiffOverlayVirtualRowProvider::new(Arc::clone(&s));
        assert_eq!(p.version(), 1);
        s.publish(Arc::new(HunkIndex {
            hunks: vec![],
            algorithm: DiffAlgorithm::Histogram,
            revision: 9,
        }));
        assert_eq!(p.version(), 9);
    }

    // D.3.b reshapes the provider so `collect()` returns the
    // cached rows populated by the off-worker refresh task.
    // The pure render path is `render_rows(session, baseline)`;
    // tests below exercise it directly so they stay sync.

    use crate::subsystem::StaticSource;
    use ropey::Rope;

    fn render(session: &DiffSession, baseline_text: &str) -> Vec<VirtualRow> {
        let base = StaticSource::new(Rope::from(baseline_text));
        DiffOverlayVirtualRowProvider::render_rows(session, &base, None).1
    }

    // D.3.b.2 (2026-05-29): variant that runs the render
    // pipeline WITH a real `SyntaxContext` so tests can
    // assert per-cell fg is populated from the one-shot
    // tree-sitter parse.
    fn render_with_syntax(session: &DiffSession, baseline_text: &str) -> Vec<VirtualRow> {
        let base = StaticSource::new(Rope::from(baseline_text));
        let registry = lattice_syntax::LangRegistry::standard().expect("standard registry");
        let reg = lattice_theme::InMemoryThemeRegistry::with_defaults();
        use lattice_theme::ThemeRegistry as _;
        let resolved = reg.resolved();
        let ids = lattice_theme::BuiltinElementIds::capture(&reg);
        let ctx = SyntaxContext {
            lang: lattice_syntax::Lang::Rust,
            registry,
            resolved,
            ids,
        };
        DiffOverlayVirtualRowProvider::render_rows(session, &base, Some(&ctx)).1
    }

    #[test]
    fn cells_emit_fg_zero_without_syntax_context() {
        // D.3.b.2 backward-compat: when syntax = None, cells
        // keep fg = 0 (pre-D.3.b.2 behaviour). Renderer falls
        // back to terminal / pane default foreground.
        let hunk = Hunk {
            kind: HunkKind::Remove,
            ranges: smallvec![LineRange::new(0, 1), LineRange::new(10, 10)],
            refine: Default::default(),
        };
        let s = session_with_hunks(bid(1), vec![hunk]);
        let rows = render(&s, "fn main() {}\n");
        assert_eq!(rows.len(), 1);
        // Every cell's fg should be 0 (unstyled).
        for cell in rows[0].cells.iter() {
            assert_eq!(cell.fg, 0, "syntax=None must leave cells unstyled");
        }
    }

    #[test]
    fn cells_emit_per_token_fg_with_syntax_context() {
        // D.3.b.2: the rust grammar should colour the `fn`
        // keyword distinct from the `main` identifier. The
        // exact RGB values depend on the theme, but they
        // must differ between the keyword and identifier
        // cells.
        let hunk = Hunk {
            kind: HunkKind::Remove,
            ranges: smallvec![LineRange::new(0, 1), LineRange::new(10, 10)],
            refine: Default::default(),
        };
        let s = session_with_hunks(bid(1), vec![hunk]);
        let rows = render_with_syntax(&s, "fn main() {}\n");
        assert_eq!(rows.len(), 1);
        let cells = &rows[0].cells;
        assert!(cells.len() >= 4, "expected at least 'fn m...' cells");
        // `f` (idx 0) and `m` (idx 3) sit in different token
        // kinds; their `fg` must differ from each other unless
        // the theme has collapsed them to the same colour
        // (which it shouldn't for a default theme).
        let fn_fg = cells[0].fg;
        let main_fg = cells[3].fg;
        assert_ne!(
            fn_fg, main_fg,
            "keyword 'fn' and identifier 'main' should have different fg colours"
        );
    }

    #[test]
    fn empty_hunks_emit_no_rows() {
        let s = session_with_hunks(bid(1), vec![]);
        assert!(render(&s, "alpha\nbeta\n").is_empty());
    }

    #[test]
    fn add_hunks_emit_no_deletion_block() {
        // Add: baseline range is empty, current has lines. No
        // baseline lines to render as deleted.
        let hunk = Hunk {
            kind: HunkKind::Add,
            ranges: smallvec![LineRange::new(5, 5), LineRange::new(5, 8)],
            refine: Default::default(),
        };
        let s = session_with_hunks(bid(1), vec![hunk]);
        assert!(render(&s, "alpha\nbeta\n").is_empty());
    }

    #[test]
    fn remove_hunk_emits_one_row_per_baseline_line() {
        // Remove: baseline had 3 lines (rows 5..8), current has
        // 0. Anchor at current's start line (10). D.3.b
        // renders the baseline-line text into the row's cells.
        let hunk = Hunk {
            kind: HunkKind::Remove,
            ranges: smallvec![LineRange::new(0, 3), LineRange::new(10, 10)],
            refine: Default::default(),
        };
        let s = session_with_hunks(bid(1), vec![hunk]);
        let rows = render(&s, "alpha\nbeta\ngamma\n");
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert_eq!(row.anchor_line, 10);
            assert_eq!(row.position, AnchorPosition::Above);
            assert_eq!(row.height, 1);
        }
        // D.3.b: the rendered cells encode the baseline line text.
        assert_eq!(rows[0].cells.len(), 5); // "alpha"
        assert_eq!(rows[1].cells.len(), 4); // "beta"
        assert_eq!(rows[2].cells.len(), 5); // "gamma"
    }

    #[test]
    fn change_hunk_emits_one_row_per_baseline_line() {
        // Change: baseline had 2 lines, current has 2 different
        // lines. Anchor at current's start line (20).
        let hunk = Hunk {
            kind: HunkKind::Change,
            ranges: smallvec![LineRange::new(0, 2), LineRange::new(20, 22)],
            refine: Default::default(),
        };
        let s = session_with_hunks(bid(1), vec![hunk]);
        let rows = render(&s, "first\nsecond\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].anchor_line, 20);
        assert_eq!(rows[1].anchor_line, 20);
        assert_eq!(rows[0].cells.len(), 5); // "first"
        assert_eq!(rows[1].cells.len(), 6); // "second"
    }

    /// D.6.i (2026-05-31): deletion-block overlay rows
    /// carry `VirtualRowKind::DeletionBlock` so the
    /// renderer paints them with the deletion-block
    /// backdrop. Distinct from filler rows
    /// (`VirtualRowKind::Filler`) which paint with no
    /// backdrop.
    #[test]
    fn deletion_block_rows_carry_deletion_block_kind() {
        let hunk = Hunk {
            kind: HunkKind::Remove,
            ranges: smallvec![LineRange::new(0, 2), LineRange::new(5, 5)],
            refine: Default::default(),
        };
        let s = session_with_hunks(bid(1), vec![hunk]);
        let rows = render(&s, "removed-1\nremoved-2\n");
        assert!(!rows.is_empty());
        for row in &rows {
            assert_eq!(
                row.kind,
                lattice_cells::VirtualRowKind::DeletionBlock,
                "deletion-block rows must be tagged DeletionBlock"
            );
        }
    }

    #[test]
    fn conflict_hunk_emits_deletion_block_like_change() {
        let hunk = Hunk {
            kind: HunkKind::Conflict,
            ranges: smallvec![
                LineRange::new(0, 2),
                LineRange::new(0, 2),
                LineRange::new(0, 2)
            ],
            refine: Default::default(),
        };
        let s = session_with_hunks(bid(1), vec![hunk]);
        let rows = render(&s, "x\ny\n");
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn out_of_range_baseline_line_renders_empty() {
        // Defensive: hunk references baseline lines past the
        // baseline rope's length (e.g., baseline file was
        // truncated between hunk compute and render). Should
        // produce empty cells, not panic.
        let hunk = Hunk {
            kind: HunkKind::Remove,
            ranges: smallvec![LineRange::new(50, 53), LineRange::new(10, 10)],
            refine: Default::default(),
        };
        let s = session_with_hunks(bid(1), vec![hunk]);
        let rows = render(&s, "only one line\n");
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert_eq!(row.cells.len(), 0);
        }
    }

    #[test]
    fn collect_returns_cached_rows() {
        // D.3.b: collect() reads the cache populated by the
        // refresh task. Without a populated cache, collect()
        // returns empty regardless of hunk state.
        let hunk = Hunk {
            kind: HunkKind::Remove,
            ranges: smallvec![LineRange::new(0, 2), LineRange::new(10, 10)],
            refine: Default::default(),
        };
        let s = session_with_hunks(bid(1), vec![hunk]);
        let p = DiffOverlayVirtualRowProvider::new(s);
        assert!(p.collect().is_empty(), "cache empty until refresh runs");
    }

    #[test]
    fn version_folds_session_revision_and_cache_version() {
        // Cache version starts at 0; XOR with session revision
        // 1 gives 1. After a session republish to revision 9,
        // version = 9 ^ 0 = 9.
        let s = session_with_hunks(bid(1), vec![]);
        let p = DiffOverlayVirtualRowProvider::new(Arc::clone(&s));
        assert_eq!(p.version(), 1);
        s.publish(Arc::new(HunkIndex {
            hunks: vec![],
            algorithm: DiffAlgorithm::Histogram,
            revision: 9,
        }));
        assert_eq!(p.version(), 9);
    }

    // ── D.3.d.0: DiffSignMap derivation ─────────────────────

    type Signs = Vec<(u32, DiffSignKind)>;

    /// The signs a gutter shows for `now` against `head`, and those a diff
    /// in panes shows for the same two texts.
    fn signs_of(head: &str, now: &str) -> (Signs, Signs) {
        let idx = crate::compute_diff(
            &[ropey::Rope::from_str(head), ropey::Rope::from_str(now)],
            DiffAlgorithm::Histogram,
        )
        .expect("a diff");
        (
            compute_gutter_sign_map(&idx, 1, ConflictLayout::Merge)
                .entries()
                .to_vec(),
            compute_diff_sign_map(&idx, 1, ConflictLayout::Merge)
                .entries()
                .to_vec(),
        )
    }

    /// A gutter marks where lines were deleted: on the line before the gap,
    /// or on the first line when the gap is at the top. A diff in panes
    /// does not; its filler rows show the deleted lines.
    #[test]
    fn a_gutter_marks_where_lines_were_deleted() {
        use DiffSignKind::{Add, Change, RemovedAbove, RemovedBelow};
        for (what, head, now, gutter) in [
            (
                "in the middle",
                "a\nb\nc\nd\n",
                "a\nd\n",
                vec![(0, RemovedBelow)],
            ),
            ("at the top", "a\nb\nc\n", "c\n", vec![(0, RemovedAbove)]),
            ("at the end", "a\nb\nc\n", "a\n", vec![(0, RemovedBelow)]),
            ("everything", "a\nb\n", "", vec![(0, RemovedAbove)]),
            (
                "beside a change and an addition",
                "a\nb\nc\nd\ne\n",
                "a\nX\nc\ne\nf\n",
                vec![(1, Change), (2, RemovedBelow), (4, Add)],
            ),
        ] {
            let (signs, in_panes) = signs_of(head, now);
            assert_eq!(signs, gutter, "{what}");
            assert!(
                !in_panes
                    .iter()
                    .any(|(_, k)| matches!(k, RemovedBelow | RemovedAbove)),
                "{what}: a diff in panes marks a deletion: {in_panes:?}"
            );
        }
    }

    /// A line that has a sign of its own keeps it when lines were deleted
    /// right after it.
    #[test]
    fn a_deletion_mark_does_not_replace_a_sign() {
        let hunk = |kind, base: (u32, u32), now: (u32, u32)| Hunk {
            kind,
            ranges: smallvec![LineRange::new(base.0, base.1), LineRange::new(now.0, now.1)],
            refine: Default::default(),
        };
        let idx = HunkIndex {
            hunks: vec![
                hunk(HunkKind::Change, (1, 2), (1, 2)),
                hunk(HunkKind::Remove, (2, 4), (2, 2)),
            ],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        let map = compute_gutter_sign_map(&idx, 1, ConflictLayout::Merge);
        assert_eq!(map.entries(), [(1, DiffSignKind::Change)]);
    }

    #[test]
    fn sign_map_empty_for_no_hunks() {
        let idx = HunkIndex {
            hunks: vec![],
            algorithm: DiffAlgorithm::Histogram,
            revision: 7,
        };
        let map = compute_diff_sign_map(&idx, 1, ConflictLayout::Merge);
        assert!(map.is_empty());
        assert_eq!(map.revision(), 7);
        assert_eq!(map.sign_at(0), None);
    }

    #[test]
    fn add_hunk_emits_add_signs_for_each_current_line() {
        let idx = HunkIndex {
            hunks: vec![Hunk {
                kind: HunkKind::Add,
                ranges: smallvec![LineRange::new(5, 5), LineRange::new(10, 13)],
                refine: Default::default(),
            }],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        let map = compute_diff_sign_map(&idx, 1, ConflictLayout::Merge);
        assert_eq!(map.len(), 3);
        assert_eq!(map.sign_at(10), Some(DiffSignKind::Add));
        assert_eq!(map.sign_at(11), Some(DiffSignKind::Add));
        assert_eq!(map.sign_at(12), Some(DiffSignKind::Add));
        assert_eq!(map.sign_at(13), None);
    }

    #[test]
    fn change_hunk_emits_change_signs_on_current_side() {
        let idx = HunkIndex {
            hunks: vec![Hunk {
                kind: HunkKind::Change,
                ranges: smallvec![LineRange::new(0, 2), LineRange::new(20, 22)],
                refine: Default::default(),
            }],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        let map = compute_diff_sign_map(&idx, 1, ConflictLayout::Merge);
        assert_eq!(map.len(), 2);
        assert_eq!(map.sign_at(20), Some(DiffSignKind::Change));
        assert_eq!(map.sign_at(21), Some(DiffSignKind::Change));
        assert_eq!(map.sign_at(19), None);
    }

    #[test]
    fn remove_hunk_emits_no_current_side_signs() {
        // Remove: baseline lines disappear. The current-side
        // range is empty (start == end at the deletion
        // anchor); there are no current-side lines to sign.
        // The deletion is surfaced through the virtual-row
        // deletion block (D.3.b).
        let idx = HunkIndex {
            hunks: vec![Hunk {
                kind: HunkKind::Remove,
                ranges: smallvec![LineRange::new(5, 8), LineRange::new(10, 10)],
                refine: Default::default(),
            }],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        let map = compute_diff_sign_map(&idx, 1, ConflictLayout::Merge);
        assert!(map.is_empty());
    }

    #[test]
    fn slot_0_is_signed_on_its_removed_and_changed_lines() {
        // Removed lines exist only in slot 0, so only its signs have them.
        let idx = HunkIndex {
            hunks: vec![
                Hunk {
                    kind: HunkKind::Remove,
                    ranges: smallvec![LineRange::new(5, 8), LineRange::new(10, 10)],
                    refine: Default::default(),
                },
                Hunk {
                    kind: HunkKind::Change,
                    ranges: smallvec![LineRange::new(0, 2), LineRange::new(20, 22)],
                    refine: Default::default(),
                },
                Hunk {
                    kind: HunkKind::Add,
                    ranges: smallvec![LineRange::new(3, 3), LineRange::new(30, 33)],
                    refine: Default::default(),
                },
            ],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        let map = compute_diff_sign_map(&idx, 0, ConflictLayout::Merge);
        // Removed baseline lines 5,6,7 are signed Remove.
        assert_eq!(map.sign_at(5), Some(DiffSignKind::Remove));
        assert_eq!(map.sign_at(7), Some(DiffSignKind::Remove));
        // Changed baseline lines 0,1 are signed Change.
        assert_eq!(map.sign_at(0), Some(DiffSignKind::Change));
        assert_eq!(map.sign_at(1), Some(DiffSignKind::Change));
        // The Add has an empty baseline range → no baseline-side sign.
        assert_eq!(map.sign_at(3), None);
    }

    /// D.6.f (2026-05-31): three-way Conflict hunks now
    /// emit their own `DiffSignKind::Conflict` rather than
    /// collapsing into Change, so renderers can decorate
    /// them with a distinct glyph (`?`) and tint
    /// (`diff_conflict_line_bg`).
    #[test]
    fn conflict_hunk_emits_conflict_signs() {
        let idx = HunkIndex {
            hunks: vec![Hunk {
                kind: HunkKind::Conflict,
                ranges: smallvec![
                    LineRange::new(0, 2),
                    LineRange::new(0, 2),
                    LineRange::new(0, 2)
                ],
                refine: Default::default(),
            }],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        let map = compute_diff_sign_map(&idx, 1, ConflictLayout::Merge);
        assert_eq!(map.len(), 2);
        assert_eq!(map.sign_at(0), Some(DiffSignKind::Conflict));
        assert_eq!(map.sign_at(1), Some(DiffSignKind::Conflict));
    }

    /// D.6.f: Conflict signs are emitted for the
    /// current-side range only (slot 1), same shape as
    /// Change. Other slots (base, remote) carry their own
    /// data but the sign map is a *current-side*
    /// decoration.
    #[test]
    fn conflict_signs_use_current_side_range() {
        // Conflict on lines 5..7 (current). base + remote
        // have different ranges in the hunk but we should
        // only see slots [5, 6] in the map.
        let idx = HunkIndex {
            hunks: vec![Hunk {
                kind: HunkKind::Conflict,
                ranges: smallvec![
                    LineRange::new(10, 12), // base
                    LineRange::new(5, 7),   // local / current
                    LineRange::new(20, 22), // remote
                ],
                refine: Default::default(),
            }],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        let map = compute_diff_sign_map(&idx, 1, ConflictLayout::Merge);
        assert_eq!(map.len(), 2);
        assert_eq!(map.sign_at(5), Some(DiffSignKind::Conflict));
        assert_eq!(map.sign_at(6), Some(DiffSignKind::Conflict));
        // Base / remote slots not classified here.
        assert_eq!(map.sign_at(10), None);
        assert_eq!(map.sign_at(20), None);
    }

    /// D.6.f: mixed Change + Conflict hunks keep their
    /// distinct classifications — a renderer walking the
    /// sign map sees both kinds in the order they appear.
    #[test]
    fn mixed_change_and_conflict_keep_distinct_signs() {
        let idx = HunkIndex {
            hunks: vec![
                Hunk {
                    kind: HunkKind::Change,
                    ranges: smallvec![LineRange::new(0, 1), LineRange::new(0, 1),],
                    refine: Default::default(),
                },
                Hunk {
                    kind: HunkKind::Conflict,
                    ranges: smallvec![
                        LineRange::new(5, 6),
                        LineRange::new(5, 6),
                        LineRange::new(5, 6),
                    ],
                    refine: Default::default(),
                },
            ],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        let map = compute_diff_sign_map(&idx, 1, ConflictLayout::Merge);
        assert_eq!(map.sign_at(0), Some(DiffSignKind::Change));
        assert_eq!(map.sign_at(5), Some(DiffSignKind::Conflict));
    }

    #[test]
    fn sign_map_entries_sorted_by_line() {
        // Out-of-order hunks (a Change at high lines + an Add
        // at low) should still produce a sorted entry list so
        // binary search works.
        let idx = HunkIndex {
            hunks: vec![
                Hunk {
                    kind: HunkKind::Change,
                    ranges: smallvec![LineRange::new(0, 1), LineRange::new(100, 102)],
                    refine: Default::default(),
                },
                Hunk {
                    kind: HunkKind::Add,
                    ranges: smallvec![LineRange::new(5, 5), LineRange::new(10, 12)],
                    refine: Default::default(),
                },
            ],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        let map = compute_diff_sign_map(&idx, 1, ConflictLayout::Merge);
        let lines: Vec<u32> = map.entries().iter().map(|(l, _)| *l).collect();
        assert_eq!(lines, vec![10, 11, 100, 101]);
        assert_eq!(map.sign_at(10), Some(DiffSignKind::Add));
        assert_eq!(map.sign_at(100), Some(DiffSignKind::Change));
    }

    /// Each file of a three-way diff is signed on its own lines. In a
    /// conflict the working file (slot 0) is the newer side, so what only
    /// it has was added and what only a copy has was removed.
    #[test]
    fn each_slot_is_signed_on_its_own_lines() {
        use DiffSignKind::{Add, Change, Conflict, Remove};
        let hunk = |kind, a: (u32, u32), b: (u32, u32), c: (u32, u32)| Hunk {
            kind,
            ranges: smallvec![
                LineRange::new(a.0, a.1),
                LineRange::new(b.0, b.1),
                LineRange::new(c.0, c.1)
            ],
            refine: Default::default(),
        };
        let idx = HunkIndex {
            hunks: vec![
                // Only the third file dropped this line.
                hunk(HunkKind::Remove, (0, 1), (0, 1), (0, 0)),
                hunk(HunkKind::Add, (2, 2), (2, 3), (1, 1)),
                hunk(HunkKind::Change, (4, 5), (5, 6), (3, 4)),
                hunk(HunkKind::Conflict, (6, 8), (7, 7), (5, 6)),
            ],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        let signs = |slot, layout| compute_diff_sign_map(&idx, slot, layout).entries().to_vec();
        let merge = ConflictLayout::Merge;
        assert_eq!(
            signs(0, merge),
            [(0, Remove), (4, Change), (6, Conflict), (7, Conflict)]
        );
        assert_eq!(signs(1, merge), [(2, Add), (5, Change)]);
        assert_eq!(signs(2, merge), [(3, Change), (5, Conflict)]);
        assert_eq!(signs(3, merge), [], "no such slot");

        let resolve = ConflictLayout::Resolve;
        assert_eq!(
            signs(0, resolve),
            [(0, Add), (4, Change), (6, Conflict), (7, Conflict)]
        );
        assert_eq!(signs(1, resolve), [(2, Remove), (5, Change)]);
    }

    /// With nothing to sign, every read is the same value. A paint is asked
    /// for when a map's identity changes.
    #[test]
    fn a_slot_with_no_signs_always_reads_the_same_map() {
        let s = DiffSession::new(bid(1), DiffAlgorithm::Histogram);
        assert!(s.sign_map(0).is_empty());
        assert!(Arc::ptr_eq(&s.sign_map(0), &s.sign_map(1)));
        s.publish_sign_maps(&HunkIndex::empty(DiffAlgorithm::Histogram));
        assert!(Arc::ptr_eq(&s.sign_map(0), &s.sign_map(1)));
    }

    #[test]
    fn published_signs_are_read_back_by_slot() {
        let s = DiffSession::new(bid(1), DiffAlgorithm::Histogram);
        s.publish_sign_maps(&HunkIndex {
            hunks: vec![Hunk {
                kind: HunkKind::Add,
                ranges: smallvec![LineRange::new(0, 0), LineRange::new(5, 7)],
                refine: Default::default(),
            }],
            algorithm: DiffAlgorithm::Histogram,
            revision: 4,
        });
        assert!(s.sign_map(0).is_empty(), "an add is not in slot 0");
        let signs = s.sign_map(1);
        assert_eq!(signs.len(), 2);
        assert_eq!(signs.revision(), 4);
        assert_eq!(signs.sign_at(5), Some(DiffSignKind::Add));
    }

    #[test]
    fn multiple_hunks_merge_their_deletion_blocks() {
        // Two hunks: one Remove (2 baseline lines) at anchor
        // 10, one Change (1 baseline line) at anchor 50.
        let hunks = vec![
            Hunk {
                kind: HunkKind::Remove,
                ranges: smallvec![LineRange::new(0, 2), LineRange::new(10, 10)],
                refine: Default::default(),
            },
            Hunk {
                kind: HunkKind::Change,
                ranges: smallvec![LineRange::new(3, 4), LineRange::new(50, 51)],
                refine: Default::default(),
            },
        ];
        let s = session_with_hunks(bid(1), hunks);
        let rows = render(&s, "a\nb\nc\nd\n");
        assert_eq!(rows.len(), 3);
        // First 2 rows from the Remove hunk anchor at 10.
        assert_eq!(rows[0].anchor_line, 10);
        assert_eq!(rows[1].anchor_line, 10);
        // Last row from the Change hunk anchors at 50.
        assert_eq!(rows[2].anchor_line, 50);
    }
}
