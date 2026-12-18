//! Custom GPUI `Element` rendering pane text via direct cosmic-text
//! shaping (`WindowTextSystem::shape_line` + `ShapedLine::paint`).
//!
//! Phase 5.8.AF.5 / Slice X3.full.1 -> .2.
//!
//! ## Why this exists
//!
//! Pre-X3.full, `window::paint_pane` built an element tree of one
//! `Div` per styled character run, per visible line. Even after X3's
//! run-collapsing (~8x reduction vs one-Div-per-char), ~100-200
//! Divs per pane per frame is the dominant cost: `paint_us` in the
//! 1300-3000µs band at 60Hz, 85-95% of frame time, downstream of
//! GPUI's flex layout + composition pass. Paramount goal #1
//! (sub-frame input latency: keystroke -> glyph within the one-frame ceiling, <= 8.3 ms at 120Hz)
//! cannot be met while the element tree has that fan-out.
//!
//! This element collapses the entire pane body into ONE element-tree
//! node. `prepaint` calls `shape_line` once per visible line (text)
//! and once per visible line (gutter); `paint` calls
//! `ShapedLine::paint` accordingly + `Window::paint_quad` for the
//! pane background and cursor. The shaping itself was already
//! happening inside the per-Div text -- the saving is the upstream
//! flex layout + element composition pass.
//!
//! ## Slice scope
//!
//! - **X3.full.1 ✅**: pane background quad, per-line shaped text,
//!   syntax colouring. (display-line B-series: the colour source
//!   migrated from the worker's `VisibleSpans` to the cells /
//!   `DisplayMatrix` substrate; B4.2 deleted the dead span cache.)
//! - **X3.full.2 (this slice)**: cursor (block / bar / underline
//!   shapes painted via `paint_quad`); gutter (fold marker + severity
//!   sign + line number, one ShapedLine per visible row); legacy
//!   per-cell row construction in `window::paint_pane` deleted.
//! - **X3.full.3 (next)**: decoration backgrounds — visual
//!   selection, hlsearch, current_match, doc_highlight, cursorline,
//!   substitute preview.
//! - **X3.full.4**: inlay-hint virtual text + per-cell diagnostic
//!   underline + GPUI frame-budget bench.
//!
//! ## Cursor positioning (monospace approximation)
//!
//! Slice X3.full.2 positions the cursor at
//! `gutter_width_px + char_col * glyph_advance`. `glyph_advance`
//! is a monospace approximation (`font_size * 0.6`); the editor's
//! default font is monospace so this is visually correct for code
//! text. Proportional-font support requires reading per-glyph X
//! advances via `layout_line` — deferred to a follow-on slice when
//! the use case appears.
//!
//! ## Indexing contract
//!
//! display-line B4.2: the active-pane span-grid indexing contract
//! (`VisibleSpans.spans[i]` ↔ absolute buffer line) was retired with
//! the dead span cache. The element now sources per-row style runs
//! from the `DisplayMatrix` (`display_matrix.row_at_source_line`),
//! falling back to default-styled text for rows the cells worker
//! hasn't built yet — a better visual fail-mode than a panic.
//!
//! See `docs/dev/operations/render-thread-discipline-remediation.md`
//! §X3.full and `docs/dev/architecture/display-line.md`.

#![cfg(feature = "window")]

use std::sync::Arc;

use gpui::{
    App, Bounds, DefiniteLength, Element, ElementId, FontFeatures, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Length, Pixels, ShapedLine, SharedString, Style,
    TextRun, Window, fill, point, px, rgb, size,
};
use lattice_cells::CellMatrix;
use lattice_host::cursor_shape::CursorShape;
use lattice_host::display_matrix::DisplayMatrix;
use lattice_syntax::{Style as SyntaxStyle, StyledSpan};

use crate::GpuiTheme;
use crate::cells_paint::{RowCoords, display_line_to_text_runs};
use crate::glyph_resolver::GlyphResolver;

/// Sentinel `col_end` for a full-row background quad: `paint` resolves it to
/// the pane's right edge rather than `col_x(row, col_end)`. Used by the
/// code-block tint so a fenced block reads as a solid rectangle to the edge
/// (including blank lines and trailing space) — a column can't name the edge,
/// and the pane's pixel width is only known at paint time. No real column
/// reaches `u32::MAX`, and only the code-block tint emits it, so the paint
/// loop's branch is unambiguous.
const FULL_ROW_COL_END: u32 = u32::MAX;

/// GD.6c: set on an overlay quad's colour to say "and strike the text
/// through". Colours here are `0x00RRGGBB`, so the top byte is free.
///
/// A flag on the colour and not a field, because the quad is a
/// `(start, end, colour)` tuple that the wrap splitter, the heading
/// splitter and every push site already carry; the two places that
/// care — the fill and the strike pass in `paint` — mask it off.
const OVERLAY_STRIKE: u32 = 1 << 24;
/// Set on an overlay quad's colour to paint it as a field widget's body: a
/// rounded fill over exactly the value's columns (`lattice_core::fields`).
/// A flag for the reason [`OVERLAY_STRIKE`] is one.
const OVERLAY_FIELD: u32 = 1 << 25;
/// Set to paint the quad as a field widget's rounded outline, in its colour.
const OVERLAY_FIELD_EDGE: u32 = 1 << 26;
/// The colour bits of an overlay quad, without its flags.
const OVERLAY_COLOR_MASK: u32 = 0x00ff_ffff;
/// How round a field widget's corners are.
const FIELD_CORNER_RADIUS: f32 = 3.0;
/// Where the strike line sits, as a fraction of the row's height from
/// its top. Unverified by eye: nothing GUI has been seen running.
const OVERLAY_STRIKE_ROW_FRACTION: f32 = 0.55;

/// Adapter: host-canonical syntax style -> packed 24-bit `0xRRGGBB`.
/// T.5.b: resolves `style` through the active theme's resolved table
/// (`resolved` + `ids`) via `resolve_syntax_style`, the replacement
/// for the retired `Theme::syntax_style`. Threaded from the caller's
/// render-state-derived theme handles so the legacy `build_line_with_inlays`
/// fallback path renders identical colours to the display-line path.
fn syntax_color(
    style: SyntaxStyle,
    resolved: &lattice_host::ui::theme::ResolvedTheme,
    ids: &lattice_host::ui::theme::BuiltinElementIds,
) -> u32 {
    let host_style = lattice_host::ui::theme::resolve_syntax_style(resolved, ids, style);
    host_style
        .fg
        .map(|c| c.to_rgb_u32(0xcdd6f4))
        .unwrap_or(0xcdd6f4)
}

fn style_at(spans: &[StyledSpan], byte: usize) -> SyntaxStyle {
    for span in spans {
        if byte >= span.start && byte < span.end {
            return span.style;
        }
    }
    SyntaxStyle::Default
}

/// Per-visible-line gutter metadata. Pre-resolved by the caller so
/// the element doesn't reach into LSP / fold caches at paint time.
pub(crate) struct GutterLineMeta {
    /// Absolute buffer-line index this gutter row decorates
    /// (`scroll..scroll+viewport_height`, skipping folded lines).
    pub(crate) line_idx: u32,
    /// K.4.6 follow-up (2026-06-02): the line number to RENDER
    /// in the gutter cell. For regular Documents this equals
    /// `line_idx` (identity — composed row IS the source line).
    /// For Multibuffer views this is the SOURCE line number in
    /// the originating file, looked up via the substrate's
    /// `display_line_numbers` map at meta-construction time
    /// (window.rs). Decoupling these two lets cursor / fold /
    /// click handling stay on `line_idx` (composed coords) while
    /// the user sees the meaningful source-file numbers.
    pub(crate) display_line: u32,
    /// Fold-start marker for this head row: `Some((glyph, colour))`
    /// where `glyph` is `▾` (open/expanded fold) or `▸` (closed/collapsed
    /// fold) and `colour` is the resolved `gutter.fold.open` /
    /// `gutter.fold.closed` theme colour. `None` when no fold starts on
    /// this row — a blank cell keeps the column aligned. Painted AFTER
    /// the line number (a separator space, the glyph, then a trailing
    /// gap: `… 99 ▸ code`), mirroring the TUI gutter, not at column 0.
    pub(crate) fold_marker: Option<(char, u32)>,
    /// The ` ⋯ N lines` summary trailing a CLOSED fold's head row:
    /// `Some((text, colour))` built by the caller from
    /// `lattice_host::folds::fold_summary_text` +
    /// `folded_line_span` (the same two helpers the TUI peer uses, so
    /// the text and the count are identical), coloured from
    /// `gutter.fold.summary`. `None` on every other row.
    ///
    /// This is trailing DECORATION, painted past the row's own advance
    /// — it deliberately does NOT reach `build_runs` / `body_cols`, so
    /// it can never change the line's wrap-segment count. Feeding it
    /// into the column model would give the line a display row the
    /// host's scroll model doesn't know about; see
    /// `docs/dev/architecture/fold-architecture.md` §5.
    pub(crate) fold_summary: Option<(String, u32)>,
    /// Pre-resolved diagnostic severity (glyph, colour). `None`
    /// renders a blank space in the severity column so alignment
    /// stays stable.
    pub(crate) severity: Option<(char, u32)>,
    /// D.3.d.2 (2026-05-29): pre-resolved diff sign (glyph,
    /// colour). `None` renders a blank space in the diff-sign
    /// column so alignment stays stable when no session is
    /// open or no hunk touches the row. Resolved by the
    /// caller (`window.rs paint_pane`) from
    /// `rs.diff.sign_map.sign_at(line_idx)`.
    pub(crate) diff_sign: Option<(char, u32)>,
    /// D.3.b.1.gpui (2026-05-29): marks this row as a virtual
    /// row (deletion block from `DiffOverlayVirtualRowProvider`,
    /// or future multibuffer excerpt header). `format_gutter_text`
    /// returns a blank-padded string for virtual rows so the
    /// gutter column stays aligned but shows nothing — the
    /// row's red backdrop quad + content text are the visible
    /// surface.
    pub(crate) is_virtual: bool,
    /// `relativenumber`: the distance from this pane's cursor line, shown
    /// in place of the line number. `None` shows the absolute number — the
    /// option is off, this IS the cursor's line (vim shows its real number
    /// there), or the pane is a multibuffer, where distance across
    /// non-contiguous source rows means nothing. The caller decides; this is
    /// only what to print.
    pub(crate) relative: Option<u32>,
}

/// Active-pane cursor state. `None` on inactive panes.
pub(crate) struct CursorState {
    /// 0-based buffer-line index.
    pub(crate) line: u32,
    /// 0-based utf-8 byte offset into that line's text.
    pub(crate) byte: u32,
    /// Modal-shape (Block / Bar / Underline). Resolved by the
    /// caller via `CursorShape::for_mode`.
    pub(crate) shape: CursorShape,
    /// 2026-05-26: the cursor's source-line text. The caller
    /// (window.rs `paint_pane`) reads it from the document
    /// snapshot at the cursor's line. Used by the cursor-layout
    /// block to compute `char_col` via `byte_to_combined_col` —
    /// `self.text` was zeroed in slice A.4 so the previous
    /// `raw_lines.get(c.line)` lookup returned `""` for any
    /// `c.line != 0` and pinned the horizontal cursor at
    /// column 0.
    pub(crate) line_text: String,
}

/// One inlay-hint row (slice X3.full.4). Caller flattens the LSP
/// `InlayHintLabel` to a plain string and pre-applies `padding_left`
/// / `padding_right` spacing; the element splices `text` into the
/// shaped line at `byte` (utf-8 byte offset into the original
/// line's text). Sorting by `(line, byte)` happens in the element
/// per visible row -- the input list ordering is irrelevant.
pub(crate) struct InlayHintRow {
    pub(crate) line: u32,
    pub(crate) byte: u32,
    pub(crate) text: String,
}

/// One diagnostic underline range (slice X3.full.4). Caller converts
/// the LSP utf-16 range to a utf-8-byte `Range` against the buffer's
/// line text. `color` is `0xRRGGBB` resolved via
/// `DiagnosticGlyphs::for_severity`. Painted as a 2px `paint_quad` along
/// the bottom of the row(s) the range covers.
pub(crate) struct DiagnosticUnderline {
    pub(crate) range: lattice_core::protocol::position::Range,
    pub(crate) color: u32,
}

/// L4a.3 (lsp-architecture.md §15): the resolved inline cursor-line
/// diagnostic summary for one pane. `line` is the absolute buffer
/// line; `text` already carries the leading gap; `color` is
/// `0xRRGGBB` from the severity's host-theme style. Resolved in
/// `window.rs` from `render_state.diagnostics.inline_summary` on the
/// ACTIVE pane only — it tracks the focused cursor, so it is painted
/// per-frame (NOT spliced into the cells cache, which would churn on
/// every cursor move).
pub(crate) struct InlineDiagSummary {
    pub(crate) line: u32,
    pub(crate) text: String,
    pub(crate) color: u32,
}

/// Pane element. One instance per pane per frame.
///
/// Caller (`window::paint_pane`) extracts all referenced values up
/// front so the element holds only owned data; no borrow against
/// `GpuiApp` survives across layout / prepaint / paint method
/// boundaries.
/// MO.2: what an `EditorElement` needs to turn a click into an action.
///
/// The pane it paints, and a weak handle to the view that owns the
/// dispatcher. Weak because the handler is registered with the window
/// and outlives the frame that made it — a strong handle would keep the
/// view alive through teardown.
#[derive(Clone)]
pub(crate) struct MouseTarget {
    pub(crate) pane_id: lattice_core::ui::pane::PaneId,
    pub(crate) view: gpui::WeakEntity<crate::window::EditorView>,
}

pub(crate) struct EditorElement {
    /// Pixels already decoded for the media blocks in view, keyed by
    /// descriptor.
    ///
    /// A LOOKUP, never a loader. `paint` consults this and draws nothing on a
    /// miss — it must not read a file or decode, which is what the whole
    /// `lattice-media` split exists to prevent. The rows keep their reserved
    /// space regardless, so pixels arriving later do not reflow anything.
    pub(crate) media_pixels: Arc<MediaPixels>,
    /// GD.5c: where this pane's text starts, in window pixels —
    /// written in `paint` (the only place the pane's bounds and its
    /// gutter width are both known) and read by the window when it
    /// places a popup at a text cell. `Some` for the focused document
    /// pane only. The reader sees the previous frame's value, which is
    /// the frame the popup's anchor was on screen.
    pub(crate) text_origin_out: Option<Arc<TextOrigin>>,
    /// Pane index inside the active pane tree. Used for
    /// `ElementId` so GPUI tracks the same element across frames.
    pub(crate) pane_idx: usize,
    /// MO.2: where a click in this element's bounds is routed, or
    /// `None` for an element that is not a document pane.
    ///
    /// `None` rather than a check on `pane_idx`: the popup and
    /// completion-docs elements are constructed with sentinel indices
    /// (`usize::MAX`, `usize::MAX - 1`) and have no pane to move a
    /// cursor in, so leaving the field off makes them inert by
    /// construction instead of by a comparison someone has to keep in
    /// sync with the sentinels.
    pub(crate) mouse: Option<MouseTarget>,
    /// Cached theme colours (bg, fg, cursor_bg, cursor_fg, ...).
    pub(crate) theme: GpuiTheme,
    /// Full document text (pre-extracted via `snapshot.text()`).
    /// `shape_line` panics on embedded newlines so the element
    /// splits on `\n` inside `prepaint`.
    pub(crate) text: Arc<String>,
    // display-line B4.2: the dead `visible_spans` field was deleted.
    // It carried the overlay worker's per-line styled-span output,
    // which B4.1 already severed every read of (the `build_runs`
    // else-branch renders default-styled now). The host-side
    // `VisibleSpans` cache it cloned from was deleted in the same
    // slice. Syntax colour flows through the cells / `DisplayMatrix`
    // substrate (`cell_matrix` / `display_matrix` below).
    /// Pane scroll (top visible doc line index, 0-based).
    pub(crate) scroll: u32,
    /// Horizontal scroll: first visible display column (0-based).
    /// Drives the body's left clip when `wrap` is off; the host pins
    /// it to 0 under wrap. Mirrors the TUI `leftcol` offset so both
    /// renderers pan identically (HS.1b).
    pub(crate) leftcol: u32,
    /// Visible viewport height in lines.
    pub(crate) viewport_height: u32,
    /// Per-visible-row gutter metadata (after fold filtering).
    /// Empty when the caller elects to render text-only (e.g. a
    /// future inactive-pane mode); `prepaint` falls back to a
    /// gutter-less walk in that case.
    pub(crate) gutter: Vec<GutterLineMeta>,
    /// Line-number column width in chars (max digits in
    /// `total_lines`).
    pub(crate) gutter_width: usize,
    /// DB.4: extra leading gutter cells to horizontally centre the buffer's
    /// content (dashboard). Added to `gutter_chars` (document lines + cursor)
    /// and to the virtual-row gutter (branding), so the whole buffer shifts
    /// right — centred with no text mutation. `0` for non-centred buffers.
    pub(crate) content_left_pad: u32,
    /// PU.1b-1a (`signcolumn`): whether to reserve the gutter sign
    /// columns (diagnostics severity + diff sign). `true` (default)
    /// keeps both cells — byte-identical to the prior render; `false`
    /// (`signcolumn=no`) drops them so content abuts the line-number
    /// column. TUI peer: `FrameView::sign_column` / `sign_columns_width`.
    pub(crate) sign_column: bool,
    /// PU.1b-1a (`number`): whether the gutter shows line numbers. `false`
    /// (help / dashboard / `:set nonumber`) omits the digits so the gutter is
    /// fold + trail only. TUI peer: `FrameView::show_line_numbers`.
    pub(crate) show_line_numbers: bool,
    /// Active-pane cursor state. `None` => inactive pane (no
    /// cursor marker painted).
    pub(crate) cursor: Option<CursorState>,
    /// True when this is the active pane. Drives whether
    /// cursorline / visual / hlsearch / substitute / doc-highlight
    /// backgrounds paint (inactive panes paint only the bg + text +
    /// gutter -- they don't carry a visual selection or search
    /// state).
    pub(crate) is_active: bool,
    /// Visual-mode selection range in utf-8 byte coordinates.
    /// `None` outside Visual mode. Caller-resolved; element paints
    /// the layered background. (Slice X3.full.3.)
    ///
    /// Used for Charwise / Linewise visual. Blockwise mode
    /// publishes `visual_block_extents` instead — a linear `Range`
    /// can't express the per-line column band a block needs.
    pub(crate) visual_range: Option<lattice_core::protocol::position::Range>,
    /// Visual(Blockwise) rectangle in utf-8 byte coordinates;
    /// `None` outside Visual(Blockwise). When `Some`, the element
    /// paints a per-line column band on each line in
    /// `[start_line, end_line]` and ignores `visual_range`.
    /// Mirrors
    /// [`lattice_host::render_state::ActiveDocumentRenderState::visual_block_extents`].
    pub(crate) visual_block_extents: Option<lattice_host::visual::BlockExtents>,
    /// `current_match`: the primary search hit the cursor sits on.
    /// Painted with the strongest match colour (yellow bg).
    pub(crate) current_match: Option<lattice_core::protocol::position::Range>,
    /// All search matches in the doc (`hlsearch`). Each painted
    /// with the softer match bg.
    pub(crate) all_matches: Vec<lattice_core::protocol::position::Range>,
    /// Ranges the active modes tint (a snippet's placeholders), from the
    /// published active document (SI.12). Painted under the selection;
    /// empty off the active pane.
    pub(crate) mode_highlights: std::sync::Arc<[lattice_host::render_state::ModeHighlightSpan]>,
    /// Substitute-preview ranges (`:s/pattern/replacement/`). Use
    /// the destructive-preview colour.
    pub(crate) substitute_matches: Vec<lattice_core::protocol::position::Range>,
    /// LSP document-highlight ranges, already converted to utf-8
    /// byte ranges by the caller (utf-16→utf-8 happens at the
    /// boundary).
    pub(crate) doc_highlights: Vec<lattice_host::render_state::DocHighlightSpan>,
    /// Perf plan B.2 slice B.2.a: worker-produced per-row
    /// pre-bucketed static-overlay quads (doc_highlight,
    /// all_matches, substitute). `Some` for the active pane
    /// (consumed in prepaint as the base of
    /// `overlay_quads_per_row`); `None` for inactive panes
    /// (which fall through to the legacy per-frame
    /// `push_range_quads` walk for the only static layer they
    /// paint — doc_highlight).
    pub(crate) worker_static_overlay_quads:
        Option<std::sync::Arc<lattice_host::render_state::StaticOverlayQuads>>,
    /// D.3.b.1.gpui (2026-05-29): published `VirtualRowMatrix`
    /// snapshot. Cloned at construction time from
    /// `rs.virtual_rows.matrix`. The prepaint walk consults
    /// the matrix per visible doc line to interleave Above-
    /// and Below-anchored virtual rows (deletion blocks today,
    /// multibuffer headers in future) into the row stream.
    pub(crate) virtual_rows: std::sync::Arc<lattice_cells::VirtualRowMatrix>,
    /// TC.3b: this pane's pinned context strip, painted after the matrix's
    /// sticky rows so the headerline keeps row 0. Lockstep peer of the TUI's
    /// `sticky_context` load in `render.rs`.
    pub(crate) sticky_context: std::sync::Arc<lattice_host::sticky_context::StickyContext>,
    /// D.3.e (2026-05-29): per-visible-row diff line-tint
    /// colour. `Some(rgb)` when a hunk's current side touches
    /// this row (Add → faint green, Change → faint yellow);
    /// `None` otherwise. Pre-resolved by the caller
    /// (`window.rs paint_pane`) from `rs.diff.sign_map.sign_at`
    /// for each visible buffer line, in the same order as
    /// `gutter` so `rel_row` indexes both arrays. Tints paint
    /// as full-row quads at the BOTTOM of `overlay_quads_per_row`
    /// — every cursor / search / selection overlay paints
    /// over them, so they read as a backdrop rather than
    /// competing with foreground emphasis.
    pub(crate) diff_tint_per_row: Vec<Option<u32>>,
    /// CM.3d (2026-07-22): compilation location-line background
    /// tint, pre-computed once per prepaint. Parallel to
    /// `diff_tint_per_row`: `Some(color)` per visible row that
    /// carries a file-location path.
    pub(crate) compilation_location_tint_per_row: Vec<Option<u32>>,
    /// MC.3: fenced/indented code-block background tint, pre-computed once per
    /// prepaint. Parallel to `diff_tint_per_row`: `Some(color)` per visible row
    /// inside a code block. Painted FIRST (under diff / compilation tints and
    /// every cursor/search/selection overlay) as the weakest, widest backdrop.
    pub(crate) code_block_tint_per_row: Vec<Option<u32>>,
    /// Background colour for the cursor line
    /// (`host_theme.cursor_line_bg` resolved by the caller, fallback
    /// Catppuccin surface0).
    pub(crate) cursorline_bg: u32,
    /// Whether the cursor-line tint is enabled for the active buffer
    /// (`:set cursorline` / `current-line-highlight`, default off).
    /// Mirrors the TUI's `option_cache.current_line_highlight` gate so
    /// both renderers agree — without it the quad paints unconditionally
    /// and `:set nocursorline` is a no-op in the GPUI peer.
    pub(crate) cursorline_enabled: bool,
    /// D.3.b.3 (2026-05-29): backdrop colour for deletion-
    /// block virtual rows. Resolved at construction time
    /// from `host_theme.diff_deletion_block_bg.to_rgb_u32(0)`
    /// so the paint pass doesn't need to hold a Theme.
    pub(crate) diff_deletion_block_bg: u32,
    /// LSP inlay hints for the buffer (slice X3.full.4). Caller
    /// flattens labels and pre-applies padding; the element
    /// splices `text` at `byte` into each affected visible row's
    /// shaped line. Empty when the buffer has no hints / no LSP
    /// attachment.
    pub(crate) inlay_hints: Vec<InlayHintRow>,
    /// Per-diagnostic underline overlays (slice X3.full.4). Caller
    /// resolves utf16→utf8 and severity→color at the boundary.
    /// Empty when no diagnostics exist for the buffer.
    pub(crate) diagnostic_underlines: Vec<DiagnosticUnderline>,
    /// `0xRRGGBB` for inlay virtual-text. `host_theme` resolved by
    /// the caller, Catppuccin overlay1 (0x7f849c) fallback.
    pub(crate) inlay_color: u32,
    /// L4a.3 (lsp-architecture.md §15): inline cursor-line diagnostic
    /// summary — trailing eol virtual text on the active pane's cursor
    /// line. `None` on inactive panes / when the host idle gate is
    /// disarmed. Painted per-frame at the row's end-of-content x by
    /// `paint` (shaped in `prepaint`), NOT spliced into the cells
    /// cache — it is cursor-transient, like the cursor / underline
    /// overlays.
    pub(crate) inline_diag_summary: Option<InlineDiagSummary>,
    /// Ghost text — `(line, byte, text, 0xRRGGBB)` — drawn italic at
    /// the cursor, the rest of the row moved right by its width (see
    /// [`GhostSplit`]). Active pane only; the host decides whether there
    /// is any (`CompletionRenderState::ghost`).
    pub(crate) ghost_text: Option<(u32, u32, String, u32)>,
    /// S4.1 (2026-05-27): cell-grid substrate snapshot. Populated
    /// from `render_state.cells.matrix.load_full()` for the active
    /// pane; `None` for inactive panes (the cells worker publishes
    /// only for the active document).
    ///
    /// When `Some` and the row's source line is covered by the
    /// matrix, `prepaint` shapes from cells (S4.0 converter →
    /// `shape_line`) and skips the legacy
    /// `build_line_with_inlays` walk. When `None` or the row is
    /// folded / out-of-matrix (boot frame, buffer-switch gap),
    /// dispatch falls through to `shape_row`. The intermediate
    /// `shape_row_from_prepaint` branch (the overlay worker's old
    /// `RowPrepaint`) retired in S4.3; display-line B4.2 then deleted
    /// the `RowPrepaint` / `visible_rows` prepaint cache entirely.
    pub(crate) cell_matrix: Option<Arc<CellMatrix>>,
    /// IG.4 (2026-08-16): this pane's indentation-guide layer, published
    /// by `cells_worker` in the same pass as the display matrix above.
    ///
    /// No stale guard of its own, unlike `cell_matrix` / `display_matrix`:
    /// the layer carries the stamp of the matrix built beside it, so the
    /// guard those two already apply covers this as well. If a matrix is
    /// current enough to paint, its guides are too.
    pub(crate) indent_guides: Arc<lattice_host::indent_guides::IndentGuides>,
    /// IG.4: index into `indent_guides.blocks` of the block enclosing this
    /// pane's cursor, or `None` at top level / with
    /// `display.indent-guides.active` off.
    ///
    /// Picked per frame from the cursor row rather than published, which is
    /// what keeps cursor motion off the worker entirely — see the design
    /// fragment.
    pub(crate) indent_guide_active: Option<u16>,
    /// B3 (2026-06-04): canonical `DisplayMatrix` snapshot — the GPU's
    /// primary shaping source. Populated from
    /// `render_state.cells.display_matrix` for the active pane (guarded on
    /// `version.text == snapshot.text_version`, like `cell_matrix`),
    /// `None` for inactive panes. `prepaint` shapes each covered row via
    /// `display_line_to_text_runs` (style-tagged runs → resolved
    /// `TextRun`s); folded / out-of-window / stale rows fall through to the
    /// legacy `shape_row`. B2.3 makes this text-current synchronously, so
    /// the stale guard no longer fires per keystroke — that retires the
    /// GPU whole-viewport flicker. `cell_matrix` is a DERIVED PROJECTION
    /// of `display_matrix` (`display_matrix_to_cell_matrix`) and is the
    /// PRODUCTION per-glyph source: `paint_cells_row` (the default
    /// active-pane glyph path, S4.final.f) reads it. Per the display-line
    /// B4 re-slice (approach A, 2026-06-20) it is RETAINED as that
    /// projection — not deleted; B4 deletes only the legacy highlight
    /// cache (`visible_spans` etc.). See architecture/display-line.md.
    pub(crate) display_matrix: Option<Arc<DisplayMatrix>>,
    /// CV.4: this pane's soft-wrap column width from the host's
    /// **live** published geometry
    /// ([`lattice_host::render_state::CellsRenderState::wrap_width_for_pane`]),
    /// or `0` when the pane does not wrap.
    ///
    /// Authoritative over the matrices' stamped `wrap_width`, which the
    /// cells worker writes asynchronously: reading the stamp first made
    /// this element paint unwrapped for as long as the worker lagged.
    /// The TUI peer computes the equivalent from its pane rect at paint
    /// time; this is the same number, derived from the same two
    /// published inputs the worker will stamp from.
    pub(crate) wrap_width_live: u32,
    /// T.5.b (theme-system): the resolved theme table + builtin
    /// element ids the display-line path resolves `DisplayRun`
    /// syntax-style tags through (`display_line_to_text_runs` →
    /// `resolve_syntax_style`). Replaces the `host_theme.syntax_style`
    /// read; populated in `window.rs` from the render-state's
    /// `resolved_theme` / `theme_ids` (T.4) — the same locals the
    /// editor element already binds.
    pub(crate) resolved_theme: std::sync::Arc<lattice_host::ui::theme::ResolvedTheme>,
    pub(crate) theme_ids: lattice_host::ui::theme::BuiltinElementIds,
    /// S4.final.b (2026-05-27): per-window glyph-id cache.
    /// `EditorElement::paint`'s body loop uses
    /// `crate::paint_cells::paint_cells_row` (which consumes
    /// this resolver) to emit per-cell `paint_glyph` calls — the
    /// DEFAULT active-pane glyph path (S4.final.f; the old
    /// `LATTICE_PAINT_CELLS` env-gate is now a no-op,
    /// `paint_cells.rs`). The `ShapedLine::paint` path is the
    /// fallback (inactive / folded / ligatures-on). Always populated from
    /// `EditorView.glyph_resolver` so the cache survives across
    /// paints + across panes within the same window. Mutex
    /// because the resolve path mutates the cache on miss and
    /// `EditorElement::paint` takes `&self`.
    pub(crate) glyph_resolver: Arc<std::sync::Mutex<GlyphResolver>>,
}

/// Per-frame layout state. Slice X3.full.2 holds nothing.
/// Decoded pixels for media blocks, ready to upload.
///
/// Populated off the UI thread by the media worker; read (never written) by
/// `paint`. An empty map is the normal state for every buffer without images
/// and costs one pointer chase to establish.
///
/// Keyed by [`MediaSource`](lattice_cells::MediaSource), so two pages
/// of one PDF are two entries, and **bounded by bytes** (`media.cache-mb`).
/// It used to hold every decoded picture for the session, which a PDF would
/// turn into gigabytes. Past the budget, what was drawn least recently goes,
/// and its claim with it, so it is decoded again if it scrolls back. What was
/// drawn in this frame or the last is never evicted: a budget smaller than a
/// screenful is exceeded rather than made to flicker.
///
/// `pub` for the `media_pixels` bench; outside `bench-internals`
/// the module is crate-private, so it reaches no further than before.
#[derive(Default)]
pub struct MediaPixels {
    /// Interior mutability because the two sides run on different threads:
    /// `paint` reads on the UI thread every frame, a background decode writes
    /// when it finishes. A `Mutex` rather than RCU because the map is small
    /// and the lock is held for a hash lookup or an insert.
    inner: std::sync::Mutex<MediaPixelsInner>,
}

/// One decoded raster and what the budget needs to know about it.
struct MediaEntry {
    image: Arc<gpui::RenderImage>,
    bytes: usize,
    /// The box, in logical pixels, it was decoded for. A block that has
    /// since changed size (the pane was resized), or a page drawn ahead into
    /// a neighbour's box that is not its own, is decoded again, with this one
    /// drawn meanwhile.
    target: (u32, u32),
    /// The file's revision it was decoded from ([`MediaBlock::revision`](lattice_cells::MediaBlock::revision)). A
    /// block naming another revision is decoded again, with this one drawn
    /// meanwhile, exactly as for a size change.
    revision: u64,
    /// The frame it was last drawn in (see [`MediaPixels::begin_frame`]).
    drawn: u64,
}

#[derive(Default)]
struct MediaPixelsInner {
    ready: std::collections::HashMap<lattice_cells::MediaSource, MediaEntry>,
    /// Decodes in flight, so a block visible for 200 frames spawns ONE task
    /// rather than 200, each with the file revision it was claimed for. It
    /// also retains sources that FAILED, which is what stops a missing file
    /// being retried on every frame forever. A landed decode leaves it, so a
    /// later size change can claim again, and a failure is retried only
    /// when the file changes, which is when it might now succeed.
    dispatched: std::collections::HashMap<lattice_cells::MediaSource, u64>,
    /// Sum of `ready`'s `bytes`.
    bytes: usize,
    /// The byte budget; 0 is "not yet configured" and means the default.
    budget: usize,
    /// Bumped once per frame that draws media.
    frame: u64,
}

/// `media.cache-mb`'s default, for a `MediaPixels` nobody configured (tests).
const DEFAULT_MEDIA_BUDGET: usize = 256 * 1024 * 1024;

impl MediaPixels {
    /// Pixels for `block`, if they have been decoded. Never loads. Marks the
    /// entry drawn this frame, which is what protects it from eviction.
    pub fn get(&self, block: &lattice_cells::MediaBlockRef) -> Option<Arc<gpui::RenderImage>> {
        let mut inner = self.inner.lock().ok()?;
        let frame = inner.frame;
        let entry = inner.ready.get_mut(&block.source)?;
        entry.drawn = frame;
        Some(Arc::clone(&entry.image))
    }

    /// Start a frame. Called once from prepaint, before any `get`.
    pub fn begin_frame(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.frame += 1;
        }
    }

    /// Set the byte budget (`media.cache-mb`), evicting at once if it shrank.
    pub fn set_budget(&self, bytes: usize) {
        if let Ok(mut inner) = self.inner.lock()
            && inner.budget != bytes
        {
            inner.budget = bytes;
            inner.evict(None);
        }
    }

    /// Claim the right to decode `source` at file `revision` into a `target`
    /// box in logical pixels, or `false` if a decode of that revision is in
    /// flight or has failed, or one has already landed in that box at that
    /// revision.
    ///
    /// Called from prepaint, on the UI thread, so it does nothing but a hash
    /// lookup — the decode itself is spawned by the caller.
    pub fn claim(
        &self,
        source: &lattice_cells::MediaSource,
        target: (u32, u32),
        revision: u64,
    ) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        if inner.dispatched.get(source) == Some(&revision)
            || inner
                .ready
                .get(source)
                .is_some_and(|e| e.target == target && e.revision == revision)
        {
            return false;
        }
        inner.dispatched.insert(source.clone(), revision);
        true
    }

    /// Record a finished decode, replacing any earlier one for the same
    /// source (a page's sharp pass replaces its soft one). Called from the
    /// landing, never from paint.
    pub fn insert(
        &self,
        source: lattice_cells::MediaSource,
        image: Arc<gpui::RenderImage>,
        bytes: usize,
        target: (u32, u32),
        revision: u64,
    ) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        // Only this decode's own claim: one for a newer revision, made while
        // this was in flight, stays in flight.
        if inner.dispatched.get(&source) == Some(&revision) {
            inner.dispatched.remove(&source);
        }
        // Drawn "now", so a page that lands while on screen is not the first
        // thing evicted to make room for itself.
        let drawn = inner.frame;
        if let Some(old) = inner.ready.insert(
            source.clone(),
            MediaEntry {
                image,
                bytes,
                target,
                revision,
                drawn,
            },
        ) {
            inner.bytes -= old.bytes;
        }
        inner.bytes += bytes;
        inner.evict(Some(&source));
    }

    /// Bytes held. For tests and diagnostics.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.inner.lock().map(|i| i.bytes).unwrap_or(0)
    }
}

impl MediaPixelsInner {
    /// Drop least-recently-drawn entries until within budget, sparing
    /// `keep` and anything drawn this frame or the last.
    fn evict(&mut self, keep: Option<&lattice_cells::MediaSource>) {
        let budget = if self.budget == 0 {
            DEFAULT_MEDIA_BUDGET
        } else {
            self.budget
        };
        while self.bytes > budget {
            let protected_from = self.frame.saturating_sub(1);
            let victim = self
                .ready
                .iter()
                .filter(|(k, e)| Some(*k) != keep && e.drawn < protected_from)
                .min_by_key(|(_, e)| e.drawn)
                .map(|(k, _)| k.clone());
            let Some(victim) = victim else {
                // Everything left is on screen: over budget, by design.
                break;
            };
            if let Some(e) = self.ready.remove(&victim) {
                self.bytes -= e.bytes;
            }
            self.dispatched.remove(&victim);
        }
    }
}

pub(crate) struct EditorElementLayoutState;

/// F.2/F.3 (Thread F): a display row whose columns are NOT uniformly the
/// base font size — one or more contiguous column runs render at a larger
/// scale, all sharing ONE baseline (the emacs markdown-heading model: the
/// `#`/`##` markers stay base-size, the title scales). F.2 introduced this
/// for headings as a fixed 2-piece split; F.3 generalizes it to N pieces
/// so **virtual rows** (the dashboard branding wordmark) get the same
/// per-token scaling.
///
/// A heading is the 2-piece case `[base markers][scaled title]`; a
/// branding row is `[base mark blocks][base gap][scaled wordmark]`; any
/// `VirtualRow::scales` pattern maps to its coalesced runs. `None` for
/// ordinary uniform rows (the untouched fast path).
///
/// Both paint paths read this: the active cell path paints each piece's
/// column range at its scaled advance sharing one baseline; the fallback
/// (inactive / folded / virtual-row) path paints each piece's pre-shaped
/// line side by side. A `ScaledLine` always holds ≥ 1 piece and at least
/// one piece with `scale > 1.0` (a fully-base row is the `None` fast path).
struct ScaledLine {
    /// Pieces in column order, contiguous, covering the whole row.
    pieces: Vec<ScaledPiece>,
    /// The tallest piece scale — the row's height multiplier
    /// (`row_scale`) and the shared-baseline ascent factor.
    max_scale: f32,
}

/// One contiguous run of display columns at a single scale within a
/// [`ScaledLine`].
struct ScaledPiece {
    /// First display column of this piece.
    start_col: u32,
    /// Number of display columns the piece spans.
    cols: u32,
    /// Font scale (`1.0` = base). Shaped at `font_size * scale`.
    scale: f32,
    /// The piece's text shaped at `font_size * scale` — fallback path.
    shaped: ShapedLine,
}

impl ScaledLine {
    /// The piece containing display column `col`, if any.
    fn piece_at(&self, col: u32) -> Option<&ScaledPiece> {
        self.pieces
            .iter()
            .find(|p| col >= p.start_col && col < p.start_col + p.cols)
    }

    /// The font scale at display column `col` (`1.0` past the last piece).
    fn scale_at(&self, col: u32) -> f32 {
        self.piece_at(col).map(|p| p.scale).unwrap_or(1.0)
    }

    /// The x offset (in `advance` units, from the row's text origin) of
    /// display column `col`, summing each preceding piece's scaled
    /// advance plus the partial advance within the piece holding `col`.
    /// `col` at/after the row end returns the full scaled width.
    fn x_offset(&self, col: u32, advance: Pixels) -> Pixels {
        self.column_scale().x_offset(col, advance)
    }

    /// MO.2: the piece layout without the shaped glyphs.
    ///
    /// A click handler needs the geometry and outlives the frame, but a
    /// `ShapedLine` is neither cheap to clone nor meaningful once the
    /// frame is gone. This is the part that answers "where is column N",
    /// and `x_offset` above now goes through it too — so the caret and a
    /// click cannot be placed by two different walks.
    fn column_scale(&self) -> ColumnScale {
        ColumnScale {
            pieces: self
                .pieces
                .iter()
                .map(|p| (p.start_col, p.cols, p.scale))
                .collect(),
        }
    }
}

/// `(start_col, cols, scale)` per piece — [`ScaledLine`] minus its
/// glyphs. See [`ScaledLine::column_scale`].
#[derive(Clone, Default)]
pub(crate) struct ColumnScale {
    pieces: Vec<(u32, u32, f32)>,
}

impl ColumnScale {
    fn x_offset(&self, col: u32, advance: Pixels) -> Pixels {
        let mut x = Pixels::ZERO;
        for (start_col, cols, scale) in &self.pieces {
            let end = start_col + cols;
            if col >= end {
                x += advance * *scale * (*cols as f32);
            } else {
                x += advance * *scale * (col.saturating_sub(*start_col) as f32);
                return x;
            }
        }
        x
    }

    fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }
}

/// State produced in `prepaint`, consumed by `paint`.
pub(crate) struct EditorElementPrepaintState {
    /// One `ShapedLine` per visible doc row (top-of-viewport
    /// first).
    shaped_text: Vec<ShapedLine>,
    /// One `ShapedLine` per visible doc row for the gutter (fold
    /// marker + severity sign + line number). Length matches
    /// `shaped_text`. Empty when `self.gutter` was empty.
    shaped_gutter: Vec<ShapedLine>,
    /// Pre-shaped cursor char for block cursors (re-stamped on top
    /// of the cursor quad in `cursor_foreground`). `None` for
    /// bar/underline cursors or when cursor is off-screen.
    shaped_cursor_char: Option<ShapedLine>,
    /// Cursor (char_column, row_in_viewport). `None` when cursor
    /// is `None` or off-screen.
    cursor_layout: Option<(u32, u32)>,
    /// Pixel height per shaped line.
    line_height: Pixels,
    /// Pixel width per monospace glyph (`font_size * 0.6`).
    glyph_advance: Pixels,
    /// Pixel width of the gutter column. Text + cursor anchor at
    /// `bounds.origin.x + gutter_width_px`.
    gutter_width_px: Pixels,
    /// Per-visible-row (absolute_buffer_line_idx, line_text_clone).
    /// Slice X3.full.3 reads this in `paint` to convert decoration
    /// byte ranges → char columns for `paint_quad` placement,
    /// without re-splitting `self.text` on the hot path.
    /// One entry per row; length matches `shaped_text`.
    row_meta: Vec<(u32, String)>,
    /// W.5 (soft-wrap): per-display-row wrap-segment index. `0` for
    /// the first display row of a source line (and for every row when
    /// wrapping is off); `1, 2, …` for continuation rows. `paint`
    /// reads this with `wrap_width` to paint the cell sub-slice
    /// (`CellRow::segment(seg, wrap_width)`) for the active pane.
    /// Length matches `shaped_text`.
    row_segment: Vec<u32>,
    /// Per-visible-row inlay-hint metadata (slice X3.full.4).
    /// Each row carries a sorted `Vec<(orig_byte, char_width)>`:
    /// orig_byte is the utf-8 byte offset INTO THE ORIGINAL LINE
    /// where the hint was inserted; char_width is the number of
    /// chars the inlay text occupies in the spliced combined line.
    /// Used by `byte_to_combined_col` to remap cursor + decoration
    /// byte coordinates onto the post-splice column space (so the
    /// cursor block stays under the right glyph, etc.). Empty
    /// vector when the row has no inlays. Length matches
    /// `shaped_text`.
    ///
    /// Currently only read inside `prepaint` (cursor + diagnostic +
    /// overlay segments all derive their column-remap from these
    /// offsets and pre-bake the final column tuples). The field is
    /// preserved on the prepaint state so future per-row read paths
    /// (e.g. hover-on-inlay, click-to-jump) can access it without
    /// changing the struct shape.
    #[allow(dead_code)]
    inlay_offsets_per_row: Vec<RowCoords>,
    /// Per-visible-row diagnostic underline segments (slice
    /// X3.full.4). Each entry is `(col_start, col_end_exclusive,
    /// color)` in combined-column space (after inlay splicing).
    /// Pre-computed in `prepaint` so `paint` is a simple walk +
    /// `paint_quad`. Length matches `shaped_text`.
    diagnostic_segments_per_row: Vec<Vec<(u32, u32, u32)>>,
    /// Per-visible-row overlay quads (perf-plan slice E.1). Each
    /// entry is `(col_start, col_end_exclusive, color)` in
    /// combined-column space — same shape as
    /// `diagnostic_segments_per_row`. Built in `prepaint` by
    /// walking the five overlay layers in fixed precedence
    /// (doc_highlights → all_matches → current_match → visual →
    /// substitute) so `paint` is a single allocation-free quad
    /// emit per row. `paint_quad` overwrites (no blending in gpui
    /// 0.2.2), so later quads in each row's `Vec` win visually —
    /// preserving the layering order the previous per-row × per-
    /// layer loop encoded. Inactive panes only carry doc-highlight
    /// quads (the other layers are active-pane state). Length
    /// matches `shaped_text`.
    overlay_quads_per_row: Vec<Vec<(u32, u32, u32)>>,
    /// S4.final.b (2026-05-27): the body font as captured in
    /// `prepaint` (from `window.text_style().font()`). Re-used
    /// by `paint_cells_row` for the resolve path's `layout_line`
    /// run; identical to the font `shape_line` was called with
    /// so cache keys line up across paths.
    font: gpui::Font,
    /// S4.final.b (2026-05-27): the body font size (`Pixels`) as
    /// captured in `prepaint`. Passed straight to
    /// `Window::paint_glyph` and to the resolver's
    /// `layout_line` call.
    font_size: Pixels,
    /// S4.final.b (2026-05-27): the typographic ascent of the
    /// body font at `font_size`. `Window::paint_glyph` takes
    /// its origin as the *baseline*; `paint_cells_row` derives
    /// the baseline from `line_y + text_ascent`.
    text_ascent: Pixels,
    /// W.5 (soft-wrap): the active matrix's wrap column width (`0`
    /// when wrapping is off / inactive pane / no matrix). `paint`
    /// uses it with `row_segment[i]` to slice the cell row
    /// (`CellRow::segment`) so each display row paints only its
    /// segment's columns. Read once from `display_matrix` /
    /// `cell_matrix` so the renderer and the host scroll model
    /// (which counts `segment_count`) agree on segment geometry.
    wrap_width: u32,
    /// F.2 (Thread F): per-display-row font-size / row-height multiplier
    /// (`syntax.heading.N` → `scale`; `1.0` for body + virtual rows).
    /// Length matches `shaped_text`. `paint` cumulative-sums it into
    /// per-row tops (variable row height) and scales the per-row glyph
    /// advance + font metrics, so a heading renders bigger AND wider on
    /// GPUI. The TUI peer has no analogue (a cell grid cannot vary font
    /// size); it degrades to the resolved bold/weight/underline.
    row_scale: Vec<f32>,
    /// F.2 (Thread F): per-row heading split (base marker prefix + scaled
    /// title). `Some` only for scaled heading rows; `None` for ordinary
    /// rows (1:1 with `shaped_text`). Drives the title-only scaling in
    /// both paint paths so the leading `#` markers stay base-size.
    row_split: Vec<Option<ScaledLine>>,
    /// L4a.3 (lsp-architecture.md §15): the inline cursor-line
    /// diagnostic summary, pre-shaped, as `(viewport_row, shaped)`.
    /// `Some` only when `self.inline_diag_summary` is set and its line
    /// is a visible row, as `(row, end_col, shaped)`. `end_col` is the
    /// source line's TRUE painted column count (source + inlay cells)
    /// from the cell matrix — the same width the cursor uses at EOL —
    /// when wrap is off; `None` for wrapped rows (paint falls back to
    /// the row's shaped width, which is segment-local). `paint` puts
    /// the summary at `text_origin_x + advance*end_col` (or the shaped
    /// width). Using the cell column count avoids landing mid-line when
    /// the cell + combined column models differ (inlay edge cases).
    inline_diag_overlay: Option<(usize, Option<u32>, ShapedLine)>,
    /// The ` ⋯ N lines` trailers for collapsed head rows, one per
    /// visible closed fold: `(row, end_col, shaped)` with the same
    /// meaning as [`Self::inline_diag_overlay`]. Painted past the
    /// row's advance so the trailer never joins the column model.
    fold_summary_overlays: Vec<(usize, u32, ShapedLine)>,
    /// The suggestion drawn at the cursor, if one shows on a visible row.
    ghost: Option<GhostSplit>,
    /// DB.4-gpui: the parsed dashboard branding composition, if the
    /// viewport holds a `BrandingBlock` virtual-row group. `paint` draws
    /// it as a 2-D composition (quad mark + shaped wordmark) over the
    /// blanked branding rows. `None` for every non-dashboard buffer.
    branding: Option<BrandingPaint>,
    /// Media blocks whose rows fall in this viewport, as
    /// `(first_display_row, row_count, descriptor)`. `paint` draws each
    /// one's pixels over the blanked rows; the rows themselves carry the alt
    /// text, which is what the TUI paints and what this peer falls back to
    /// while a decode is in flight.
    media: Vec<MediaPaint>,
}

/// One media block located in the current viewport.
struct MediaPaint {
    /// Display-row index of the block's first row (its `y` = `row_top`).
    first_row: usize,
    /// Rows in the group — the vertical box the image is drawn into.
    row_count: usize,
    block: lattice_cells::MediaBlockRef,
}

/// DB.4-gpui: the dashboard branding composition, parsed from a
/// `VirtualRowKind::BrandingBlock` row group's cells and laid out by the
/// GPUI peer as a 2-D image the flat cell grid can't express — the mark
/// as crisp square quads (corner cuts preserved), the "Lattice" wordmark
/// shaped large and vertically centred beside it. The TUI peer paints the
/// same rows as cells (its terminal-art treatment); this struct is
/// GPUI-only. Tunable geometry lives in `paint` (tile size, gap, wordmark
/// scale) so the look can be dialled in-app.
struct BrandingPaint {
    /// Display-row index of the first branding row (its `y` = `row_top`).
    first_row: usize,
    /// Number of branding rows in the group (defines the vertical box).
    row_count: usize,
    /// Mark grid extent (rows × cols), for square-tile layout.
    mark_rows: u32,
    mark_cols: u32,
    /// Each mark block as `(local_row, col, rgb)` — logo blue or cursor
    /// amber, straight from the cell fg. Absent grid cells (the cut
    /// corners) simply have no tile, so the negative space is preserved.
    tiles: Vec<(u32, u32, u32)>,
    /// The wordmark + tagline + version as `(text, rgb)`, parsed from the
    /// row group. The version is shaped at base font size (not 3.7x).
    wordmark: (String, u32),
    tagline: (String, u32),
    version: (String, u32),
}

/// The full-block glyph the branding provider uses for a mark cell (both
/// the logo bracket and the amber cursor bar). GPUI turns each such cell
/// into a square quad.
const BRANDING_MARK_GLYPH: u32 = 0x2588; // █

impl EditorElement {
    /// Start a background decode for any visible block that has no
    /// pixels yet, so the image appears WITHOUT the user pressing anything.
    ///
    /// Called from prepaint, on the UI thread, and does no I/O itself: a hash
    /// lookup per visible block, then `spawn` onto GPUI's background executor
    /// for the ones that need it. `claim` makes the dispatch idempotent, so a
    /// block visible for two hundred frames starts one task rather than two
    /// hundred — and a path that FAILED stays claimed, which is what stops a
    /// missing file being retried on every frame forever.
    ///
    /// The completion writes into `MediaPixels` and calls `refresh`, which is
    /// the "reaches the screen without a keypress" half. Without that the
    /// image would sit decoded and invisible until the user happened to type,
    /// which is the exact bug shape `boot-composition.md` §3 exists to
    /// prevent.
    fn dispatch_media_decodes(
        &self,
        paints: &[MediaPaint],
        font_size: Pixels,
        scale_factor: f32,
        cx: &mut App,
    ) {
        self.media_pixels.begin_frame();
        let line_px = f32::from(font_size) * 1.3;
        for m in paints {
            // Decode to the size the block will actually draw at. `height_lh`
            // is `Some` here — unresolved blocks are never collected into a
            // paint — so this is not a guess.
            let target_h = (m.block.height_lh.unwrap_or(1.0) * line_px).max(1.0) as u32;
            let revision = m.block.revision;
            match &m.block.source {
                lattice_cells::MediaSource::Path(path) => {
                    // Width bound is generous: `block_geometry` already fitted
                    // the height to the pane, and `decode` preserves aspect
                    // ratio, so the height is the binding constraint.
                    let target = (target_h.saturating_mul(8).max(1), target_h);
                    if !self.media_pixels.claim(&m.block.source, target, revision) {
                        continue;
                    }
                    self.spawn_picture_decode(
                        m.block.source.clone(),
                        path.clone(),
                        target,
                        revision,
                        cx,
                    );
                }
                lattice_cells::MediaSource::PdfPage { path, page } => {
                    // The block's box: its height, and the width its page's
                    // aspect gives it. A page is drawn AT this size (it is
                    // vector), so it is the box, not a bound.
                    let (iw, ih) = m.block.intrinsic.unwrap_or((1, 1));
                    let target_w = ((target_h as f32) * iw as f32 / ih.max(1) as f32)
                        .round()
                        .max(1.0) as u32;
                    // This page, then the one after and the one before
                    // (`pdf-mode.md` §3: the viewport plus one either side), so a
                    // page turn lands on a page that is already drawn. The
                    // neighbours borrow this page's box: pages of one
                    // document are almost always one size, and one that is
                    // not is redrawn at its own when it comes into view,
                    // since its box is then a different claim.
                    // Page `n+1` past the end fails its render once and stays
                    // claimed, which is the end of it.
                    let neighbours = [Some(*page), page.checked_add(1), page.checked_sub(1)];
                    for p in neighbours.into_iter().flatten() {
                        let source = lattice_cells::MediaSource::PdfPage {
                            path: path.clone(),
                            page: p,
                        };
                        if !self
                            .media_pixels
                            .claim(&source, (target_w, target_h), revision)
                        {
                            continue;
                        }
                        self.spawn_page_render(
                            source,
                            (target_w, target_h),
                            revision,
                            scale_factor,
                            cx,
                        );
                    }
                }
            }
        }
    }

    /// Decode one picture off the UI thread and land it.
    fn spawn_picture_decode(
        &self,
        source: lattice_cells::MediaSource,
        path: std::path::PathBuf,
        target: (u32, u32),
        revision: u64,
        cx: &mut App,
    ) {
        let pixels = self.media_pixels.clone();
        cx.spawn(async move |cx: &mut gpui::AsyncApp| {
            // The decode itself runs on the BACKGROUND executor — this is
            // the one call in the whole feature that must not happen on
            // the UI thread.
            let decoded = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move {
                        lattice_media::decode(
                            &path,
                            target,
                            lattice_media::PixelFormat::BgraPremultiplied8,
                        )
                        .and_then(upload_ready)
                    }
                })
                .await;
            match decoded {
                Ok(ready) => land_media(&pixels, source, ready, target, revision, cx),
                Err(err) => {
                    // Logged once: `claim` keeps the source claimed on
                    // failure, so a missing file is not retried every
                    // frame forever. The alt text stands in.
                    tracing::debug!(%err, path = %path.display(),
                        "inline media unavailable; alt text stands in");
                }
            }
        })
        .detach();
    }

    /// Render one PDF page off the UI thread, in two passes.
    ///
    /// The first pass draws at the block's size in logical pixels and lands
    /// at once, so a slow page (up to 330 ms measured for a dense figure at 2×)
    /// shows soft rather than late. The second draws at the display's scale
    /// and replaces it. On a 1× display there is no second pass.
    fn spawn_page_render(
        &self,
        source: lattice_cells::MediaSource,
        target: (u32, u32),
        revision: u64,
        scale_factor: f32,
        cx: &mut App,
    ) {
        let lattice_cells::MediaSource::PdfPage { path, page } = &source else {
            return;
        };
        let (path, page) = (path.clone(), *page);
        let pixels = self.media_pixels.clone();
        let sharp = (scale_factor > 1.01).then(|| {
            (
                (target.0 as f32 * scale_factor).round() as u32,
                (target.1 as f32 * scale_factor).round() as u32,
            )
        });
        cx.spawn(async move |cx: &mut gpui::AsyncApp| {
            for (pass, size) in std::iter::once(target).chain(sharp).enumerate() {
                let started = std::time::Instant::now();
                let rendered = cx
                    .background_executor()
                    .spawn({
                        let path = path.clone();
                        async move {
                            lattice_media::render_pdf_page(
                                &path,
                                page,
                                size,
                                lattice_media::PixelFormat::BgraPremultiplied8,
                            )
                            .and_then(upload_ready)
                        }
                    })
                    .await;
                match rendered {
                    Ok(ready) => {
                        tracing::debug!(
                            page,
                            pass,
                            width = ready.width,
                            height = ready.height,
                            ms = started.elapsed().as_secs_f32() * 1000.0,
                            "PDF page rendered"
                        );
                        land_media(&pixels, source.clone(), ready, target, revision, cx);
                    }
                    Err(err) => {
                        // Once, as for a picture: the source stays claimed. A
                        // page past the end lands here too, for the
                        // look-ahead past the last page.
                        if pass == 0 {
                            tracing::debug!(%err, page, path = %path.display(),
                                "PDF page unavailable; alt text stands in");
                        }
                        return;
                    }
                }
            }
        })
        .detach();
    }
}

/// Decoded pixels as gpui draws them, with what the cache budget counts.
struct UploadReady {
    image: Arc<gpui::RenderImage>,
    bytes: usize,
    width: u32,
    height: u32,
}

/// Wrap decoded pixels for gpui. On the background executor, with the
/// decode: it copies every pixel, which is O(the page) and so no work for
/// the UI thread. A buffer the wrong length for its size (a decoder bug)
/// is an error, not a picture.
fn upload_ready(
    img: lattice_media::DecodedImage,
) -> Result<UploadReady, lattice_media::MediaError> {
    let bytes = img.rgba.len();
    let raster =
        image::RgbaImage::from_raw(img.width, img.height, img.rgba.to_vec()).ok_or_else(|| {
            lattice_media::MediaError::Undecodable(format!(
                "{} bytes for a {}x{} image",
                bytes, img.width, img.height
            ))
        })?;
    Ok(UploadReady {
        image: Arc::new(gpui::RenderImage::new(vec![image::Frame::new(raster)])),
        bytes,
        width: img.width,
        height: img.height,
    })
}

/// Put upload-ready pixels into the cache, then ask for a frame: the half
/// that makes media appear WITHOUT a keypress (`boot-composition.md` §3).
fn land_media(
    pixels: &MediaPixels,
    source: lattice_cells::MediaSource,
    ready: UploadReady,
    target: (u32, u32),
    revision: u64,
    cx: &mut gpui::AsyncApp,
) {
    pixels.insert(source, ready.image, ready.bytes, target, revision);
    let _ = cx.update(|cx| cx.refresh_windows());
}

/// Coalesce this frame's MediaBlock rows into one entry per block.
///
/// Rows arrive in display order, so a run of consecutive display rows sharing
/// the same descriptor is one block. A block partly scrolled off the top
/// still produces an entry — `first_row` is simply the first row still
/// visible, and `paint` clips to the pane — so an image does not vanish the
/// moment its top edge leaves the viewport.
fn build_media_paints(rows: &[(usize, lattice_cells::MediaBlockRef)]) -> Vec<MediaPaint> {
    let mut out: Vec<MediaPaint> = Vec::new();
    for (row, block) in rows {
        match out.last_mut() {
            // Same block, adjacent row ⇒ extend the run.
            Some(last)
                if std::sync::Arc::ptr_eq(&last.block, block)
                    && last.first_row + last.row_count == *row =>
            {
                last.row_count += 1;
            }
            _ => out.push(MediaPaint {
                first_row: *row,
                row_count: 1,
                block: block.clone(),
            }),
        }
    }
    out
}

/// DB.4-gpui: parse a `BrandingBlock` row group (each entry is
/// `(display_row_index, cells)`) into a [`BrandingPaint`]. Block-glyph
/// cells become mark tiles (keyed by their fg colour); the remaining
/// printable cells accumulate per row into the wordmark (first text row)
/// and tagline (second). Returns `None` if there are no mark tiles.
fn build_branding_paint(
    rows: &[(usize, std::sync::Arc<[lattice_cells::Cell]>)],
) -> Option<BrandingPaint> {
    let first_row = rows.first()?.0;
    let mut tiles: Vec<(u32, u32, u32)> = Vec::new();
    // Text segments keyed by (row_index, segment_index) — a segment
    // covers a run of printable cells with the same FG colour. Color
    // changes (e.g. the brand-blue wordmark → default-fg version) produce
    // adjacent segments rather than one merged string, so each one
    // retains its own theme-resolved colour.
    let mut segments: Vec<(usize, String, u32)> = Vec::new();
    for (gi, (_, cells)) in rows.iter().enumerate() {
        let mut seg_text = String::new();
        let mut seg_color = 0u32;
        for (col, cell) in cells.iter().enumerate() {
            if cell.codepoint == BRANDING_MARK_GLYPH {
                tiles.push((gi as u32, col as u32, cell.fg));
            } else if let Some(ch) = char::from_u32(cell.codepoint) {
                if ch == ' ' {
                    if !seg_text.is_empty() {
                        seg_text.push(' ');
                    }
                } else if !ch.is_control() {
                    // Colour changed from the current segment?  Finalise
                    // the old segment and start a new one with the new
                    // colour so each themed run stays distinct.
                    if seg_color != cell.fg && !seg_text.is_empty() && seg_color != 0 {
                        let trimmed = seg_text.trim_end().to_string();
                        if !trimmed.is_empty() {
                            segments.push((gi, trimmed, seg_color));
                        }
                        seg_text.clear();
                        seg_color = cell.fg;
                    }
                    if seg_color == 0 && cell.fg != 0 {
                        seg_color = cell.fg;
                    }
                    seg_text.push(ch);
                }
            }
        }
        let trimmed = seg_text.trim_end();
        if !trimmed.is_empty() {
            segments.push((gi, trimmed.to_string(), seg_color));
        }
    }
    if tiles.is_empty() {
        return None;
    }

    // DB.4-tui-double: the TUI dashboard mark doubles its column count
    // (10 vs 5 logical) to compensate for the terminal cell aspect ratio
    // (~2:1 height:width). The GPUI peer renders with square tiles, so
    // halve the column resolution — keep only even columns and divide by
    // 2 — to restore the logical 5×6 proportion. A width >= 8 cols is
    // well beyond the original 5-col mark, so it serves as the detector.
    if tiles.iter().any(|t| t.1 >= 8) {
        tiles.retain(|t| t.1 % 2 == 0);
        for t in tiles.iter_mut() {
            t.1 /= 2;
        }
    }

    let min_row = tiles.iter().map(|t| t.0).min().unwrap_or(0);
    let max_row = tiles.iter().map(|t| t.0).max().unwrap_or(0);
    let max_col = tiles.iter().map(|t| t.1).max().unwrap_or(0);
    for t in tiles.iter_mut() {
        t.0 -= min_row;
    }
    // Segments are already in row-then-column order (produced by the
    // cell scan above). Wordmark = first segment; version = second
    // segment on the same row (if any); tagline = first segment on the
    // next row (if any).
    let wordmark = segments
        .first()
        .map(|s| (s.1.clone(), s.2))
        .unwrap_or_default();
    let first_seg_row = segments.first().map(|s| s.0);
    let version = first_seg_row
        .and_then(|row| segments.get(1).filter(|s| s.0 == row))
        .map(|s| (s.1.clone(), s.2))
        .unwrap_or_default();
    let tagline = first_seg_row
        .and_then(|row| segments.iter().find(|s| s.0 != row))
        .map(|s| (s.1.clone(), s.2))
        .unwrap_or_default();
    Some(BrandingPaint {
        first_row,
        row_count: rows.len(),
        mark_rows: max_row - min_row + 1,
        mark_cols: max_col + 1,
        tiles,
        wordmark,
        tagline,
        version,
    })
}

impl IntoElement for EditorElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = EditorElementLayoutState;
    type PrepaintState = EditorElementPrepaintState;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name(SharedString::from(format!(
            "lattice-editor-pane-{}",
            self.pane_idx
        ))))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = Style {
            flex_grow: 1.0,
            size: gpui::Size {
                width: Length::Definite(DefiniteLength::Fraction(1.0)),
                height: Length::Definite(DefiniteLength::Fraction(1.0)),
            },
            ..Style::default()
        };
        let layout_id = window.request_layout(style, [], cx);
        (layout_id, EditorElementLayoutState)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let raw_lines: Vec<&str> = self.text.split('\n').collect();

        let text_style = window.text_style();
        let mut font = text_style.font();
        if !self.theme.ligatures {
            font.features = FontFeatures::disable_ligatures();
        }
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height: Pixels = font_size * 1.3;
        // S4.final.b (2026-05-27): typographic ascent of the
        // body font at `font_size`. `Window::paint_glyph`
        // expects its origin to be the *baseline*; paint_cells
        // derives the per-row baseline as `line_y + text_ascent`.
        // Computed once here (LineLayoutCache caches the
        // FontMetrics lookup behind it) and stashed on the
        // prepaint state.
        let text_ascent: Pixels = {
            let font_id = window.text_system().resolve_font(&font);
            window.text_system().ascent(font_id, font_size)
        };
        // Measure the actual advance width of one monospace cell by
        // shaping a reference character. GPUI's LineLayoutCache
        // memoises the result, so this shape call costs one hash
        // lookup after the first frame. Fallback to the 0.6
        // approximation if shaping fails (shouldn't happen for any
        // real font, but keeps the renderer non-panicking).
        let glyph_advance: Pixels = {
            let ref_run = TextRun {
                len: 1,
                font: font.clone(),
                color: gpui::Rgba::default().into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(SharedString::from("M"), font_size, &[ref_run], None)
                .width
        };
        let gutter_chars: usize = self.content_left_pad as usize
            + if self.gutter.is_empty() {
                0
            } else {
                // PU.1b-1a: the leading `2` is the severity + diff sign
                // cells — dropped when `signcolumn=no` so the px width
                // tracks `format_gutter_text`'s gated output.
                //
                // The trailing `3` is the separator space after the digits
                // (1) + the fold-marker cell (1) + the trailing gap after the
                // glyph (1) — the `… 99 ▸ code` layout. This MUST match
                // `format_gutter_text`'s full width (`{sev}{diff}{num:>width$}
                // {fold} ` = sign + digits + 3) and the virtual-row
                // reservation (`gutter_width + 3 + sign_cells`). If it
                // undercounts, the code's first column lands inside the
                // gutter and the line number runs flush against the code.
                // 2026-08-16: `+ 1` is the LEADING pad. The TUI's
                // `gutter_width` is `digits + 1 + trailing`, and the host
                // reserves the same through `cells_worker::gutter_cols`;
                // this peer had `digits + trailing` and so painted a
                // gutter one column narrower than the other two. It was
                // self-consistent while the host under-reserved by the
                // same column, and stopped being so the moment the host
                // was corrected — GPUI would have wrapped one column
                // narrower than its own body. `gutter_cols_matches_the_
                // gpui_gutter` pins all three together now.
                // The leading pad exists only alongside the digits —
                // `gutter_width` is 0 exactly when `number` is off, which
                // is the same gate the TUI and `gutter_cols` use.
                gutter_cells(self.gutter_width, self.sign_column)
            };
        let gutter_width_px: Pixels = glyph_advance * (gutter_chars as f32);

        let row_capacity = self.gutter.len().max(self.viewport_height as usize);
        let mut shaped_text = Vec::with_capacity(row_capacity);
        let mut shaped_gutter = Vec::with_capacity(self.gutter.len());
        let mut row_meta: Vec<(u32, String)> = Vec::with_capacity(row_capacity);
        // W.5 (soft-wrap): per-display-row wrap-segment index, 1:1 with
        // `shaped_text`. `paint` reads it with `wrap_width` to paint
        // the right cell sub-slice for each display row.
        let mut row_segment: Vec<u32> = Vec::with_capacity(row_capacity);
        // F.2 (Thread F): per-display-row font-size / row-height
        // multiplier, 1:1 with `shaped_text`. `1.0` for body + virtual
        // rows; `> 1.0` for scaled heading rows. `paint` cumulative-sums
        // it into per-row tops (variable row height) + scales the per-row
        // glyph advance / font metrics. The TUI peer has no analogue.
        let mut row_scale: Vec<f32> = Vec::with_capacity(row_capacity);
        // F.2: per-row heading split (None for ordinary rows).
        let mut row_split: Vec<Option<ScaledLine>> = Vec::with_capacity(row_capacity);
        let mut inlay_offsets_per_row: Vec<RowCoords> = Vec::with_capacity(row_capacity);
        let mut diagnostic_segments_per_row: Vec<Vec<(u32, u32, u32)>> =
            Vec::with_capacity(row_capacity);
        let mut overlay_quads_per_row: Vec<Vec<(u32, u32, u32)>> = Vec::with_capacity(row_capacity);
        // DB.4-gpui: `(display_row, cells)` for each BrandingBlock virtual
        // row emitted this frame; parsed into a `BrandingPaint` below.
        let mut branding_rows: Vec<(usize, std::sync::Arc<[lattice_cells::Cell]>)> = Vec::new();
        // `(display_row, descriptor)` for each MediaBlock virtual row
        // emitted this frame, coalesced into groups below.
        let mut media_rows: Vec<(usize, lattice_cells::MediaBlockRef)> = Vec::new();
        // D.3.b.1.gpui (2026-05-29): for each entry in
        // `self.gutter`, the shaped_text row index of the
        // corresponding doc row after virtual-row interleaving.
        // Cursor lookup remaps through this Vec.
        let mut doc_to_shaped_row_local: Vec<u32> = Vec::with_capacity(self.gutter.len());

        // Slice X3.full.4: precompute per-line inlay-hint lists,
        // sorted by byte offset, so the per-row shaping loop just
        // filters by line. Typical doc has 0-3 inlays per line; the
        // sort is over the buffer's full hint set (also typically
        // small -- hundreds at worst).
        let mut sorted_inlays: Vec<&InlayHintRow> = self.inlay_hints.iter().collect();
        sorted_inlays.sort_by_key(|h| (h.line, h.byte));

        // W.5 (soft-wrap): build a source line's (combined, runs,
        // inlay_offsets) WITHOUT shaping — `push_wrapped_doc_row`
        // shapes per wrap segment. Prefers the canonical
        // `DisplayMatrix` row (style-tagged runs resolved → `TextRun`s
        // via the host theme, replacing the retired
        // `shape_row_from_cells`); folded / out-of-window / stale rows
        // fall through to the `build_line_with_inlays` walk over
        // default-styled spans + LSP inlay hints. (For the active pane
        // the body glyphs come from `paint_cells_row`; this shape is
        // the fallback for inactive panes / boot frames / folded
        // rows. display-line B4.2: the worker's `visible_spans` /
        // `visible_rows` prepaint cache the fallback used to read was
        // deleted — the fallback now renders default-styled text.)
        let build_runs =
            |line: &str, _rel: usize, line_idx: u32| -> (String, Vec<TextRun>, RowCoords) {
                // 2026-06-02: parity with TUI cells-empty fallback. A
                // display row may exist but be empty (transient
                // doc-switch / new-buffer publish race); in that case
                // the rope line is the source of truth.
                let display_row = self
                    .display_matrix
                    .as_ref()
                    .and_then(|m| m.row_at_source_line(line_idx))
                    .filter(|dl| !dl.text.is_empty() || line.is_empty());
                if let Some(dl) = display_row {
                    display_line_to_text_runs(dl, &self.resolved_theme, &self.theme_ids, &font)
                } else {
                    // B4.1 (2026-06-20): rows the canonical `DisplayMatrix`
                    // doesn't cover (boot / stale / out-of-window /
                    // transient post-split) render DEFAULT-styled — empty
                    // spans, mirroring the TUI's plain-text fallback (DR.3).
                    // B4.1 severed the GPU peer's last `visible_spans` read;
                    // B4.2 deleted the cache. Covered rows (the steady
                    // state) get full syntax colour from `display_matrix`
                    // above. (`build_line_with_inlays` still splices LSP
                    // inlays; with empty spans the line text is default-fg.)
                    let line_spans: &[StyledSpan] = &[];
                    let inlays_on_line: Vec<(usize, &str)> = sorted_inlays
                        .iter()
                        .filter(|h| h.line == line_idx)
                        .map(|h| (h.byte as usize, h.text.as_str()))
                        .collect();
                    // The uncovered-row fallback splices inlays but has
                    // no DisplayLine, so it has no conceal ranges either
                    // — correct rather than a gap: an uncovered row is
                    // rendered from the rope, unconcealed, exactly as it
                    // is rendered unstyled.
                    {
                        let (t, r, inlays) = build_line_with_inlays(
                            line,
                            line_spans,
                            &inlays_on_line,
                            &font,
                            self.inlay_color,
                            &self.resolved_theme,
                            &self.theme_ids,
                        );
                        (
                            t,
                            r,
                            RowCoords {
                                inlays,
                                conceals: Vec::new(),
                            },
                        )
                    }
                }
            };

        // W.5: the wrap column width (0 = wrapping off / inactive pane
        // / no matrix → every line is one segment, a byte-identical
        // non-wrapping render).
        //
        // CV.4: `wrap_width_live` — the host's published per-pane
        // geometry — is authoritative, and the matrix stamps are only
        // the fallback. The stamps are written by the cells worker
        // asynchronously, so reading them *first* meant this element
        // painted UNWRAPPED for as long as the worker lagged: on a
        // freshly opened file, right after a resize, and on the
        // keystroke that ran `:set wrap`. The TUI peer never had this
        // because it computes its wrap width from the pane rect at
        // paint time; the two peers disagreeing about how many rows a
        // line occupies is exactly the class of desync CV.1 fixed on
        // the host's scroll clamp.
        let wrap_width: u32 = if self.wrap_width_live > 0 {
            self.wrap_width_live
        } else {
            self.display_matrix
                .as_ref()
                .map(|m| m.wrap_width)
                .or_else(|| self.cell_matrix.as_ref().map(|m| m.wrap_width))
                .unwrap_or(0)
        };
        // HS.1b: the horizontal pan the shaped rows take — the same gate
        // `paint` applies (pinned to 0 under wrap).
        let leftcol = if wrap_width == 0 { self.leftcol } else { 0 };

        // Per-row diagnostic-segment computation. Walks
        // `self.diagnostic_underlines` against (line_idx, line_text,
        // inlay_offsets); returns (col_start, col_end_excl, color)
        // tuples in combined-column space.
        let diag_segments_for_row =
            |line_idx: u32, line_text: &str, inlay_offsets: &RowCoords| -> Vec<(u32, u32, u32)> {
                let mut segs = Vec::new();
                let line_len = line_text.len();
                for d in &self.diagnostic_underlines {
                    let r = &d.range;
                    if line_idx < r.start.line || line_idx > r.end.line {
                        continue;
                    }
                    let start_byte = if line_idx == r.start.line {
                        (r.start.byte as usize).min(line_len)
                    } else {
                        0
                    };
                    let end_byte = if line_idx == r.end.line {
                        (r.end.byte as usize).min(line_len)
                    } else {
                        line_len
                    };
                    if end_byte <= start_byte {
                        continue;
                    }
                    let col_start =
                        byte_to_combined_col(line_text, start_byte, inlay_offsets) as u32;
                    let col_end = byte_to_combined_col(line_text, end_byte, inlay_offsets) as u32;
                    if col_end <= col_start {
                        continue;
                    }
                    segs.push((col_start, col_end, d.color));
                }
                segs
            };

        // Perf-plan slice E.1: per-row overlay quads. Walks the
        // five overlay layers in fixed precedence and emits
        // `(col_start, col_end, color)` tuples — same shape as
        // `diagnostic_segments_per_row`. Layering is encoded by
        // push order: `paint_quad` overwrites, so the last quad
        // pushed for a given (col, row) wins visually. Doc-
        // highlights paint on every pane that shares the active
        // buffer; the other four layers are active-pane state.
        // Replaces the prior per-row × per-layer
        // `paint_range_overlay` calls that ran on the hot paint
        // loop.
        let is_active = self.is_active;
        let doc_highlights = &self.doc_highlights;
        let all_matches = &self.all_matches;
        let mode_highlights = &self.mode_highlights;
        let current_match = &self.current_match;
        let visual_range = &self.visual_range;
        let visual_block_extents = self.visual_block_extents;
        let substitute_matches = &self.substitute_matches;
        // Perf plan B.2 slice B.2.a: active pane consumes the
        // worker's pre-bucketed static quads as the base of
        // `overlay_quads_per_row` and only walks the cursor-coupled
        // layers (`current_match`, `visual_range`) per frame.
        // Inactive panes fall through to the legacy per-frame walk
        // for the only static layer they paint — doc_highlight.
        let worker_static_overlay_quads: Option<
            &[Vec<lattice_host::render_state::RowOverlayQuad>],
        > = self
            .worker_static_overlay_quads
            .as_ref()
            .map(|q| q.quads.as_ref());
        // T.6: overlay layer colors resolve from the registered theme
        // elements (shared with the TUI peer; closes the prior drift).
        // GD.6c: a document highlight carries its kind, so a write is
        // tinted differently from a read — the terminal's three-way
        // split. A substitute preview is also struck through
        // ([`OVERLAY_STRIKE`]): "this is what `<CR>` replaces".
        let resolved_theme = &self.resolved_theme;
        let theme_ids = self.theme_ids;
        let color_for_layer = |layer: lattice_host::render_state::OverlayLayer| -> u32 {
            let (id, fallback) = match layer {
                lattice_host::render_state::OverlayLayer::DocHighlight(kind) => {
                    use lattice_host::render_state::DocHighlightKind as K;
                    match kind {
                        K::Read => (theme_ids.doc_highlight_read, 0x585b70),
                        K::Write => (theme_ids.doc_highlight_write, 0x585b70),
                        K::Text => (theme_ids.doc_highlight_text, 0x585b70),
                    }
                }
                lattice_host::render_state::OverlayLayer::AllMatches => {
                    (theme_ids.search_match, 0x6c7086)
                }
                lattice_host::render_state::OverlayLayer::Substitute => {
                    (theme_ids.substitute_preview, 0xf38ba8)
                }
            };
            let color = resolved_theme
                .get(id)
                .bg
                .map(|c| c.to_rgb_u32(fallback))
                .unwrap_or(fallback)
                & OVERLAY_COLOR_MASK;
            if matches!(layer, lattice_host::render_state::OverlayLayer::Substitute) {
                color | OVERLAY_STRIKE
            } else {
                color
            }
        };
        // One range per call: each highlight has its own kind and so its
        // own colour.
        let push_doc_highlights = |quads: &mut Vec<(u32, u32, u32)>,
                                   line_idx: u32,
                                   line_text: &str,
                                   inlay_offsets: &RowCoords| {
            for d in doc_highlights {
                push_range_quads(
                    quads,
                    std::slice::from_ref(&d.range),
                    line_idx,
                    line_text,
                    inlay_offsets,
                    color_for_layer(lattice_host::render_state::OverlayLayer::DocHighlight(
                        d.kind,
                    )),
                );
            }
        };
        // T.6: cursor-coupled overlay colors resolve from the registered
        // `search.current` / `selection` elements (shared with the TUI
        // peer's `match_style` / `visual_style`). Resolved once here, not
        // per row (paramount #1).
        let current_match_color: u32 = resolved_theme
            .get(theme_ids.search_current)
            .bg
            .map(|c| c.to_rgb_u32(0xf9e2af))
            .unwrap_or(0xf9e2af);
        let selection_color: u32 = resolved_theme
            .get(theme_ids.selection)
            .bg
            .map(|c| c.to_rgb_u32(0x45475a))
            .unwrap_or(0x45475a);
        let diff_tint_per_row = &self.diff_tint_per_row;
        // A field widget's fill and, per kind, its outline: the outline takes
        // the colour the value's text has in both peers.
        let field_fill = resolved_theme
            .get(theme_ids.field_widget)
            .bg
            .map(|c| c.to_rgb_u32(0x313244))
            .unwrap_or(0x313244)
            & OVERLAY_COLOR_MASK;
        let field_edge = |kind: lattice_core::FieldKind| -> u32 {
            let id = match kind {
                lattice_core::FieldKind::Toggle { on: true } => theme_ids.field_toggle_on,
                lattice_core::FieldKind::Toggle { on: false } => theme_ids.field_toggle_off,
                lattice_core::FieldKind::Choice => theme_ids.field_choice,
                lattice_core::FieldKind::Text => theme_ids.field_text,
            };
            resolved_theme
                .get(id)
                .fg
                .map(|c| c.to_rgb_u32(0x6c7086))
                .unwrap_or(0x6c7086)
                & OVERLAY_COLOR_MASK
        };
        // Two DIFFERENT row indices, and conflating them is a bug:
        //
        // * `vis_row` — position in the caller's fold-aware visible
        //   list (`gutter` / `raw_lines` / the tint arrays are all
        //   built in that one order). Not contiguous in source lines
        //   once a fold is closed.
        // * `src_off` — `line_idx - scroll`, the SOURCE offset the
        //   overlay worker buckets its quads by (the TUI peer indexes
        //   the same bucket the same way).
        //
        // They coincide only when nothing is folded, which is why the
        // single `rel_row` that used to serve both looked correct
        // until a fold closed and silently shifted the diff tints.
        let overlay_quads_for_row = |line_idx: u32,
                                     vis_row: usize,
                                     src_off: usize,
                                     line_text: &str,
                                     inlay_offsets: &RowCoords|
         -> Vec<(u32, u32, u32)> {
            let mut quads: Vec<(u32, u32, u32)> = Vec::new();
            // MC.3: full-row code-block tint, pushed FIRST so it sits UNDER the
            // diff / compilation tints and every cursor/selection/search overlay
            // — a code block is the weakest, widest statement about a row. Same
            // full-row shape as the diff tint below.
            let code_block_tint_per_row = &self.code_block_tint_per_row;
            if let Some(&Some(tint_color)) = code_block_tint_per_row.get(vis_row) {
                // Full-row rectangle to the pane's right edge — NOT just the
                // text width — so the fenced block reads as a solid rectangle
                // including blank lines and trailing space. The TUI peer gets
                // this for free (its `apply_diff_tint` fills the row's trailing
                // pad); this peer had no pad, so short/blank lines left the row
                // ragged. `FULL_ROW_COL_END` is resolved to the edge in `paint`.
                quads.push((0, FULL_ROW_COL_END, tint_color));
            }
            // D.3.e: full-row diff tint, painted FIRST so
            // every cursor / selection / search overlay
            // composites OVER it. Width is the line's
            // total combined columns (source chars +
            // inlay-virtual-text chars). Zero-width rows
            // (empty lines) get a 1-column tint so the
            // backdrop is still visible.
            if let Some(&Some(tint_color)) = diff_tint_per_row.get(vis_row) {
                let source_cols = line_text.chars().count() as u32;
                let inlay_cols: u32 = inlay_offsets.inlays.iter().map(|(_, w)| *w).sum();
                let total_cols = source_cols + inlay_cols;
                let width = total_cols.max(1);
                quads.push((0, width, tint_color));
            }
            // CM.3d (2026-07-22): compilation location-line
            // bg tint. Same shape as diff tint above.
            let compilation_tint_per_row = &self.compilation_location_tint_per_row;
            if let Some(&Some(tint_color)) = compilation_tint_per_row.get(vis_row) {
                let source_cols = line_text.chars().count() as u32;
                let inlay_cols: u32 = inlay_offsets.inlays.iter().map(|(_, w)| *w).sum();
                let total_cols = source_cols + inlay_cols;
                let width = total_cols.max(1);
                quads.push((0, width, tint_color));
            }
            // Field widgets, under every highlight so a search match or the
            // selection still shows over a value. Read from the row the
            // worker built, in the columns the value's text occupies.
            if let Some(row) = self
                .display_matrix
                .as_ref()
                .and_then(|m| m.row_at_source_line(line_idx))
            {
                push_field_quads(
                    &mut quads,
                    &row.fields,
                    line_text,
                    inlay_offsets,
                    field_fill,
                    field_edge,
                );
            }
            if is_active {
                // Worker bucket carries doc_highlight + all_matches +
                // substitute already in combined-column space.
                // Splice cursor-coupled layers in between AllMatches
                // and Substitute to preserve the original precedence
                // (doc_highlight → all_matches → current_match →
                // visual → substitute).
                if let Some(rows) = worker_static_overlay_quads
                    && let Some(row) = rows.get(src_off)
                {
                    for q in row {
                        match q.layer {
                            lattice_host::render_state::OverlayLayer::DocHighlight(_)
                            | lattice_host::render_state::OverlayLayer::AllMatches => {
                                let cs = byte_to_combined_col(
                                    line_text,
                                    q.source_byte_start as usize,
                                    inlay_offsets,
                                ) as u32;
                                let ce = byte_to_combined_col(
                                    line_text,
                                    q.source_byte_end as usize,
                                    inlay_offsets,
                                ) as u32;
                                if ce > cs {
                                    quads.push((cs, ce, color_for_layer(q.layer)));
                                }
                            }
                            lattice_host::render_state::OverlayLayer::Substitute => {
                                // Defer substitute until after the
                                // cursor-coupled layers are pushed.
                            }
                        }
                    }
                } else {
                    // Worker bucket missing (boot before first
                    // recompute, or buffer mismatch). Fall back to
                    // the legacy per-frame walk so static overlays
                    // still paint correctly.
                    push_doc_highlights(&mut quads, line_idx, line_text, inlay_offsets);
                    push_range_quads(
                        &mut quads,
                        all_matches,
                        line_idx,
                        line_text,
                        inlay_offsets,
                        color_for_layer(lattice_host::render_state::OverlayLayer::AllMatches),
                    );
                }
                // SI.12: mode range highlights, from the same snapshot as
                // the text, under current-match and the selection.
                push_mode_highlight_quads(
                    &mut quads,
                    mode_highlights,
                    line_idx,
                    line_text,
                    inlay_offsets,
                    |id| {
                        resolved_theme
                            .get(id)
                            .bg
                            .map(|c| c.to_rgb_u32(0x313244) & OVERLAY_COLOR_MASK)
                    },
                );
                if let Some(r) = current_match {
                    push_range_quads(
                        &mut quads,
                        std::slice::from_ref(r),
                        line_idx,
                        line_text,
                        inlay_offsets,
                        current_match_color,
                    );
                }
                // Blockwise visual: per-line column band
                // [start_col, end_col]. Both ends are inclusive
                // byte columns — match TUI's
                // `apply_match_overlay` semantics (`end + 1`
                // exclusive). The band paints on every line in
                // [start_line, end_line]; lines short of
                // `start_col` paint nothing. Blockwise
                // suppresses the linear `visual_range` overlay
                // since the host still publishes a charwise-
                // shaped fallback for it.
                if let Some(b) = visual_block_extents {
                    if line_idx >= b.start_line && line_idx <= b.end_line {
                        let line_len = line_text.len();
                        let start = (b.start_col as usize).min(line_len);
                        let end = ((b.end_col as usize) + 1).min(line_len);
                        if start < end {
                            let cs = byte_to_combined_col(line_text, start, inlay_offsets) as u32;
                            let ce = byte_to_combined_col(line_text, end, inlay_offsets) as u32;
                            if ce > cs {
                                quads.push((cs, ce, selection_color));
                            }
                        }
                    }
                } else if let Some(r) = visual_range {
                    push_range_quads(
                        &mut quads,
                        std::slice::from_ref(r),
                        line_idx,
                        line_text,
                        inlay_offsets,
                        selection_color,
                    );
                }
                // Push the deferred substitute layer last so it
                // sits on top of cursor + visual per the original
                // precedence. Worker bucket again preferred; legacy
                // walk fallback if no bucket exists.
                if let Some(rows) = worker_static_overlay_quads
                    && let Some(row) = rows.get(src_off)
                {
                    for q in row {
                        if matches!(
                            q.layer,
                            lattice_host::render_state::OverlayLayer::Substitute
                        ) {
                            let cs = byte_to_combined_col(
                                line_text,
                                q.source_byte_start as usize,
                                inlay_offsets,
                            ) as u32;
                            let ce = byte_to_combined_col(
                                line_text,
                                q.source_byte_end as usize,
                                inlay_offsets,
                            ) as u32;
                            if ce > cs {
                                quads.push((cs, ce, color_for_layer(q.layer)));
                            }
                        }
                    }
                } else {
                    push_range_quads(
                        &mut quads,
                        substitute_matches,
                        line_idx,
                        line_text,
                        inlay_offsets,
                        color_for_layer(lattice_host::render_state::OverlayLayer::Substitute),
                    );
                }
            } else {
                // Inactive pane: only doc_highlight is painted
                // (the other static layers + cursor-coupled
                // layers are active-pane state). Bucket isn't
                // available for inactive panes; per-frame walk
                // stays on the cheap N path (doc_highlight is
                // capped tiny by the LSP response).
                push_doc_highlights(&mut quads, line_idx, line_text, inlay_offsets);
            }
            quads
        };

        if self.gutter.is_empty() {
            // Slice 1 fallback (no gutter metadata supplied):
            // walk the visible window directly. Folds aren't
            // applied here because the caller would need to
            // pre-filter the rows for fold-skipping; without that,
            // the fallback paints every line in
            // `[scroll, scroll+viewport_height)`.
            //
            // PU.2: `self.text` is the VISIBLE WINDOW starting at
            // `scroll` (caller-supplied), so `raw_lines` is indexed by
            // the window-relative offset `rel` (0-based) while the
            // ABSOLUTE source line is `scroll + rel` — the latter keys
            // the `DisplayMatrix` lookup in `build_runs`. Iterate `rel`
            // directly so the window is correct at ANY scroll: the prior
            // `[scroll, scroll+vh).min(raw_lines.len())` math clamped the
            // END to the window LENGTH, dropping `scroll`-many rows once
            // `scroll > 0` (only correct for `scroll == 0`). No
            // production caller passed an empty gutter before PU.2's
            // floating popup, so this fix is regression-free.
            let visible_count = (self.viewport_height.max(1) as usize).min(raw_lines.len());
            for rel in 0..visible_count {
                // W.5: respect the height cap (wrapped lines can fill
                // the viewport mid-window).
                if shaped_text.len() as u32 >= self.viewport_height {
                    break;
                }
                let line_idx = (self.scroll as usize).saturating_add(rel);
                let line = raw_lines.get(rel).copied().unwrap_or("");
                let (combined, runs, inlay_offsets) = build_runs(line, rel, line_idx as u32);
                let full_diag = diag_segments_for_row(line_idx as u32, line, &inlay_offsets);
                let full_overlay =
                    // Fallback walk is contiguous from `scroll` (no fold
                    // filtering), so visible position == source offset.
                    overlay_quads_for_row(line_idx as u32, rel, rel, line, &inlay_offsets);
                // W.5: source line → `seg_count` display rows. Take the
                // larger of the cell-row and combined column counts so
                // neither the active-pane cells paint nor the
                // ShapedLine fallback drops a trailing segment if the
                // two column models differ (e.g. inlay edge cases).
                let cell_cols = self
                    .cell_matrix
                    .as_ref()
                    .and_then(|m| m.row_at_source_line(line_idx as u32))
                    .map(|r| r.col_count())
                    .unwrap_or(0);
                let body_cols = cell_cols.max(combined.chars().count() as u32);
                let seg_count = if wrap_width == 0 {
                    1
                } else {
                    lattice_cells::wrap_segments(body_cols, wrap_width).max(1)
                };
                // F.2: the heading split for this line (base marker
                // prefix cols + title scale), or `None` for ordinary text.
                let heading_scale = self
                    .display_matrix
                    .as_ref()
                    .and_then(|m| m.row_at_source_line(line_idx as u32))
                    .and_then(|dl| {
                        crate::cells_paint::heading_scale_split(
                            dl,
                            &self.resolved_theme,
                            &self.theme_ids,
                        )
                    });
                push_wrapped_doc_row(
                    line_idx as u32,
                    line,
                    &combined,
                    &runs,
                    inlay_offsets,
                    &full_diag,
                    &full_overlay,
                    seg_count,
                    wrap_width,
                    leftcol,
                    None,
                    self.gutter_width,
                    self.sign_column,
                    &font,
                    font_size,
                    heading_scale,
                    self.viewport_height,
                    window,
                    &mut shaped_text,
                    &mut shaped_gutter,
                    &mut row_meta,
                    &mut row_segment,
                    &mut row_scale,
                    &mut row_split,
                    &mut inlay_offsets_per_row,
                    &mut diagnostic_segments_per_row,
                    &mut overlay_quads_per_row,
                );
            }
        } else {
            // Gutter-driven walk: caller already pre-filtered the
            // visible rows (skipping folded lines) and built the
            // gutter metadata; the text rows mirror that filter.
            //
            // D.3.b.1.gpui (2026-05-29): around each visible doc
            // row, interleave Above- and Below-anchored virtual
            // rows from `self.virtual_rows`. The interleaver
            // tracks the shaped_text row index for each gutter
            // entry via `doc_to_shaped_row_local` so the cursor
            // lookup below remaps from doc-row index (position
            // in self.gutter) to shaped_text row.
            // 2026-06-03: cap interleaved (doc + virtual) display
            // rows at `viewport_height`, mirroring the TUI's
            // `compose_visible_lines_inner` `while out.len() <
            // height` loop. Without this, the gutter walk emits
            // `viewport_height` DOC rows and then stacks virtual
            // rows (excerpt headers) on top, overflowing the pane
            // and painting the surplus behind the modeline. The
            // host's `bottom_anchored_scroll` keeps the cursor
            // within this budget, so the cap only ever drops rows
            // below the cursor that wouldn't fit anyway. Parity
            // with the TUI peer per [[feedback_tui_gpui_parity]].
            // Sticky pre-pass: render fixed-top rows before scrollable content.
            // These are excluded from virtual_rows_at_gpui to avoid double-paint.
            for vrow in self.virtual_rows.sticky_rows() {
                if shaped_text.len() as u32 >= self.viewport_height {
                    break;
                }
                push_virtual_row(
                    vrow,
                    self.gutter_width,
                    &font,
                    font_size,
                    self.theme.foreground,
                    vrow.bg.unwrap_or(0),
                    window,
                    &mut shaped_text,
                    &mut shaped_gutter,
                    &mut row_meta,
                    &mut row_segment,
                    &mut row_scale,
                    &mut row_split,
                    &mut inlay_offsets_per_row,
                    &mut diagnostic_segments_per_row,
                    &mut overlay_quads_per_row,
                    &mut branding_rows,
                    &mut media_rows,
                );
            }
            // TC.3b: the pinned context strip, AFTER the matrix's sticky rows
            // and never instead of them — the headerline keeps row 0 whatever
            // it shows, and context reaches the top only when there is no
            // headerline to displace. Adapted to `VirtualRow` and pushed
            // through `push_virtual_row` rather than given a second painter,
            // so the two peers and the two row kinds cannot drift.
            // TC.12: a trailing separator row is not a scope, so it must not
            // take the `active` styling meant for the innermost scope.
            let innermost = self.sticky_context.innermost_scope();
            for (idx, row) in self.sticky_context.rows.iter().enumerate() {
                if shaped_text.len() as u32 >= self.viewport_height {
                    break;
                }
                let is_innermost = Some(idx) == innermost;
                let vrow = lattice_cells::VirtualRow {
                    media: None,
                    anchor_line: row.source_line,
                    position: lattice_cells::AnchorPosition::Above,
                    cells: row.cells.clone(),
                    height: 1,
                    kind: lattice_cells::VirtualRowKind::Sticky,
                    // TC.11: the LAST row is the innermost scope — the one the
                    // cursor is in. Falls back to the shared backdrop when the
                    // theme leaves `active` unset.
                    bg: if is_innermost {
                        self.sticky_context.active_bg.or(self.sticky_context.bg)
                    } else {
                        self.sticky_context.bg
                    },
                    scales: None,
                    // TC.8: the header's real place in the file. Decided
                    // host-side (`context.line-numbers`) so neither peer reads
                    // a plugin option — they only paint what the layer says.
                    // ANDed with the pane's own `number`: `context.line-numbers`
                    // asks for numbers, `:set nonumber` says this pane shows
                    // none, and the pane wins — a strip numbered above
                    // unnumbered code reads as a stray column.
                    // A separator mirrors no source line, so no number.
                    gutter_line: (self.sticky_context.line_numbers
                        && self.show_line_numbers
                        && !(self.sticky_context.has_separator
                            && idx + 1 == self.sticky_context.rows.len()))
                    .then_some(row.source_line),
                    gutter_fg: self.sticky_context.line_number_fg,
                };
                push_virtual_row(
                    &vrow,
                    self.gutter_width,
                    &font,
                    font_size,
                    self.theme.foreground,
                    if is_innermost {
                        self.sticky_context
                            .active_bg
                            .or(self.sticky_context.bg)
                            .unwrap_or(0)
                    } else {
                        self.sticky_context.bg.unwrap_or(0)
                    },
                    window,
                    &mut shaped_text,
                    &mut shaped_gutter,
                    &mut row_meta,
                    &mut row_segment,
                    &mut row_scale,
                    &mut row_split,
                    &mut inlay_offsets_per_row,
                    &mut diagnostic_segments_per_row,
                    &mut overlay_quads_per_row,
                    &mut branding_rows,
                    &mut media_rows,
                );
            }
            'rows: for (vis_row, meta) in self.gutter.iter().enumerate() {
                if shaped_text.len() as u32 >= self.viewport_height {
                    break;
                }
                let line_idx = meta.line_idx as usize;
                // `raw_lines` / the tint arrays are built in `gutter`
                // order by the caller's fold-aware walk, so the visible
                // POSITION indexes them. `line_idx - scroll` would only
                // work while the visible set is contiguous — i.e. until
                // the first fold closes.
                let line = raw_lines.get(vis_row).copied().unwrap_or("");
                // The overlay worker buckets by source offset from
                // scroll; see `overlay_quads_for_row`.
                let src_off = line_idx.saturating_sub(self.scroll as usize);
                // D.3.b.1.gpui: emit Above-anchored virtual rows
                // for this doc line first.
                for vrow in virtual_rows_at_gpui(
                    &self.virtual_rows,
                    meta.line_idx,
                    lattice_cells::AnchorPosition::Above,
                ) {
                    if shaped_text.len() as u32 >= self.viewport_height {
                        break 'rows;
                    }
                    push_virtual_row(
                        vrow,
                        self.gutter_width,
                        &font,
                        font_size,
                        self.theme.foreground,
                        self.diff_deletion_block_bg,
                        window,
                        &mut shaped_text,
                        &mut shaped_gutter,
                        &mut row_meta,
                        &mut row_segment,
                        &mut row_scale,
                        &mut row_split,
                        &mut inlay_offsets_per_row,
                        &mut diagnostic_segments_per_row,
                        &mut overlay_quads_per_row,
                        &mut branding_rows,
                        &mut media_rows,
                    );
                }
                // The doc row itself must also respect the budget:
                // if Above-rows just filled the viewport, stop
                // before pushing it (and its gutter entry) so the
                // per-row vecs stay 1:1 and nothing paints past the
                // pane.
                if shaped_text.len() as u32 >= self.viewport_height {
                    break;
                }
                // Record the shaped_text row index of this doc row's
                // FIRST display segment for the cursor remap below.
                // The cursor adds its own segment index on top.
                doc_to_shaped_row_local.push(shaped_text.len() as u32);
                // W.5: build the line's (combined, runs, inlay_offsets)
                // un-shaped (see `build_runs`), its full-width overlay /
                // diagnostic quads, and the gutter for segment 0, then
                // expand into `seg_count` display rows via
                // `push_wrapped_doc_row`. The gutter-driven walk already
                // pre-filters folded lines, so coverage gaps only occur
                // on boot / buffer-switch (handled inside `build_runs`).
                let (combined, runs, inlay_offsets) = build_runs(line, vis_row, meta.line_idx);
                let full_diag = diag_segments_for_row(meta.line_idx, line, &inlay_offsets);
                let full_overlay =
                    overlay_quads_for_row(meta.line_idx, vis_row, src_off, line, &inlay_offsets);
                let cell_cols = self
                    .cell_matrix
                    .as_ref()
                    .and_then(|m| m.row_at_source_line(meta.line_idx))
                    .map(|r| r.col_count())
                    .unwrap_or(0);
                let body_cols = cell_cols.max(combined.chars().count() as u32);
                let seg_count = if wrap_width == 0 {
                    1
                } else {
                    lattice_cells::wrap_segments(body_cols, wrap_width).max(1)
                };
                let gutter_text = format_gutter_text(
                    meta,
                    self.gutter_width,
                    self.sign_column,
                    self.show_line_numbers,
                );
                let gutter_runs =
                    build_gutter_runs(&gutter_text, meta, font.clone(), self.sign_column);
                let shaped_g = window.text_system().shape_line(
                    SharedString::from(gutter_text),
                    font_size,
                    &gutter_runs,
                    None,
                );
                // F.2: the heading split for this line (base marker
                // prefix cols + title scale), or `None` for ordinary text.
                let heading_scale = self
                    .display_matrix
                    .as_ref()
                    .and_then(|m| m.row_at_source_line(meta.line_idx))
                    .and_then(|dl| {
                        crate::cells_paint::heading_scale_split(
                            dl,
                            &self.resolved_theme,
                            &self.theme_ids,
                        )
                    });
                let capped = push_wrapped_doc_row(
                    meta.line_idx,
                    line,
                    &combined,
                    &runs,
                    inlay_offsets,
                    &full_diag,
                    &full_overlay,
                    seg_count,
                    wrap_width,
                    leftcol,
                    Some(shaped_g),
                    self.gutter_width,
                    self.sign_column,
                    &font,
                    font_size,
                    heading_scale,
                    self.viewport_height,
                    window,
                    &mut shaped_text,
                    &mut shaped_gutter,
                    &mut row_meta,
                    &mut row_segment,
                    &mut row_scale,
                    &mut row_split,
                    &mut inlay_offsets_per_row,
                    &mut diagnostic_segments_per_row,
                    &mut overlay_quads_per_row,
                );
                if capped {
                    break 'rows;
                }

                // D.3.b.1.gpui: emit Below-anchored virtual
                // rows after the doc row.
                for vrow in virtual_rows_at_gpui(
                    &self.virtual_rows,
                    meta.line_idx,
                    lattice_cells::AnchorPosition::Below,
                ) {
                    if shaped_text.len() as u32 >= self.viewport_height {
                        break 'rows;
                    }
                    push_virtual_row(
                        vrow,
                        self.gutter_width,
                        &font,
                        font_size,
                        self.theme.foreground,
                        self.diff_deletion_block_bg,
                        window,
                        &mut shaped_text,
                        &mut shaped_gutter,
                        &mut row_meta,
                        &mut row_segment,
                        &mut row_scale,
                        &mut row_split,
                        &mut inlay_offsets_per_row,
                        &mut diagnostic_segments_per_row,
                        &mut overlay_quads_per_row,
                        &mut branding_rows,
                        &mut media_rows,
                    );
                }
            }
        }

        // Cursor layout + char pre-shaping.
        let (cursor_layout, shaped_cursor_char) = match &self.cursor {
            None => (None, None),
            Some(c) => {
                // Cursor row inside the visible viewport: linear
                // search over `self.gutter` (the source of truth
                // for "which absolute line is at viewport row R"
                // once folds are involved). If gutter is empty
                // (fallback), compute directly from `scroll`.
                let row_in_viewport = if self.gutter.is_empty() {
                    let row = (c.line as i64) - (self.scroll as i64);
                    if (0..self.viewport_height as i64).contains(&row) {
                        Some(row as u32)
                    } else {
                        None
                    }
                } else {
                    // D.3.b.1.gpui: position in self.gutter
                    // gives the doc-row index; remap through
                    // doc_to_shaped_row_local to the shaped_text
                    // row index (which includes interleaved
                    // virtual rows).
                    self.gutter
                        .iter()
                        .position(|m| m.line_idx == c.line)
                        .and_then(|p| doc_to_shaped_row_local.get(p).copied())
                };
                match row_in_viewport {
                    None => (None, None),
                    Some(row) => {
                        // 2026-05-26 (rev 2): `self.text` was zeroed
                        // in slice A.4 (`1e1da8d`) and `row_meta`
                        // is populated from the same empty source,
                        // so neither carries the cursor's line
                        // text. The caller (window.rs `paint_pane`)
                        // reads the cursor's source line from the
                        // document snapshot and passes it via
                        // `CursorState.line_text`.
                        let line: &str = c.line_text.as_str();
                        // Floor to a char boundary: a cursor byte that
                        // lands inside a multi-byte char (em-dash etc.)
                        // would panic the `line[byte..]` slice below.
                        // The cursor sits ON the char containing this
                        // byte, so the char's start is the right anchor.
                        let mut byte = (c.byte as usize).min(line.len());
                        while byte > 0 && !line.is_char_boundary(byte) {
                            byte -= 1;
                        }
                        // Slice X3.full.4: remap byte → combined col
                        // via the cursor row's inlay offsets so the
                        // block cursor stays under the right glyph
                        // when inlays are present earlier on the line.
                        let default_coords = RowCoords::default();
                        let cursor_row_inlays: &RowCoords = inlay_offsets_per_row
                            .get(row as usize)
                            .unwrap_or(&default_coords);
                        let char_col = byte_to_combined_col(line, byte, cursor_row_inlays) as u32;
                        // W.5 (soft-wrap): the combined column splits
                        // into a segment index (which display row of the
                        // wrapped line the cursor sits on) and the column
                        // within that segment. `row` is the line's first
                        // display segment (recorded in
                        // `doc_to_shaped_row_local`); the cursor adds its
                        // own segment. `wrap_width == 0` ⇒ the whole
                        // column, no extra row (pre-W.5 behaviour). This
                        // mirrors the TUI peer's
                        // `display_col / wrap_width` + `% wrap_width`.
                        let (own_segment, body_col) = if wrap_width > 0 {
                            (char_col / wrap_width, char_col % wrap_width)
                        } else {
                            (0, char_col)
                        };
                        let cursor_row = row + own_segment;
                        if cursor_row >= self.viewport_height {
                            // The cursor's wrapped segment fell past the
                            // viewport budget (its continuation rows were
                            // capped). Treat as off-screen — the host
                            // scroll model keeps the cursor in budget, so
                            // this only guards the transient overflow.
                            (None, None)
                        } else {
                            let shaped =
                                if matches!(c.shape, CursorShape::Block) && byte < line.len() {
                                    let ch = block_cursor_char(line, byte, cursor_row_inlays);
                                    let runs = vec![TextRun {
                                        len: ch.len_utf8(),
                                        font: font.clone(),
                                        color: rgb(self.theme.cursor_foreground).into(),
                                        background_color: None,
                                        underline: None,
                                        strikethrough: None,
                                    }];
                                    // F.2/F.3: a block cursor on a scaled row
                                    // shapes its covered char at that column's
                                    // scale — base over the markers, scaled
                                    // over the title — so the re-stamped glyph
                                    // matches the underlying text.
                                    let cur_scale = match row_split.get(cursor_row as usize) {
                                        Some(Some(sl)) => sl.scale_at(body_col),
                                        _ => 1.0,
                                    };
                                    Some(window.text_system().shape_line(
                                        SharedString::from(ch.to_string()),
                                        font_size * cur_scale,
                                        &runs,
                                        None,
                                    ))
                                } else {
                                    None
                                };
                            (Some((body_col, cursor_row)), shaped)
                        }
                    }
                }
            }
        };

        // L4a.3: shape the inline cursor-line diagnostic summary (when
        // armed + its line is a visible row) into its own ShapedLine,
        // painted at the row's end-of-content x in `paint`. Active pane
        // only — `self.inline_diag_summary` is `None` on inactive panes.
        // Italic + severity colour mirror the TUI peer's eol style.
        let inline_diag_overlay = self.inline_diag_summary.as_ref().and_then(|sum| {
            // LAST visible row for the source line (the only row when
            // wrap is off; the final wrap segment otherwise) so the
            // summary trails the whole line, not the first segment.
            let row = row_meta.iter().rposition(|(l, _)| *l == sum.line)?;
            // True painted end column (source + inlay cells) from the
            // cell matrix — matches the cursor's EOL x. Only reliable
            // with wrap off (one row per line); wrapped rows use the
            // shaped width fallback in paint.
            let end_col = if wrap_width == 0 {
                self.cell_matrix
                    .as_ref()
                    .and_then(|m| m.row_at_source_line(sum.line))
                    .map(|r| r.col_count())
            } else {
                None
            };
            let mut italic = font.clone();
            italic.style = gpui::FontStyle::Italic;
            let runs = vec![TextRun {
                len: sum.text.len(),
                font: italic,
                color: rgb(sum.color).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            let shaped = window.text_system().shape_line(
                SharedString::from(sum.text.clone()),
                font_size,
                &runs,
                None,
            );
            Some((row, end_col, shaped))
        });

        // The ` ⋯ N lines` fold summary, as an end-of-row overlay —
        // the same shape as the inline diagnostic summary above, and
        // the reason this is an overlay at all: painted past the row's
        // advance, it can never widen `body_cols` and so can never add
        // a display row the host's scroll model doesn't know about.
        // (The TUI peer folds the text into the row's spans instead,
        // which is exactly how it grew a phantom wrap row — see
        // `docs/dev/architecture/fold-architecture.md` §5.)
        //
        // Anchored to the LAST visible row of the head line so the
        // summary trails the whole heading when it wraps, matching the
        // diagnostic summary's `rposition`.
        let fold_summary_overlays: Vec<(usize, u32, ShapedLine)> = self
            .gutter
            .iter()
            .filter_map(|meta| {
                let (text, color) = meta.fold_summary.as_ref()?;
                let row = row_meta.iter().rposition(|(l, _)| *l == meta.line_idx)?;
                // Columns painted on the ANCHOR row — what the trailer
                // has to clear. Always resolved here (never left to a
                // paint-time width fallback) because `shaped_text` is
                // shaped at BASE size even for a scaled heading row, so
                // its `.width` under-measures a markdown `#` heading and
                // the trailer would land back on top of the title. Paint
                // maps this column through `col_x`, which knows about
                // per-piece scaling.
                let total_cols = self
                    .cell_matrix
                    .as_ref()
                    .and_then(|m| m.row_at_source_line(meta.line_idx))
                    .map(|r| r.col_count())
                    .unwrap_or(0);
                let end_col = if wrap_width == 0 {
                    total_cols
                } else {
                    // Wrapped: only the final segment's own columns sit
                    // on the anchor row.
                    let seg = row_segment.get(row).copied().unwrap_or(0);
                    total_cols.saturating_sub(seg.saturating_mul(wrap_width))
                };
                let runs = vec![TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: rgb(*color).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
                let shaped = window.text_system().shape_line(
                    SharedString::from(text.clone()),
                    font_size,
                    &runs,
                    None,
                );
                Some((row, end_col, shaped))
            })
            .collect();
        // Ghost text, drawn inside its row: the row's own text is shaped
        // again either side of it for the paths that paint shaped text,
        // and the cell path splits its cells at the same column.
        let ghost = self
            .ghost_text
            .as_ref()
            .and_then(|(line, byte, text, color)| {
                let first = row_meta.iter().position(|(l, _)| l == line)?;
                // A scaled heading row paints in pieces of its own; it gets
                // no suggestion rather than one drawn over its title.
                if row_split.get(first).is_some_and(|s| s.is_some()) {
                    return None;
                }
                let line_text = row_meta[first].1.clone();
                let coords = inlay_offsets_per_row
                    .get(first)
                    .cloned()
                    .unwrap_or_default();
                let at_col = byte_to_combined_col(&line_text, *byte as usize, &coords) as u32;
                let rows = row_meta[first..]
                    .iter()
                    .take_while(|(l, _)| l == line)
                    .count();
                let segments = &row_segment[first..first + rows];
                let (offset, col) = ghost_place(at_col, wrap_width, leftcol, segments)?;
                let row = first + offset;
                let (combined, runs, _) = build_runs(&line_text, 0, *line);
                let total = combined.chars().count();
                let seg = row_segment.get(row).copied().unwrap_or(0);
                let (lo, hi) = shaped_char_range(total, seg, wrap_width, leftcol, false);
                let split = (at_col as usize).clamp(lo, hi);
                let shape = |text: String, runs: Vec<TextRun>, size: Pixels| {
                    window
                        .text_system()
                        .shape_line(SharedString::from(text), size, &runs, None)
                };
                let (t, r) = slice_runs_to_char_range(&combined, &runs, lo, split);
                let before = shape(t, r, font_size);
                let (t, r) = slice_runs_to_char_range(&combined, &runs, split, hi);
                let after = shape(t, r, font_size);
                let mut italic = font.clone();
                italic.style = gpui::FontStyle::Italic;
                let ghost_runs = vec![TextRun {
                    len: text.len(),
                    font: italic,
                    color: rgb(*color).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
                let shaped = shape(text.clone(), ghost_runs, font_size);
                Some(GhostSplit {
                    row,
                    col,
                    cell: (split - lo) as u32,
                    shaped,
                    before,
                    after,
                })
            });

        EditorElementPrepaintState {
            shaped_text,
            shaped_gutter,
            shaped_cursor_char,
            cursor_layout,
            line_height,
            glyph_advance,
            gutter_width_px,
            row_meta,
            row_segment,
            inlay_offsets_per_row,
            diagnostic_segments_per_row,
            overlay_quads_per_row,
            font: font.clone(),
            font_size,
            text_ascent,
            wrap_width,
            row_scale,
            row_split,
            inline_diag_overlay,
            fold_summary_overlays,
            ghost,
            branding: build_branding_paint(&branding_rows),
            media: {
                let paints = build_media_paints(&media_rows);
                self.dispatch_media_decodes(&paints, font_size, window.scale_factor(), _cx);
                paints
            },
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Pane background.
        window.paint_quad(fill(bounds, rgb(self.theme.background)));
        let line_height = prepaint.line_height;
        let advance = prepaint.glyph_advance;
        let text_origin_x = bounds.origin.x + prepaint.gutter_width_px;
        if let Some(out) = &self.text_origin_out {
            out.set(f32::from(text_origin_x), f32::from(bounds.origin.y));
        }
        // HS.1b: horizontal scroll. With wrap off, the body pans left
        // by `leftcol` display columns — `col_x` subtracts it (cursor
        // + selection/decoration quads) and the body-glyph paint
        // slices the first `leftcol` cells off each ordinary row, so
        // column `leftcol` lands at `text_origin_x` (never over the
        // gutter, no content mask needed). Pinned to 0 under wrap.
        // Heading-split rows are left unoffset for now (they rarely
        // pan); full coverage is a follow-up.
        let leftcol = if prepaint.wrap_width == 0 {
            self.leftcol
        } else {
            0
        };

        // F.2 (Thread F): per-display-row vertical metrics for variable
        // row height. A row's height is `line_height * row_scale[i]`
        // (1.0 for body + virtual rows; > 1.0 for scaled headings) and
        // `row_top(i)` is its cumulative top y. Built once here, O(rows);
        // every paint site below reads by index instead of the old
        // uniform `bounds.origin.y + line_height * i`. With all-1.0
        // scales this reduces to the prior arithmetic exactly.
        let row_count = prepaint.shaped_text.len();
        let mut row_tops: Vec<Pixels> = Vec::with_capacity(row_count);
        let mut row_heights: Vec<Pixels> = Vec::with_capacity(row_count);
        {
            let mut y = bounds.origin.y;
            for i in 0..row_count {
                let s = prepaint.row_scale.get(i).copied().unwrap_or(1.0);
                row_tops.push(y);
                let h = line_height * s;
                row_heights.push(h);
                y += h;
            }
        }
        // Index helpers with a uniform-height fallback for any row index
        // beyond the built vecs (defensive; the loops below stay in range).
        let row_top = |i: usize| -> Pixels {
            row_tops
                .get(i)
                .copied()
                .unwrap_or(bounds.origin.y + line_height * (i as f32))
        };
        let row_h = |i: usize| -> Pixels { row_heights.get(i).copied().unwrap_or(line_height) };
        // F.2/F.3: per-token scaling makes the glyph advance NON-uniform
        // within a scaled row — base over the base pieces, scaled over the
        // scaled ones. `col_x` maps a display column to its x pixel;
        // `col_scale` gives that column's font scale. Ordinary rows (no
        // split) reduce to the uniform `text_origin_x + advance * col`.
        let row_split = &prepaint.row_split;
        // MO.2: the glyph-free piece layout, built once per frame and
        // shared by `col_x` and the click handler so both place a column
        // with the same walk.
        let row_scales: Vec<ColumnScale> = row_split
            .iter()
            .map(|o| o.as_ref().map(|sl| sl.column_scale()).unwrap_or_default())
            .collect();
        let col_scale = |i: usize, col: u32| -> f32 {
            match row_split.get(i) {
                Some(Some(sl)) => sl.scale_at(col),
                _ => 1.0,
            }
        };
        // Columns after the suggestion's are drawn past it.
        let ghost_shift = prepaint
            .ghost
            .as_ref()
            .map(|g| (g.row, g.col, g.shaped.width));
        let col_x = |i: usize, col: u32| -> Pixels {
            let x = column_origin_x(row_scales.get(i), col, text_origin_x, advance, leftcol);
            match ghost_shift {
                Some((row, at, width)) if row == i && col > at => x + width,
                _ => x,
            }
        };
        // F.2: with variable row height the cumulative stack of
        // `viewport_height` rows can exceed the pane (the host still
        // estimates capacity at the uniform row height — see the deferred
        // F.1 follow-on). Clip rows whose top is at/below the pane bottom
        // so a tall heading never bleeds over the modeline below. With
        // all-1.0 scales no row is ever clipped (exactly `viewport_height`
        // uniform rows fit), so this is a no-op for ordinary buffers.
        let pane_bottom = bounds.origin.y + bounds.size.height;

        // ── MO.2: click and drag ──────────────────────────────────
        //
        // Registered here rather than as a `div` listener because this
        // is the only place the element's BOUNDS exist, and every term
        // below is relative to them. `None` for popups, which are not
        // panes (see `EditorElement::mouse`).
        //
        // Everything the closures need is captured now: the handler
        // outlives the frame, and reaching back into `prepaint` later
        // would read a layout that has since been rebuilt. The clone is
        // O(visible rows) of short strings and mostly-empty vecs, next
        // to a paint that shapes every one of those rows.
        if let Some(target) = self.mouse.clone() {
            let geom = std::sync::Arc::new(MouseGeometry {
                bounds,
                row_tops: row_tops.clone(),
                rows: prepaint
                    .row_meta
                    .iter()
                    .enumerate()
                    .map(|(i, (line, text))| {
                        (
                            *line,
                            prepaint.row_segment.get(i).copied().unwrap_or(0),
                            text.clone(),
                        )
                    })
                    .collect(),
                coords: prepaint.inlay_offsets_per_row.clone(),
                splits: row_scales.clone(),
                text_origin_x,
                advance,
                leftcol,
                wrap_width: prepaint.wrap_width,
            });

            // A press positions; a move with the button still down
            // extends from where the press landed. Two events, one
            // resolver, differing by `extend` alone — the same split the
            // TUI peer makes, so the two cannot drift on what a drag
            // means.
            let press = (geom.clone(), target.clone());
            window.on_mouse_event(move |ev: &gpui::MouseDownEvent, phase, _window, cx| {
                if phase != gpui::DispatchPhase::Bubble || ev.button != gpui::MouseButton::Left {
                    return;
                }
                press.0.dispatch(&press.1, ev.position, false, cx);
            });
            let drag = (geom, target);
            window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _window, cx| {
                if phase != gpui::DispatchPhase::Bubble
                    || ev.pressed_button != Some(gpui::MouseButton::Left)
                {
                    return;
                }
                drag.0.dispatch(&drag.1, ev.position, true, cx);
            });
        }

        // Slice X3.full.3: per-row decoration backgrounds. Layered
        // bottom -> top so the strongest signal wins visually:
        //   cursorline (full row) -> doc_highlight -> hlsearch ->
        //   current_match -> visual -> substitute.
        // `paint_quad` overwrites (no blending in gpui 0.2.2), so
        // the last paint at a given (col, row) is what the user
        // sees. Inactive panes paint only the doc-highlight layer
        // (search / selection / substitute / cursorline are active-
        // pane state) so a tagged-but-inactive pane still hints at
        // symbol relations.
        if self.is_active && !prepaint.row_meta.is_empty() {
            // Cursorline: paint a full-row quad on whichever
            // visible row hosts the cursor — but only when
            // `:set cursorline` is on (`current-line-highlight`).
            // Mirrors the TUI gate so `:set nocursorline` works in
            // both renderers; default-off means no quad until opt-in.
            if self.cursorline_enabled
                && let Some((_, cur_row)) = prepaint.cursor_layout
            {
                let row_y = row_top(cur_row as usize);
                let pane_width = bounds.size.width;
                let row_bounds = Bounds::new(
                    point(bounds.origin.x, row_y),
                    gpui::size(pane_width, row_h(cur_row as usize)),
                );
                window.paint_quad(fill(row_bounds, rgb(self.cursorline_bg)));
            }
        }
        // Per-line range overlays (perf-plan slice E.1). Quads
        // were pre-built in `prepaint` (see
        // `overlay_quads_per_row` + `push_range_quads`); paint
        // here is an allocation-free walk that mirrors the
        // diagnostic-underline loop below. Layering order is
        // encoded by push order in the inner Vec — `paint_quad`
        // overwrites, so later quads win visually.
        for (row_idx, quads) in prepaint.overlay_quads_per_row.iter().enumerate() {
            if quads.is_empty() {
                continue;
            }
            let row_y = row_top(row_idx);
            if row_y >= pane_bottom {
                break;
            }
            for (col_start, col_end, color) in quads {
                let quad_x = col_x(row_idx, *col_start);
                // `FULL_ROW_COL_END` (code-block tint) extends to the pane's
                // right edge; a column can't name the edge, and the pane pixel
                // width is only known here. Everything else is column-bounded.
                let quad_w = if *col_end == FULL_ROW_COL_END {
                    (bounds.origin.x + bounds.size.width - quad_x).max(px(0.))
                } else {
                    col_x(row_idx, *col_end) - quad_x
                };
                let quad_bounds = Bounds::new(point(quad_x, row_y), size(quad_w, row_h(row_idx)));
                let rgb_bits = rgb(*color & OVERLAY_COLOR_MASK);
                if color & (OVERLAY_FIELD | OVERLAY_FIELD_EDGE) == 0 {
                    window.paint_quad(fill(quad_bounds, rgb_bits));
                    continue;
                }
                // A widget sits a pixel inside its row, so the widgets of
                // two lines one above the other read as two.
                let inset = Bounds::new(
                    point(quad_x, row_y + px(1.)),
                    size(quad_w, (row_h(row_idx) - px(2.)).max(px(0.))),
                );
                let quad = if color & OVERLAY_FIELD_EDGE != 0 {
                    fill(inset, gpui::transparent_black())
                        .border_widths(px(1.))
                        .border_color(rgb_bits)
                } else {
                    fill(inset, rgb_bits)
                };
                window.paint_quad(quad.corner_radii(px(FIELD_CORNER_RADIUS)));
            }
        }

        // Gutter.
        for (i, shaped_g) in prepaint.shaped_gutter.iter().enumerate() {
            // F.2: the gutter (line number) stays at the base font size,
            // vertically centered within the (possibly taller) row by
            // passing the row's height as the line box.
            let line_y = row_top(i);
            if line_y >= pane_bottom {
                break;
            }
            // DB.4: the shaped gutter text is `gutter_chars − content_left_pad`
            // cells wide (`format_gutter_text` omits the centring pad), while
            // the body starts at the full `gutter_width_px`. Paint the gutter
            // shifted right by the pad so its RIGHT edge meets the body —
            // otherwise the gutter (and its fold marker) strands at the pane's
            // left edge while the centred content sits far to the right. The
            // TUI peer gets this for free by folding the pad into `gutter_w`
            // and right-aligning the glyph. `content_left_pad` is 0 for
            // non-centred buffers, so this is a no-op off the dashboard.
            let gutter_x = bounds.origin.x + prepaint.glyph_advance * self.content_left_pad as f32;
            let origin = point(gutter_x, line_y);
            if let Err(err) = shaped_g.paint(origin, row_h(i), window, cx) {
                tracing::warn!(
                    target: "lattice_gpui::editor_element",
                    row = i,
                    pane = self.pane_idx,
                    error = ?err,
                    "gutter ShapedLine::paint failed"
                );
            }
        }

        // Text body. S4.final.f: `paint_cells_row` is the default
        // for active-pane document bodies when `ui.ligatures=false`.
        // When `ui.ligatures=true` (LG.1), bg quads still come from
        // the cell matrix (for syntax-token backgrounds) but glyphs
        // are emitted by `ShapedLine::paint` — which shapes the full
        // multi-char TextRun so OpenType ligature sequences form.
        // Folded rows / boot frames / buffer-switch gaps / inactive
        // panes (`cell_matrix == None`) fall through to
        // `ShapedLine::paint` — same behaviour regardless of the
        // ligatures flag.
        let ligatures = self.theme.ligatures;
        let use_paint_cells = self.cell_matrix.is_some();
        for (i, shaped_line) in prepaint.shaped_text.iter().enumerate() {
            let line_y = row_top(i);
            if line_y >= pane_bottom {
                break;
            }
            let origin = point(text_origin_x, line_y);
            let painted_via_cells = if use_paint_cells {
                let row_meta_entry = prepaint.row_meta.get(i);
                match (self.cell_matrix.as_ref(), row_meta_entry) {
                    (Some(matrix), Some((line_idx, line_text))) => {
                        match matrix.row_at_source_line(*line_idx) {
                            // 2026-06-03 fix: mirror prepaint's
                            // cell-row filter
                            // (`!cells.is_empty() || line.is_empty()`).
                            // An empty cells row over a NON-empty line
                            // means the cells worker hasn't produced
                            // content for this composed row yet (the
                            // multibuffer search view's composed lines
                            // sit empty in the matrix until covered).
                            // prepaint already built the correct legacy
                            // `ShapedLine` for it; painting the empty
                            // cells row here draws zero glyphs AND sets
                            // `painted_via_cells = true`, suppressing
                            // that ShapedLine — which blanked the first
                            // match line on the active pane (inactive
                            // panes have `cell_matrix == None`, so they
                            // always took the ShapedLine path and looked
                            // correct). Fall through to ShapedLine when
                            // the cells row can't cover the line.
                            Some(cell_row)
                                if !cell_row.cells.is_empty() || line_text.is_empty() =>
                            {
                                // W.5 (soft-wrap): paint only this
                                // display row's wrap segment. `segment`
                                // slices `[seg·w, (seg+1)·w)`; with
                                // `wrap_width == 0` segment 0 is the
                                // whole row (byte-identical to pre-W.5).
                                let seg = prepaint.row_segment.get(i).copied().unwrap_or(0);
                                let seg_cells = cell_row.segment(seg, prepaint.wrap_width);
                                // HS.1b: pan ordinary rows left by
                                // `leftcol` cells (wrap off) so column
                                // `leftcol` paints at `text_origin_x`.
                                // Heading-split rows keep their prefix
                                // math and are not offset yet.
                                let seg_cells = if leftcol > 0
                                    && row_split.get(i).is_none_or(|s| s.is_none())
                                {
                                    &seg_cells[(leftcol as usize).min(seg_cells.len())..]
                                } else {
                                    seg_cells
                                };
                                // A continuation segment with no cells but
                                // whose fallback ShapedLine carries text
                                // (column models diverged) falls through so
                                // the ShapedLine segment paints it.
                                if seg_cells.is_empty() && seg > 0 && !line_text.is_empty() {
                                    false
                                } else {
                                    // F.2/F.3 (Thread F): a scaled row paints
                                    // in N pieces sharing ONE baseline — each
                                    // piece's column run at its own scale
                                    // (base markers, scaled title; base mark
                                    // blocks, scaled wordmark). Ordinary rows
                                    // paint once at base (byte-identical to
                                    // pre-F.2). LG.1 ligatures-on emits bg-only
                                    // here + glyphs via the ShapedLine
                                    // fallback.
                                    match row_split.get(i) {
                                        Some(Some(sl)) => {
                                            // Shared baseline = the tallest
                                            // piece's ascent, so base pieces
                                            // sit on the scaled baseline.
                                            let shared_ascent = prepaint.text_ascent * sl.max_scale;
                                            for p in &sl.pieces {
                                                let start =
                                                    (p.start_col as usize).min(seg_cells.len());
                                                let end = ((p.start_col + p.cols) as usize)
                                                    .min(seg_cells.len());
                                                let piece_cells = &seg_cells[start..end];
                                                let piece_origin = point(
                                                    origin.x + sl.x_offset(p.start_col, advance),
                                                    line_y,
                                                );
                                                if ligatures {
                                                    crate::paint_cells::paint_cells_row_bg_only(
                                                        piece_cells,
                                                        piece_origin,
                                                        advance * p.scale,
                                                        row_h(i),
                                                        window,
                                                    );
                                                } else {
                                                    crate::paint_cells::paint_cells_row(
                                                        piece_cells,
                                                        piece_origin,
                                                        advance * p.scale,
                                                        row_h(i),
                                                        shared_ascent,
                                                        &prepaint.font,
                                                        prepaint.font_size * p.scale,
                                                        self.theme.foreground,
                                                        &self.glyph_resolver,
                                                        window,
                                                    );
                                                }
                                            }
                                            // ligatures: glyphs still come
                                            // from the ShapedLine fallback.
                                            !ligatures
                                        }
                                        _ => {
                                            let ghost = prepaint
                                                .ghost
                                                .as_ref()
                                                .filter(|g| g.row == i)
                                                .map(|g| (g.cell as usize, g.shaped.width));
                                            for (cells, at) in
                                                split_at_ghost(seg_cells, origin, advance, ghost)
                                            {
                                                if ligatures {
                                                    crate::paint_cells::paint_cells_row_bg_only(
                                                        cells,
                                                        at,
                                                        advance,
                                                        row_h(i),
                                                        window,
                                                    );
                                                } else {
                                                    crate::paint_cells::paint_cells_row(
                                                        cells,
                                                        at,
                                                        advance,
                                                        row_h(i),
                                                        prepaint.text_ascent,
                                                        &prepaint.font,
                                                        prepaint.font_size,
                                                        self.theme.foreground,
                                                        &self.glyph_resolver,
                                                        window,
                                                    );
                                                }
                                            }
                                            !ligatures
                                        }
                                    }
                                }
                            }
                            _ => false,
                        }
                    }
                    _ => false,
                }
            } else {
                false
            };
            if !painted_via_cells {
                // F.2/F.3: fallback (inactive / folded / ligatures-glyph /
                // virtual-row) path. A scaled row paints its N pre-shaped
                // pieces side by side, all sharing one baseline so base
                // pieces stay base-size — kept consistent with the active
                // cell path above so a focus change never resizes anything
                // ([[feedback_decorations_update_in_place]]).
                match row_split.get(i) {
                    Some(Some(sl)) => {
                        // Align baselines: gpui paints a line's baseline at
                        // `origin.y + (line_height + ascent - descent)/2`
                        // (text_system/line.rs). The tallest piece defines
                        // the baseline (painted at `line_y`); every shorter
                        // piece shifts DOWN so its baseline matches.
                        let h = row_h(i);
                        let max_ad = sl
                            .pieces
                            .iter()
                            .map(|p| p.shaped.ascent - p.shaped.descent)
                            .fold(Pixels::ZERO, |a, b| if b > a { b } else { a });
                        for p in &sl.pieces {
                            let piece_ad = p.shaped.ascent - p.shaped.descent;
                            let piece_y = line_y + (max_ad - piece_ad) * 0.5;
                            let piece_x = text_origin_x + sl.x_offset(p.start_col, advance);
                            let _ = p.shaped.paint(point(piece_x, piece_y), h, window, cx);
                        }
                    }
                    _ if prepaint.ghost.as_ref().is_some_and(|g| g.row == i) => {
                        if let Some(g) = prepaint.ghost.as_ref() {
                            let after = ghost_after_x(origin.x, advance, g.cell, g.shaped.width);
                            let _ = g.before.paint(origin, row_h(i), window, cx);
                            let _ = g.after.paint(point(after, line_y), row_h(i), window, cx);
                        }
                    }
                    _ => {
                        if let Err(err) = shaped_line.paint(origin, row_h(i), window, cx) {
                            tracing::warn!(
                                target: "lattice_gpui::editor_element",
                                line_index = self.scroll as usize + i,
                                pane = self.pane_idx,
                                error = ?err,
                                "text ShapedLine::paint failed"
                            );
                        }
                    }
                }
            }
        }

        // IG.4: indentation guides — a one-pixel rule down each marked
        // column, two pixels for the block enclosing the cursor.
        //
        // After the body glyphs so the rule sits over the (blank) cell
        // rather than under it, and before the diagnostic underlines so a
        // squiggle still wins where the two meet.
        //
        // Which columns carry a guide is decided once, in the producer
        // (`IndentBlock::paints_on`), so nothing here re-derives it and the
        // two renderer peers cannot drift. What differs from the TUI is
        // only the mechanism: a terminal cell can hold a box-drawing glyph,
        // this can hold a hairline that joins across rows into one line.
        if !self.indent_guides.is_empty() {
            let guide_fg = rgb(self.theme.indent_guide);
            let guide_fg_active = rgb(self.theme.indent_guide_active);
            let pane_right = bounds.origin.x + bounds.size.width;
            for (i, meta) in prepaint.row_meta.iter().enumerate() {
                let line_y = row_top(i);
                if line_y >= pane_bottom {
                    break;
                }
                // `u32::MAX` is the virtual-row sentinel (diff deletion
                // block, excerpt header). Such a row belongs to no source
                // line, so no guide passes through it.
                let (line_idx, _) = meta;
                if *line_idx == u32::MAX {
                    continue;
                }
                let marks = self.indent_guides.marks_for_line(*line_idx);
                if marks.is_empty() {
                    continue;
                }
                for guide in
                    crate::indent_guides::visible_guides(marks, self.indent_guide_active, leftcol)
                {
                    // `col_x` re-applies the `leftcol` pan, so hand it the
                    // absolute column the guide came from.
                    let x = col_x(i, guide.col + leftcol);
                    if x >= pane_right {
                        continue;
                    }
                    let colour = if guide.active {
                        guide_fg_active
                    } else {
                        guide_fg
                    };
                    window.paint_quad(fill(
                        Bounds::new(
                            point(x, line_y),
                            size(
                                px(crate::indent_guides::guide_width(guide.active)),
                                row_h(i),
                            ),
                        ),
                        colour,
                    ));
                }
            }
        }

        // GD.6c: strike through the quads that ask for it (a substitute
        // preview). After the text body so the line crosses the glyphs,
        // in the text colour, independent of which path painted them.
        for (row_idx, quads) in prepaint.overlay_quads_per_row.iter().enumerate() {
            let row_y = row_top(row_idx);
            if row_y >= pane_bottom {
                break;
            }
            for (col_start, col_end, color) in quads {
                if color & OVERLAY_STRIKE == 0 || *col_end == FULL_ROW_COL_END {
                    continue;
                }
                let x = col_x(row_idx, *col_start);
                let w = col_x(row_idx, *col_end) - x;
                let y = row_y + row_h(row_idx) * OVERLAY_STRIKE_ROW_FRACTION;
                window.paint_quad(fill(
                    Bounds::new(point(x, y), size(w, px(1.0))),
                    rgb(self.theme.foreground),
                ));
            }
        }

        // Slice X3.full.4: per-cell diagnostic underlines. Painted
        // after the text body so the underline sits visually under
        // the glyphs (2px quad along the row bottom). Pre-computed
        // in `prepaint` so this loop is allocation-free; segments
        // are already in combined-column space.
        for (row_idx, segs) in prepaint.diagnostic_segments_per_row.iter().enumerate() {
            if segs.is_empty() {
                continue;
            }
            let row_y = row_top(row_idx);
            if row_y >= pane_bottom {
                break;
            }
            let underline_y = row_y + row_h(row_idx) - px(2.0);
            for (col_start, col_end, color) in segs {
                if col_end <= col_start {
                    continue;
                }
                let quad_x = col_x(row_idx, *col_start);
                let quad_w = col_x(row_idx, *col_end) - quad_x;
                let quad_bounds = Bounds::new(point(quad_x, underline_y), size(quad_w, px(2.0)));
                window.paint_quad(fill(quad_bounds, rgb(*color)));
            }
        }

        // L4a.3 (lsp-architecture.md §15): inline cursor-line diagnostic
        // summary. Painted at the row's end-of-content x (after inlays),
        // per-frame — no cells-cache involvement (the summary is
        // cursor-transient interaction state, like the cursor / underline
        // overlays). Mirrors the TUI peer's `splice_virtual_text_into_spans`
        // eol splice ([[feedback_tui_gpui_parity]]).
        if let Some((row, end_col, shaped)) = &prepaint.inline_diag_overlay {
            let line_y = row_top(*row);
            if line_y < pane_bottom {
                // Prefer the cell matrix's painted column count
                // (source + inlay cells) × advance — the true end of
                // the line, matching the cursor's EOL x. Fall back to
                // the row's shaped width for wrapped (segment-local)
                // rows where the column count isn't a flat line width.
                let eol_x = match end_col {
                    Some(c) => text_origin_x + advance * (*c as f32),
                    None => text_origin_x + prepaint.shaped_text[*row].width,
                };
                if let Err(err) = shaped.paint(point(eol_x, line_y), row_h(*row), window, cx) {
                    tracing::warn!(
                        target: "lattice_gpui::editor_element",
                        row = *row,
                        pane = self.pane_idx,
                        error = ?err,
                        "inline diagnostic summary ShapedLine::paint failed"
                    );
                }
            }
        }

        // Fold summary (` ⋯ N lines`) trailing each collapsed head row.
        // Same end-of-row placement as the inline diagnostic summary
        // above; painted after the body so it sits over the row's
        // background but under the cursor.
        for (row, end_col, shaped) in &prepaint.fold_summary_overlays {
            let line_y = row_top(*row);
            if line_y >= pane_bottom {
                continue;
            }
            // `col_x` (not `advance * col`) so the trailer clears a
            // SCALED heading: on a markdown `#` row the title is drawn
            // at `font_size * title_scale`, so the row's real advance is
            // wider than the uniform column metric and the summary would
            // otherwise be painted over the heading text.
            let eol_x = col_x(*row, *end_col);
            if let Err(err) = shaped.paint(point(eol_x, line_y), row_h(*row), window, cx) {
                tracing::warn!(
                    target: "lattice_gpui::editor_element",
                    row = *row,
                    pane = self.pane_idx,
                    error = ?err,
                    "fold summary ShapedLine::paint failed"
                );
            }
        }

        if let Some(g) = prepaint.ghost.as_ref() {
            let line_y = row_top(g.row);
            if line_y < pane_bottom
                && let Err(err) =
                    g.shaped
                        .paint(point(col_x(g.row, g.col), line_y), row_h(g.row), window, cx)
            {
                tracing::warn!(
                    target: "lattice_gpui::editor_element",
                    row = g.row,
                    pane = self.pane_idx,
                    error = ?err,
                    "ghost text ShapedLine::paint failed"
                );
            }
        }

        // Cursor (painted on top for bar/underline; block re-stamps
        // the covered char in cursor_foreground via shaped_cursor_char).
        if let (Some(cursor), Some((char_col, row))) = (&self.cursor, prepaint.cursor_layout) {
            // F.2: a cursor on a heading row uses that column's scale +
            // the row height so the block/bar/underline matches the glyph
            // it covers — base over the markers, scaled over the title.
            let advance = prepaint.glyph_advance * col_scale(row as usize, char_col);
            let row_height = row_h(row as usize);
            let cursor_x = col_x(row as usize, char_col);
            let cursor_y = row_top(row as usize);
            // F.2: cursor clipped past the pane bottom (variable-height
            // overflow) — nothing more to paint (this is the last block).
            if cursor_y >= pane_bottom {
                return;
            }
            let origin = point(cursor_x, cursor_y);
            match cursor.shape {
                CursorShape::Block => {
                    let cell = Bounds::new(origin, size(advance, row_height));
                    window.paint_quad(fill(cell, rgb(self.theme.cursor_background)));
                    if let Some(shaped) = &prepaint.shaped_cursor_char
                        && let Err(err) = shaped.paint(origin, row_height, window, cx)
                    {
                        tracing::warn!(
                            target: "lattice_gpui::editor_element",
                            pane = self.pane_idx,
                            error = ?err,
                            "cursor char ShapedLine::paint failed"
                        );
                    }
                }
                CursorShape::Bar => {
                    let bar = Bounds::new(origin, size(px(2.0), row_height));
                    window.paint_quad(fill(bar, rgb(self.theme.cursor_background)));
                }
                CursorShape::Underline => {
                    let underline_origin = point(origin.x, origin.y + row_height - px(2.0));
                    let underline = Bounds::new(underline_origin, size(advance, px(2.0)));
                    window.paint_quad(fill(underline, rgb(self.theme.cursor_background)));
                }
            }
        }

        // Inline media. Each block's pixels are drawn over its blanked
        // rows, aspect-preserved inside the reserved box and clipped to the
        // pane.
        //
        // Nothing here reads a file or decodes anything: `paint` consults a
        // cache that `lattice-media` filled off-thread. A miss draws nothing
        // at all and leaves the reserved rows blank — the block already
        // reserved its space from its intrinsic size, so the document does
        // not reflow when the pixels arrive.
        for m in &prepaint.media {
            let Some(pixels) = self.media_pixels.get(&m.block) else {
                continue;
            };
            let top = row_top(m.first_row);
            let box_h = (0..m.row_count)
                .map(|i| row_h(m.first_row + i))
                .fold(Pixels::ZERO, |a, b| a + b);
            // Start where TEXT starts, not where the pane does — an image
            // aligns with the content column, clear of gutter and signs.
            let origin_x = text_origin_x;
            let box_w = (bounds.origin.x + bounds.size.width) - origin_x;

            // Fit inside the box, preserving aspect. The box came from the
            // same intrinsic size, so this is normally a no-op — it matters
            // when the pane has been resized since the block resolved, where
            // drawing at the stale size would overflow into the text below.
            let dims = pixels.size(0);
            let (iw, ih) = (i32::from(dims.width) as f32, i32::from(dims.height) as f32);
            if iw <= 0.0 || ih <= 0.0 {
                continue;
            }
            let scale = (f32::from(box_w) / iw).min(f32::from(box_h) / ih).min(1.0);
            let draw_w = px(iw * scale);
            let draw_h = px(ih * scale);

            let img_bounds = Bounds {
                origin: point(origin_x, top),
                size: size(draw_w, draw_h),
            };
            // A failed upload must not take the frame down — the rows stay
            // blank and the next frame retries.
            if let Err(err) = window.paint_image(
                img_bounds,
                gpui::Corners::default(),
                pixels.clone(),
                0,
                false,
            ) {
                tracing::debug!(?err, "media block paint failed; leaving the box blank");
            }
        }

        // DB.4-gpui: the dashboard branding, painted as a 2-D composition
        // over the (blanked) BrandingBlock rows — the mark as crisp square
        // quads (absent grid cells = cut corners preserved), TOP-ALIGNED
        // with the "Lattice" wordmark so the mark's top edge lines up
        // precisely with the wordmark's cap-height top (not vertically
        // centred against the whole title+subtitle block — that visibly
        // sinks the mark below the title). The subtitle sits on its own
        // line below, slightly larger than body text so it stands out,
        // starting at the SAME pen origin as the wordmark. The knobs below
        // (mark↔text gap, title↔subtitle gap, subtitle scale) are
        // deliberately in one place so the look can be dialled in-app.
        if let Some(b) = &prepaint.branding {
            let clamp0 = |p: Pixels| if p < Pixels::ZERO { Pixels::ZERO } else { p };
            let word_scale = 3.7_f32; // "Lattice" font scale vs base

            // Shape the wordmark (scaled) + tagline (slightly-larger-than-
            // body). Empty strings degrade to a single space so
            // `shape_line` never sees a zero-length input.
            let word_fs = prepaint.font_size * word_scale;
            let word_color = if b.wordmark.1 == 0 {
                self.theme.foreground
            } else {
                b.wordmark.1
            };
            let word_text = if b.wordmark.0.is_empty() {
                " ".to_string()
            } else {
                b.wordmark.0.clone()
            };
            let word_run = TextRun {
                len: word_text.len(),
                font: prepaint.font.clone(),
                color: rgb(word_color).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let word_shaped = window.text_system().shape_line(
                SharedString::from(word_text),
                word_fs,
                &[word_run],
                None,
            );
            let tag_scale = 1.15_f32; // subtitle: slightly bigger than body, to stand out
            let tag_fs = prepaint.font_size * tag_scale;
            let tag_color = if b.tagline.1 == 0 {
                self.theme.foreground
            } else {
                b.tagline.1
            };
            let tag_text = if b.tagline.0.is_empty() {
                " ".to_string()
            } else {
                b.tagline.0.clone()
            };
            let tag_run = TextRun {
                len: tag_text.len(),
                font: prepaint.font.clone(),
                color: rgb(tag_color).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let tag_shaped = window.text_system().shape_line(
                SharedString::from(tag_text),
                tag_fs,
                &[tag_run],
                None,
            );

            // Shape the version string at base font size (not the 3.7×
            // wordmark scale) so it reads as regular body-sized text.
            let ver_color = if b.version.1 == 0 {
                self.theme.foreground
            } else {
                b.version.1
            };
            let ver_text = if b.version.0.is_empty() {
                " ".to_string()
            } else {
                b.version.0.clone()
            };
            let ver_run = TextRun {
                len: ver_text.len(),
                font: prepaint.font.clone(),
                color: rgb(ver_color).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let ver_shaped = window.text_system().shape_line(
                SharedString::from(ver_text),
                prepaint.font_size,
                &[ver_run],
                None,
            );

            // Tight (no built-in leading padding) glyph extents: painting
            // at `line_height == ascent - descent` makes `ShapedLine::paint`
            // put the glyph top EXACTLY at the given origin (zero padding),
            // so "mark top == wordmark top" is exact, not approximate.
            // "Lattice" has no descenders, so its VISIBLE height (top of
            // "L" to baseline) is `ascent` alone — `ascent - descent` is the
            // full glyph BOX (including the empty space reserved below the
            // baseline for descenders like g/y), which is why deriving the
            // mark from it made the mark overshoot past "Lattice"'s
            // baseline. `ascent` is the anatomically precise reference.
            let word_h = word_shaped.ascent;
            let tag_h = tag_shaped.ascent - tag_shaped.descent;
            let title_subtitle_gap = word_h * 0.4; // push the subtitle clearly onto its own line

            // The mark is scaled up 1.5× from the wordmark cap height so the
            // logo tiles are visibly larger and balanced against the large
            // 3.7× wordmark. Square tiles; no gap between them.
            let mark_h = word_h * 1.5;
            let tile_h = mark_h * (1.0 / b.mark_rows.max(1) as f32);
            let tile_w = tile_h;
            let mark_w = tile_w * (b.mark_cols as f32);
            let mark_text_gap = tile_w * 1.4;

            let block_h = mark_h.max(word_h + title_subtitle_gap + tag_h);

            // The blanked branding rows reserve this vertical box; centre
            // the composition's bounding box within it (vertical only).
            let box_top = row_top(b.first_row);
            let box_h = line_height * (b.row_count as f32);
            let block_top = box_top + clamp0((box_h - block_h) * 0.5);

            // Horizontal placement: start at `text_origin_x`, the SAME
            // left edge every other dashboard row uses. The host already
            // centres the whole dashboard's content column in the pane via
            // `content_left_pad` (baked into `gutter_width_px` — see
            // `crates/lattice-host/src/dispatch.rs` `rebuild_option_cache`
            // and `dashboard.md` §5.3 "rows are left-aligned within the
            // gutter, so the mark's columns line up"). Re-centring here
            // against the raw pane width — what an earlier version of this
            // code did — computes a DIFFERENT reference than the rest of
            // the page, which is exactly what made the branding look
            // off-centre relative to the body text below it.
            let mark_x = text_origin_x;
            let mark_y = block_top;
            for (r, c, color) in &b.tiles {
                let tx = mark_x + tile_w * (*c as f32);
                let ty = mark_y + tile_h * (*r as f32);
                window.paint_quad(fill(
                    Bounds::new(point(tx, ty), size(tile_w, tile_h)),
                    rgb(*color),
                ));
            }

            // Wordmark — glyph top exactly at `block_top` (tight line
            // height `word_h` means zero built-in padding, so this is
            // exact, not approximate).
            let text_x = mark_x + mark_w + mark_text_gap;
            let _ = word_shaped.paint(point(text_x, block_top), word_h, window, cx);

            // Version — base font size, painted after the wordmark with
            // a small gap, baselines aligned so the text sits on the same
            // invisible line as the bottom of the brand name.
            if !b.version.0.is_empty() {
                let ver_gap = px(6.0);
                let ver_x = text_x + word_shaped.width + ver_gap;
                let ver_h = ver_shaped.ascent - ver_shaped.descent;
                let ver_y = block_top + word_shaped.ascent - ver_shaped.ascent;
                let _ = ver_shaped.paint(point(ver_x, ver_y), ver_h, window, cx);
            }

            // Subtitle — same pen origin `text_x` is not quite enough: a
            // larger font's left side-bearing (the gap between the pen
            // origin and the glyph's visible ink) is proportionally larger
            // in absolute pixels than a smaller font's, so pinning both to
            // the same pen origin leaves the subtitle's ink start slightly
            // LEFT of the wordmark's ink start. `bearing_frac` is an
            // approximation of that side-bearing as a fraction of font
            // size (gpui doesn't expose per-glyph ink bounds here); nudge
            // it if the "A" and "L" ink still don't line up exactly.
            let bearing_frac = 0.055_f32;
            let tag_indent = (word_fs - tag_fs) * bearing_frac;
            let tag_top = block_top + word_h + title_subtitle_gap;
            let _ = tag_shaped.paint(point(text_x + tag_indent, tag_top), tag_h, window, cx);
        }
    }
}

/// MO.2: everything a click handler needs, captured at paint time.
///
/// Captured rather than looked up later because the handler outlives
/// the frame that registered it: by the time a click arrives the
/// prepaint state has been rebuilt, and reading it then would resolve
/// against a layout the user never clicked on.
struct MouseGeometry {
    bounds: Bounds<Pixels>,
    /// Cumulative row tops. Rows are NOT uniform height — a scaled
    /// heading is taller — so the row under a y is a search over these
    /// rather than a division.
    row_tops: Vec<Pixels>,
    /// Per painted row: source line, wrap segment, and the row's source
    /// text.
    rows: Vec<(u32, u32, String)>,
    coords: Vec<RowCoords>,
    splits: Vec<ColumnScale>,
    text_origin_x: Pixels,
    advance: Pixels,
    leftcol: u32,
    wrap_width: u32,
}

impl MouseGeometry {
    /// Window position → buffer position, or `None` outside the pane.
    fn resolve(&self, pos: gpui::Point<Pixels>) -> Option<(u32, u32)> {
        if !self.bounds.contains(&pos) {
            return None;
        }
        // The last row whose top is at or above the click. Inverting the
        // cumulative stack rather than dividing by a line height is what
        // makes a click on a scaled heading land on the heading.
        let row = self.row_tops.iter().rposition(|t| *t <= pos.y)?;
        let (line, segment, text) = self.rows.get(row)?;
        let coords = self.coords.get(row)?;
        let split = self.splits.get(row);

        // The row's own column space, then the line's. Under wrap a
        // continuation row starts `segment * wrap_width` into the
        // logical line; with wrap off `wrap_width` is 0 and `leftcol`
        // carries the pan instead (inside `column_origin_x`), so the two
        // terms are never both live.
        let max_col = byte_to_combined_col(text, text.len(), coords) as u32;
        let col = x_to_column(
            split,
            pos.x,
            self.text_origin_x,
            self.advance,
            self.leftcol,
            max_col,
        );
        let logical = segment * self.wrap_width + col;
        let byte = crate::hit_test::combined_col_to_byte(text, logical, coords);
        Some((*line, byte as u32))
    }

    fn dispatch(
        &self,
        target: &MouseTarget,
        pos: gpui::Point<Pixels>,
        extend: bool,
        cx: &mut gpui::App,
    ) {
        let Some((line, byte)) = self.resolve(pos) else {
            return;
        };
        let pane = target.pane_id;
        let _ = target.view.update(cx, |view, cx| {
            view.app
                .dispatch_action(lattice_host::action::Action::MouseGoto {
                    pane,
                    line,
                    byte,
                    extend,
                });
            cx.notify();
        });
    }
}

/// The x origin of display column `col` on a row.
///
/// Extracted so `paint`'s `col_x` and MO.2's click inverse read ONE
/// expression. Two things live in here that a naive `advance * col`
/// misses, and each is a class of click landing in the wrong place:
/// per-token scaling on a heading row (the advance is not uniform
/// across the row), and horizontal scroll (`leftcol` pans ordinary
/// rows left).
pub(crate) fn column_origin_x(
    split: Option<&ColumnScale>,
    col: u32,
    text_origin_x: Pixels,
    advance: Pixels,
    leftcol: u32,
) -> Pixels {
    match split.filter(|s| !s.is_empty()) {
        // Scaled rows: sum each preceding piece's scaled advance.
        // No h-scroll offset on scaled content yet (follow-up).
        Some(sl) => text_origin_x + sl.x_offset(col, advance),
        // Ordinary rows pan left by `leftcol` (wrap off).
        None => text_origin_x + advance * (col.saturating_sub(leftcol) as f32),
    }
}

/// MO.2: which display column an x coordinate falls in — the inverse of
/// [`column_origin_x`], and derived from it by binary search for the
/// same reason every other inverse in this feature is: it cannot
/// disagree with where the glyph was painted, because it *is* the
/// function that placed it. A scaled heading row and a horizontally
/// scrolled row come out right without this knowing what either is.
///
/// Returns the column the x is *inside*, which is conventional caret
/// placement for a click, and clamps to `max_col` for an x past the end
/// of the row's text — a window reports a position for every pixel in
/// the pane, so that is the ordinary case.
pub(crate) fn x_to_column(
    split: Option<&ColumnScale>,
    x: Pixels,
    text_origin_x: Pixels,
    advance: Pixels,
    leftcol: u32,
    max_col: u32,
) -> u32 {
    let mut lo = 0u32;
    let mut hi = max_col;
    while lo < hi {
        // Bias up so `lo = mid` advances; rounding down fails to
        // terminate on `hi == lo + 1`.
        let mid = lo + (hi - lo).div_ceil(2);
        if column_origin_x(split, mid, text_origin_x, advance, leftcol) <= x {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// The character a block cursor at `byte` re-stamps: the one painted in
/// its cell. Usually the source char at `byte`, but a byte inside a
/// concealed range is not painted — its caret sits at the range's start
/// column ([`lattice_cells::subtract_conceals`]), where the first char
/// PAST the range is drawn. Stamping the hidden char instead would show
/// the `)` of a concealed link under the cursor; the terminal peer shows
/// the cell's own glyph, so this keeps the two block cursors alike.
///
/// A `byte` inside a multi-byte character means that character, as in
/// [`byte_to_combined_col`], which places the cursor.
fn block_cursor_char(line: &str, byte: usize, coords: &RowCoords) -> char {
    let ci = line[..line.floor_char_boundary(byte)].chars().count() as u32;
    let shown = coords
        .conceals
        .iter()
        .find(|(start, end)| *start <= ci && ci < *end)
        .map_or(ci, |(_, end)| *end);
    line.chars().nth(shown as usize).unwrap_or(' ')
}

/// Convert a utf-8 byte offset within `line` to a char column in
/// the inlay-spliced combined line. `inlay_offsets` is a sorted
/// slice of `(orig_byte, char_width)`: every inlay whose
/// `orig_byte <= byte` shifts the column by its `char_width` (the
/// element splices inlay text BEFORE the char at `orig_byte`).
///
/// Empty `inlay_offsets` reduces this to a plain
/// `line[..byte].chars().count()` -- the slice-X3.full.3 behaviour
/// before inlay support landed.
///
/// Saturating: `byte >= line.len()` returns the line's char count
/// plus the sum of every inlay's `char_width`.
pub fn byte_to_combined_col(line: &str, byte: usize, coords: &RowCoords) -> usize {
    // Defensive (2026-06-03): a `byte` that lands inside a
    // multi-byte char (e.g. an em-dash `—`, 3 bytes) would panic
    // the `line[..byte]` slice below. Floor to the containing
    // char's start — the column of the char this byte belongs
    // to. Never panic on the paint hot path (CLAUDE.md).
    let byte = {
        let mut b = byte.min(line.len());
        while b > 0 && !line.is_char_boundary(b) {
            b -= 1;
        }
        b
    };
    let base = if byte >= line.len() {
        line.chars().count()
    } else {
        line[..byte].chars().count()
    };
    let inlay_shift: usize = coords
        .inlays
        .iter()
        .filter(|(orig, _)| (*orig as usize) <= byte)
        .map(|(_, w)| *w as usize)
        .sum();
    // H.3: conceal removes columns where inlays add them. The clamp for
    // a position INSIDE a hidden range lives in `lattice-cells` so this
    // peer and the display substrate cannot drift — the symptom of a
    // stale copy is a caret sitting off its own match on one renderer
    // and not the other. `base` is the source column, which is the
    // space conceal ranges are expressed in.
    lattice_cells::subtract_conceals((base + inlay_shift) as u32, base as u32, &coords.conceals)
        as usize
}

/// Push a field widget for each of `fields`: a body quad in `fill` and an
/// outline quad in the field's `edge` colour, both over exactly the columns
/// the value's text occupies in `line` (a source line, `coords` its inlays
/// and conceals). A field that occupies no column, all concealed, gets none.
pub fn push_field_quads(
    quads: &mut Vec<(u32, u32, u32)>,
    fields: &[lattice_core::FieldSpan],
    line: &str,
    coords: &RowCoords,
    fill: u32,
    edge: impl Fn(lattice_core::FieldKind) -> u32,
) {
    for f in fields {
        let start = byte_to_combined_col(line, f.start as usize, coords) as u32;
        let end = byte_to_combined_col(line, f.end as usize, coords) as u32;
        if end <= start {
            continue;
        }
        quads.push((start, end, (fill & OVERLAY_COLOR_MASK) | OVERLAY_FIELD));
        quads.push((
            start,
            end,
            (edge(f.kind) & OVERLAY_COLOR_MASK) | OVERLAY_FIELD_EDGE,
        ));
    }
}

/// Push a `(col_start, col_end_exclusive, color)` tuple for every
/// `ranges[i]` that intersects `line_idx`'s row, in combined-column
/// space (i.e. after inlay-offset splicing). Same shape as
/// `diagnostic_segments_per_row`. `line_text` + `inlay_offsets`
/// drive the utf-8 byte → combined-char-column conversion
/// (monospace advance assumption matches the cursor + gutter maths).
///
/// Perf-plan slice E.1 moves this work from the hot paint loop
/// (formerly `paint_range_overlay`) into `prepaint`, so the
/// painter just walks pre-built tuples without re-computing
/// intersections or byte-to-column conversions per frame.
///
/// Slice X3.full.3 paints BACKGROUNDS only — the underlying
/// syntax colours of the text remain unchanged. Vim's classic
/// "current_match inverts fg" is deferred until a slice that
/// re-shapes the covered text with a different `TextRun`; the bg
/// alone is enough to make matches visible against the syntax
/// palette.
pub fn push_range_quads(
    out: &mut Vec<(u32, u32, u32)>,
    ranges: &[lattice_core::protocol::position::Range],
    line_idx: u32,
    line_text: &str,
    inlay_offsets: &RowCoords,
    color: u32,
) {
    let line_len = line_text.len();
    for r in ranges {
        if line_idx < r.start.line || line_idx > r.end.line {
            continue;
        }
        let start_byte = if line_idx == r.start.line {
            (r.start.byte as usize).min(line_len)
        } else {
            0
        };
        let end_byte = if line_idx == r.end.line {
            (r.end.byte as usize).min(line_len)
        } else {
            line_len
        };
        if end_byte <= start_byte {
            continue;
        }
        let col_start = byte_to_combined_col(line_text, start_byte, inlay_offsets) as u32;
        let col_end = byte_to_combined_col(line_text, end_byte, inlay_offsets) as u32;
        if col_end <= col_start {
            continue;
        }
        out.push((col_start, col_end, color));
    }
}

/// SI.12: one row's quads for a mode's range highlights, each in its
/// element's colour (`color_of`); an element with no background paints
/// nothing.
pub fn push_mode_highlight_quads(
    out: &mut Vec<(u32, u32, u32)>,
    spans: &[lattice_host::render_state::ModeHighlightSpan],
    line_idx: u32,
    line_text: &str,
    inlay_offsets: &RowCoords,
    color_of: impl Fn(lattice_host::ui::theme::ElementId) -> Option<u32>,
) {
    for span in spans {
        if let Some(color) = color_of(span.element) {
            push_range_quads(
                out,
                std::slice::from_ref(&span.range),
                line_idx,
                line_text,
                inlay_offsets,
                color,
            );
        }
    }
}

/// Slice X3.full.4 helper: build a `(combined_text, runs,
/// inlay_offsets)` triple for one visible line, splicing inlay
/// virtual text into the line at each hint's byte offset.
///
/// - `combined_text` is the line text with inlay strings inserted
///   at each `(orig_byte, _)` position; passed to
///   `WindowTextSystem::shape_line` as-is.
/// - `runs` colours every byte of `combined_text`. Adjacent chars
///   with the same colour merge into one run (the analogue of
///   `build_text_runs`'s collapse); inlay chars always carry
///   `inlay_color` and so break the merge across their boundary.
/// - `inlay_offsets` is `[(orig_byte, char_width)]` sorted by
///   `orig_byte`. Each entry records that an inlay of `char_width`
///   chars was inserted BEFORE byte `orig_byte` of the original
///   line -- so cursor + decoration code can apply the shift via
///   `byte_to_combined_col`.
///
/// `inlays` MUST be sorted by `orig_byte` ascending. Trailing
/// hints whose `orig_byte >= line.len()` paint at end-of-line.
pub fn build_line_with_inlays(
    line: &str,
    spans: &[StyledSpan],
    inlays: &[(usize, &str)],
    font: &gpui::Font,
    inlay_color: u32,
    resolved: &lattice_host::ui::theme::ResolvedTheme,
    ids: &lattice_host::ui::theme::BuiltinElementIds,
) -> (String, Vec<TextRun>, Vec<(u32, u32)>) {
    let inlay_byte_total: usize = inlays.iter().map(|(_, t)| t.len()).sum();
    let mut b = LineRunBuilder::new(font, line.len() + inlay_byte_total);

    let mut inlay_idx = 0usize;
    for (orig_byte, ch) in line.char_indices() {
        while inlay_idx < inlays.len() && inlays[inlay_idx].0 <= orig_byte {
            let (off, text) = inlays[inlay_idx];
            let char_width = text.chars().count() as u32;
            b.inlay_offsets.push((off as u32, char_width));
            b.emit(text, inlay_color);
            inlay_idx += 1;
        }
        let color = syntax_color(style_at(spans, orig_byte), resolved, ids);
        let mut buf = [0u8; 4];
        b.emit(ch.encode_utf8(&mut buf), color);
    }
    // Trailing inlays at or past EOL.
    while inlay_idx < inlays.len() {
        let (off, text) = inlays[inlay_idx];
        let char_width = text.chars().count() as u32;
        b.inlay_offsets.push((off as u32, char_width));
        b.emit(text, inlay_color);
        inlay_idx += 1;
    }
    b.finish()
}

/// Internal builder for `build_line_with_inlays`. Tracks the
/// in-progress text run so adjacent same-colour chars merge.
struct LineRunBuilder<'a> {
    combined: String,
    runs: Vec<TextRun>,
    inlay_offsets: Vec<(u32, u32)>,
    font: &'a gpui::Font,
    current_color: u32,
    current_len: usize,
    started: bool,
}

impl<'a> LineRunBuilder<'a> {
    fn new(font: &'a gpui::Font, capacity: usize) -> Self {
        Self {
            combined: String::with_capacity(capacity),
            runs: Vec::new(),
            inlay_offsets: Vec::new(),
            font,
            current_color: 0,
            current_len: 0,
            started: false,
        }
    }

    fn emit(&mut self, s: &str, color: u32) {
        if !self.started {
            self.current_color = color;
            self.current_len = s.len();
            self.started = true;
        } else if color == self.current_color {
            self.current_len += s.len();
        } else {
            self.runs.push(make_run_with_color(
                self.current_color,
                self.current_len,
                self.font,
            ));
            self.current_color = color;
            self.current_len = s.len();
        }
        self.combined.push_str(s);
    }

    fn finish(mut self) -> (String, Vec<TextRun>, Vec<(u32, u32)>) {
        if self.started && self.current_len > 0 {
            self.runs.push(make_run_with_color(
                self.current_color,
                self.current_len,
                self.font,
            ));
        }
        (self.combined, self.runs, self.inlay_offsets)
    }
}

/// Build a flat fg-only [`TextRun`] for `len` utf-8 bytes —
/// the shape `build_line_with_inlays`'s [`LineRunBuilder`]
/// emits. Cell-derived runs go through
/// [`crate::cells_paint::cell_row_to_text_runs`] instead, which
/// carries modifier bits (S4.2). Kept `pub(crate)` for symmetry
/// with the rest of the legacy path; demote to `fn` once the
/// legacy path retires (S4.final).
pub(crate) fn make_run_with_color(color: u32, len: usize, font: &gpui::Font) -> TextRun {
    TextRun {
        len,
        font: font.clone(),
        color: rgb(color).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// Catppuccin Mocha overlay2 -- gutter line-number colour for
/// non-cursor lines.
const GUTTER_NORMAL_COLOR: u32 = 0x9399b2;
/// Fold-marker glyphs, shared with the TUI peer (`fold_glyph_for`):
/// `▾` on an open (expanded) foldable head, `▸` on a closed (collapsed)
/// one. Small triangles that render in any monospace font — no Nerd-Font
/// dependency. The colour is resolved per-marker from the theme
/// (`gutter.fold.open` / `gutter.fold.closed`) and carried in
/// `GutterLineMeta::fold_marker`, so these consts are glyph-only.
pub(crate) const FOLD_GLYPH_OPEN: char = '▾';
pub(crate) const FOLD_GLYPH_CLOSED: char = '▸';

/// W.5 (soft-wrap): continuation-row gutter marker. U+21AA
/// (rightwards arrow with hook); no Nerd-Font dependency, so it
/// renders in any monospace font. Matches the TUI peer's
/// `WRAP_CONT_MARKER` for cross-renderer parity.
const WRAP_CONT_MARKER: &str = "↪";
/// W.5: dim colour for the continuation marker (Catppuccin Mocha
/// surface2). Reads as "this row continues the line above" without
/// competing with the real line numbers.
const WRAP_CONT_GUTTER_COLOR: u32 = 0x585b70;

/// W.5 (soft-wrap): char range `[start, end)` of display segment
/// `seg` for a line of `total_chars` columns wrapped at `wrap_width`.
/// `wrap_width == 0` (wrapping off) returns the whole line on segment
/// 0. Segment boundaries match `lattice_cells::wrap_segments`, so the
/// renderer and the host scroll model agree on display-row counts.
/// The char range of a doc row's text that one shaped row carries.
///
/// Wrap on: the segment's slice ([`segment_char_range`]). Wrap off: the
/// whole line panned left by `leftcol`, exactly as the cell path slices
/// its cells (HS.1b) — this range feeds the `ShapedLine` that paints the
/// glyphs whenever ligatures are on, which is the default, so an unpanned
/// range here scrolled the cursor and the decorations (`col_x` subtracts
/// `leftcol`) but not the text under them. Heading-split rows are not
/// panned, on either path.
fn shaped_char_range(
    total_chars: usize,
    seg: u32,
    wrap_width: u32,
    leftcol: u32,
    heading_split: bool,
) -> (usize, usize) {
    if wrap_width > 0 {
        return segment_char_range(total_chars, seg, wrap_width);
    }
    let lo = if heading_split {
        0
    } else {
        (leftcol as usize).min(total_chars)
    };
    (lo, total_chars)
}

/// Text suggested at the cursor (`CompletionRenderState::ghost`), drawn
/// inside its row: the row's text after it moves right by its width, as
/// every editor with inline suggestions draws them. The caret stays in
/// front of it.
struct GhostSplit {
    /// The display row it is drawn in.
    row: usize,
    /// Its column, in the space `col_x` takes.
    col: u32,
    /// How many of the row's painted cells come before it.
    cell: u32,
    shaped: ShapedLine,
    /// The row's own text either side of it, for the paths that paint
    /// shaped text rather than cells.
    before: ShapedLine,
    after: ShapedLine,
}

/// Where a suggestion at display column `col` of a line goes: which of
/// the line's display rows it lands in, by offset into `segments` (each
/// row's wrap segment, in order), and its column there in the space
/// `col_x` takes — the line's column with wrapping off, the row's own
/// with it on. At a segment's end it stays in that row, where the caret
/// is. `None` when panned off to the left.
fn ghost_place(col: u32, wrap_width: u32, leftcol: u32, segments: &[u32]) -> Option<(usize, u32)> {
    if wrap_width == 0 {
        return (col >= leftcol && !segments.is_empty()).then_some((0, col));
    }
    let seg = col / wrap_width;
    let offset = segments.iter().rposition(|s| *s <= seg)?;
    let start = segments[offset].saturating_mul(wrap_width);
    Some((offset, col - start))
}

/// The x the text after a suggestion starts at: `cell` cells into the
/// row, plus the suggestion's width.
fn ghost_after_x(origin_x: Pixels, advance: Pixels, cell: u32, width: Pixels) -> Pixels {
    origin_x + advance * (cell as f32) + width
}

/// A row's cells either side of a suggestion — `ghost` is how many cells
/// come before it and its width — each with the origin it is painted at.
/// Without one, everything is in the first part.
fn split_at_ghost(
    cells: &[lattice_cells::Cell],
    origin: gpui::Point<Pixels>,
    advance: Pixels,
    ghost: Option<(usize, Pixels)>,
) -> [(&[lattice_cells::Cell], gpui::Point<Pixels>); 2] {
    let Some((at, width)) = ghost else {
        return [(cells, origin), (&[], origin)];
    };
    let (before, after) = cells.split_at(at.min(cells.len()));
    let after_x = ghost_after_x(origin.x, advance, before.len() as u32, width);
    [(before, origin), (after, point(after_x, origin.y))]
}

fn segment_char_range(total_chars: usize, seg: u32, wrap_width: u32) -> (usize, usize) {
    if wrap_width == 0 {
        return (0, total_chars);
    }
    let w = wrap_width as usize;
    let start = (seg as usize).saturating_mul(w).min(total_chars);
    let end = start.saturating_add(w).min(total_chars);
    (start, end)
}

/// W.5 (soft-wrap): slice a shaped line's `(combined, runs)` to the
/// char range `[char_start, char_end)` for one wrap segment,
/// preserving each run's style. `runs` are byte-length-keyed and
/// contiguous over `combined`; the slice keeps the per-run overlap
/// with the segment's byte window. Returns `(segment_text,
/// segment_runs)` whose run lengths sum to `segment_text.len()`,
/// ready for `shape_line`.
fn slice_runs_to_char_range(
    combined: &str,
    runs: &[TextRun],
    char_start: usize,
    char_end: usize,
) -> (String, Vec<TextRun>) {
    let byte_start = combined
        .char_indices()
        .nth(char_start)
        .map(|(b, _)| b)
        .unwrap_or(combined.len());
    let byte_end = combined
        .char_indices()
        .nth(char_end)
        .map(|(b, _)| b)
        .unwrap_or(combined.len());
    let seg_text = combined.get(byte_start..byte_end).unwrap_or("").to_string();
    let mut out: Vec<TextRun> = Vec::new();
    let mut pos = 0usize;
    for r in runs {
        let r_start = pos;
        let r_end = pos + r.len;
        pos = r_end;
        let lo = r_start.max(byte_start);
        let hi = r_end.min(byte_end);
        if hi > lo {
            let mut nr = r.clone();
            nr.len = hi - lo;
            out.push(nr);
        }
    }
    (seg_text, out)
}

/// W.5 (soft-wrap): project a source line's full-width column quads
/// (overlay backgrounds / diagnostic underlines, in combined-column
/// space) onto one wrap segment's local column window `[lo, hi)`. A
/// quad `[cs, ce)` is intersected with the window and re-based to the
/// segment's column 0. GPUI paints these as positioned `paint_quad`s
/// (unlike the TUI, which bakes overlay styles into the spans it
/// splits), so the renderer must re-bucket the quads per segment.
fn quads_for_segment(full: &[(u32, u32, u32)], lo: u32, hi: u32) -> Vec<(u32, u32, u32)> {
    full.iter()
        .filter_map(|&(cs, ce, color)| {
            let s = cs.max(lo);
            let e = ce.min(hi);
            // Lazy `then` (not `then_some`): the subtraction must not
            // be evaluated when the quad doesn't overlap the segment
            // (`e` may be < `lo`, which would underflow `e - lo`).
            (e > s).then(|| (s - lo, e - lo, color))
        })
        .collect()
}

/// W.5 (soft-wrap): shape the gutter for a wrapped continuation row —
/// a dim `↪` right-aligned in the line-number column, with the
/// severity / diff / fold columns blank. Same total width as
/// `format_gutter_text` (`sign_cells + gutter_width + 3`) so
/// continuation rows align with their source line's gutter.
fn shaped_continuation_gutter(
    gutter_width: usize,
    font: &gpui::Font,
    font_size: Pixels,
    sign_column: bool,
    window: &mut Window,
) -> ShapedLine {
    // Leading blanks: [severity + diff when signcolumn=yes] +
    // right-aligned marker in the number column + 3 trailing blanks
    // (separator space + blank fold slot + trailing gap) — the fold
    // marker now sits AFTER the digits, so it is a trailing blank here.
    // PU.1b-1a: drop the two sign blanks when `signcolumn=no` so the
    // continuation gutter matches `format_gutter_text`'s gated width.
    let lead = if sign_column { "  " } else { "" };
    let text = format!("{lead}{WRAP_CONT_MARKER:>gutter_width$}   ");
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color: rgb(WRAP_CONT_GUTTER_COLOR).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(SharedString::from(text), font_size, &[run], None)
}

/// W.5 (soft-wrap): push one source line as `seg_count` display rows.
/// Segment 0 carries the real gutter (`gutter_seg0`); continuation
/// rows get a dim `↪`. The body text and the overlay / diagnostic
/// quads are sliced to each segment's local column window, and every
/// parallel per-row array is pushed so the row participates in paint.
/// Returns `true` if the viewport-height cap was hit mid-line (the
/// caller should stop emitting further rows for the viewport).
///
/// `gutter_seg0 == None` selects the gutter-less fallback (the
/// `self.gutter.is_empty()` path): no `shaped_gutter` entries are
/// pushed, matching the pre-W.5 behaviour.
///
/// `seg_count <= 1` or `wrap_width == 0` (wrapping off, or the line
/// fits) pushes the full `combined` / `runs` / quads verbatim, so a
/// non-wrapping render is byte-identical to the pre-W.5 single push.
#[allow(clippy::too_many_arguments)]
fn push_wrapped_doc_row(
    line_idx: u32,
    line_text: &str,
    combined: &str,
    runs: &[TextRun],
    inlay_offsets: RowCoords,
    full_diag: &[(u32, u32, u32)],
    full_overlay: &[(u32, u32, u32)],
    seg_count: u32,
    wrap_width: u32,
    leftcol: u32,
    gutter_seg0: Option<ShapedLine>,
    gutter_width: usize,
    sign_column: bool,
    font: &gpui::Font,
    font_size: Pixels,
    heading_scale: Option<(u32, f32)>,
    viewport_height: u32,
    window: &mut Window,
    shaped_text: &mut Vec<ShapedLine>,
    shaped_gutter: &mut Vec<ShapedLine>,
    row_meta: &mut Vec<(u32, String)>,
    row_segment: &mut Vec<u32>,
    row_scale: &mut Vec<f32>,
    row_split: &mut Vec<Option<ScaledLine>>,
    inlay_offsets_per_row: &mut Vec<RowCoords>,
    diagnostic_segments_per_row: &mut Vec<Vec<(u32, u32, u32)>>,
    overlay_quads_per_row: &mut Vec<Vec<(u32, u32, u32)>>,
) -> bool {
    let total_chars = combined.chars().count();
    let single = seg_count <= 1 || wrap_width == 0;
    // F.2 (Thread F): only a SINGLE-segment row is eligible for the
    // heading split (markers base-size + title scaled). A wrapped heading
    // (rare — wrapping is usually off) renders at base size; the split is
    // skipped. `shaped_text` is ALWAYS shaped at BASE size — the scaled
    // rendering for a heading row comes from the `HeadingSplit` built
    // below, read by both paint paths. Ordinary rows: byte-identical to
    // pre-F.2.
    let heading = if single { heading_scale } else { None };
    let has_gutter = gutter_seg0.is_some();
    let mut gutter_seg0 = gutter_seg0;
    for seg in 0..seg_count.max(1) {
        // Segment 0 always fits (the caller checked the budget before
        // calling); continuations stop at the height cap so the
        // per-row vecs stay 1:1 and nothing paints past the pane.
        if seg > 0 && shaped_text.len() as u32 >= viewport_height {
            return true;
        }
        let (lo, hi) = shaped_char_range(total_chars, seg, wrap_width, leftcol, heading.is_some());
        let (seg_text, seg_runs) = if (lo, hi) == (0, total_chars) {
            (combined.to_string(), runs.to_vec())
        } else {
            slice_runs_to_char_range(combined, runs, lo, hi)
        };
        let shaped = window.text_system().shape_line(
            SharedString::from(seg_text),
            font_size,
            &seg_runs,
            None,
        );
        shaped_text.push(shaped);
        if has_gutter {
            if seg == 0 {
                shaped_gutter.push(
                    gutter_seg0
                        .take()
                        .expect("gutter_seg0 present on segment 0"),
                );
            } else {
                shaped_gutter.push(shaped_continuation_gutter(
                    gutter_width,
                    font,
                    font_size,
                    sign_column,
                    window,
                ));
            }
        }
        row_meta.push((line_idx, line_text.to_string()));
        row_segment.push(seg);
        // F.2/F.3: build the scaled line for an eligible (single-segment)
        // heading row — the markers shaped at base, the title at
        // `font_size * title_scale`, both for the fallback paint path. This
        // is the 2-piece case of the general N-piece `ScaledLine` (virtual
        // rows build N pieces from `VirtualRow::scales`). The row's height
        // multiplier (`row_scale`) is the tallest piece scale. Ordinary
        // rows push `None` + `1.0` (fast path).
        match heading {
            Some((prefix_cols, title_scale)) => {
                let mut pieces: Vec<ScaledPiece> = Vec::with_capacity(2);
                if prefix_cols > 0 {
                    let (pre_text, pre_runs) =
                        slice_runs_to_char_range(combined, runs, 0, prefix_cols as usize);
                    let prefix_shaped = window.text_system().shape_line(
                        SharedString::from(pre_text),
                        font_size,
                        &pre_runs,
                        None,
                    );
                    pieces.push(ScaledPiece {
                        start_col: 0,
                        cols: prefix_cols,
                        scale: 1.0,
                        shaped: prefix_shaped,
                    });
                }
                let (title_text, title_runs) =
                    slice_runs_to_char_range(combined, runs, prefix_cols as usize, total_chars);
                let title_shaped = window.text_system().shape_line(
                    SharedString::from(title_text),
                    font_size * title_scale,
                    &title_runs,
                    None,
                );
                pieces.push(ScaledPiece {
                    start_col: prefix_cols,
                    cols: (total_chars as u32).saturating_sub(prefix_cols),
                    scale: title_scale,
                    shaped: title_shaped,
                });
                row_scale.push(title_scale);
                row_split.push(Some(ScaledLine {
                    pieces,
                    max_scale: title_scale,
                }));
            }
            None => {
                row_scale.push(1.0);
                row_split.push(None);
            }
        }
        // The full inlay offsets live on segment 0 (the cursor
        // base-row lookup reads them there); continuations don't need
        // them (their overlay/diag quads are already pre-bucketed).
        inlay_offsets_per_row.push(if seg == 0 {
            inlay_offsets.clone()
        } else {
            RowCoords::default()
        });
        if single {
            diagnostic_segments_per_row.push(full_diag.to_vec());
            overlay_quads_per_row.push(full_overlay.to_vec());
        } else {
            let lo = seg.saturating_mul(wrap_width);
            let hi = lo.saturating_add(wrap_width);
            diagnostic_segments_per_row.push(quads_for_segment(full_diag, lo, hi));
            overlay_quads_per_row.push(quads_for_segment(full_overlay, lo, hi));
        }
    }
    false
}

/// Format a gutter row's text content: 1 char fold marker + 1
/// char severity sign + N-char right-aligned line number + 1
/// space. Total width = `2 + gutter_width + 1`.
/// D.3.b.1.gpui (2026-05-29): iterate `VirtualRowMatrix` rows
/// anchored at `line` with the given `position`. Mirrors the
/// TUI helper of the same name.
fn virtual_rows_at_gpui<'a>(
    matrix: &'a lattice_cells::VirtualRowMatrix,
    line: u32,
    position: lattice_cells::AnchorPosition,
) -> impl Iterator<Item = &'a lattice_cells::VirtualRow> + 'a {
    let start = matrix.first_row_at_or_after(line) as usize;
    matrix.rows[start..]
        .iter()
        .take_while(move |r| r.anchor_line == line)
        .filter(move |r| r.position == position)
        // Pinned rows (sticky headerlines + the branding masthead) are
        // rendered at the pane top in the pre-pass; skip them here so they
        // don't double-paint in the content loop.
        .filter(|r| !r.kind.is_pinned())
}

/// F.3 (Thread F): build the N-piece [`ScaledLine`] for a virtual row
/// from its per-column [`lattice_cells::VirtualRow::scales`], or `None`
/// when the row is uniformly base size (the fast path). Coalesces the
/// scales into contiguous runs — exactly as the shaping loop coalesces
/// per-cell `fg` — and shapes each run's text slice at `font_size *
/// scale` for the fallback paint path. The dashboard branding wordmark
/// is the first consumer: its "Lattice" run scales while the mark blocks
/// stay base.
fn build_virtual_row_scaled_line(
    vrow: &lattice_cells::VirtualRow,
    content: &str,
    content_cols: u32,
    runs: &[TextRun],
    font_size: Pixels,
    window: &mut Window,
) -> Option<ScaledLine> {
    let scales = vrow.scales.as_ref()?;
    let scale_runs = lattice_cells::coalesce_scales(scales, content_cols);
    // Fast path: every run is base size ⇒ no ScaledLine (uniform row).
    if !scale_runs
        .iter()
        .any(|r| r.scale != lattice_cells::BASE_SCALE)
    {
        return None;
    }
    let mut pieces: Vec<ScaledPiece> = Vec::with_capacity(scale_runs.len());
    let mut max_scale = 1.0f32;
    for r in &scale_runs {
        let scale = r.scale as f32 / lattice_cells::BASE_SCALE as f32;
        if scale > max_scale {
            max_scale = scale;
        }
        let (piece_text, piece_runs) = slice_runs_to_char_range(
            content,
            runs,
            r.start_col as usize,
            (r.start_col + r.cols) as usize,
        );
        let shaped = window.text_system().shape_line(
            SharedString::from(piece_text),
            font_size * scale,
            &piece_runs,
            None,
        );
        pieces.push(ScaledPiece {
            start_col: r.start_col,
            cols: r.cols,
            scale,
            shaped,
        });
    }
    Some(ScaledLine { pieces, max_scale })
}

/// D.3.b.1.gpui (2026-05-29): shape a virtual row's content
/// and push it + placeholder entries into every parallel
/// per-row array so the row participates in the paint pass.
/// The gutter renders as fully blank (alignment placeholder);
/// the body's deletion-block backdrop is added as a
/// full-row overlay quad. Uses sentinel `line_idx = u32::MAX`
/// in `row_meta` so the cells-fast-path lookup in `paint`
/// returns `None` and falls back to `ShapedLine::paint`.
#[allow(clippy::too_many_arguments)]
fn push_virtual_row(
    vrow: &lattice_cells::VirtualRow,
    gutter_width: usize,
    font: &gpui::Font,
    font_size: Pixels,
    body_color: u32,
    backdrop_color: u32,
    window: &mut Window,
    shaped_text: &mut Vec<ShapedLine>,
    shaped_gutter: &mut Vec<ShapedLine>,
    row_meta: &mut Vec<(u32, String)>,
    row_segment: &mut Vec<u32>,
    row_scale: &mut Vec<f32>,
    row_split: &mut Vec<Option<ScaledLine>>,
    inlay_offsets_per_row: &mut Vec<RowCoords>,
    diagnostic_segments_per_row: &mut Vec<Vec<(u32, u32, u32)>>,
    overlay_quads_per_row: &mut Vec<Vec<(u32, u32, u32)>>,
    branding_rows: &mut Vec<(usize, std::sync::Arc<[lattice_cells::Cell]>)>,
    media_rows: &mut Vec<(usize, lattice_cells::MediaBlockRef)>,
) {
    // DB.4-gpui: a BrandingBlock row is recorded (with its display index +
    // cells) for the 2-D branding pass and then rendered BLANK here — the
    // GPUI peer paints the quad mark + shaped wordmark over it, so the raw
    // mark/wordmark cells must not double-paint. (The TUI peer paints the
    // cells directly; it never reaches this function.)
    // A MediaBlock row is recorded for the image pass and then rendered
    // BLANK, so the alt-text cells do not show through the picture. Only when
    // the block HAS pixels to draw — an unresolved or failed block keeps its
    // cells, which is how the alt text becomes the placeholder rather than a
    // separate code path. (The TUI never reaches this function; it paints the
    // cells directly, which is its whole rendering of a block.)
    if vrow.kind == lattice_cells::VirtualRowKind::MediaBlock
        && let Some(block) = vrow.media.as_ref()
        && block.height_lh.is_some()
    {
        media_rows.push((shaped_text.len(), block.clone()));
        let blank = window.text_system().shape_line(
            SharedString::from(" "),
            font_size,
            &[TextRun {
                len: 1,
                font: font.clone(),
                color: rgb(body_color).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        // A media block reserves N whole display rows; each MUST push a
        // gutter entry too, or `shaped_gutter` falls short of
        // `shaped_text` and every line number after the image is painted
        // at the wrong `row_top(i)` — drifting up by the block's row
        // count. `gutter_line` is `None` for a media row, so this renders
        // blank, exactly as the BrandingBlock and generic paths below do.
        let blank_gutter: String = virtual_row_gutter_text(vrow.gutter_line, gutter_width);
        let shaped_g = window.text_system().shape_line(
            SharedString::from(blank_gutter.clone()),
            font_size,
            &[TextRun {
                len: blank_gutter.len(),
                font: font.clone(),
                color: rgb(GUTTER_NORMAL_COLOR).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        shaped_text.push(blank);
        shaped_gutter.push(shaped_g);
        row_meta.push(Default::default());
        row_segment.push(0);
        row_scale.push(1.0);
        row_split.push(None);
        inlay_offsets_per_row.push(RowCoords::default());
        diagnostic_segments_per_row.push(Vec::new());
        overlay_quads_per_row.push(Vec::new());
        return;
    }
    if vrow.kind == lattice_cells::VirtualRowKind::BrandingBlock {
        branding_rows.push((shaped_text.len(), vrow.cells.clone()));
        let blank = window.text_system().shape_line(
            SharedString::from(" "),
            font_size,
            &[TextRun {
                len: 1,
                font: font.clone(),
                color: rgb(body_color).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        let blank_gutter: String = virtual_row_gutter_text(vrow.gutter_line, gutter_width);
        let shaped_g = window.text_system().shape_line(
            SharedString::from(blank_gutter.clone()),
            font_size,
            &[TextRun {
                len: blank_gutter.len(),
                font: font.clone(),
                color: rgb(GUTTER_NORMAL_COLOR).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        shaped_text.push(blank);
        shaped_gutter.push(shaped_g);
        row_meta.push((u32::MAX, String::new()));
        row_segment.push(0);
        row_scale.push(1.0);
        row_split.push(None);
        inlay_offsets_per_row.push(RowCoords::default());
        diagnostic_segments_per_row.push(Vec::new());
        overlay_quads_per_row.push(Vec::new());
        return;
    }
    // D.3.b.2 (2026-05-29): build the body text + a parallel
    // `Vec<TextRun>` keyed by per-cell `fg`. Adjacent cells
    // sharing the same fg coalesce into a single TextRun so
    // an 80-char line produces ~5 runs, not 80. `cell.fg = 0`
    // is the "use default" sentinel; fall back to
    // `body_color` (the theme foreground passed by the
    // caller). For empty rows we still emit one space so
    // `shape_line` doesn't fail on a zero-length input.
    let mut content = String::with_capacity(vrow.cells.len());
    let mut runs: Vec<TextRun> = Vec::new();
    let mut current_color: Option<u32> = None;
    let mut current_len: usize = 0;
    let flush = |color: Option<u32>, len: usize, runs: &mut Vec<TextRun>, font: &gpui::Font| {
        if len == 0 {
            return;
        }
        let resolved = color.filter(|c| *c != 0).unwrap_or(body_color);
        runs.push(TextRun {
            len,
            font: font.clone(),
            color: rgb(resolved).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    };
    for cell in vrow.cells.iter() {
        let Some(ch) = char::from_u32(cell.codepoint) else {
            continue;
        };
        let cell_color = Some(cell.fg);
        if current_color.is_none() {
            current_color = cell_color;
        }
        if current_color != cell_color {
            flush(current_color, current_len, &mut runs, font);
            current_color = cell_color;
            current_len = 0;
        }
        let ch_bytes = ch.len_utf8();
        content.push(ch);
        current_len += ch_bytes;
    }
    flush(current_color, current_len, &mut runs, font);
    if content.is_empty() {
        content.push(' ');
        runs.push(TextRun {
            len: 1,
            font: font.clone(),
            color: rgb(body_color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    let content_cols = content.chars().count() as u32;
    // F.3 (Thread F): per-token scaling for virtual rows. Coalesce the
    // row's per-column `scales` into contiguous runs (mirroring the fg
    // coalescing above) and, if any run is larger than base, build the
    // N-piece `ScaledLine` the paint path reads — each piece shaped at
    // `font_size * scale` on a shared baseline. A row with no scaled run
    // stays on the fast path (`None` + `row_scale = 1.0`). Built from
    // `&content` before it is moved into the base `shaped_body`.
    let scaled_line =
        build_virtual_row_scaled_line(vrow, &content, content_cols, &runs, font_size, window);
    let row_scale_val = scaled_line.as_ref().map(|s| s.max_scale).unwrap_or(1.0);
    let shaped_body =
        window
            .text_system()
            .shape_line(SharedString::from(content), font_size, &runs, None);
    // Gutter: fully blank-padded to match
    // `format_gutter_text`'s virtual-row width.
    let blank_gutter: String = virtual_row_gutter_text(vrow.gutter_line, gutter_width);
    let gutter_run = TextRun {
        len: blank_gutter.len(),
        font: font.clone(),
        color: rgb(vrow.gutter_fg.unwrap_or(GUTTER_NORMAL_COLOR)).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped_g = window.text_system().shape_line(
        SharedString::from(blank_gutter),
        font_size,
        &[gutter_run],
        None,
    );
    // D.6.i (2026-05-31): per-virtual-row-kind backdrop
    // selection. Deletion blocks (D.3) paint with the
    // `diff_deletion_block_bg` quad so the user sees
    // "this content existed in baseline but is gone."
    // Filler rows (D.4.c / D.6.b) are visual padding for
    // side-by-side alignment — they paint with no
    // backdrop, otherwise the deletion-block red would
    // mis-read them as deleted lines. Generic (the
    // default for any other virtual-row source) gets the
    // deletion-block backdrop for back-compat with
    // pre-D.6.i providers.
    let quads = match vrow.kind {
        lattice_cells::VirtualRowKind::DeletionBlock | lattice_cells::VirtualRowKind::Generic => {
            let backdrop_width = content_cols.max(1);
            // T.7 (2026-06-18): honor `vrow.bg` first, matching the TUI
            // peer (render.rs `vrow.bg.map(...).or_else(kind default)`).
            // A multibuffer excerpt header is a Generic row carrying a
            // baked `bg`; without this it would paint the deletion-block
            // red. `bg: None` Generic rows still fall back to the
            // deletion-block backdrop (D.6.i back-compat).
            let quad_color = vrow.bg.unwrap_or(backdrop_color);
            vec![(0u32, backdrop_width, quad_color)]
        }
        lattice_cells::VirtualRowKind::Sticky => {
            // backdrop_color is set to vrow.bg by the sticky pre-pass caller.
            if backdrop_color != 0 {
                let backdrop_width = content_cols.max(1);
                vec![(0u32, backdrop_width, backdrop_color)]
            } else {
                Vec::new()
            }
        }
        // Filler: no backdrop (blank padding). BrandingBlock: no cell
        // backdrop either — the GPUI branding pass (DB.4-gpui) paints the
        // 2-D composition over these rows itself.
        // MG.26b: an annotation carries no backdrop of its own — a
        // blame heading tinted like a deletion would read as one.
        // A media block paints its own pixels over these rows; a cell
        // backdrop behind them would tint the image. An unresolved block
        // reaches here too and stays blank behind its alt text.
        lattice_cells::VirtualRowKind::Annotation
        | lattice_cells::VirtualRowKind::Filler
        | lattice_cells::VirtualRowKind::MediaBlock
        | lattice_cells::VirtualRowKind::BrandingBlock => Vec::new(),
    };
    shaped_text.push(shaped_body);
    shaped_gutter.push(shaped_g);
    row_meta.push((u32::MAX, String::new()));
    // W.5: virtual rows are a single display row each (segment 0).
    row_segment.push(0);
    // F.3: virtual rows honor per-token scaling — `row_scale_val` grows
    // the row height to the tallest piece; `scaled_line` carries the
    // pieces (or `None` for an all-base row, the fast path).
    row_scale.push(row_scale_val);
    row_split.push(scaled_line);
    inlay_offsets_per_row.push(RowCoords::default());
    diagnostic_segments_per_row.push(Vec::new());
    overlay_quads_per_row.push(quads);
}

/// TC.8: the gutter text for a virtual row — right-aligned digits when the row
/// carries a source line, blank otherwise.
///
/// The returned string is ALWAYS the same length as the blank it replaces, so
/// a numbered strip occupies exactly the columns an unnumbered one did.
/// `format_gutter_text`'s virtual-row branch owns that width; this mirrors its
/// three trailing cells (separator, fold slot, gap) rather than inventing a
/// layout, which is what keeps the digits under the document's digits.
fn virtual_row_gutter_text(gutter_line: Option<u32>, gutter_width: usize) -> String {
    let total = gutter_width + 5;
    // `gutter_width == 0` is `nonumber`: there is no digit slot, and the
    // document rows beneath show nothing. A strip that numbered itself anyway
    // would be the only numbered thing on screen AND would push its own body
    // right of the code it heads.
    let Some(line) = gutter_line.filter(|_| gutter_width > 0) else {
        return " ".repeat(total);
    };
    let num = (line as usize + 1).to_string();
    // A number wider than the gutter keeps all its digits and eats the leading
    // pad: truncating a line number is worse than a one-frame misalignment,
    // and the gutter widens with the file's line count anyway.
    let lead = total.saturating_sub(num.chars().count() + 3);
    format!("{:lead$}{num}   ", "", lead = lead)
}

/// Columns a gutter row occupies: sign cells + digits + the leading pad
/// + the three trailing cells.
///
/// Extracted 2026-09-14 because the copy of this formula that lived in
/// `gutter_text_width_matches_reserved_chars` went stale and nothing
/// said so. `c9236c61` added the leading pad to the production path (to
/// stop this peer wrapping a column narrower than the TUI and the host)
/// and updated the six FIXTURES it broke, but not the six unit tests —
/// which are `#[cfg(feature = "window")]` and so are never built by
/// `scripts/precommit.sh`. A test that restates a formula instead of
/// calling it can only be as current as the last person to remember it.
///
/// `format_gutter_text` must produce exactly this many chars, and
/// `gutter_text_width_matches_reserved_chars` is what says so.
pub(crate) fn gutter_cells(gutter_width: usize, sign_column: bool) -> usize {
    // The pad exists only alongside the digits — `gutter_width` is 0
    // exactly when `number` is off, the same gate the TUI and
    // `cells_worker::gutter_cols` use.
    let num_pad = usize::from(gutter_width > 0);
    let sign_cells = if sign_column { 2 } else { 0 };
    sign_cells + gutter_width + num_pad + 3
}

fn format_gutter_text(
    meta: &GutterLineMeta,
    gutter_width: usize,
    sign_column: bool,
    show_line_numbers: bool,
) -> String {
    // The line-number digits are shown only when `number` is set; otherwise the
    // digit slot is blank (gutter_width is 0 in that case anyway). Matches the
    // TUI `show_line_numbers` gate.
    let num: String = if show_line_numbers {
        match meta.relative {
            Some(distance) => distance.to_string(),
            None => (meta.display_line as usize + 1).to_string(),
        }
    } else {
        String::new()
    };
    // PU.1b-1a: the two sign cells (severity + diff) are present only
    // when `signcolumn=yes` (default). `signcolumn=no` drops them so
    // the gutter is fold + line-number + trail only — content abuts
    // the digits, exactly the geometry `gutter_chars` reserves.
    if meta.is_virtual {
        // D.3.b.1.gpui: virtual rows render a fully-blank gutter so
        // the column stays the same width as document rows. Width =
        // [1 (sev) + 1 (diff) when reserved] + gutter_width + 3 (the
        // separator space + fold-marker slot + trailing gap).
        let sign_cells = if sign_column { 2 } else { 0 };
        let num_pad = usize::from(gutter_width > 0);
        return " ".repeat(gutter_width + num_pad + 3 + sign_cells);
    }
    // Fold marker now sits AFTER the line number (a separator space,
    // the glyph, then a trailing gap: `… 99 ▸ code`), mirroring the
    // TUI gutter — not at column 0. A blank glyph keeps non-fold rows
    // the same width.
    let fold = meta.fold_marker.map(|(g, _)| g).unwrap_or(' ');
    if !sign_column {
        return format!(
            "{pad}{num:>width$} {fold} ",
            pad = if show_line_numbers { " " } else { "" },
            num = num,
            width = gutter_width,
            fold = fold,
        );
    }
    let sev = meta.severity.map(|(g, _)| g).unwrap_or(' ');
    // D.3.d.2: diff-sign column sits LEFT of the line number
    // (between severity and the digits) — matches editor
    // convention (Vim signcolumn, Helix, Zed, VSCode,
    // JetBrains). LSP severity and diff occupy adjacent
    // dedicated columns so the two decoration types don't
    // compete (Helix-style). Same blank-space-when-absent
    // discipline so the layout never shifts on :diff /
    // :diffoff.
    let diff = meta.diff_sign.map(|(g, _)| g).unwrap_or(' ');
    format!(
        "{sev}{diff}{pad}{num:>width$} {fold} ",
        sev = sev,
        diff = diff,
        pad = if show_line_numbers { " " } else { "" },
        num = num,
        width = gutter_width,
        fold = fold,
    )
}

/// Build the `TextRun`s for a gutter row. The text is
/// `{sev}{diff}{num} {fold} ` (severity + diff omitted when
/// `signcolumn=no`): severity, diff sign, then the line-number column +
/// separator space in the normal gutter colour, the fold glyph in its
/// own resolved colour, and a trailing gap. Colouring the fold glyph
/// separately is why it gets its own run rather than riding along with
/// the digits.
fn build_gutter_runs(
    text: &str,
    meta: &GutterLineMeta,
    font: gpui::Font,
    sign_column: bool,
) -> Vec<TextRun> {
    let mut runs = Vec::with_capacity(5);
    let mut bytes_consumed = 0usize;
    let push = |runs: &mut Vec<TextRun>, len: usize, color: u32| {
        if len == 0 {
            return;
        }
        runs.push(TextRun {
            len,
            font: font.clone(),
            color: rgb(color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    };

    // PU.1b-1a: the severity + diff sign runs exist only when
    // `signcolumn=yes` — `format_gutter_text` omitted those two chars
    // for `no`, so consuming them here would mis-slice the digits.
    if sign_column {
        // Run: severity sign.
        let sev_color = meta.severity.map(|(_, c)| c).unwrap_or(GUTTER_NORMAL_COLOR);
        let sev_len = text[bytes_consumed..]
            .chars()
            .next()
            .unwrap_or(' ')
            .len_utf8();
        push(&mut runs, sev_len, sev_color);
        bytes_consumed += sev_len;

        // Run: D.3.d.2 diff sign (left of line number, between
        // severity and digits — Vim/Helix/Zed/VSCode convention).
        let diff_color = meta
            .diff_sign
            .map(|(_, c)| c)
            .unwrap_or(GUTTER_NORMAL_COLOR);
        let diff_len = text[bytes_consumed..]
            .chars()
            .next()
            .unwrap_or(' ')
            .len_utf8();
        push(&mut runs, diff_len, diff_color);
        bytes_consumed += diff_len;
    }

    // Tail layout: `{num:>width} {fold} ` — the fold glyph is the
    // second-to-last char and the trailing gap is the last. Slice from
    // the END so a multi-byte glyph (`▸`/`▾`, 3 bytes) or a blank space
    // are handled uniformly.
    let trailing_len = text.chars().next_back().map(char::len_utf8).unwrap_or(0);
    let before_trailing = &text[..text.len() - trailing_len];
    let fold_len = before_trailing
        .chars()
        .next_back()
        .map(char::len_utf8)
        .unwrap_or(0);
    // Line number + separator space (normal colour), up to the glyph.
    let mid_len = before_trailing.len() - fold_len - bytes_consumed;
    push(&mut runs, mid_len, GUTTER_NORMAL_COLOR);
    // The fold glyph in its resolved colour (falls back to the normal
    // gutter tone for a blank non-fold row).
    let fold_color = meta
        .fold_marker
        .map(|(_, c)| c)
        .unwrap_or(GUTTER_NORMAL_COLOR);
    push(&mut runs, fold_len, fold_color);
    // Trailing gap.
    let tail_len = trailing_len;
    if tail_len > 0 {
        runs.push(TextRun {
            len: tail_len,
            font,
            color: rgb(GUTTER_NORMAL_COLOR).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    runs
}

#[cfg(test)]
mod tests {
    /// TC.8 (GPUI peer): a numbered virtual-row gutter occupies exactly the
    /// columns the blank one did.
    ///
    /// The TUI gets this for free by calling `render_gutter`; GPUI shapes a
    /// string, so the width is asserted directly. A gutter one character wider
    /// pushes the whole context strip right of the code it heads — the one
    /// failure mode that looks like a renderer bug rather than a feature.
    #[test]
    fn a_numbered_virtual_row_gutter_is_the_width_of_a_blank_one() {
        for gutter_width in [0usize, 3, 5, 8] {
            let blank = super::virtual_row_gutter_text(None, gutter_width);
            for line in [0u32, 8, 99, 4_242] {
                let numbered = super::virtual_row_gutter_text(Some(line), gutter_width);
                assert_eq!(
                    numbered.chars().count(),
                    blank.chars().count(),
                    "width {gutter_width}, line {line}: `{numbered}` vs `{blank}`"
                );
                if gutter_width == 0 {
                    // `nonumber`: no digit slot, so the strip shows nothing
                    // either — the document rows beneath show nothing.
                    assert_eq!(numbered, blank);
                } else {
                    assert!(
                        numbered.contains(&(line + 1).to_string()),
                        "1-based, like every gutter: {numbered}"
                    );
                }
            }
        }
    }

    /// A line number too wide for the gutter keeps every digit rather than
    /// being clipped. It costs a column of alignment for one frame (the gutter
    /// widens with the file's line count); a truncated number is simply wrong.
    #[test]
    fn a_number_wider_than_the_gutter_is_not_truncated() {
        let text = super::virtual_row_gutter_text(Some(123_456), 2);
        assert!(text.contains("123457"), "got `{text}`");
    }

    use super::*;

    #[test]
    fn a_suggestion_lands_in_the_row_holding_its_column() {
        // Unwrapped: the line's one row, at the line's column.
        assert_eq!(ghost_place(5, 0, 0, &[0]), Some((0, 5)));
        assert_eq!(ghost_place(5, 0, 2, &[0]), Some((0, 5)), "col_x pans");
        assert_eq!(ghost_place(5, 0, 10, &[0]), None, "panned off");
        // Wrapped at 10: the row's own column.
        assert_eq!(ghost_place(15, 10, 0, &[0, 1]), Some((1, 5)));
        assert_eq!(ghost_place(3, 10, 0, &[0, 1]), Some((0, 3)));
        // At the end of a full last segment the caret is on that row.
        assert_eq!(ghost_place(20, 10, 0, &[0, 1]), Some((1, 10)));
        // Rows cut off by the pane's height: the last one shown.
        assert_eq!(ghost_place(25, 10, 0, &[0]), Some((0, 25)));
    }

    #[test]
    fn the_cells_after_a_suggestion_move_right_by_its_width() {
        let cells = [lattice_cells::Cell::BLANK; 6];
        let origin = point(px(10.), px(4.));
        let [(before, at0), (after, at1)] =
            split_at_ghost(&cells, origin, px(8.), Some((2, px(24.))));
        assert_eq!((before.len(), after.len()), (2, 4));
        assert_eq!(at0, origin);
        assert_eq!(at1, point(px(10. + 16. + 24.), px(4.)));

        let [(all, _), (none, _)] = split_at_ghost(&cells, origin, px(8.), None);
        assert_eq!((all.len(), none.len()), (6, 0));
        let [(all, _), (none, _)] = split_at_ghost(&cells, origin, px(8.), Some((9, px(24.))));
        assert_eq!((all.len(), none.len()), (6, 0), "at the end of the row");
    }

    /// A block visible for two hundred frames must start ONE decode,
    /// not two hundred. `claim` is what makes prepaint's dispatch idempotent.
    #[test]
    fn a_decode_is_claimed_once_however_many_frames_the_block_is_visible() {
        let pixels = MediaPixels::default();
        let p = &lattice_cells::MediaSource::Path("/tmp/x.png".into());
        assert!(pixels.claim(p, (10, 10), 0), "first frame claims it");
        for _ in 0..200 {
            assert!(
                !pixels.claim(p, (10, 10), 0),
                "every later frame is a no-op"
            );
        }
    }

    /// A path that FAILED stays claimed. Otherwise a missing file is retried
    /// on every frame forever — a permanent background-task treadmill for a
    /// file that will never appear.
    #[test]
    fn a_failed_path_is_not_retried_every_frame() {
        let pixels = MediaPixels::default();
        let p = &lattice_cells::MediaSource::Path("/tmp/missing.png".into());
        assert!(pixels.claim(p, (10, 10), 0));
        // No `insert` follows — this is the failure path.
        assert!(
            !pixels.claim(p, (10, 10), 0),
            "still claimed, so no second attempt"
        );
        // Retried only when the file changes: a broken PDF fixed on
        // disk draws, an unchanged one is never tried twice.
        assert!(
            pixels.claim(p, (10, 10), 7),
            "a new revision is a new attempt"
        );
        assert!(!pixels.claim(p, (10, 10), 7));
    }

    fn raster() -> Arc<gpui::RenderImage> {
        Arc::new(gpui::RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]))
    }

    fn page(n: u32) -> lattice_cells::MediaSource {
        lattice_cells::MediaSource::PdfPage {
            path: "/d/paper.pdf".into(),
            page: n,
        }
    }

    impl MediaPixels {
        fn claim_page(&self, n: u32) -> bool {
            self.claim(&page(n), (10, 10), 0)
        }
    }

    /// A page drawn ahead into its neighbour's box (a portrait page beside
    /// a landscape one) is drawn again in its own when that box differs,
    /// though the height is the same.
    #[test]
    fn a_page_drawn_into_another_box_is_drawn_again_in_its_own() {
        let pixels = MediaPixels::default();
        assert!(pixels.claim(&page(1), (70, 100), 0), "drawn ahead");
        pixels.insert(page(1), raster(), 100, (70, 100), 0);
        assert!(!pixels.claim(&page(1), (70, 100), 0), "same box: landed");
        assert!(
            pixels.claim(&page(1), (140, 100), 0),
            "its own, wider box: drawn again"
        );
    }

    /// A block that changes size is decoded again, and the old pixels are
    /// still there to draw until the new ones land (no blank page on resize).
    #[test]
    fn a_resized_block_is_decoded_again_without_losing_what_is_drawn() {
        let pixels = MediaPixels::default();
        let mut b = lattice_cells::MediaBlock::from_source(page(0), None);
        b.height_lh = Some(1.0);
        let b = Arc::new(b);
        assert!(pixels.claim(&page(0), (10, 10), 0));
        pixels.insert(page(0), raster(), 100, (10, 10), 0);
        assert!(!pixels.claim(&page(0), (10, 10), 0), "landed at this size");
        assert!(
            pixels.claim(&page(0), (20, 20), 0),
            "the pane grew: decode again"
        );
        assert!(pixels.get(&b).is_some(), "the old size draws meanwhile");
        assert!(!pixels.claim(&page(0), (20, 20), 0), "in flight");
    }

    /// Two pages of one PDF are two entries, not one picture.
    #[test]
    fn two_pages_of_one_pdf_are_claimed_separately() {
        let pixels = MediaPixels::default();
        assert!(pixels.claim_page(0));
        assert!(pixels.claim_page(1), "a different page is a different key");
        assert!(!pixels.claim_page(0));
    }

    /// Past the budget the least recently drawn entry goes, and its
    /// claim with it, so it is decoded again when it scrolls back into view.
    /// What was drawn in this frame or the last stays, even over budget: the
    /// alternative is a page that blinks out while it is being read.
    #[test]
    fn the_budget_evicts_the_least_recently_drawn_and_spares_the_screen() {
        let pixels = MediaPixels::default();
        pixels.set_budget(250);
        let block = |n| {
            let mut b = lattice_cells::MediaBlock::from_source(page(n), None);
            b.height_lh = Some(1.0);
            Arc::new(b)
        };

        // Frame 1 draws page 0; frame 2 draws page 1; frame 3 draws page 2.
        for n in 0..3u32 {
            pixels.begin_frame();
            assert!(pixels.claim_page(n));
            pixels.insert(page(n), raster(), 100, (10, 10), 0);
            assert!(pixels.get(&block(n)).is_some());
        }
        // 300 bytes against 250: page 0, drawn two frames ago, went.
        assert_eq!(pixels.bytes(), 200);
        assert!(pixels.get(&block(0)).is_none(), "the oldest was evicted");
        assert!(pixels.claim_page(0), "and can be decoded again");
        assert!(
            pixels.get(&block(1)).is_some(),
            "last frame's page is spared"
        );

        // Shrink the budget below one screenful: nothing on screen goes.
        pixels.begin_frame();
        assert!(pixels.get(&block(1)).is_some());
        assert!(pixels.get(&block(2)).is_some());
        pixels.set_budget(50);
        assert_eq!(pixels.bytes(), 200, "over budget rather than flickering");
    }

    /// A sharp pass replaces its soft pass for the same page: the bytes are
    /// the new raster's, not the sum of both.
    #[test]
    fn a_second_pass_replaces_the_first() {
        let pixels = MediaPixels::default();
        pixels.insert(page(0), raster(), 100, (10, 10), 0);
        pixels.insert(page(0), raster(), 400, (10, 10), 0);
        assert_eq!(pixels.bytes(), 400);
    }

    /// A file rewritten on disk is decoded again, its old pixels draw
    /// until the new ones land (no blank page on reload), and a decode of
    /// the old revision that lands late cannot cancel the new one's claim.
    #[test]
    fn a_new_revision_is_decoded_again_with_the_old_pixels_as_placeholder() {
        let pixels = MediaPixels::default();
        let mut b = lattice_cells::MediaBlock::from_source(page(0), None);
        b.height_lh = Some(1.0);
        let b = Arc::new(b);
        assert!(pixels.claim(&page(0), (10, 10), 1));
        pixels.insert(page(0), raster(), 100, (10, 10), 1);
        assert!(
            !pixels.claim(&page(0), (10, 10), 1),
            "landed at this revision"
        );

        assert!(
            pixels.claim(&page(0), (10, 10), 2),
            "the file changed: decode again"
        );
        assert!(pixels.get(&b).is_some(), "the old raster draws meanwhile");
        // A second pass of the OLD render lands after the new claim.
        pixels.insert(page(0), raster(), 100, (10, 10), 1);
        assert!(
            !pixels.claim(&page(0), (10, 10), 2),
            "the new decode is still in flight"
        );
        pixels.insert(page(0), raster(), 100, (10, 10), 2);
        assert!(!pixels.claim(&page(0), (10, 10), 2), "and has landed");
    }

    /// Consecutive rows sharing a descriptor coalesce into ONE block,
    /// so a five-row image is painted once rather than five times stacked on
    /// top of each other.
    #[test]
    fn media_rows_coalesce_into_one_paint_per_block() {
        let a: lattice_cells::MediaBlockRef =
            std::sync::Arc::new(lattice_cells::MediaBlock::new("/a.png", None));
        let b: lattice_cells::MediaBlockRef =
            std::sync::Arc::new(lattice_cells::MediaBlock::new("/b.png", None));

        let rows = vec![
            (3, a.clone()),
            (4, a.clone()),
            (5, a.clone()),
            (9, b.clone()),
            (10, b.clone()),
        ];
        let paints = build_media_paints(&rows);
        assert_eq!(paints.len(), 2, "two blocks, not five rows");
        assert_eq!((paints[0].first_row, paints[0].row_count), (3, 3));
        assert_eq!((paints[1].first_row, paints[1].row_count), (9, 2));
    }

    /// A gap in display rows ends a run even for the same descriptor — two
    /// separate references to one file are two blocks, and merging them would
    /// stretch a single image across the text between them.
    #[test]
    fn a_row_gap_starts_a_new_block_even_for_the_same_image() {
        let a: lattice_cells::MediaBlockRef =
            std::sync::Arc::new(lattice_cells::MediaBlock::new("/a.png", None));
        let paints = build_media_paints(&[(1, a.clone()), (2, a.clone()), (7, a.clone())]);
        assert_eq!(paints.len(), 2);
        assert_eq!((paints[0].first_row, paints[0].row_count), (1, 2));
        assert_eq!((paints[1].first_row, paints[1].row_count), (7, 1));
    }

    /// A block scrolled half off the top still paints: `first_row` is the
    /// first row still visible. Otherwise an image would vanish the moment
    /// its top edge left the viewport.
    #[test]
    fn a_partly_scrolled_block_still_produces_a_paint() {
        let a: lattice_cells::MediaBlockRef =
            std::sync::Arc::new(lattice_cells::MediaBlock::new("/a.png", None));
        let paints = build_media_paints(&[(0, a.clone())]);
        assert_eq!(paints.len(), 1);
        assert_eq!((paints[0].first_row, paints[0].row_count), (0, 1));
    }

    /// DB.4-gpui: the branding parser turns a `BrandingBlock` row group's
    /// cells into mark tiles (by fg colour) + wordmark/tagline text, and —
    /// critically — leaves absent grid cells (the cut corners) tile-less so
    /// the interlocking negative space is preserved.
    #[test]
    fn build_branding_paint_parses_tiles_and_text_preserving_corners() {
        use lattice_cells::Cell;
        let block = BRANDING_MARK_GLYPH;
        let blue = 0x1f6febu32;
        let amber = 0xf59e0bu32;
        let white = 0xffffffu32;
        let cell = |cp: u32, fg: u32| Cell::new(cp, fg, 0, 0);
        let sp = cell(' ' as u32, 0);
        // Row at display index 3: blocks at cols 0 and 2 (col 1 is a CUT
        // corner — a space), then the wordmark "Hi".
        let row_a = vec![
            cell(block, blue),
            sp,
            cell(block, blue),
            sp,
            cell('H' as u32, white),
            cell('i' as u32, white),
        ];
        // Row at index 4: amber cursor tile at col 1, then tagline "yo".
        let row_b = vec![
            sp,
            cell(block, amber),
            sp,
            sp,
            cell('y' as u32, 0x999999),
            cell('o' as u32, 0x999999),
        ];
        let rows = vec![
            (3usize, std::sync::Arc::from(row_a.into_boxed_slice())),
            (4usize, std::sync::Arc::from(row_b.into_boxed_slice())),
        ];
        let b = build_branding_paint(&rows).expect("branding parses");
        assert_eq!(b.first_row, 3);
        assert_eq!(b.row_count, 2);
        assert_eq!(b.mark_cols, 3, "widest mark col is 2 → 3 cols");
        assert_eq!(b.mark_rows, 2);
        // Tiles present with their colours; the cut corner (row 0, col 1)
        // has NO tile — negative space preserved.
        assert!(b.tiles.contains(&(0, 0, blue)));
        assert!(b.tiles.contains(&(0, 2, blue)));
        assert!(b.tiles.contains(&(1, 1, amber)), "amber cursor tile");
        assert!(
            !b.tiles.iter().any(|t| t.0 == 0 && t.1 == 1),
            "cut corner stays tile-less"
        );
        assert_eq!(b.wordmark, ("Hi".to_string(), white));
        assert_eq!(b.tagline.0, "yo");
    }

    /// The rendered gutter text MUST be exactly the width the element
    /// reserves for `gutter_width_px` (`sign_cells + gutter_width + 3`,
    /// where the `+3` is the separator space + fold-marker cell + the
    /// trailing gap — the `… 99 ▸ code` layout). If the reservation
    /// mismatches, the code's first column lands inside the gutter and the
    /// line number runs flush against the code. Pins both the document and
    /// the virtual-row branch against the reservation formula.
    #[test]
    fn gutter_text_width_matches_reserved_chars() {
        let doc = GutterLineMeta {
            line_idx: 41,
            display_line: 41,
            fold_marker: None,
            fold_summary: None,
            severity: None,
            diff_sign: None,
            is_virtual: false,
            relative: None,
        };
        let virt = GutterLineMeta {
            line_idx: 41,
            display_line: 41,
            fold_marker: None,
            fold_summary: None,
            severity: None,
            diff_sign: None,
            is_virtual: true,
            relative: None,
        };
        let gutter_width = 3usize;
        for &sign in &[false, true] {
            // Derived, not restated — see `gutter_cells`.
            let reserved = gutter_cells(gutter_width, sign);
            assert_eq!(
                format_gutter_text(&doc, gutter_width, sign, true)
                    .chars()
                    .count(),
                reserved,
                "document gutter must fill the reserved width (sign={sign})"
            );
            assert_eq!(
                format_gutter_text(&virt, gutter_width, sign, true)
                    .chars()
                    .count(),
                reserved,
                "virtual gutter must match the reserved width (sign={sign})"
            );
        }
    }

    /// T.5.b: the resolved table + builtin ids the
    /// `build_line_with_inlays` / `syntax_color` tests resolve syntax
    /// colours through — the default registry, same construction the
    /// renderer uses at boot.
    fn theme_defaults() -> (
        std::sync::Arc<lattice_host::ui::theme::ResolvedTheme>,
        lattice_host::ui::theme::BuiltinElementIds,
    ) {
        use lattice_host::ui::theme::ThemeRegistry as _;
        let reg = lattice_host::ui::theme::InMemoryThemeRegistry::with_defaults();
        let resolved = reg.resolved();
        let ids = lattice_host::ui::theme::BuiltinElementIds::capture(&reg);
        (resolved, ids)
    }

    // ----- W.5 soft-wrap segment helpers -----

    #[test]
    fn w5_segment_char_range_splits_on_wrap_width() {
        // Wrap off → the whole line lands on segment 0.
        assert_eq!(segment_char_range(10, 0, 0), (0, 10));
        assert_eq!(segment_char_range(10, 5, 0), (0, 10));
        // Width 4 over 10 chars → [0,4) [4,8) [8,10).
        assert_eq!(segment_char_range(10, 0, 4), (0, 4));
        assert_eq!(segment_char_range(10, 1, 4), (4, 8));
        assert_eq!(segment_char_range(10, 2, 4), (8, 10));
        // Out-of-range segment clamps to the end (empty).
        assert_eq!(segment_char_range(10, 3, 4), (10, 10));
    }

    #[test]
    fn w5_quads_for_segment_rebuckets_into_local_columns() {
        // A full-line quad spanning cols [2, 9), wrapped at width 4.
        let full = vec![(2u32, 9u32, 0xff0000u32)];
        // Segment 0 covers [0,4): overlap [2,4) → local [2,4).
        assert_eq!(quads_for_segment(&full, 0, 4), vec![(2, 4, 0xff0000)]);
        // Segment 1 covers [4,8): overlap [4,8) → local [0,4).
        assert_eq!(quads_for_segment(&full, 4, 8), vec![(0, 4, 0xff0000)]);
        // Segment 2 covers [8,12): overlap [8,9) → local [0,1).
        assert_eq!(quads_for_segment(&full, 8, 12), vec![(0, 1, 0xff0000)]);
        // A segment with no overlap drops the quad.
        assert!(quads_for_segment(&full, 12, 16).is_empty());
    }

    #[test]
    fn w5_slice_runs_to_char_range_preserves_styles_per_segment() {
        let font = gpui::font("monospace");
        // "aabbbb" — run A (red, 2 chars) + run B (green, 4 chars).
        let combined = "aabbbb";
        let runs = vec![
            make_run_with_color(0xff0000, 2, &font),
            make_run_with_color(0x00ff00, 4, &font),
        ];
        // Segment 0 = chars [0,4) = "aabb": run A full (2) + run B partial (2).
        let (text0, runs0) = slice_runs_to_char_range(combined, &runs, 0, 4);
        assert_eq!(text0, "aabb");
        assert_eq!(runs0.len(), 2);
        assert_eq!(runs0[0].len, 2);
        assert_eq!(runs0[1].len, 2);
        let red: gpui::Hsla = rgb(0xff0000).into();
        let green: gpui::Hsla = rgb(0x00ff00).into();
        assert_eq!(runs0[0].color, red);
        assert_eq!(runs0[1].color, green);
        // Run lengths sum to the segment byte length (ascii: 1 byte/char).
        assert_eq!(runs0.iter().map(|r| r.len).sum::<usize>(), text0.len());
        // Segment 1 = chars [4,6) = "bb": only run B (green, 2 chars).
        let (text1, runs1) = slice_runs_to_char_range(combined, &runs, 4, 6);
        assert_eq!(text1, "bb");
        assert_eq!(runs1.len(), 1);
        assert_eq!(runs1[0].len, 2);
        assert_eq!(runs1[0].color, green);
    }

    #[test]
    fn w5_slice_runs_to_char_range_cuts_on_char_boundaries() {
        let font = gpui::font("monospace");
        // "→→ab" — 2 arrows (3 bytes each) + 2 ascii, one run over all.
        let combined = "→→ab";
        let runs = vec![make_run_with_color(0x123456, combined.len(), &font)];
        // Chars [0,2) = "→→" (6 bytes) — must not split a codepoint.
        let (text, sliced) = slice_runs_to_char_range(combined, &runs, 0, 2);
        assert_eq!(text, "→→");
        assert_eq!(sliced.len(), 1);
        assert_eq!(sliced[0].len, "→→".len());
        assert_eq!(sliced[0].len, text.len());
    }

    #[test]
    fn text_runs_no_spans_one_default_run() {
        let (resolved, ids) = theme_defaults();
        let line = "let x = 1;";
        let (combined, runs, offsets) = build_line_with_inlays(
            line,
            &[],
            &[],
            &gpui::font("monospace"),
            0x7f849c,
            &resolved,
            &ids,
        );
        assert!(offsets.is_empty());
        assert_eq!(combined, line);
        assert_eq!(runs.len(), 1, "no-span line collapses to a single run");
        assert_eq!(runs[0].len, line.len());
        let expected: gpui::Hsla = rgb(syntax_color(SyntaxStyle::Default, &resolved, &ids)).into();
        assert_eq!(runs[0].color, expected);
    }

    #[test]
    fn text_runs_collapse_same_style_split_on_change() {
        let line = "abcde";
        let spans = vec![
            StyledSpan {
                start: 0,
                end: 2,
                style: SyntaxStyle::Keyword,
            },
            StyledSpan {
                start: 2,
                end: 3,
                style: SyntaxStyle::String,
            },
            StyledSpan {
                start: 3,
                end: 5,
                style: SyntaxStyle::Keyword,
            },
        ];
        let (resolved, ids) = theme_defaults();
        let (_, runs, _) = build_line_with_inlays(
            line,
            &spans,
            &[],
            &gpui::font("monospace"),
            0x7f849c,
            &resolved,
            &ids,
        );
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].len, 2);
        assert_eq!(runs[1].len, 1);
        assert_eq!(runs[2].len, 2);
        let total: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(total, line.len());
    }

    #[test]
    fn text_runs_empty_line_no_runs() {
        let (resolved, ids) = theme_defaults();
        let (combined, runs, offsets) = build_line_with_inlays(
            "",
            &[],
            &[],
            &gpui::font("monospace"),
            0x7f849c,
            &resolved,
            &ids,
        );
        assert!(combined.is_empty());
        assert!(runs.is_empty());
        assert!(offsets.is_empty());
    }

    /// GD.6a — `relativenumber` prints the distance, in the same cells.
    ///
    /// The gutter always printed `display_line + 1`; `:set relativenumber`
    /// did nothing in this peer. The distance replaces the number and
    /// nothing else moves — the column is as wide as it was, so toggling the
    /// option cannot shift the text beside it.
    #[test]
    fn a_relative_gutter_row_prints_its_distance_in_the_same_width() {
        let row = |relative| GutterLineMeta {
            line_idx: 41,
            display_line: 41,
            fold_marker: None,
            fold_summary: None,
            severity: None,
            diff_sign: None,
            is_virtual: false,
            relative,
        };
        assert_eq!(format_gutter_text(&row(None), 3, true, true), "    42   ");
        assert_eq!(
            format_gutter_text(&row(Some(7)), 3, true, true),
            "     7   "
        );
        for relative in [None, Some(7), Some(120)] {
            assert_eq!(
                format_gutter_text(&row(relative), 3, true, true)
                    .chars()
                    .count(),
                gutter_cells(3, true),
                "{relative:?}"
            );
        }
        // `number` off blanks the digits whatever `relativenumber` says.
        assert_eq!(format_gutter_text(&row(Some(7)), 0, true, false).trim(), "");
    }

    #[test]
    fn gutter_text_format_renders_padding_and_default_chars() {
        let meta = GutterLineMeta {
            line_idx: 0,
            display_line: 0,
            fold_marker: None,
            fold_summary: None,
            severity: None,
            diff_sign: None,
            is_virtual: false,
            relative: None,
        };
        // {sev}{diff}{pad}{num:>3} {fold} = "  " + " " + "  1" + " "
        // + " " + " " = "     1   " (9 chars): the leading pad is
        // `c9236c61`'s, and the fold marker trails the number.
        assert_eq!(format_gutter_text(&meta, 3, true, true), "     1   ");
        assert_eq!(
            format_gutter_text(&meta, 3, true, true).chars().count(),
            gutter_cells(3, true)
        );
    }

    #[test]
    fn gutter_text_format_fold_marker() {
        let meta = GutterLineMeta {
            line_idx: 41,
            display_line: 41,
            fold_marker: Some((FOLD_GLYPH_CLOSED, 0x9399b2)),
            fold_summary: None,
            severity: None,
            diff_sign: None,
            is_virtual: false,
            relative: None,
        };
        // {sev}{diff}{pad}{num:>3} {fold} = "  " + " " + " 42" + " "
        // + "▸" + " " = "    42 ▸ " (9 chars): the glyph sits AFTER the
        // number, and the leading pad is `c9236c61`'s.
        assert_eq!(format_gutter_text(&meta, 3, true, true), "    42 ▸ ");
    }

    #[test]
    fn fold_summary_is_a_trailer_not_gutter_text() {
        // The ` ⋯ N lines` summary is an end-of-row overlay painted past
        // the body's advance — it must not widen the gutter column, and
        // (more importantly) it never reaches `build_runs` / `body_cols`,
        // so it cannot change the line's `wrap_segments` count. That is
        // the invariant the TUI peer broke by folding the same text into
        // the row's spans; see fold-architecture.md §5.
        let bare = GutterLineMeta {
            line_idx: 41,
            display_line: 41,
            fold_marker: Some((FOLD_GLYPH_CLOSED, 0x9399b2)),
            fold_summary: None,
            severity: None,
            diff_sign: None,
            is_virtual: false,
            relative: None,
        };
        let with_summary = GutterLineMeta {
            fold_summary: Some((lattice_host::folds::fold_summary_text(4), 0x6c7086)),
            ..bare
        };
        assert_eq!(
            format_gutter_text(&with_summary, 3, true, true),
            format_gutter_text(&bare, 3, true, true),
            "the summary is a trailer — it must not occupy gutter columns"
        );
    }

    #[test]
    fn gutter_text_format_severity_glyph() {
        let meta = GutterLineMeta {
            line_idx: 9,
            display_line: 9,
            fold_marker: None,
            fold_summary: None,
            severity: Some(('E', 0xff0000)),
            diff_sign: None,
            is_virtual: false,
            relative: None,
        };
        // 'E' + ' ' (diff) + ' ' (pad) + "10" + ' ' + ' ' (fold) + ' '
        // = "E  10   ".
        assert_eq!(format_gutter_text(&meta, 2, true, true), "E  10   ");
    }

    #[test]
    fn gutter_text_format_diff_sign_left_of_line_number() {
        let meta = GutterLineMeta {
            line_idx: 9,
            display_line: 9,
            fold_marker: None,
            fold_summary: None,
            severity: None,
            diff_sign: Some(('+', 0x33aa33)),
            is_virtual: false,
            relative: None,
        };
        // D.3.d.2: ' ' (sev) + '+' (diff) + ' ' (pad) + "10" + ' '
        // + ' ' (fold) + ' ' = " + 10   ".
        assert_eq!(format_gutter_text(&meta, 2, true, true), " + 10   ");
    }

    #[test]
    fn gutter_text_signcolumn_no_drops_severity_and_diff_cells() {
        // PU.1b-1a: with `signcolumn=no` the severity + diff cells are
        // gone even when a diagnostic + hunk touch the line. Gutter is
        // pad + line-number + separator + fold + trail: ' ' + "10"
        // + ' ' + ' ' + ' ' = " 10   ".
        let meta = GutterLineMeta {
            line_idx: 9,
            display_line: 9,
            fold_marker: None,
            fold_summary: None,
            severity: Some(('E', 0xff0000)),
            diff_sign: Some(('+', 0x33aa33)),
            is_virtual: false,
            relative: None,
        };
        assert_eq!(format_gutter_text(&meta, 2, false, true), " 10   ");
        // The reserved (default) form keeps both sign cells.
        assert_eq!(format_gutter_text(&meta, 2, true, true), "E+ 10   ");
        // build_gutter_runs must not mis-slice the gated text: with no
        // sign cells the runs are (line-number+separator), (fold slot),
        // (trailing gap) = 3 runs summing to the full text length.
        let runs = build_gutter_runs(" 10   ", &meta, gpui::font("monospace"), false);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), " 10   ".len());
    }

    #[test]
    fn gutter_runs_colour_the_fold_glyph_separately() {
        // The fold glyph rides its own run in its resolved colour, sliced
        // out from between the line-number run and the trailing gap even
        // though the glyph is multi-byte (`▸` = 3 bytes).
        let meta = GutterLineMeta {
            line_idx: 41,
            display_line: 41,
            fold_marker: Some((FOLD_GLYPH_CLOSED, 0xabcdef)),
            fold_summary: None,
            severity: None,
            diff_sign: None,
            is_virtual: false,
            relative: None,
        };
        let text = format_gutter_text(&meta, 3, true, true); // "   42 ▸ "
        let runs = build_gutter_runs(&text, &meta, gpui::font("monospace"), true);
        // Runs sum to the whole text (no bytes dropped / double-counted).
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
        // Exactly one run carries the fold colour, and it is glyph-wide.
        let fold_runs: Vec<_> = runs
            .iter()
            .filter(|r| r.color == rgb(0xabcdef).into())
            .collect();
        assert_eq!(fold_runs.len(), 1, "one run should carry the fold colour");
        assert_eq!(fold_runs[0].len, FOLD_GLYPH_CLOSED.len_utf8());
    }

    #[test]
    fn shaped_rows_pan_by_leftcol_with_wrap_off() {
        // `$` on a 129-column table row in an 80-column popup: the host
        // scrolls to `leftcol = 88`, so the shaped text starts there.
        assert_eq!(shaped_char_range(129, 0, 0, 88, false), (88, 129));
        assert_eq!(shaped_char_range(129, 0, 0, 0, false), (0, 129));
        // Panned past the end: nothing left to shape, never a bad slice.
        assert_eq!(shaped_char_range(10, 0, 0, 40, false), (10, 10));
        // Heading-split rows keep their prefix math, like the cell path.
        assert_eq!(shaped_char_range(129, 0, 0, 88, true), (0, 129));
        // Wrap on: the segment, and `leftcol` plays no part.
        assert_eq!(shaped_char_range(129, 1, 80, 0, false), (80, 129));
    }

    #[test]
    fn a_block_cursor_inside_a_character_stamps_that_character() {
        let line = "aé🦀b";
        for (at, c) in line.char_indices() {
            for byte in at..at + c.len_utf8() {
                assert_eq!(
                    block_cursor_char(line, byte, &RowCoords::default()),
                    c,
                    "byte {byte}"
                );
            }
        }
    }

    /// A field widget covers exactly its value's columns, after whatever
    /// inlays put before it, as a body and an outline in the kind's colour.
    #[test]
    fn a_field_widget_covers_exactly_its_values_columns() {
        use lattice_core::{FieldKind, FieldSpan};
        let line = "ui.é = \"full\" # x";
        // The value `"full"`: bytes 8..14 (`é` is two bytes), columns 7..13.
        let field = FieldSpan {
            start: 8,
            end: 14,
            kind: FieldKind::Choice,
        };
        let edge = |kind: FieldKind| match kind {
            FieldKind::Choice => 0x0000ff,
            _ => 0xff0000,
        };
        let mut quads = Vec::new();
        push_field_quads(
            &mut quads,
            &[field],
            line,
            &RowCoords::default(),
            0x313244,
            edge,
        );
        assert_eq!(
            quads,
            vec![
                (7, 13, 0x313244 | OVERLAY_FIELD),
                (7, 13, 0x0000ff | OVERLAY_FIELD_EDGE),
            ]
        );

        // A three-column inlay at the line's start moves the widget with the
        // text.
        let coords = RowCoords {
            inlays: vec![(0, 3)],
            ..RowCoords::default()
        };
        let mut quads = Vec::new();
        push_field_quads(&mut quads, &[field], line, &coords, 0x313244, edge);
        assert_eq!((quads[0].0, quads[0].1), (10, 16));
    }

    /// A field widget split across wrapped rows stays a widget on each, and
    /// is never taken for a struck-through substitute preview.
    #[test]
    fn a_wrapped_field_keeps_its_widget_flags() {
        let full = [
            (6, 14, 0x313244 | OVERLAY_FIELD),
            (6, 14, 0x89b4fa | OVERLAY_FIELD_EDGE),
        ];
        for (lo, hi) in [(0, 10), (10, 20)] {
            for (_, _, color) in quads_for_segment(&full, lo, hi) {
                assert_ne!(color & (OVERLAY_FIELD | OVERLAY_FIELD_EDGE), 0);
                assert_eq!(color & OVERLAY_STRIKE, 0);
                assert_eq!(
                    color & OVERLAY_COLOR_MASK,
                    color & !(OVERLAY_FIELD | OVERLAY_FIELD_EDGE)
                );
            }
        }
    }

    /// A field whose every column is concealed gets no widget, rather than a
    /// sliver drawn at the edge of what hides it.
    #[test]
    fn a_concealed_field_gets_no_widget() {
        use lattice_core::{FieldKind, FieldSpan};
        let line = "a = true";
        let coords = RowCoords {
            conceals: vec![(4, 8)],
            ..RowCoords::default()
        };
        let mut quads = Vec::new();
        push_field_quads(
            &mut quads,
            &[FieldSpan {
                start: 4,
                end: 8,
                kind: FieldKind::Toggle { on: true },
            }],
            line,
            &coords,
            0,
            |_| 0,
        );
        assert!(quads.is_empty(), "{quads:?}");
    }

    #[test]
    fn a_block_cursor_on_a_concealed_byte_stamps_the_painted_char() {
        let line = "see [a](b.md) x";
        let coords = RowCoords {
            conceals: vec![(4, 5), (6, 13)],
            ..RowCoords::default()
        };
        assert_eq!(block_cursor_char(line, 5, &coords), 'a', "visible: itself");
        assert_eq!(
            block_cursor_char(line, 12, &coords),
            ' ',
            "hidden `)`: the char after"
        );
        assert_eq!(
            block_cursor_char(
                "[a](b)",
                5,
                &RowCoords {
                    conceals: vec![(0, 1), (2, 6)],
                    ..RowCoords::default()
                }
            ),
            ' ',
            "past the end: blank"
        );
    }

    #[test]
    fn byte_to_combined_col_no_inlays_matches_char_count() {
        // 'café' is 5 bytes utf-8 (c=1, a=1, f=1, é=2). Char-col at
        // byte 3 (start of é) is 3; the EOL byte (5) is 4 chars.
        assert_eq!(byte_to_combined_col("café", 3, &RowCoords::default()), 3);
        assert_eq!(byte_to_combined_col("café", 5, &RowCoords::default()), 4); // EOL
        // ASCII fast path: char-col == byte for the whole prefix.
        assert_eq!(byte_to_combined_col("abc", 2, &RowCoords::default()), 2);
    }

    #[test]
    fn byte_to_combined_col_shifts_by_inlay_widths_before_or_at_byte() {
        // Line "let x = 1;", inlay ": i32" (5 chars) spliced at
        // byte 5 (just after "let x"). Cursor at byte 5 ("=") sits
        // AFTER the inlay -- the inlay's orig_byte (5) is <= cursor
        // byte (5), so col shifts by 5.
        let line = "let x = 1;";
        let inlays = RowCoords {
            inlays: vec![(5u32, 5u32)],
            conceals: Vec::new(),
        };
        assert_eq!(byte_to_combined_col(line, 5, &inlays), 5 + 5);
        // Cursor at byte 4 ("x") sits BEFORE the inlay -- no shift.
        assert_eq!(byte_to_combined_col(line, 4, &inlays), 4);
        // Cursor at EOL: shift still applies.
        assert_eq!(
            byte_to_combined_col(line, line.len(), &inlays),
            line.chars().count() + 5
        );
    }

    #[test]
    fn build_line_with_inlays_no_inlays_matches_build_text_runs() {
        let line = "let x = 1;";
        let spans = vec![StyledSpan {
            start: 0,
            end: 3,
            style: SyntaxStyle::Keyword,
        }];
        let font = gpui::font("monospace");
        let (resolved, ids) = theme_defaults();
        let (combined, runs, offsets) =
            build_line_with_inlays(line, &spans, &[], &font, 0x7f849c, &resolved, &ids);
        assert_eq!(combined, line, "no inlays => combined == line");
        assert!(offsets.is_empty(), "no inlays => no offsets");
        let total_len: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(total_len, line.len(), "runs must cover the line");
    }

    #[test]
    fn build_line_with_inlays_splices_text_and_records_offset() {
        let line = "let x = 1;";
        let spans: Vec<StyledSpan> = Vec::new();
        let inlays: Vec<(usize, &str)> = vec![(5, ": i32")];
        let font = gpui::font("monospace");
        let (resolved, ids) = theme_defaults();
        let (combined, runs, offsets) =
            build_line_with_inlays(line, &spans, &inlays, &font, 0x7f849c, &resolved, &ids);
        assert_eq!(
            combined, "let x: i32 = 1;",
            "inlay text spliced before byte 5 of orig line"
        );
        assert_eq!(offsets, vec![(5, 5)], "one inlay, 5 chars wide");
        let total_len: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(total_len, combined.len(), "runs cover combined text");
        // 3 runs: orig prefix (default color), inlay (overlay1),
        // orig suffix (default color again).
        assert_eq!(runs.len(), 3);
        let expected_inlay_color: gpui::Hsla = rgb(0x7f849c).into();
        assert_eq!(runs[1].color, expected_inlay_color);
    }

    #[test]
    fn build_line_with_inlays_trailing_inlay_appended_at_eol() {
        let line = "fn foo()";
        let inlays: Vec<(usize, &str)> = vec![(line.len(), " -> i32")];
        let (resolved, ids) = theme_defaults();
        let (combined, _, offsets) = build_line_with_inlays(
            line,
            &[],
            &inlays,
            &gpui::font("monospace"),
            0x7f849c,
            &resolved,
            &ids,
        );
        assert_eq!(combined, "fn foo() -> i32");
        assert_eq!(offsets, vec![(line.len() as u32, 7)]);
    }

    // --- Slice E.1 — push_range_quads (overlay-quad pre-bucket) ---

    use lattice_core::protocol::position::{Position, Range};

    fn range(start_line: u32, start_byte: u32, end_line: u32, end_byte: u32) -> Range {
        Range {
            start: Position::new(start_line, start_byte),
            end: Position::new(end_line, end_byte),
        }
    }

    #[test]
    fn push_range_quads_skips_rows_outside_range() {
        let line_text = "hello world";
        let mut out = Vec::new();
        let ranges = [range(5, 0, 5, 5)];
        push_range_quads(
            &mut out,
            &ranges,
            3,
            line_text,
            &RowCoords::default(),
            0xaaaaaa,
        );
        push_range_quads(
            &mut out,
            &ranges,
            7,
            line_text,
            &RowCoords::default(),
            0xaaaaaa,
        );
        assert!(out.is_empty(), "rows outside the range emit no quads");
    }

    #[test]
    fn push_range_quads_single_line_range_clipped_to_bytes() {
        let line_text = "hello world";
        let mut out = Vec::new();
        // Range covers bytes 6..11 ("world").
        push_range_quads(
            &mut out,
            &[range(2, 6, 2, 11)],
            2,
            line_text,
            &RowCoords::default(),
            0xbeef,
        );
        assert_eq!(out, vec![(6, 11, 0xbeef)]);
    }

    #[test]
    fn push_range_quads_multi_line_range_uses_full_line_in_middle() {
        let line_text = "abcdef";
        let mut out = Vec::new();
        // Range spans lines 4..=6; line 5 is fully covered.
        push_range_quads(
            &mut out,
            &[range(4, 2, 6, 3)],
            5,
            line_text,
            &RowCoords::default(),
            1,
        );
        assert_eq!(out, vec![(0, 6, 1)], "middle row gets [0, line_len) cols");
    }

    #[test]
    fn push_range_quads_multi_line_range_start_row_uses_start_byte() {
        let line_text = "abcdef";
        let mut out = Vec::new();
        push_range_quads(
            &mut out,
            &[range(4, 2, 6, 3)],
            4,
            line_text,
            &RowCoords::default(),
            2,
        );
        assert_eq!(
            out,
            vec![(2, 6, 2)],
            "start row spans [start_byte, line_len)"
        );
    }

    #[test]
    fn push_range_quads_multi_line_range_end_row_uses_end_byte() {
        let line_text = "abcdef";
        let mut out = Vec::new();
        push_range_quads(
            &mut out,
            &[range(4, 2, 6, 3)],
            6,
            line_text,
            &RowCoords::default(),
            3,
        );
        assert_eq!(out, vec![(0, 3, 3)], "end row spans [0, end_byte)");
    }

    #[test]
    fn push_range_quads_inlay_shifts_columns() {
        // Line "ab|cd" where a 2-char inlay is spliced before
        // byte 2; range 1..3 → cols 1..5 in combined space
        // (1 + 2 inlay chars before the closing byte).
        let line_text = "abcd";
        let inlay_offsets = RowCoords {
            inlays: vec![(2u32, 2u32)],
            conceals: Vec::new(),
        };
        let mut out = Vec::new();
        push_range_quads(
            &mut out,
            &[range(0, 1, 0, 3)],
            0,
            line_text,
            &inlay_offsets,
            0x42,
        );
        assert_eq!(out, vec![(1, 5, 0x42)]);
    }

    #[test]
    fn mode_highlights_paint_in_their_elements_colour() {
        use lattice_host::render_state::ModeHighlightSpan;
        use lattice_host::ui::theme::ElementId;
        let spans = [
            ModeHighlightSpan {
                range: range(0, 4, 0, 6),
                element: ElementId(1),
            },
            ModeHighlightSpan {
                range: range(0, 0, 0, 1),
                element: ElementId(2),
            },
            ModeHighlightSpan {
                range: range(1, 0, 1, 2),
                element: ElementId(1),
            },
        ];
        let mut out = Vec::new();
        // "for é x": the `é` is two bytes, so bytes 4..6 are column 4..5.
        push_mode_highlight_quads(
            &mut out,
            &spans,
            0,
            "for é x",
            &RowCoords::default(),
            |id| (id == ElementId(1)).then_some(0xabcdef),
        );
        assert_eq!(
            out,
            vec![(4, 5, 0xabcdef)],
            "columns, not bytes; no colour, no quad; another row's span skipped"
        );
    }

    #[test]
    fn push_range_quads_empty_range_skipped() {
        let line_text = "abc";
        let mut out = Vec::new();
        push_range_quads(
            &mut out,
            &[range(0, 2, 0, 2)],
            0,
            line_text,
            &RowCoords::default(),
            9,
        );
        assert!(out.is_empty(), "end_byte == start_byte emits nothing");
    }

    #[test]
    fn push_range_quads_layering_preserved_by_push_order() {
        // Two layers stacked on the same row in order A, B; the
        // walk emits A then B so the painter (which overwrites
        // last-wins) draws B on top of A. The pre-bucket
        // preserves this contract by appending without sorting.
        let line_text = "hello";
        let mut out = Vec::new();
        push_range_quads(
            &mut out,
            &[range(0, 0, 0, 5)],
            0,
            line_text,
            &RowCoords::default(),
            0xa,
        );
        push_range_quads(
            &mut out,
            &[range(0, 1, 0, 4)],
            0,
            line_text,
            &RowCoords::default(),
            0xb,
        );
        assert_eq!(out, vec![(0, 5, 0xa), (1, 4, 0xb)]);
    }

    // ── MO.2: the column ↔ x inverse ──────────────────────────────

    fn px(v: f32) -> Pixels {
        gpui::px(v)
    }

    /// On an ordinary row the inverse is the plain division, and a click
    /// inside a cell lands on that cell rather than the next one.
    #[test]
    fn x_to_column_is_the_plain_division_on_an_unscaled_row() {
        let (origin, adv) = (px(100.0), px(10.0));
        for col in 0..8u32 {
            let x = column_origin_x(None, col, origin, adv, 0);
            assert_eq!(x_to_column(None, x, origin, adv, 0, 20), col);
            // …and anywhere inside the cell resolves to the same column.
            assert_eq!(x_to_column(None, x + px(9.0), origin, adv, 0, 20), col);
        }
    }

    /// Horizontal scroll pans the row, and the inverse pans with it:
    /// the left edge of a row scrolled by 5 is column 5, not column 0.
    #[test]
    fn x_to_column_accounts_for_horizontal_scroll() {
        let (origin, adv) = (px(100.0), px(10.0));
        assert_eq!(x_to_column(None, origin, origin, adv, 5, 50), 5);
        assert_eq!(x_to_column(None, origin + px(20.0), origin, adv, 5, 50), 7);
    }

    /// **A scaled heading row.** Its glyphs are wider, so a uniform
    /// division would drift further right the further along the row you
    /// click — landing several columns off by the end of a heading.
    /// Inverting the same walk that placed the glyphs cannot drift.
    #[test]
    fn x_to_column_follows_a_scaled_rows_own_advance() {
        // `## ` at base size, then a 2× title.
        let scale = ColumnScale {
            pieces: vec![(0, 3, 1.0), (3, 10, 2.0)],
        };
        let (origin, adv) = (px(0.0), px(10.0));

        for col in 0..13u32 {
            let x = column_origin_x(Some(&scale), col, origin, adv, 0);
            assert_eq!(
                x_to_column(Some(&scale), x, origin, adv, 0, 13),
                col,
                "column {col} sits at x {x:?} and must come back"
            );
        }
        // The drift a uniform division would produce, stated concretely:
        // column 10 is 3 base cells + 7 double cells = 170px, which a
        // uniform 10px walk would call column 17.
        assert_eq!(column_origin_x(Some(&scale), 10, origin, adv, 0), px(170.0));
        assert_eq!(x_to_column(Some(&scale), px(170.0), origin, adv, 0, 13), 10);
    }

    /// An x past the end of the row's text clamps to its last column —
    /// the ordinary case, since a window reports a position for every
    /// pixel in the pane, not only the ones with glyphs under them.
    #[test]
    fn x_past_the_end_of_a_row_clamps_to_its_last_column() {
        let (origin, adv) = (px(0.0), px(10.0));
        assert_eq!(x_to_column(None, px(9999.0), origin, adv, 0, 12), 12);
    }

    /// An x left of the text origin — a click on the gutter — clamps to
    /// column 0 rather than going negative.
    #[test]
    fn x_left_of_the_text_clamps_to_column_zero() {
        let (origin, adv) = (px(100.0), px(10.0));
        assert_eq!(x_to_column(None, px(0.0), origin, adv, 0, 12), 0);
    }

    /// `ScaledLine::x_offset` and the click inverse must walk the same
    /// pieces — that is the whole point of `column_scale()`, and a
    /// divergence would put the caret and the click in different places
    /// on exactly the rows (headings) where it is most visible.
    #[test]
    fn the_scale_view_agrees_with_the_shaped_lines_own_offsets() {
        let scale = ColumnScale {
            pieces: vec![(0, 2, 1.0), (2, 6, 1.5)],
        };
        let adv = px(8.0);
        // Hand-computed: 2 base cells, then 1.5× cells.
        assert_eq!(scale.x_offset(0, adv), px(0.0));
        assert_eq!(scale.x_offset(2, adv), px(16.0));
        assert_eq!(scale.x_offset(4, adv), px(16.0 + 24.0));
        assert_eq!(scale.x_offset(8, adv), px(16.0 + 72.0));
        // …and past the end it stops growing rather than extrapolating.
        assert_eq!(scale.x_offset(99, adv), px(16.0 + 72.0));
    }
}

/// GD.5c: the focused pane's text origin (window pixels), handed from
/// `paint` to the window's popup placement. A mutex and not a `Cell`
/// because it sits beside [`MediaPixels`] in an `Arc`; it is only ever
/// touched on the UI thread, so it is never contended.
#[derive(Debug, Default)]
pub(crate) struct TextOrigin(std::sync::Mutex<Option<(f32, f32)>>);

impl TextOrigin {
    fn set(&self, x: f32, y: f32) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some((x, y));
        }
    }

    /// `(x, y)` of column 0, row 0 of the pane's text, or `None` before
    /// the pane has painted once.
    pub(crate) fn get(&self) -> Option<(f32, f32)> {
        self.0.lock().ok().and_then(|slot| *slot)
    }
}
