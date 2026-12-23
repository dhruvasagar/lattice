//! GPUI window-opening entry point — [`run`] opens a native
//! GPUI window, constructs an [`EditorView`], drives the event
//! loop, and tears down cleanly on `editor.should_quit`.
//!
//! Phase 5.9 migration: the body used to live in
//! `src/bin/lattice_gpui.rs`. Moving it into the lib (behind
//! the `window` Cargo feature) lets `lattice-cli` route through
//! a single `lattice --gpu` flag without duplicating the
//! window setup. The `lattice-gpui` binary becomes a thin
//! shim: tracing init + CLI arg parse + [`run`].
//!
//! The whole module is `#[cfg(feature = "window")]`-gated by
//! `lib.rs`, so `cargo test -p lattice-ui-gpui` on a headless
//! host (without display libs) still works — gpui only links
//! when the `window` feature is on.
//!
//! ## Pipeline
//!
//! 1. [`run`] takes a [`Document`] (path-bearing or empty),
//!    constructs `gpui::Application::new()`, and opens a 720×480
//!    centered window whose root element is an [`EditorView`].
//! 2. [`EditorView::new`] calls `GpuiApp::new(document)`, which
//!    delegates to [`lattice_host::editor::Editor::boot`] for the
//!    full renderer-neutral setup (LSP, command + mode + snippet
//!    registries, syntax handle, buffer registry, persistent
//!    config, picker registry, ...).
//! 3. After `cx.open_window` returns, we do a second
//!    `window.update(cx, ...)` to focus the editor view + call
//!    `cx.activate(true)`. The focus call HAS to happen after
//!    `open_window` -- calling it inside the builder closure
//!    runs before gpui's focus tree is fully initialised and is
//!    silently dropped. The pattern matches gpui's
//!    `examples/input.rs`.
//! 4. Keystrokes flow `on_key_down` → `dispatch_keystroke` →
//!    `editor.dispatch` → renderer signals + next-action chain;
//!    `cx.notify()` schedules a repaint; `cx.stop_propagation()`
//!    prevents the platform default action map from claiming the
//!    chord.
//! 5. `editor.should_quit` → `cx.quit()` tears the application
//!    down.
//!
//! ## What renders today
//!
//! - **Document area**: per-character cells laid out under
//!   `flex_row` lines + `flex_col` columns on a monospace font,
//!   with a left-side line-number gutter (5.8.D). Syntax
//!   highlights (5.8.A) color each span via the Catppuccin Mocha
//!   palette when an `editor.syntax` handle exists.
//! - **Vim-style cursor**: three shapes via [`CursorShape`]
//!   (block / bar / underline) based on `editor.modal` (5.7.B.11).
//! - **Status line / minibuffer**: shows
//!   `<MODAL>   <path>[+]   L:<n>  C:<n>` (5.8.B), or the
//!   in-progress `:command` / `/pattern` line when in Command /
//!   Search modes (5.8.C).
//! - **DisplayBuffer popup** (5.7.B.10): centered overlay for
//!   `:ls`, `:describe-buffer`, etc. Esc dismisses.
//! - **Picker overlay** (5.8.E): for `:picker files`,
//!   `:picker commands`.
//! - **Insert-mode completion popup** (5.8.F): top-right
//!   anchored panel.

use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, App, AppContext, Application, Bounds, Context, ExternalPaths, FocusHandle,
    Focusable, FontFeatures, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, Menu,
    MenuItem, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, TextRun,
    Window, WindowBounds, WindowOptions, div, font, px, rgb, size,
};
use lattice_core::Document;
use lattice_core::ui::pane::{PaneNode, PaneState};
use lattice_grammar::ModalState;
use lattice_host::cursor_shape::CursorShape;
use lattice_host::per_buffer_cache::PerBufferCacheExt;

use crate::{GpuiApp, GpuiTheme};

// Phase 5.8.AF.5 / Slice X3.full.2: `CellStyle` + `run_to_cell`
// (per-cell styled-Div construction) deleted -- replaced by the
// shaping-layer logic in `crate::editor_element::build_text_runs`.
// PU.2: `syntax_color` + `style_at` deleted — the popup-overlay's
// manual per-cell Div walk they fed is gone (the popup interior now
// renders through `EditorElement` reading the synthetic POPUP matrix,
// which resolves syntax styles via the shared `display_line_to_text_runs`
// path like every pane).

/// Popup sizing constants. 2026-05-27: popup geometry is locked to
/// a window-relative size so the box does not grow with content
/// (which previously caused width-jump on long-line scroll). Both
/// `:describe-*` (Centered) and `K` hover (CursorAnchored) use the
/// same fixed dimensions for visual consistency.
///
/// Width / height are computed each frame as
///   `clamp(MIN, RATIO × viewport_dim, MAX)`
/// so small windows shrink the popup, normal windows hit MAX, and
/// the body never expands to fit text. The inner content area
/// (where the popup body paints) is the outer size minus chrome
/// (border + `.p_4()` padding + header row + separator row +
/// `.pb_2()` header gap); see `popup_chrome_v_px` for the
/// breakdown. The integer row count derived from inner pixels
/// doubles as the cursor-clamp viewport when the popup is focused
/// (mirrors TUI's `help_popup_inner_height`).
/// PU.5d: the completion-docs side popup is a fixed-width box placed to the
/// left of GPUI's top-right candidate popup. Width matches the candidate
/// popup (`max_w(px(360.0))`); height grows to the doc body, capped.
pub(crate) const COMPLETION_DOCS_W_PX: f32 = 360.0;

/// The insert-completion popup's maximum width, and how many candidates it
/// shows at once. Both feed its placement estimate as well as its layout.
const COMPLETION_W_PX: f32 = 360.0;
const COMPLETION_MAX_VISIBLE: usize = 10;

/// Where a popup anchored to a text cell goes: `(top, left)` in window
/// pixels.
///
/// Directly below the cell's row when the popup fits there; above the row
/// when it does not; and when neither side has room, pinned to whichever has
/// more, so it clips against the window rather than covering the row it
/// belongs to more than it must. Horizontally it starts at the cell and is
/// pulled left only as far as needed to stay inside the window.
///
/// Shared by the hover popup and the insert-completion popup, which is what
/// makes them agree about which side of the cursor a popup appears on.
/// The top-left of a text cell in window pixels: `(top, left)`.
///
/// `origin` is where the pane's text starts — its column 0, row 0 — as
/// the pane last painted it, so it already includes the gutter, the
/// pane's padding, the tabline and a split pane's offset. Before the
/// pane has painted once there is none, and `fallback` (the single-pane
/// estimate this used to be everywhere) stands in.
fn text_cell_px(
    origin: Option<(f32, f32)>,
    fallback: (f32, f32),
    col: u32,
    row: u32,
    cell_w_px: f32,
    row_px: f32,
) -> (f32, f32) {
    let (x0, y0) = origin.unwrap_or(fallback);
    (y0 + row as f32 * row_px, x0 + col as f32 * cell_w_px)
}

fn anchored_popup_origin(
    cell_top_px: f32,
    row_px: f32,
    cell_left_px: f32,
    (popup_w_px, popup_h_px): (f32, f32),
    (viewport_w_px, viewport_h_px): (f32, f32),
) -> (f32, f32) {
    let below_top = cell_top_px + row_px;
    let above_top = cell_top_px - popup_h_px;
    let top = if below_top + popup_h_px <= viewport_h_px {
        below_top
    } else if above_top >= 0.0 {
        above_top
    } else if viewport_h_px - below_top >= cell_top_px {
        (viewport_h_px - popup_h_px).max(0.0)
    } else {
        0.0
    };
    let left = cell_left_px.min((viewport_w_px - popup_w_px).max(0.0));
    (top, left)
}

/// The left edge of a panel shown beside a box: to the box's right when it
/// fits in the window, otherwise to its left, otherwise against the window's
/// left edge.
fn side_panel_left(
    box_left_px: f32,
    box_w_px: f32,
    panel_w_px: f32,
    gap_px: f32,
    viewport_w_px: f32,
) -> f32 {
    let right_of = box_left_px + box_w_px + gap_px;
    if right_of + panel_w_px <= viewport_w_px {
        right_of
    } else {
        (box_left_px - gap_px - panel_w_px).max(0.0)
    }
}
pub(crate) const COMPLETION_DOCS_MAX_ROWS: u32 = 16;

pub(crate) const POPUP_MAX_W_PX: f32 = 900.0;
pub(crate) const POPUP_MIN_W_PX: f32 = 480.0;
pub(crate) const POPUP_MIN_H_PX: f32 = 240.0;
pub(crate) const POPUP_W_RATIO: f32 = 0.70;
// Three-quarters of the viewport, matching the TUI (`popup_outer_size`). Height
// has NO upper ceiling (only the `POPUP_MIN_H_PX` floor): a large help doc
// should use the vertical room the screen allows, and ¾ still leaves a quarter
// of the window for context. The old `POPUP_MAX_H_PX = 600.0` ceiling made the
// popup feel cramped on tall / high-resolution displays — the reason it "looked
// the same size" no matter how big the window got.
pub(crate) const POPUP_H_RATIO: f32 = 0.75;
/// Popup TITLE is rendered at this multiple of the body font size (bold).
/// The title row's locked height is `row_px * POPUP_TITLE_SCALE` (the larger
/// font's line height), which `popup_chrome_v_px` reserves so the body
/// geometry stays exact. Shared by the chrome math AND the header paint.
pub(crate) const POPUP_TITLE_SCALE: f32 = 1.2;

/// Compute the popup's outer pixel dimensions from the window's
/// viewport pixels. Window-relative: width stays capped for readable line
/// length; height is a true three-quarters of the viewport (floor only, no
/// ceiling) so large help docs use the room a tall screen gives them.
pub(crate) fn popup_outer_dims_px(viewport_w_px: f32, viewport_h_px: f32) -> (f32, f32) {
    let w = (viewport_w_px * POPUP_W_RATIO).clamp(POPUP_MIN_W_PX, POPUP_MAX_W_PX);
    let h = (viewport_h_px * POPUP_H_RATIO).max(POPUP_MIN_H_PX);
    (w, h)
}

/// WK.5: pixel dimensions for a `MinibufferBand` popup — which-key's
/// placement. The peer of the TUI's `position_help_popup` branch, landing
/// in the same patch per the cross-renderer rule.
///
/// Full viewport width, and height sized to the content it will paint
/// rather than to a window ratio: this is a hint whose row count is known
/// (the grid was laid out to the pane before the popup opened). Capped at
/// half the viewport so it can never swallow the buffer.
pub(crate) fn popup_band_dims_px(
    viewport_w_px: f32,
    viewport_h_px: f32,
    content_rows: u32,
    rem: f32,
    row_px: f32,
) -> (f32, f32) {
    let chrome = popup_chrome_v_px(rem, row_px);
    let wanted = chrome + content_rows.max(1) as f32 * row_px;
    let h = wanted.min(viewport_h_px * 0.5).max(row_px + chrome);
    (viewport_w_px, h)
}

/// WK.13: the outer box for ONE overlay surface, by its placement.
///
/// The popup and the band are sized independently because both can paint in
/// the same frame and their rules differ: a band spans the viewport and is as
/// tall as its content, a popup is a window-ratio box. Pure, so the choice is
/// testable without a window.
pub(crate) fn surface_box_px(
    placement: lattice_core::ui::popup::PopupPlacement,
    content_rows: u32,
    viewport_w_px: f32,
    viewport_h_px: f32,
    rem: f32,
    row_px: f32,
) -> (f32, f32) {
    match placement {
        lattice_core::ui::popup::PopupPlacement::MinibufferBand => {
            popup_band_dims_px(viewport_w_px, viewport_h_px, content_rows, rem, row_px)
        }
        _ => popup_outer_dims_px(viewport_w_px, viewport_h_px),
    }
}

/// Pixel cost of the popup's vertical chrome (border + .p_4 padding
/// top+bottom + the bold/larger title row + .pb_2 header gap).
/// Subtract from the popup's outer height to get the inner body area.
///
/// 2026-06: the `───` separator row was removed (the bold, larger title +
/// the `.pb_2()` gap separate the header from the body); the title row
/// is now `row_px * POPUP_TITLE_SCALE` tall (the larger font's line
/// height), locked in the paint so this stays exact.
pub(crate) fn popup_chrome_v_px(rem: f32, row_px: f32) -> f32 {
    let border_v = 2.0 * 2.0; // .border_2() top + bottom
    let p4_v = rem * 1.0 * 2.0; // .p_4() top + bottom = 2rem
    let title_row = row_px * POPUP_TITLE_SCALE; // bold/larger title row
    let pb_2_v = rem * 0.5; // header .pb_2() = 0.5rem
    border_v + p4_v + title_row + pb_2_v
}

/// Derive integer body-row count from popup outer height + chrome.
pub(crate) fn popup_inner_height_rows(popup_h_px: f32, rem: f32, row_px: f32) -> u32 {
    let chrome = popup_chrome_v_px(rem, row_px);
    ((popup_h_px - chrome) / row_px).floor().max(1.0) as u32
}

/// Horizontal chrome: border (left + right) + .p_4 padding (left +
/// right). Drives `popup_inner_cols` for wrap-at-width.
pub(crate) fn popup_chrome_h_px(rem: f32) -> f32 {
    let border_h = 2.0 * 2.0; // .border_2() left + right
    let p4_h = rem * 1.0 * 2.0; // .p_4() left + right = 2rem
    border_h + p4_h
}

/// Derive integer body-col count from popup outer width + chrome.
/// `glyph_advance_px` is the monospace cell width (measured by
/// shaping a reference char on the popup's font).
pub(crate) fn popup_inner_cols(popup_w_px: f32, rem: f32, glyph_advance_px: f32) -> u32 {
    let chrome = popup_chrome_h_px(rem);
    ((popup_w_px - chrome) / glyph_advance_px).floor().max(1.0) as u32
}

/// Pixel height the popup body div is locked to. Uses the FULL available
/// inner height (`popup_h_px − chrome`), NOT `inner_rows × row_px`.
///
/// The body paints exactly [`popup_inner_height_rows`] rows via its
/// `EditorElement`, but that element lays each row out at its OWN
/// `line_height` (`font_size × 1.3`), which GPUI rounds to physical pixels.
/// Flooring the body to `inner_rows × estimated_row_px` left ZERO vertical
/// slack, so the accumulated rounding pushed the last row a sub-pixel past
/// the locked body and `overflow_hidden` clipped it — the last line rendered
/// "partially behind" the bottom edge once `G` parked the cursor on it.
/// Claiming the full inner height keeps the floor remainder (< one row) as
/// harmless slack below the last row, absorbing the rounding. The row COUNT
/// (scroll / matrix / cursor clamp) is still `popup_inner_height_rows`, so
/// the content fills the popup; only the body div's lock loosens.
pub(crate) fn popup_body_h_px(popup_h_px: f32, rem: f32, row_px: f32) -> f32 {
    (popup_h_px - popup_chrome_v_px(rem, row_px)).max(row_px)
}

/// The real line height GPUI resolves for plain UI text — the per-pane
/// modeline/status row and the global cmdline row — at the `text_sm` font
/// size (0.875rem). Those elements are `div().child(text)` and never call
/// `.line_height(...)`, so they get GPUI's DEFAULT `TextStyle::line_height`
/// (`phi()`, the golden ratio, ≈1.618× font_size) — NOT the `1.3×`
/// multiplier `EditorElement` uses for its own content rows (an explicit,
/// unrelated override at `editor_element.rs:618`). A prior version of this
/// file reused the `1.3×` content-row estimate for these UI rows too,
/// undercounting their real height by ~25%: the per-pane chrome budget came
/// out too small, the computed row count one too many, and the extra row
/// was silently clipped by `overflow_hidden` right where the modeline
/// starts ("last line behind the modeline," independent of the tabline).
/// Measured via GPUI's own `TextStyle::line_height_in_pixels` so this can't
/// silently drift from GPUI's actual default again.
pub(crate) fn default_ui_row_px(rem_size: gpui::Pixels) -> f32 {
    f32::from(
        gpui::TextStyle {
            font_size: gpui::rems(0.875).into(),
            ..Default::default()
        }
        .line_height_in_pixels(rem_size),
    )
}

/// A pane's text rows: how many fit, and how tall each one is.
#[derive(Clone, Copy)]
struct RowBand {
    row_px: f32,
    count: u32,
}

/// The space a node of the pane tree is painted in, and the cell size that
/// a pinned split's cells are measured in.
#[derive(Clone, Copy)]
struct PaneSpace {
    width_px: f32,
    height_px: f32,
    row_px: f32,
    col_px: f32,
}

/// Per-leaf chrome and cell size, constant across one pane-tree walk.
#[derive(Clone, Copy)]
struct LeafMetrics {
    per_leaf_v_chrome_px: f32,
    per_leaf_h_chrome_px: f32,
    row_px: f32,
    col_px: f32,
}

/// Reads the typed `picker.display` option and returns `true` iff
/// the user wants the vertico-style minibuffer layout (default).
/// Unknown / missing values fall back to the design default rather
/// than panicking -- the validator already gates set-time. Matches
/// the TUI peer's `picker_display_is_minibuffer` so both renderers
/// agree on the same source of truth.
/// Issue #25 (2026-05-22): per-pane geometry collector. Walks
/// the pane tree distributing the container's pixel rectangle
/// to each leaf based on split orientation, then converts each
/// leaf's allocated pixels into `(rows, cols)` for the host's
/// `PaneState.viewport_height` / `viewport_width` fields.
///
/// - `HorizontalSplit { top, bottom }` divides HEIGHT between
///   children; both get the full width.
/// - `VerticalSplit { left, right }` divides WIDTH between
///   children; both get the full height.
/// - `Leaf` consumes per-leaf chrome (status row + py + p_3
///   padding vertically; p_3 padding horizontally), converts
///   to row/col count via `row_px` / `col_px`.
///
/// Each leaf's `(pane_idx, rows, cols)` is pushed into `out`.
/// The caller fires `editor_actor.set_pane_viewport(idx, rows,
/// cols)` once per entry — the host writes per-pane values
/// into PaneState and mirrors the active pane's height into
/// `Editor::viewport_height` for cursor-clamp / highlights
/// worker.
fn collect_pane_geometries(
    node: &lattice_core::ui::pane::PaneNode,
    available_w_px: f32,
    available_h_px: f32,
    leaf: LeafMetrics,
    out: &mut Vec<(usize, u32, u32)>,
) {
    use lattice_core::ui::pane::PaneNode;
    let LeafMetrics {
        per_leaf_v_chrome_px,
        per_leaf_h_chrome_px,
        row_px,
        col_px,
    } = leaf;
    match node {
        PaneNode::Leaf(idx) => {
            let usable_h = (available_h_px - per_leaf_v_chrome_px).max(0.0);
            let usable_w = (available_w_px - per_leaf_h_chrome_px).max(0.0);
            let rows = (usable_h / row_px).floor().max(1.0) as u32;
            let cols = (usable_w / col_px).floor().max(1.0) as u32;
            out.push((*idx, rows, cols));
        }
        // Sized by `SplitSize::first_share`, the rule `compute_rects` uses,
        // so a pinned pane is as many cells here as in the terminal.
        PaneNode::HorizontalSplit { top, bottom, size } => {
            let top_h = available_h_px * size.first_share(available_h_px, row_px);
            let bot_h = available_h_px - top_h;
            collect_pane_geometries(top, available_w_px, top_h, leaf, out);
            collect_pane_geometries(bottom, available_w_px, bot_h, leaf, out);
        }
        PaneNode::VerticalSplit { left, right, size } => {
            let left_w = available_w_px * size.first_share(available_w_px, col_px);
            let right_w = available_w_px - left_w;
            collect_pane_geometries(left, left_w, available_h_px, leaf, out);
            collect_pane_geometries(right, right_w, available_h_px, leaf, out);
        }
    }
}

/// Whether the global cmdline/echo bottom row should be painted this
/// frame. It is suppressed in exactly one case: a picker open in
/// minibuffer mode, where the picker carries its OWN prompt row that
/// claims the bottom slot — mirroring the TUI peer's `draw_picker_prompt`,
/// which draws into the cmdline row instead of `draw_command_or_echo`.
/// Painting both would wedge an empty cmdline row between the modeline and
/// the picker prompt (the GPUI gap this guards against). cmdline-completion
/// keeps the row (the `:cmd` line IS its prompt); picker popup-mode keeps
/// it (echo stays visible under the floating overlay). Pure, so the truth
/// table is unit-testable without a gpui render context.
fn global_bottom_row_visible(picker_use_minibuffer: bool, picker_has_state: bool) -> bool {
    !(picker_use_minibuffer && picker_has_state)
}

/// GD.5b: one piece of the text being typed in the bottom row, with
/// the colour it takes (`None` = the row's own foreground).
type TypedSeg = (String, Option<u32>);

/// Split typed-text segments at the caret: everything before byte
/// `caret` of their concatenation, and everything from it on. A segment
/// the caret falls inside is cut in two and both halves keep its
/// colour. `caret` is expected on a character boundary
/// (`cmdline_row::caret_byte`); one that is not is moved back to one,
/// so this never panics on a slice.
fn split_segments_at_caret(segs: Vec<TypedSeg>, caret: usize) -> (Vec<TypedSeg>, Vec<TypedSeg>) {
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut pos = 0usize;
    for (text, color) in segs {
        let end = pos + text.len();
        if end <= caret {
            before.push((text, color));
        } else if pos >= caret {
            after.push((text, color));
        } else {
            let cut = lattice_host::cmdline_row::caret_byte(&text, caret - pos);
            let (l, r) = text.split_at(cut);
            if !l.is_empty() {
                before.push((l.to_string(), color));
            }
            if !r.is_empty() {
                after.push((r.to_string(), color));
            }
        }
        pos = end;
    }
    (before, after)
}

/// The `:` line's typed text as coloured segments: the published
/// decoration spans over `line`, with the gaps between them uncoloured.
/// A span that overlaps the previous one or does not sit on character
/// boundaries is skipped, as the terminal renderer skips it.
fn decorated_segments(line: &str, spans: &[(std::ops::Range<usize>, u32)]) -> Vec<TypedSeg> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    for (range, color) in spans {
        let s = range.start.min(line.len());
        let e = range.end.min(line.len());
        if s < pos || e < s || !line.is_char_boundary(s) || !line.is_char_boundary(e) {
            continue;
        }
        if s > pos {
            out.push((line[pos..s].to_string(), None));
        }
        if e > s {
            out.push((line[s..e].to_string(), Some(*color)));
        }
        pos = e;
    }
    if pos < line.len() {
        out.push((line[pos..].to_string(), None));
    }
    out
}

/// A text caret for a flex row of text: a thin bar that takes no
/// width of its own, so the text after it does not shift as it moves.
fn inline_caret(color: u32) -> gpui::Div {
    div().relative().w(px(0.)).child(
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(1.5))
            .bg(rgb(color)),
    )
}

/// One row of a minibuffer: `prefix` (the `:` / `/` prompt or a
/// prompt's label), the typed segments, and the caret before byte
/// `caret` of the typed text when this row holds it.
fn typed_row(
    prefix: String,
    segs: Vec<TypedSeg>,
    caret: Option<usize>,
    caret_color: u32,
) -> gpui::Div {
    let seg_div = |(text, color): TypedSeg| match color {
        Some(c) => div().text_color(rgb(c)).child(text),
        None => div().child(text),
    };
    let mut row = div().flex().flex_row();
    if !prefix.is_empty() {
        row = row.child(prefix);
    }
    match caret {
        Some(caret) => {
            let (before, after) = split_segments_at_caret(segs, caret);
            for seg in before {
                row = row.child(seg_div(seg));
            }
            row = row.child(inline_caret(caret_color));
            for seg in after {
                row = row.child(seg_div(seg));
            }
        }
        None => {
            for seg in segs {
                row = row.child(seg_div(seg));
            }
        }
    }
    row
}

/// Select the global bottom-row content (vim's shared cmdline / echo
/// line) plus the echo level for colouring. While typing `:` / `/` it's
/// the in-progress minibuffer; otherwise it's the last echo message — a
/// `:set foo?` value, a command error, or the `-- INSERT --` showmode
/// (ML.5d) — restoring the echo the TUI peer shows (GPUI previously left
/// the row blank outside Command/Search). Pure, so it is unit-testable
/// without a gpui render context.
fn bottom_row_content(
    modal: lattice_grammar::ModalState,
    modeline: &lattice_host::render_state::ModelineRenderState,
    messages: &lattice_host::render_state::MessagesRenderState,
) -> (String, Option<lattice_host::action::EchoLevel>) {
    use lattice_grammar::ModalState;
    // MB.2: the expanded tier-2 band grows the one-row prompt into a
    // full-modal mini-buffer. The prompt prefix depends on which minibuffer
    // is expanded: `:` for the command line, `/` or `?` for the search line.
    if modeline.cmdline_expanded {
        let prefix: char = if modeline.search_direction.is_some() {
            match modeline.search_direction {
                Some(lattice_grammar::SearchDirection::Forward) => '/',
                Some(lattice_grammar::SearchDirection::Backward) => '?',
                _ => '/',
            }
        } else {
            ':'
        };
        let full: &str = &modeline.cmdline_full_text;
        let mut result = String::with_capacity(full.len() + full.matches('\n').count());
        for (i, l) in full.split('\n').enumerate() {
            if i > 0 {
                result.push('\n');
            }
            if i == 0 {
                result.push(prefix);
            }
            result.push_str(l);
        }
        return (result, None);
    }
    match modal {
        ModalState::Command => (format!(":{}", modeline.cmdline_text), None),
        // MG.51: `Effect::OpenPrompt` splits the prompt in two — the
        // LABEL goes to the echo, the typed text to the `*prompt-line*`
        // buffer. Falling through to the echo arm below drew the label
        // alone, so the prompt looked like a dead input that
        // nonetheless submitted. Both halves, in the order the user
        // reads them.
        ModalState::Prompt => {
            let label = messages
                .last
                .as_deref()
                .map(|m| m.text.as_str())
                .unwrap_or("");
            (format!("{label}{}", modeline.prompt_text), None)
        }
        ModalState::Search(dir) => {
            let prefix = match dir {
                lattice_grammar::SearchDirection::Forward => '/',
                lattice_grammar::SearchDirection::Backward => '?',
            };
            let pattern = modeline.search_pattern.as_deref().unwrap_or("");
            (format!("{prefix}{pattern}"), None)
        }
        // Any non-minibuffer mode shows the last echo message (until the
        // next command / mode change overwrites or clears it).
        _ => match messages.last.as_deref() {
            Some(msg) => (msg.text.clone(), Some(msg.level)),
            None => (String::new(), None),
        },
    }
}

/// What lies over a terminal cell besides its own SGR attributes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TermHighlight {
    None,
    /// A search hit that is not the current one: underlined, colours kept.
    Search,
    /// The current search match, or a Visual-selected cell: fg and bg swap.
    Inverted,
}

/// Which highlight a terminal cell shows. The current match and the Visual
/// selection outrank an ordinary search hit, as in the TUI
/// (`terminal_row_spans`): all three used to collapse into one fg/bg swap
/// here, so every hit on screen looked like the one `n` would go to.
fn terminal_highlight(current_match: bool, visual: bool, search_hit: bool) -> TermHighlight {
    if current_match || visual {
        TermHighlight::Inverted
    } else if search_hit {
        TermHighlight::Search
    } else {
        TermHighlight::None
    }
}

/// How one run of terminal cells is painted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct TermRunPaint {
    fg: u32,
    /// `None` leaves the pane's own background showing.
    bg: Option<u32>,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
}

/// Resolve a terminal run's paint from its colours (already swapped for SGR
/// reverse), its SGR attributes and what is highlighted over it.
///
/// Before GD.7 this peer honoured two attributes — reverse, and underline
/// drawn as a bottom border. Bold, italic, dim and strikethrough were
/// dropped, so a prompt's bold segment, a dimmed `ls` hint and `git log`'s
/// italics all came out plain.
///
/// Dim attenuates the foreground the way the document painter does
/// (`cells_paint::dim_channel`), so "dim" is one shade across the window.
fn terminal_run_paint(
    fg: u32,
    bg: u32,
    default_bg: u32,
    attrs: lattice_terminal::CellAttrs,
    highlight: TermHighlight,
) -> TermRunPaint {
    let fg = if attrs.dim {
        crate::cells_paint::dim_channel(fg)
    } else {
        fg
    };
    let (fg, bg) = match highlight {
        TermHighlight::Inverted => (bg, Some(fg)),
        TermHighlight::None | TermHighlight::Search => (fg, (bg != default_bg).then_some(bg)),
    };
    TermRunPaint {
        fg,
        bg,
        bold: attrs.bold,
        italic: attrs.italic,
        underline: attrs.underline || highlight == TermHighlight::Search,
        strikethrough: attrs.strikethrough,
    }
}

/// The `(row, column)` of a terminal pane where text still being composed is
/// drawn: the program's cursor. `None` when that is not on screen, because
/// the pane is scrolled back or the row is above `row_start`. A program that
/// hides its cursor still has one, so visibility is not considered.
fn terminal_composition_cell(
    snap: &lattice_terminal::TerminalSnapshot,
    row_start: u16,
) -> Option<(u32, u32)> {
    if snap.scroll_offset != 0 || snap.cursor_row >= snap.rows || snap.cursor_col >= snap.cols {
        return None;
    }
    let row = snap.cursor_row.checked_sub(row_start)?;
    Some((u32::from(row), u32::from(snap.cursor_col)))
}

/// Text the platform is still composing, drawn at `(top, left)`: underlined,
/// on the pane's background so it covers what is under it.
fn composition_preview(
    text: &str,
    (top, left): (f32, f32),
    row_px: f32,
    theme: &GpuiTheme,
) -> gpui::Div {
    div()
        .absolute()
        .top(px(top))
        .left(px(left))
        .h(px(row_px))
        .bg(rgb(theme.background))
        .text_color(rgb(theme.foreground))
        .underline()
        .child(SharedString::from(text.to_string()))
}

/// First grid row to paint for a terminal of `snap_rows` shown in a pane that
/// can hold `pane_rows` rows (`0` = not yet published ⇒ no cap). Returns the
/// START row so the BOTTOM `min(snap_rows, pane_rows)` rows render — recent
/// output + the cursor — and the pane NEVER paints more rows than it has. A
/// terminal grid is sized by the PTY, not the pane, so a horizontal split
/// (halved height) leaves the grid taller than its pane; without this bound
/// the `flex_shrink_0` rows overflow `pane_chrome` and push the modeline +
/// cmdline off-screen. Pure, so the clipping is unit-testable.
fn terminal_row_start(snap_rows: u16, pane_rows: u32) -> u16 {
    let max_rows: u16 = if pane_rows > 0 {
        (pane_rows as u16).min(snap_rows)
    } else {
        snap_rows
    };
    snap_rows.saturating_sub(max_rows)
}

fn picker_display_is_minibuffer(app: &GpuiApp) -> bool {
    // Slice 3c.final.B.10: typed-options registry via published
    // `options()` sub-state — wait-free Arc clone.
    app.options()
        .config
        .get_typed::<lattice_config::core_options::PickerDisplay>()
        .map(|s| s.as_str() != "popup")
        .unwrap_or(true)
}

// PU.2: `popup_wrap_enabled` (read of the `popup.wrap` option) deleted
// — the floating help popup now always wraps via the synthetic POPUP
// matrix's `wrap_width` (the host builds it with `wrap = true`, help-mode's
// declared `Wrap`), matching the TUI peer (PU.1b-3). No renderer-side
// wrap branch remains.

/// 2026-05-27: read `ui.inactive_pane_opacity` (percent 0-100) and
/// convert to a 0.0..=1.0 alpha. `dim_inactive` false — the pane's
/// buffer resolved `ui.dim_inactive` off, by the user or by a mode
/// such as `hover-mode` — short-circuits to 1.0 so it paints at full
/// opacity.
///
/// `dim_inactive` is per buffer (`PaneOptions::dim_inactive`); the
/// opacity itself is one global setting. Used by `pane_chrome` and the
/// floating popup; renderers without alpha support (TUI) use their own
/// dim modifier instead.
fn inactive_pane_opacity(app: &GpuiApp, dim_inactive: bool) -> f32 {
    if !dim_inactive {
        return 1.0;
    }
    let percent = app
        .options()
        .config
        .get_typed::<lattice_host::ui::theme_options::UiInactivePaneOpacity>()
        .map(|v| *v)
        .unwrap_or(50);
    (percent.clamp(0, 100) as f32) / 100.0
}

/// `media.cache-mb` in bytes: how much decoded media the window keeps.
fn media_budget_bytes(app: &GpuiApp) -> usize {
    let mb = app
        .options()
        .config
        .get_typed::<lattice_host::ui::theme_options::MediaCacheMb>()
        .map(|v| *v)
        .unwrap_or(256);
    (mb.max(1) as usize).saturating_mul(1024 * 1024)
}

/// 2026-05-27: insert-completion filter-chord footer helpers.
/// Mirror the TUI peer's adaption logic — full form when it fits,
/// compact `[b]uf │ [o]lsp …` otherwise, prune from the right
/// when even compact overflows. Order matches the popup keymap
/// (buffer / lsp / path / tree-sitter / snippet).
struct GpuiFilterChordEntry {
    key: &'static str,
    label: &'static str,
}

fn gpui_filter_chord_entries(
    sources_present: &std::collections::BTreeSet<&str>,
) -> Vec<GpuiFilterChordEntry> {
    let mut out: Vec<GpuiFilterChordEntry> = Vec::new();
    if sources_present.contains(lattice_completion::insert::BufferWordsSource::ID) {
        out.push(GpuiFilterChordEntry {
            key: "b",
            label: "buf",
        });
    }
    if sources_present.contains(lattice_completion::insert::LSP_COMPLETION_SOURCE_ID) {
        out.push(GpuiFilterChordEntry {
            key: "o",
            label: "lsp",
        });
    }
    if sources_present.contains(lattice_completion::insert::PATH_SOURCE_ID) {
        out.push(GpuiFilterChordEntry {
            key: "f",
            label: "path",
        });
    }
    if sources_present.contains(lattice_completion::insert::TREE_SITTER_SYMBOL_SOURCE_ID) {
        out.push(GpuiFilterChordEntry {
            key: "t",
            label: "ts",
        });
    }
    if sources_present.contains(lattice_completion::insert::SNIPPET_SOURCE_ID) {
        out.push(GpuiFilterChordEntry {
            key: "s",
            label: "snip",
        });
    }
    out
}

fn gpui_render_filter_chord_footer(entries: &[GpuiFilterChordEntry], width_cols: u16) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let w = width_cols as usize;
    let render = |full: bool, take: usize| -> String {
        let parts: Vec<String> = entries
            .iter()
            .take(take)
            .map(|e| {
                if full {
                    format!("<C-{}> {}", e.key, e.label)
                } else {
                    // `^` is the standard Ctrl indicator
                    // (e.g. `^C` = Ctrl-C). `[^b]uf` reads as
                    // "Ctrl-b → buf" in half the chars of the
                    // full form.
                    format!("[^{}]{}", e.key, e.label)
                }
            })
            .collect();
        format!(" {} ", parts.join(" │ "))
    };
    let full = render(true, entries.len());
    if full.chars().count() <= w {
        return full;
    }
    let compact = render(false, entries.len());
    if compact.chars().count() <= w {
        return compact;
    }
    for take in (1..entries.len()).rev() {
        let pruned = render(false, take);
        if pruned.chars().count() <= w {
            return pruned;
        }
    }
    compact.chars().take(w).collect()
}

/// Slice `3c.unify.gpui-annotation-render`: shared candidate-row
/// builder for the picker (minibuffer + overlay) and cmdline-
/// completion (minibuffer + overlay) surfaces. Replaces four
/// near-identical inline row builders.
///
/// Layout: `[display + match highlights]   [annotations]` —
/// candidate text on the left, annotations right-aligned in a
/// dimmer colour. Matches the TUI peer's `candidate_to_line`
/// shape. Empty `annotations` → no right column (no extra width
/// reserved, no two-space gap).
///
/// `padded`: when true, applies `px_2()` for the strip variants
/// that need horizontal padding. The overlay variants paint
/// inside a bordered container that already has its own padding.
#[allow(clippy::too_many_arguments)]
fn paint_candidate_row(
    cand: &lattice_completion::RenderedCandidate,
    selected: bool,
    theme: &GpuiTheme,
    padded: bool,
    display_col_chars: usize,
    columns: &lattice_completion::AnnotationColumns,
    // T.6: the resolved theme table + ids so annotation base colors
    // read from the registered `completion.annotation.*` elements.
    resolved: &lattice_host::ui::theme::ResolvedTheme,
    ids: &lattice_host::ui::theme::BuiltinElementIds,
) -> gpui::Div {
    // Issue #35 (2026-05-22): match highlight now uses
    // `picker_match_highlight` (Catppuccin peach by default,
    // distinct from `foreground`). Previously used
    // `cursor_background` which is identical to `foreground`
    // in the Catppuccin Mocha defaults — match highlights
    // were invisible. PH.1: the u32 is passed straight to
    // `preview_char_color_rgb` (no `rgb()` wrap needed here).
    let row_bg = if selected {
        Some(rgb(theme.status_background))
    } else {
        None
    };
    let row_fg = if selected {
        rgb(theme.status_foreground)
    } else {
        rgb(theme.foreground)
    };
    // Marginalia (kind glyph on the left + annotations on the
    // right) uses `picker_marginalia_fg`. The selected-row
    // case bumps to a slightly brighter shade so it stays
    // legible against the status background.
    let marginalia_fg = if selected {
        rgb(theme.foreground)
    } else {
        rgb(theme.picker_marginalia_fg)
    };
    let display = &cand.raw.display;

    // Left side: display text with optional per-char match
    // highlighting + PH.1 syntax-highlight overlay. Fast path:
    // no match ranges AND no syntax spans → single child
    // (empty-query "show all" with a plain preview hits this
    // every row).
    let display_div: gpui::Div =
        if cand.match_ranges.is_empty() && cand.raw.display_spans.is_empty() {
            div().child(display.clone()).text_color(row_fg)
        } else {
            // PH.1: per-char composition — fuzzy-match highlight over
            // the `display_spans` syntax overlay (match wins on
            // overlap, picker-preview-highlight.md §5). Decision is a
            // pure helper shared with the parity test; mirrors the TUI
            // peer's `push_preview_run`.
            let row_fg_u32 = if selected {
                theme.status_foreground
            } else {
                theme.foreground
            };
            let cells: Vec<gpui::Div> = display
                .char_indices()
                .map(|(byte_idx, c)| {
                    let fg = preview_char_color_rgb(
                        byte_idx,
                        &cand.match_ranges,
                        &cand.raw.display_spans,
                        resolved,
                        ids,
                        row_fg_u32,
                        theme.picker_match_highlight,
                    );
                    div().child(c.to_string()).text_color(rgb(fg))
                })
                .collect();
            div().flex().flex_row().children(cells)
        };

    // 2026-05-27 column-aligned annotations. Caller computes
    // `display_col_chars` as the widest display in the visible
    // set; we pad this row's display with trailing spaces to
    // that column count so all rows' annotations start at the
    // same x. Bounded by candidate width, not container width
    // (an earlier `flex_grow` approach right-justified to the
    // container edge — fine for narrow popups but pushed the
    // annotation absurdly far in maximized windows). `+ 2`
    // leaves a small gap between the longest display and the
    // annotation column.
    // MARG.3 (2026-06-03): per-variant annotation rendering —
    // each annotation gets its own child div coloured by its
    // category. Catppuccin palette below matches the design's
    // intent (yellow for keybinding, cyan for doc, etc.); the
    // TUI peer uses ratatui named colours for the same five
    // categories, palette parity. See
    // `docs/dev/architecture/marginalia.md` §5. Theme-driven
    // slot lookup remains a queued follow-up (same slice as
    // the matcher-highlight theme TODO at the top of
    // `lattice-ui-tui::render::candidate_to_line`); for now
    // each peer hardcodes its own palette tuned to its
    // baseline (Catppuccin here, ratatui 16-colour there).
    let mut row = div().flex().flex_row().w_full();
    if padded {
        row = row.px_2();
    }
    // Left-margin kind glyph (one ASCII char) so the user can
    // scan candidates by kind (`f` = file, `b` = buffer,
    // `:` = command, etc.). Marginalia color so it doesn't
    // compete with the display text.
    let kind_glyph = format!("{} ", cand.raw.kind.glyph());
    row = row
        .child(
            div()
                .text_color(marginalia_fg)
                .flex_shrink_0()
                .child(kind_glyph),
        )
        .child(display_div.flex_shrink_0());
    // MARG.5 (2026-06-03): per-category column-aligned
    // annotations. Walk `columns` (pre-computed per-visible-
    // set max widths) in display order; render this
    // candidate's matching annotation per column or a blank
    // cell of the column width. Mirrors the TUI peer's
    // shape (`candidate_to_line`).
    if !columns.is_empty() {
        // Pad spaces so the first annotation column lands at
        // the same x as every other row. `+ 2` leaves a small
        // gap between candidate text and the column band.
        let display_chars = display.chars().count();
        let pad_chars = display_col_chars
            .saturating_sub(display_chars)
            .saturating_add(2);
        if pad_chars > 0 {
            row = row.child(
                div()
                    .text_color(marginalia_fg)
                    .flex_shrink_0()
                    .child(" ".repeat(pad_chars)),
            );
        }
        for (i, (category, col_width)) in columns.iter().enumerate() {
            if i > 0 {
                row = row.child(div().text_color(marginalia_fg).flex_shrink_0().child("  "));
            }
            let ann_for_col = cand.annotations.iter().find(|a| a.category() == category);
            match ann_for_col {
                Some(ann) => {
                    let text_chars = ann.display_text().chars().count();
                    let cell_pad = col_width.saturating_sub(text_chars);
                    match ann {
                        // MR.2: a styled cell paints one child div per
                        // segment, each resolved from its own theme slot
                        // (per-bit permission coloring). Selection shows via
                        // the row background, so segments read the slot fg in
                        // both states (no per-segment brightening). Parity
                        // with the TUI peer's `candidate_to_line`.
                        lattice_completion::Annotation::Styled { segments, .. } => {
                            for seg in segments {
                                let segfg = styled_segment_color_rgb(&seg.slot, resolved, ids);
                                row = row.child(
                                    div()
                                        .text_color(rgb(segfg))
                                        .flex_shrink_0()
                                        .child(seg.text.to_string()),
                                );
                            }
                        }
                        _ => {
                            let fg = rgb(annotation_color_rgb(ann, selected, resolved, ids));
                            row = row.child(
                                div()
                                    .text_color(fg)
                                    .flex_shrink_0()
                                    .child(ann.display_text().into_owned()),
                            );
                        }
                    }
                    if cell_pad > 0 {
                        row = row.child(
                            div()
                                .text_color(marginalia_fg)
                                .flex_shrink_0()
                                .child(" ".repeat(cell_pad)),
                        );
                    }
                }
                None => {
                    // Blank cell — keeps downstream columns
                    // aligned vertically across rows.
                    if col_width > 0 {
                        row = row.child(
                            div()
                                .text_color(marginalia_fg)
                                .flex_shrink_0()
                                .child(" ".repeat(col_width)),
                        );
                    }
                }
            }
        }
    }
    if let Some(bg) = row_bg {
        row.bg(bg)
    } else {
        row
    }
}

/// MR.2 (2026-06-30): resolve one [`lattice_completion::AnnotationSegment`]'s
/// foreground from its theme slot, as a `0xRRGGBB`. `ids.annotation_slot`
/// maps the slot key to its element (unknown → custom annotation); the
/// resolved fg falls back to the custom-blue literal only if even that
/// slot is unset. Shares the slot→id resolver with the TUI peer so a
/// styled marginalia cell colors identically across renderers.
fn styled_segment_color_rgb(
    slot: &str,
    resolved: &lattice_host::ui::theme::ResolvedTheme,
    ids: &lattice_host::ui::theme::BuiltinElementIds,
) -> u32 {
    resolved
        .get(ids.annotation_slot(slot))
        .fg
        .map(|c| c.to_rgb_u32(0x89b4fa))
        .unwrap_or(0x89b4fa)
}

/// PH.1: resolve one display char's foreground, composing the
/// fuzzy-match highlight over the `display_spans` syntax overlay.
/// **Match wins on overlap** (picker-preview-highlight.md §5): a
/// char inside any `match_ranges` paints `match_fg`; otherwise
/// the syntax color from the covering `display_spans` entry
/// (resolved via `resolve_syntax_style`, so `:colorscheme`
/// recolors live); otherwise `row_fg` (today's plain preview).
/// Pure so the paint path and the parity test share one source
/// of truth — the GPUI mirror of the TUI peer's
/// `push_preview_run`.
fn preview_char_color_rgb(
    byte_idx: usize,
    match_ranges: &[std::ops::Range<usize>],
    display_spans: &[lattice_completion::DisplaySpan],
    resolved: &lattice_host::ui::theme::ResolvedTheme,
    ids: &lattice_host::ui::theme::BuiltinElementIds,
    row_fg: u32,
    match_fg: u32,
) -> u32 {
    if match_ranges
        .iter()
        .any(|r| byte_idx >= r.start && byte_idx < r.end)
    {
        return match_fg;
    }
    display_spans
        .iter()
        .find(|ds| byte_idx >= ds.range.start && byte_idx < ds.range.end)
        .and_then(|ds| {
            lattice_host::ui::theme::resolve_syntax_style(resolved, ids, ds.style)
                .fg
                .map(|c| c.to_rgb_u32(row_fg))
        })
        .unwrap_or(row_fg)
}

/// MARG.3 (2026-06-03): map each [`lattice_completion::Annotation`]
/// variant to a Catppuccin-palette `0xRRGGBB`. `selected` lifts the
/// shade so it stays legible against the selected-row background
/// (`theme.status_background`). Mirrors the TUI peer's
/// `annotation_color` helper; the two peers maintain palette parity
/// even though one uses ratatui named colours and the other uses
/// concrete RGB. Theme-slot lookup is the queued follow-up that
/// would unify both.
///
/// Palette intent (matches `docs/dev/architecture/marginalia.md` §5):
/// - kind        → overlay2 grey (subtle, doesn't compete)
/// - doc snippet → sky (cyan family)
/// - keybinding  → yellow (Catppuccin Yellow; matches help-mode
///   chord highlight)
/// - source      → mauve (purple/magenta)
/// - custom      → blue (fallback for plugin annotations)
///
/// T.6: resolve a completion-annotation color. The *base*
/// (unselected) color now reads from the registered
/// `completion.annotation.{kind,doc,keybinding,source,custom}`
/// elements (shared with the host's theme registry). The selected-row
/// BRIGHTENING stays renderer logic: a selected row returns the
/// pre-existing brightened literal so the contrast against the
/// status-background stays intact (the brightening is NOT a separate
/// element). Fallbacks reproduce the legacy base literals.
fn annotation_color_rgb(
    ann: &lattice_completion::Annotation,
    selected: bool,
    resolved: &lattice_host::ui::theme::ResolvedTheme,
    ids: &lattice_host::ui::theme::BuiltinElementIds,
) -> u32 {
    use lattice_completion::Annotation;
    let (id, base_fallback, brightened) = match ann {
        Annotation::Kind(_) => (ids.completion_annotation_kind, 0x9399b2, 0xcdd6f4),
        Annotation::DocSnippet(_) => (ids.completion_annotation_doc, 0x89dceb, 0xbfeaf5),
        Annotation::Keybinding(_) => (ids.completion_annotation_keybinding, 0xf9e2af, 0xfff0b8),
        Annotation::Source(_) => (ids.completion_annotation_source, 0xcba6f7, 0xe2cfff),
        // Plugin / extension fallback. Unknown `slot` strings
        // all resolve to this colour pre-Phase-4; the typed
        // theme registry that resolves slot keys to colours
        // lands with the WASM plugin host.
        // A plugin's own slot, resolved rather than discarded — see the TUI
        // peer for why. Kept in lockstep: a slot that colours in one renderer
        // and not the other is worse than one that colours in neither.
        Annotation::Custom { slot, .. } => (ids.annotation_slot(slot), 0x89b4fa, 0xb6d3ff),
        // `Styled` cells are painted per-segment by the caller (each
        // segment resolves its own slot via `ids.annotation_slot`), so
        // this whole-cell path is never taken for them; map to the custom
        // fallback for exhaustiveness.
        Annotation::Styled { .. } => (ids.completion_annotation_custom, 0x89b4fa, 0xb6d3ff),
    };
    if selected {
        // Brightened form preserved as renderer logic on top of the base.
        brightened
    } else {
        resolved
            .get(id)
            .fg
            .map(|c| c.to_rgb_u32(base_fallback))
            .unwrap_or(base_fallback)
    }
}

/// Resolve the diagnostic gutter glyph + colour for a severity by
/// reading the host's `Theme` (the same source the TUI peer uses
/// via `theme::diagnostic_glyph_and_style`). Returns the glyph
/// character and a Catppuccin-compatible `0xRRGGBB` color the
/// renderer applies to that cell.
///
/// Phase 5.8.I introduced this as hardcoded matches; 5.8.N hoists
/// the source of truth to `host_theme` so `:set ui.diagnostics.*`
/// overrides flow to both renderer peers identically. Falls back
/// to overlay2 grey on Unknown severities (rare; future LSP versions
/// could add new variants).
/// T.6.t: read a single-char `ui.diagnostic-*-glyph` typed option,
/// falling back to `dflt` (matches the deleted host `Theme::default()`
/// glyph literals: `■▲●·`). The TUI peer reads the same options via its
/// native `Theme` cache (`build_tui_theme`).
fn diagnostic_glyph_option<D>(config: &lattice_config::ConfigRegistry, dflt: char) -> char
where
    D: lattice_config::OptionDecl<Value = String>,
{
    config
        .get_typed::<D>()
        .and_then(|s| s.chars().next())
        .unwrap_or(dflt)
}

/// One notification row: the level's icon, then the text, both in the
/// level's colour. Peer of the TUI's `notification_line` — same glyph
/// function, same theme elements (`diagnostic.*`, `diff.add.sign`).
fn notification_row(
    item: &lattice_notify::Notification,
    theme: &crate::GpuiTheme,
    nerd_fonts: bool,
) -> gpui::Div {
    use lattice_notify::NotificationLevel as L;
    let colour = match item.level {
        L::Info => theme.notification_info,
        L::Success => theme.notification_success,
        L::Warn => theme.notification_warn,
        L::Error => theme.notification_error,
    };
    let mut row = div()
        .flex()
        .flex_row()
        .gap_2()
        .text_color(rgb(colour))
        .child(item.level.glyph(nerd_fonts));
    // NC.2: the scope as its own bold column, as the TUI draws it.
    if let Some(scope) = &item.scope {
        row = row.child(
            div()
                .font_weight(gpui::FontWeight::BOLD)
                .child(format!("{scope} {}", lattice_notify::SCOPE_SEPARATOR)),
        );
    }
    row.child(item.text.clone())
}

/// T.6.t, restored: the four severity glyphs and their resolved
/// colours, read ONCE per frame.
///
/// `ConfigRegistry::get_typed` takes a mutex, a `TypeId` hashmap lookup,
/// an `Arc` clone and a downcast. The original T.6.t hoisted the four
/// glyph reads out of the per-line closure for exactly that reason; a
/// later change routed every read through a
/// `diagnostic_glyph_and_color(config, ..)` helper that did its own
/// lookup per call, which put that mutex back on the paint path — once
/// per diagnostic, per frame. The hoisted bindings went unused and
/// nothing said so, because `--features window` was never built.
///
/// This is `Copy` and holds resolved values, so `for_severity` is a
/// match and nothing else. The TUI peer has always done it this way
/// (`build_tui_theme` resolves all four at theme-build time); GPUI was
/// the outlier.
#[derive(Clone, Copy)]
struct DiagnosticGlyphs {
    error: (char, u32),
    warning: (char, u32),
    info: (char, u32),
    hint: (char, u32),
}

impl DiagnosticGlyphs {
    /// The only place the four typed options are read. Call once per
    /// frame, outside every per-line / per-diagnostic loop.
    fn resolve(
        config: &lattice_config::ConfigRegistry,
        resolved: &lattice_host::ui::theme::ResolvedTheme,
        ids: &lattice_host::ui::theme::BuiltinElementIds,
    ) -> Self {
        use lattice_host::ui::theme_options as opts;
        // 0x9399b2 is Catppuccin overlay2 — the v1 muted fallback if the
        // theme uses `Color::Default` (no concrete RGB).
        let colour = |element| {
            resolved
                .get(element)
                .fg
                .map(|c| c.to_rgb_u32(0x9399b2))
                .unwrap_or(0x9399b2)
        };
        Self {
            error: (
                diagnostic_glyph_option::<opts::UiDiagnosticErrorGlyph>(config, '■'),
                colour(ids.diagnostic_error),
            ),
            warning: (
                diagnostic_glyph_option::<opts::UiDiagnosticWarningGlyph>(config, '▲'),
                colour(ids.diagnostic_warning),
            ),
            info: (
                diagnostic_glyph_option::<opts::UiDiagnosticInfoGlyph>(config, '●'),
                colour(ids.diagnostic_info),
            ),
            hint: (
                diagnostic_glyph_option::<opts::UiDiagnosticHintGlyph>(config, '·'),
                colour(ids.diagnostic_hint),
            ),
        }
    }

    /// An unknown severity reads as INFORMATION, which is what the
    /// per-call helper this replaced did — the LSP spec leaves the value
    /// open, and treating an unrecognised one as the neutral level beats
    /// dropping the mark.
    fn for_severity(&self, severity: lattice_lsp::DiagnosticSeverity) -> (char, u32) {
        match severity {
            lattice_lsp::DiagnosticSeverity::ERROR => self.error,
            lattice_lsp::DiagnosticSeverity::WARNING => self.warning,
            lattice_lsp::DiagnosticSeverity::INFORMATION => self.info,
            lattice_lsp::DiagnosticSeverity::HINT => self.hint,
            _ => self.info,
        }
    }
}

// 5.8.N: `CursorShape` lives host-side
// (`lattice_host::cursor_shape::CursorShape`); both renderer
// peers map the host shape to their native cursor primitive.
// Re-imported via `use` at the top of the file.

/// The renderer-side composition root rendered as a GPUI
/// `Entity`. Holds the [`GpuiApp`] + a [`FocusHandle`] so the
/// window's key events actually route to our dispatcher.
/// ML.4: the hover tooltip for a modeline element.
///
/// GPUI-only by design. A terminal has no hover, so the TUI peer
/// ignores `HoverSpec` rather than approximating it with an echo-line
/// hint — both peers honour `on_click`, and only this one surface
/// diverges (modeline.md §9, "graceful degradation, not a parity
/// break").
///
/// Deliberately plain: a popup's background and the theme's text colour,
/// handed in by the modeline row that owns the theme. It used to carry two
/// dark-palette literals while this comment said it read the theme — a
/// dark box on every light theme (GD.8b).
struct ModelineTooltip {
    text: String,
    bg: u32,
    fg: u32,
}

impl Render for ModelineTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(rgb(self.bg))
            .text_color(rgb(self.fg))
            .px_2()
            .py_1()
            .child(self.text.clone())
    }
}

// Application-level actions: the ones the OS, not a keystroke in a buffer,
// asks for. `Quit` is Cmd+Q and the menu item.
// `Edit*`, not `Copy` / `Cut`: an action is a type, and one named `Copy`
// would shadow the trait in this module.
gpui::actions!(
    lattice,
    [Quit, EditUndo, EditRedo, EditCut, EditCopy, EditPaste]
);

/// Files the operating system asked the application to open, on their way to
/// the editor.
///
/// macOS delivers "open this file" (Finder, `open -a Lattice file`) through a
/// callback registered on the `Application` before it runs. That callback has
/// no app context and can fire before the window exists, so it cannot open a
/// buffer itself: it queues the path here and wakes the window, which drains
/// the queue. `Notify::notify_one` stores a permit, so a path queued before
/// the window is listening is not lost.
#[derive(Default)]
struct OpenRequests {
    paths: std::sync::Mutex<Vec<std::path::PathBuf>>,
    wake: tokio::sync::Notify,
}

impl OpenRequests {
    fn push_urls(&self, urls: Vec<String>) {
        let mut queued = false;
        for url in urls {
            match crate::path_from_open_url(&url) {
                Some(path) => {
                    if let Ok(mut paths) = self.paths.lock() {
                        paths.push(path);
                        queued = true;
                    }
                }
                None => tracing::warn!(%url, "lattice-gpui: not a file to open; skipped"),
            }
        }
        if queued {
            self.wake.notify_one();
        }
    }

    fn take(&self) -> Vec<std::path::PathBuf> {
        self.paths
            .lock()
            .map(|mut paths| std::mem::take(&mut *paths))
            .unwrap_or_default()
    }
}

pub(crate) struct EditorView {
    /// IM.5: decoded pixels for the media blocks in view, shared with every
    /// pane's `EditorElement`. Written only by the media landing (off the UI
    /// thread's critical path); read by `paint`, which never loads.
    media_pixels: std::sync::Arc<crate::editor_element::MediaPixels>,
    /// GD.5c: the focused pane's text origin as of its last paint, for
    /// placing the completion and hover popups at a text cell.
    text_origin: std::sync::Arc<crate::editor_element::TextOrigin>,
    /// IM.7a: last `(row_px, col_px)` published to the host, so the metrics
    /// are sent on CHANGE rather than every frame. Same diff-then-send
    /// discipline as `set_pane_viewport` above it, and for the same reason:
    /// an unconditional per-frame dispatch is an actor RPC plus a full
    /// `publish_render_state` at 60fps for a field that only moves on a
    /// resize or a font change.
    last_cell_metrics: Option<(f32, f32)>,
    pub(crate) app: GpuiApp,
    focus_handle: FocusHandle,
    /// Text the platform is still composing (a dead key's accent, an
    /// input method's candidate). Window state only — see `text_input`.
    composition: crate::text_input::Composition,
    /// The caret's cell as of the last render, `(top, left, row_px,
    /// col_px)` in window pixels: where the in-progress text is drawn and
    /// where the platform is told to put its candidate list.
    caret_px: Option<(f32, f32, f32, f32)>,
    /// The title the window currently shows, and one waiting to be shown.
    /// The repaint wake computes the title (it reads the buffer registry,
    /// which locks) and `render` only hands a changed one to the platform.
    shown_title: String,
    pending_title: Option<String>,
    /// The window's width in text columns, as last sent to the host.
    last_window_columns: Option<u16>,
    /// Perf plan A.3: per-frame ensure-work delta cache.
    /// S4.final.b (2026-05-27): per-window glyph-id cache
    /// (cached `char → ResolvedGlyph` map keyed by FontId).
    /// Shared across panes within this window — paint_cells
    /// looks up cells from this resolver instead of going
    /// through `shape_line`. Wrapped in `Mutex` for
    /// `&mut self` access during paint without conflicting with
    /// any other mutable borrows on `EditorView` itself.
    /// Gated only by the `window` feature (mirrors `app`);
    /// the resolve path uses `&mut Window` which is paint-only.
    glyph_resolver: std::sync::Arc<std::sync::Mutex<crate::glyph_resolver::GlyphResolver>>,
    /// PU.2: last floating-popup inner `(rows, cols)` pushed to the host
    /// via `App::set_popup_viewport`. Diff-then-send across frames (the
    /// GPUI peer of the TUI runtime's `last_popup_dims` local) so a
    /// steady-state popup fires zero actor RPCs; `None` once on dismiss.
    last_popup_dims: Option<(u32, u32)>,
    /// WK.13: the same diff-then-send cache for the minibuffer band, which is
    /// sized independently of the popup because both can paint at once.
    last_band_dims: Option<(u32, u32)>,
    /// PU.5d: diff-then-send cache for the completion-docs popup geometry
    /// (`set_completion_docs_viewport`), peer of `last_popup_dims`.
    last_completion_docs_dims: Option<(u32, u32)>,
}

impl EditorView {
    fn new(
        document: Document,
        startup_lesson: Option<Option<u32>>,
        open_requests: std::sync::Arc<OpenRequests>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut app = GpuiApp::new(document);
        // Before the first frame, so it already reflects the user's config.
        app.load_user_environment();
        // `--tutor [N]`, after the config so the user's settings land first.
        if let Some(lesson) = startup_lesson {
            app.open_tutor(lesson);
        }
        // Files the OS asked for. The first wait returns at once if any
        // were queued before this window existed.
        cx.spawn(async move |this, cx| {
            loop {
                open_requests.wake.notified().await;
                let paths = open_requests.take();
                let alive = this.update(cx, |view, cx| {
                    for path in paths {
                        view.app.open_path(path);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        // X1b: spawn the worker-paint-request bridge. The background
        // workers (cells / display-matrix, overlay) fire
        // `editor.paint_request.notify_one()` after every
        // content-changing `WorkerDecision::Recomputed`; this future
        // awaits each wake and calls `cx.notify()` so GPUI schedules
        // a paint even when no user input is in flight. Without this
        // bridge, an async worker recompute that finishes while the
        // user is idle (e.g. final reparse after a held-key burst
        // settles) would publish fresh matrix / overlay output that
        // nothing reads until the next keystroke -- breaking goal-#4
        // asynchronicity (the renderer would effectively poll on
        // keystrokes for worker output).
        //
        // `cx.spawn` runs the future on GPUI's foreground
        // executor; the `AsyncWindowContext` argument lets us
        // upgrade the weak entity handle and call `cx.notify()`.
        // The future exits cleanly when the weak handle can't
        // upgrade (window closed).
        // Slice 3c.final.B-extension: paint_request cached on GpuiApp
        // at boot (no read_editor round-trip — wait-free Arc clone).
        //
        // AW.3: this bridge is a PURE repaint forwarder — `paint_request`
        // → `cx.notify()`. It no longer drains `run_tick_pending` itself.
        // The editor actor's `async_landed` arm (`editor_actor.rs`) is the
        // single, renderer-agnostic drain chokepoint: every async result
        // (LSP action requests, picker init / live-query, event-bus
        // arrivals, worker recomputes) fires `async_landed`, and the actor
        // runs `run_tick_pending` + `publish_render_state` + fires
        // `paint_request` ON THE ACTOR THREAD before this bridge ever wakes.
        // So by the time we get here the result is already in the published
        // `RenderState`; we only need to schedule a GPUI paint. This makes
        // the GPUI peer a pure consumer of published state, exactly like the
        // TUI's `Wake::Repaint` arm — the drain is no longer duplicated in a
        // renderer-specific path. (Previously the bridge ran its own
        // `run_tick_pending` to close the idle-hover gap; that gap is now
        // closed uniformly by `async_landed` — see lsp-architecture §12.)
        let paint_request = app.paint_request.clone();
        cx.spawn(async move |this, cx| {
            loop {
                paint_request.notified().await;
                let alive = this.update(cx, |view, cx| {
                    // Two things a repaint wake can carry that a paint alone
                    // does not finish: renderer-owned effects an async path
                    // queued (applied here, off `render`, and only when the
                    // published flag says there are any), and a quit raised
                    // by something other than a key.
                    view.app.drain_idle_renderer_effects();
                    view.app.acknowledge_redraw_if_pending();
                    view.quit_if_requested(cx);
                    view.refresh_title();
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        let title = app.window_title();
        Self {
            shown_title: String::new(),
            last_window_columns: None,
            pending_title: Some(title),
            media_pixels: Default::default(),
            text_origin: Default::default(),
            last_cell_metrics: None,
            app,
            focus_handle: cx.focus_handle(),
            composition: crate::text_input::Composition::default(),
            caret_px: None,
            glyph_resolver: std::sync::Arc::new(std::sync::Mutex::new(
                crate::glyph_resolver::GlyphResolver::new(),
            )),
            last_popup_dims: None,
            last_band_dims: None,
            last_completion_docs_dims: None,
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        tracing::debug!(
            key = %ks.key,
            // What the platform says the key types, after layout, dead
            // keys and composition. `None` for a key that types nothing.
            key_char = ?ks.key_char,
            held = event.is_held,
            ctrl = ks.modifiers.control,
            alt = ks.modifiers.alt,
            shift = ks.modifiers.shift,
            platform = ks.modifiers.platform,
            "lattice-gpui: key down"
        );
        // Slice 3c.final.B (group 3): popup gate via published
        // substate (`render_state.popup.is_open()`).
        // Slice 3c.final.E.5j: read RS via `App::render_state` (App
        // owns the same Arc, cloned at construction time).
        if (ks.key.eq_ignore_ascii_case("escape") || ks.key.eq_ignore_ascii_case("esc"))
            && self.app.esc_dismisses_popup()
        {
            tracing::debug!("lattice-gpui: dismissing popup overlay (Esc)");
            self.app.dismiss_popup();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // OS paste. A terminal hands the TUI a bracketed-paste burst
        // carrying the text (`Event::Paste`); a GUI toolkit has no such
        // event — the shortcut arrives as an ordinary key and the
        // application reads the clipboard itself. Without this arm,
        // Cmd+V into `:`, `/`, a prompt or Insert mode did nothing at
        // all in this peer.
        //
        // **Plain `<C-v>` is deliberately NOT a paste here.** It is
        // vim's blockwise Visual, and taking it would trade a grammar
        // chord for a shortcut that already has a free slot. `Cmd` is
        // that slot on macOS (nothing in the grammar binds `SUPER`), and
        // `<C-S-v>` is the convention everywhere else — the same chord
        // Linux terminals use, chosen for the same reason.
        //
        // The clipboard read itself is `do_paste_from_clipboard`'s, on
        // the editor actor: `Clipboard::read` may block, and this is the
        // renderer's thread.
        let paste_chord = ks.key.eq_ignore_ascii_case("v")
            && !ks.modifiers.alt
            && ((ks.modifiers.platform && !ks.modifiers.control)
                || (ks.modifiers.control && ks.modifiers.shift && !ks.modifiers.platform));
        if paste_chord {
            tracing::debug!("lattice-gpui: OS paste");
            self.app.mutate_editor(|e| e.do_paste_from_clipboard());
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // Ctrl-Cmd-Space is the macOS emoji and symbols panel. No
        // menu item carries it here, so the window opens the panel itself;
        // what the user picks arrives through the input handler like any
        // other committed text. Only where text is entered — in Normal mode
        // a picked character would have nowhere to go.
        if crate::text_input::Composer::CURRENT == crate::text_input::Composer::MacOs
            && ks.key.eq_ignore_ascii_case("space")
            && ks.modifiers.control
            && ks.modifiers.platform
            && !ks.modifiers.alt
            && !ks.modifiers.shift
        {
            if self.app.input_state().text_entry {
                tracing::debug!("lattice-gpui: opening the character palette");
                window.show_character_palette();
            }
            cx.stop_propagation();
            return;
        }
        // A key that types text where text is being entered is the
        // platform's to compose, and so on Linux is a dead key or Compose
        // sequence in any mode. Returning WITHOUT stopping propagation is
        // the hand-off: GPUI then calls back through `EntityInputHandler`
        // with what the key types (`ö`, `é` for a dead key and a vowel, a
        // candidate from an input method).
        let route = crate::text_input::route_key(
            self.app.input_state(),
            &ks.key,
            ks.key_char.as_deref(),
            ks.modifiers.control,
            ks.modifiers.alt,
            ks.modifiers.platform,
            || self.app.option_chord_is_bound(&ks.key, ks.modifiers.shift),
        );
        if route == crate::text_input::KeyRoute::Platform {
            tracing::debug!("lattice-gpui: key left to the platform's text input");
            return;
        }
        // A key the window handles itself abandons an open composition:
        // the platform declined it (it offers composing keys there first).
        if self.composition.clear() {
            cx.notify();
        }
        let outcome = crate::text_input::chord_to_dispatch(
            crate::text_input::Composer::CURRENT,
            &ks.key,
            ks.key_char.as_deref(),
            ks.modifiers.control,
            ks.modifiers.alt,
            ks.modifiers.shift,
            ks.modifiers.platform,
        )
        .map(|chord| self.app.dispatch_chord(chord));
        // 3c.atomic.H: post-dispatch tracing reads through the
        // published render-state cell. `dispatch_keystroke`'s
        // chain ends with `publish_render_state()` so `ad()` is
        // current here.
        let ad = self.app.ad();
        tracing::debug!(
            modal = ?ad.modal,
            cursor_line = ad.cursor.line,
            cursor_byte = ad.cursor.byte,
            dispatched = outcome.is_some(),
            "lattice-gpui: post-dispatch state"
        );
        cx.stop_propagation();
        cx.notify();
        self.quit_if_requested(cx);
    }

    /// Note a changed window title for `render` to apply.
    fn refresh_title(&mut self) {
        let title = self.app.window_title();
        if title != self.shown_title && self.pending_title.as_deref() != Some(title.as_str()) {
            self.pending_title = Some(title);
        }
    }

    /// The close button, Cmd+Q, the Quit menu item: ask the editor, and
    /// report whether the window may go.
    ///
    /// `false` means an unsaved buffer refused; the echo area says which,
    /// and the window stays.
    fn request_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.app.request_close() {
            // The process may end without returning to `main`, which is
            // where the TUI's flush runs.
            lattice_host::flush_plugin_stores();
            true
        } else {
            cx.notify();
            false
        }
    }

    /// Open files dropped on the window.
    fn on_files_dropped(
        &mut self,
        paths: &ExternalPaths,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for path in paths.paths() {
            self.app.open_path(path.clone());
        }
        cx.notify();
    }

    /// Close the application if the editor has asked to quit.
    ///
    /// Called wherever control returns to the window: after a key, and on
    /// every repaint wake — which covers a quit raised by a mouse click or
    /// an async path, since both end in a publish. It used to be checked
    /// only at the end of `on_key_down`, so such a quit sat until the user
    /// pressed something.
    fn quit_if_requested(&mut self, cx: &mut Context<Self>) {
        if !self.app.should_quit() {
            return;
        }
        tracing::info!("lattice-gpui: editor.should_quit set; closing application");
        // Before `quit`: on macOS it may end the process without
        // returning to `main`, which is where the TUI's flush runs.
        lattice_host::flush_plugin_stores();
        cx.quit();
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EditorView {
    /// Recursive walker over `editor.pane_tree.root()`. Each
    /// [`PaneNode::Leaf`] paints via [`Self::paint_pane`]; splits
    /// wrap children in `flex_col` (horizontal split: stacked
    /// vertically) or `flex_row` (vertical split: side by side)
    /// with a thin divider border between them. The active leaf
    /// gets the richer rendering (cursor + cached highlights);
    /// inactive leaves get a simpler text + gutter + per-pane
    /// status view.
    ///
    /// Phase 5.8.H: multi-pane visible in the GPUI peer. Single-
    /// pane case still works (the root is just `Leaf(0)`); v1
    /// inactive-pane rendering deliberately omits highlights +
    /// cursor markers — those need per-pane caches the host
    /// already populates for the TUI peer via
    /// `refresh_pane_highlights`, queued for a future slice.
    fn paint_pane_tree(
        &self,
        node: &PaneNode,
        theme: &GpuiTheme,
        active_idx: usize,
        space: PaneSpace,
        pane_rows: &std::collections::HashMap<usize, u32>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        // 2026-05-27: split branches drop `.size_full()`. With both
        // `.flex_grow()` and `.size_full()`, the split's hypothetical
        // main size resolved to `height: 100%` of the parent (which
        // is the document area, but for the second split level the
        // parent is the WINDOW root because flex children's percentage
        // resolves up the tree). With three+ panes the cumulative
        // hypothetical sum exceeded the window height; the cmdline
        // row at the bottom got pushed off-screen — `:q<CR>` worked
        // but no minibuffer was visible. `.flex_grow()` alone gives
        // the split a `basis: auto` so it consumes only free space,
        // never claiming an explicit 100% that displaces siblings.
        //
        // `space.row_px` is the editor row height threaded through so
        // terminal panes can lock each painted row to exactly that
        // metric (default GPUI `text-sm` line-height is ~20px while
        // the editor uses ~18.2px; the mismatch made a terminal pane
        // claim more vertical space than allocated and pushed the
        // modeline/cmdline off-screen when split alongside a doc).
        // 2026-05-27: each split child gets a ratio-weighted
        // `flex_basis` + `min_w(px(0))` / `min_h(px(0))`.
        //
        // The `min_*` line lets the item shrink below its content's
        // intrinsic min-size (default `min: auto`).
        //
        // The basis is set to `ratio × RATIO_SCALE` (where RATIO_SCALE
        // is large enough that the basis sum always exceeds the
        // container width on any plausible window — at which point
        // the flex shrink algorithm distributes the deficit
        // proportionally to basis, giving each child exactly its
        // `ratio` fraction of the container). This decouples the
        // visual split ratio from content (so a wide terminal can't
        // hijack the split) AND honours the host's `ratio` field
        // (so `<C-w>>` / `<C-w><` user resizing actually moves the
        // visible boundary instead of just rescaling the underlying
        // alacritty grid).
        //
        // Earlier `flex_basis(px(0))` was content-independent but
        // ignored ratio entirely (always 50/50); reverting to
        // `flex_basis: auto` let content win (terminal hijack).
        // Ratio-weighted basis is the third path that satisfies
        // both invariants.
        const RATIO_SCALE: f32 = 1_000_000.0;
        match node {
            PaneNode::Leaf(idx) => {
                self.paint_pane(*idx, theme, *idx == active_idx, space.row_px, pane_rows, cx)
            }
            PaneNode::HorizontalSplit { top, bottom, size } => {
                // The rule `compute_rects` and `collect_pane_geometries`
                // size a split with, so a pinned pane holds its rows here.
                let ratio = size.first_share(space.height_px, space.row_px);
                let top_space = PaneSpace {
                    height_px: space.height_px * ratio,
                    ..space
                };
                let bottom_space = PaneSpace {
                    height_px: space.height_px - top_space.height_px,
                    ..space
                };
                div()
                    .flex()
                    .flex_col()
                    .flex_grow()
                    .child(
                        self.paint_pane_tree(top, theme, active_idx, top_space, pane_rows, cx)
                            .flex_grow()
                            .flex_basis(px(ratio * RATIO_SCALE))
                            .min_h(px(0.0))
                            .border_b_1()
                            .border_color(rgb(theme.popup_border)),
                    )
                    .child(
                        self.paint_pane_tree(
                            bottom,
                            theme,
                            active_idx,
                            bottom_space,
                            pane_rows,
                            cx,
                        )
                        .flex_grow()
                        .flex_basis(px((1.0 - ratio) * RATIO_SCALE))
                        .min_h(px(0.0)),
                    )
            }
            PaneNode::VerticalSplit { left, right, size } => {
                let ratio = size.first_share(space.width_px, space.col_px);
                let left_space = PaneSpace {
                    width_px: space.width_px * ratio,
                    ..space
                };
                let right_space = PaneSpace {
                    width_px: space.width_px - left_space.width_px,
                    ..space
                };
                div()
                    .flex()
                    .flex_row()
                    .flex_grow()
                    .child(
                        self.paint_pane_tree(left, theme, active_idx, left_space, pane_rows, cx)
                            .flex_grow()
                            .flex_basis(px(ratio * RATIO_SCALE))
                            .min_w(px(0.0))
                            .border_r_1()
                            .border_color(rgb(theme.popup_border)),
                    )
                    .child(
                        self.paint_pane_tree(right, theme, active_idx, right_space, pane_rows, cx)
                            .flex_grow()
                            .flex_basis(px((1.0 - ratio) * RATIO_SCALE))
                            .min_w(px(0.0)),
                    )
            }
        }
    }

    /// Paint a single pane. Active pane uses `editor.cursor` +
    /// `editor.visible_highlights` (refreshed at the top of
    /// Shared pane chrome (2026-05-25): wraps `inner` content with
    /// the per-pane structural layout — flex-column outer that
    /// `flex_grow`s into the parent allocation and `overflow_hidden`s
    /// excess content, an inner padded content slot for the buffer
    /// painter, and the per-pane status bar at the bottom. Applied
    /// uniformly to every buffer kind (document, terminal, oil,
    /// file-tree, ...) so no kind can render past its allocated
    /// vertical space and bleed into the modeline / cmdline
    /// [[feedback_buffers_no_special_case]].
    /// ML.2: build the per-pane modeline as a zone / per-`Span` flex row,
    /// reusing the SAME host resolver the TUI uses
    /// (`lattice_host::modeline`) so the *content* is identical across
    /// peers — only this paint differs. Three zones via `justify_between`
    /// (Left flush-left, Right flush-right, Center between); flexbox gives
    /// the zone layout natively. Per-role colours are adapted inline from
    /// the resolved theme (GPUI keeps no style cache;
    /// `feedback_renderer_cache_protects_ux`). Active panes compose the
    /// per-role fg over the `modeline.active` bar bg; inactive panes use
    /// the uniform muted `modeline.inactive` bar.
    ///
    /// GD.7b: a file-tree / oil / help pane's label (`[tree] <root>`, …)
    /// comes from the same resolver as the path — the buffer's mode put
    /// it in the modeline store, so there is nothing peer-side to look up.
    fn modeline_row(
        pane: &PaneState,
        is_active: bool,
        rs: &lattice_host::render_state::RenderState,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        const FALLBACK_FG: u32 = 0x00cd_d6f4; // palette `text`
        const FALLBACK_BAR: u32 = 0x001e_1e2e; // palette `base`
        let snap = &rs.modeline_elements;
        let resolved = &rs.resolved_theme;
        let ids = &rs.theme_ids;

        // Bar background — active (`surface1`) vs inactive (`surface0`).
        let bar = if is_active {
            resolved.get(ids.modeline_active)
        } else {
            resolved.get(ids.modeline_inactive)
        };
        let bar_bg = bar
            .bg
            .map(|c| c.to_rgb_u32(FALLBACK_BAR))
            .unwrap_or(FALLBACK_BAR);
        // The hover tooltip is a popup with the modeline's text colour.
        let tip_bg = resolved
            .get(ids.ui_popup_background)
            .bg
            .map(|c| c.to_rgb_u32(bar_bg))
            .unwrap_or(bar_bg);
        let tip_fg = resolved
            .get(ids.modeline_path)
            .fg
            .map(|c| c.to_rgb_u32(FALLBACK_FG))
            .unwrap_or(FALLBACK_FG);

        // ML.5: the `ui.modeline.{left,center,right}` config drives zone
        // membership + order; `resolve_layout` returns the per-zone
        // descriptor lists (Auto = descriptor placement) + the configured
        // separator. Content per descriptor is still resolved here
        // (built-ins host-side, pushed from the snapshot) — same shape as
        // the TUI's `resolve_zone`, parity in lockstep.
        let layout = lattice_host::modeline::resolve_layout(&snap.registry, &rs.options.config);
        let sep = layout.separator.clone();
        // ML.4: each run carries its element's declared `on_click` and
        // `hover`, so the styled-run builder below can attach a listener
        // and a tooltip. The TUI reaches the same behaviour by recording
        // painted column ranges — a terminal has no element tree to hang
        // a listener on — which is the mechanism split modeline.md §9
        // specifies rather than a parity gap.
        type Run = (
            String,
            Option<lattice_mode::ModelineRole>,
            Option<lattice_grammar::CommandId>,
            // (tooltip text, owning element id). The id makes the
            // hoverable run's gpui `ElementId` stable across frames,
            // which is what keeps a tooltip from flickering while the
            // modeline repaints under the pointer.
            Option<(String, String)>,
        );
        let zone_runs = |els: &[&lattice_mode::ModelineElement]| -> Vec<Run> {
            let mut runs: Vec<Run> = Vec::new();
            for el in els {
                // §7: Global-scope elements (e.g. the diff summary) render
                // only on the active pane; PaneLocal is the default.
                if matches!(el.scope, lattice_mode::Scope::Global) && !is_active {
                    continue;
                }
                let id = el.id.as_str();
                let content = if id.starts_with("core.") {
                    lattice_host::modeline::resolve_builtin_content(id, pane, is_active, rs)
                } else {
                    // Pushed elements (modes / plugins, ML.3): resolved
                    // per the descriptor's scope against this pane's
                    // buffer (PaneLocal) or the global slot.
                    snap.resolve(el, pane.buffer_id)
                        .cloned()
                        .unwrap_or_default()
                };
                if content.is_empty() {
                    continue;
                }
                // Configured separator between elements within a zone
                // (`ui.modeline.separator`, default a single space).
                if !runs.is_empty() && !sep.is_empty() {
                    // The gap between two elements belongs to neither,
                    // so it is never clickable.
                    runs.push((sep.clone(), None, None, None));
                }
                let click = el.interaction.as_ref().and_then(|i| i.on_click);
                // Tooltip text is the hover spec's content flattened —
                // every run of one element shares it, so hovering any
                // part of a multi-span element shows the same tip.
                let hover: Option<(String, String)> = el.interaction.as_ref().and_then(|i| {
                    i.hover.as_ref().map(|h| {
                        (
                            h.content
                                .spans
                                .iter()
                                .map(|s| s.text.as_str())
                                .collect::<String>(),
                            el.id.as_str().to_string(),
                        )
                    })
                });
                for span in content.spans {
                    if !span.text.is_empty() {
                        runs.push((span.text, Some(span.role), click, hover.clone()));
                    }
                }
            }
            runs
        };

        let mut left = zone_runs(&layout.left);
        let center = zone_runs(&layout.center);
        let mut right = zone_runs(&layout.right);
        // `ui.modeline.padding`: blank margin at the row's start / end,
        // expressed as content spaces so it matches the TUI peer exactly
        // (the old `px_2` chrome in `pane_chrome` is dropped in favour of
        // this configurable, cell-uniform margin).
        if layout.padding > 0 {
            let pad = (" ".repeat(layout.padding), None, None, None);
            left.insert(0, pad.clone());
            right.push(pad);
        }

        // Style one run: inactive → uniform muted; active → per-role fg.
        let styled_run = |text: String, role: Option<lattice_mode::ModelineRole>| -> gpui::Div {
            use lattice_host::modeline as ml;
            let style = if is_active {
                // Per-role element id (inferred type; inline to avoid
                // naming `lattice_theme::ElementId` here).
                let id = match role.as_ref().map(|r| r.as_str()) {
                    Some(ml::ROLE_MODE) => ids.modeline_mode,
                    Some(ml::ROLE_PATH) => ids.modeline_path,
                    Some(ml::ROLE_POSITION) => ids.modeline_position,
                    Some(ml::ROLE_LANG) => ids.modeline_lang,
                    Some(ml::ROLE_MODE_ITEM) => ids.modeline_mode_item,
                    // Padding / unknown: text-ish on the bar.
                    _ => ids.modeline_path,
                };
                resolved.get(id)
            } else {
                resolved.get(ids.modeline_inactive)
            };
            let fg = style
                .fg
                .map(|c| c.to_rgb_u32(FALLBACK_FG))
                .unwrap_or(FALLBACK_FG);
            let mut span = div().text_color(rgb(fg)).child(text);
            if style.modifiers.bold {
                span = span.font_weight(gpui::FontWeight::BOLD);
            }
            span
        };
        let zone_div = |runs: Vec<Run>| -> gpui::Div {
            let mut z = div().flex().flex_row();
            for (text, role, click, hover) in runs {
                let mut run = styled_run(text, role);
                // ML.4: dispatch the element's declared command through
                // the ordinary invocation path — the same one a
                // keystroke bound to that command takes. The handler
                // body lives in the mode or plugin that registered the
                // element; this is pure routing (modeline.md §6, §9).
                if let Some(command) = click {
                    run = run.cursor_pointer().on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _event, _window, cx| {
                            this.app
                                .dispatch_action(lattice_host::action::Action::Invoke(
                                    lattice_grammar::CommandInvocation::of(command),
                                ));
                            cx.notify();
                        }),
                    );
                }
                // GPUI-only, by design: a terminal has no hover, so the
                // TUI ignores this rather than approximating it. Both
                // peers honour `on_click`; only `hover` diverges, which
                // §9 calls graceful degradation, not a parity break.
                // `.id(..)` turns the Div into a `Stateful<Div>` — a
                // different type — so the hoverable case branches here
                // rather than reassigning `run`.
                match hover {
                    Some((tip, element_id)) => {
                        let tipped = run
                            .id(SharedString::from(format!("modeline-{element_id}")))
                            .tooltip(move |_window, cx: &mut App| {
                                let tip = tip.clone();
                                cx.new(|_| ModelineTooltip {
                                    text: tip,
                                    bg: tip_bg,
                                    fg: tip_fg,
                                })
                                .into()
                            });
                        z = z.child(tipped);
                    }
                    None => z = z.child(run),
                }
            }
            z
        };

        div()
            .flex()
            .flex_row()
            .w_full()
            .justify_between()
            .bg(rgb(bar_bg))
            .child(zone_div(left))
            .child(zone_div(center))
            .child(zone_div(right))
    }

    /// Wrap a pane's `inner` content with the per-pane modeline row
    /// beneath it. The row is the styled flex element built by
    /// [`Self::modeline_row`] (it already carries the bar bg + per-role
    /// spans); this just stacks content + row and dims inactive content.
    fn pane_chrome(
        inner: AnyElement,
        status_row: gpui::Div,
        render_active: bool,
        inactive_opacity: f32,
    ) -> gpui::Div {
        // 2026-05-27: dim the buffer content (NOT the status row) when
        // this pane is inactive. `inactive_opacity` is user-configurable
        // via `:set ui.inactive_pane_opacity=N`. The status row stays at
        // full opacity (its own muted styling marks it inactive).
        let content_opacity: f32 = if render_active { 1.0 } else { inactive_opacity };
        div()
            .flex()
            .flex_col()
            .flex_grow()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(
                // `min_h(0)` lets the content area shrink below its content's
                // intrinsic min-size (a terminal's `flex_shrink_0` rows) so it
                // is bounded by the pane and the per-pane modeline (the sibling
                // below) is never pushed out — `overflow_hidden` then clips the
                // excess. Without it, taffy keeps the content's full min-size.
                div()
                    .flex_grow()
                    .min_h(px(0.0))
                    .p_3()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .opacity(content_opacity)
                    .child(inner),
            )
            // Horizontal margin is now content-level (`ui.modeline.padding`,
            // applied in `modeline_row` as leading/trailing spaces) so it
            // matches the TUI peer exactly; only the vertical chrome stays.
            .child(status_row.py_1())
    }

    /// render); inactive panes use the stashed `PaneState::cursor`
    /// and no highlights. Each pane gets its own status line at
    /// its bottom (path + cursor coords), which keeps the visible
    /// boundary between panes legible without a hard chrome border.
    fn paint_pane(
        &self,
        pane_idx: usize,
        theme: &GpuiTheme,
        is_active: bool,
        row_px: f32,
        pane_rows: &std::collections::HashMap<usize, u32>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        // Slice 3c.final.E.swap: paint reads route through the
        // App's own `render_state` Arc (cloned from
        // `editor.render_state` at construction). No `&Editor`
        // borrow held across the function body.
        let ad = self.app.ad();
        let rs_guard = self.app.render_state.load();
        // PF.3b: the decoded-media budget follows `media.cache-mb` live. A
        // compare under an uncontended lock when it has not changed.
        self.media_pixels.set_budget(media_budget_bytes(&self.app));
        // display-line B4.2: the `visible_spans` / `visible_rows`
        // prepaint loads retired here. `EditorElement`'s active-pane
        // shaping reads from `rs_guard.cells.matrix` /
        // `rs_guard.cells.display_matrix`, falling back to
        // default-styled text for boot frames / folded rows.
        // Perf plan B.2 slice B.2.a: worker's per-row pre-bucketed
        // static-overlay quads (doc_highlight / all_matches /
        // substitute). Active pane consumes this directly; inactive
        // panes fall through to the legacy per-frame bucket (only
        // doc_highlight is painted for them and N is small).
        let active_overlay_quads_guard = rs_guard.syntax.static_overlay_quads.load();
        // Phase 5.8.AF.5 / Slice 3c.final.B (group 1): pane tree
        // + buffer registry read through `rs_guard.panes` /
        // `rs_guard.buffers` instead of `editor.X` directly.
        let leaves = rs_guard.panes.tree.leaves();
        if pane_idx >= leaves.len() {
            return div().child(format!("(stale pane index {pane_idx})"));
        }
        let pane: &PaneState = &leaves[pane_idx];
        // Issue #40 / Terminal-mode T1: paint terminal-kind panes
        // from the PTY-reader's published `TerminalSnapshot`. T2
        // promotes the inner-content build to a pane-render
        // provider registered by `terminal-mode`; until then the
        // dispatch lives inline. Critically — content is returned
        // as an AnyElement that flows through the same
        // [`Self::pane_chrome`] wrapper as every other buffer kind
        // so the modeline / cmdline / per-pane status bar always
        // reserves its row, no kind-specific layout
        // [[feedback_buffers_no_special_case]].
        if matches!(pane.buffer, lattice_core::BufferKind::Terminal) {
            // T2.b: the cursor cell renders as a left vertical
            // bar in Terminal-Insert and as a full bg/fg-swap
            // block in Normal-in-terminal. Only the active pane
            // honours `terminal_insert_active`; inactive panes
            // always paint the block so the user can still see
            // where each shell's cursor sits.
            let insert_active = is_active && ad.terminal_insert_active;
            // Bound to THIS frame's fresh pane-row budget (falls back to the
            // published `viewport_height` if absent) so the terminal never
            // overflows a height-reduced (horizontal-split) pane.
            let fresh_rows = pane_rows
                .get(&pane_idx)
                .copied()
                .unwrap_or(pane.viewport_height);
            let inner = self.build_terminal_inner(
                pane,
                &rs_guard,
                theme,
                insert_active,
                is_active,
                RowBand {
                    row_px,
                    count: fresh_rows,
                },
            );
            // ML.2: terminal panes get the same zone/per-Span modeline as
            // every other kind (shared resolver) — no kind-specific status.
            let status_row = Self::modeline_row(pane, is_active, &rs_guard, cx);
            let dim_inactive =
                *rs_guard.resolved_option_for::<lattice_config::UiDimInactive>(pane.buffer_id);
            return Self::pane_chrome(
                inner,
                status_row,
                is_active,
                inactive_pane_opacity(&self.app, dim_inactive),
            );
        }
        // DL.4/DL.5: oil and the file tree USED to have arms here,
        // because their content lived in `BufferData::Oil` /
        // `BufferData::FileTree` rather than behind `document_handle`
        // and the shared path could not reach it. Both are
        // `DocumentEntry` now, so they fall through to that path and
        // get the cursorline, wrap, folds, gutter and hlsearch these
        // bespoke builders never implemented.
        // Resolve the buffer's document handle. Inactive panes may
        // reference buffers different from `editor.document`; the
        // registry clone on `rs_guard.buffers` shares the editor's
        // `Arc<Mutex<...>>` so the lookup sees the latest state.
        // 2026-06-02: pull both the snapshot AND the per-pane
        // `display_line_numbers` mapping from the SAME handle.
        // Previously the gutter meta below cloned
        // `rs_guard.active_document.load().display_line_numbers`, which
        // gave inactive multibuffer panes the active doc's
        // mapping (None for regular files → identity numbering
        // 1,2,3 instead of source line numbers). Per "active
        // state only affects the active pane" — TUI/GPUI parity
        // [[feedback_tui_gpui_parity]].
        let handle_opt = rs_guard.buffers.registry.document_handle(pane.buffer_id);
        let Some(handle) = handle_opt else {
            return div()
                .p_3()
                .child(format!("(buffer {:?} unavailable)", pane.buffer_id));
        };
        let snapshot = handle.snapshot();
        let pane_display_line_numbers: Option<std::sync::Arc<[u32]>> =
            handle.display_line_numbers();
        // Stage A.1 [DONE]: full `snapshot.text()` + `split('\n')`
        // materialisation removed; visible rows are pulled from the
        // rope below. The 3c.atomic.L timing scaffold that surrounded
        // that work is now gated behind `profile-frames` (perf plan
        // A.4) — see the `frame_us` block at the end of `render`.
        #[cfg(feature = "profile-frames")]
        let text_us: u64 = 0;
        // 2026-05-22 issue #24 (cursor companion of pane_scroll
        // below): when popup owns active_buffer, ad.cursor
        // describes the popup buffer's cursor — the document
        // pane's cursor must come from its stashed snapshot.
        // MB.1 (rich minibuffer): while the `:` line is open, `self.document`
        // is the synthetic `*command-line*` buffer. The active pane must keep
        // its own buffer's cursor / scroll (the pane body is already
        // registry-keyed) rather than adopting the command-line cursor — the
        // same treatment as a focus-stealing popup.
        // MB.5: same for the `/`·`?` search line.
        let popup_owns_active = ad.popup_focused || ad.command_line_active || ad.search_line_active;
        // When the popup has focus the document pane should look
        // inactive — no cursorline, no selection, no active status
        // bar — the same appearance it has when a different pane has
        // focus.
        // PI.3/PI.4: a pane that is *previewing* another buffer renders as an
        // isolated projection — it reads the DISPLAYED buffer's snapshot
        // (via `pane.buffer_id`, already substituted in the published leaf)
        // plus the preview cursor / scroll baked into the leaf, NOT the
        // active document's (`ad.*`). So the focused pane is "render active"
        // only when showing its committed buffer.
        let render_active = is_active && !popup_owns_active && !pane.is_previewing();
        let cursor = if render_active {
            ad.cursor
        } else {
            pane.cursor
        };
        // CV.3: content space. Sizes the gutter and bounds the fold
        // walk; it must move in lockstep with the host's
        // `cells_worker::gutter_cols` and the TUI's `gutter_width`,
        // because the soft-wrap width is `viewport_width - gutter` —
        // a half-move desyncs the vertical clamp from what is painted.
        let total_lines_u32 = snapshot.buffer.content_line_count();
        let total_lines = total_lines_u32 as usize;
        // we will fill raw_lines after computing visible_start/end
        #[cfg(feature = "profile-frames")]
        tracing::debug!(
            target: "lattice_gpui::perf",
            pane_idx,
            is_active,
            text_bytes = snapshot.buffer.byte_len(),
            line_count = total_lines_u32 as u64,
            text_us,
            split_us = 0u64,
            "paint_pane text materialisation"
        );
        // 5.8.O: clip the visible window to `[scroll, scroll +
        // viewport_height)` so large docs don't render every line
        // every frame. Active pane reads scroll from `editor.scroll`
        // (the dispatch tail keeps it sane); inactive
        // panes read their stashed `PaneState::scroll`. The
        // gutter, status, and cursor maths still work in terms of
        // absolute line indices — only the iter range tightens.
        // 2026-05-22 issue #24: when active_buffer is Help, the
        // popup has "stolen" ad.scroll / ad.cursor (they now
        // describe the popup buffer's state, not the document
        // pane's). The document pane is still painted underneath
        // — its scroll should come from the stashed `pane.scroll`
        // captured at popup-open via `snapshot_active_pane`,
        // NOT from ad.scroll. Without this guard, opening
        // `:describe-buffer` scrolled the background document to
        // line 0 (the help buffer's initial scroll).
        let pane_scroll = if render_active {
            ad.scroll
        } else {
            pane.scroll
        };
        // HS.1b: horizontal scroll mirrors the same active-vs-stashed
        // rule as `pane_scroll`. `ad.leftcol` is the active pane's
        // live value; an inactive (or popup-backgrounded) pane reads
        // its stashed `PaneState::leftcol`.
        let pane_leftcol = if render_active {
            ad.leftcol
        } else {
            pane.leftcol
        };
        // 2026-05-27: when the popup is focused (State B), `ad`
        // describes the POPUP's viewport_height (the
        // `popup_inner_rows` override the render loop applies up
        // top), not the document pane's. The doc pane sits behind
        // the popup, dimmed but fully painted — read its OWN
        // leaf viewport so `visible_end` paints the full pane area,
        // not the popup-sized subset. Same fallback applies to
        // inactive split panes (their `pane.viewport_height` is
        // their leaf row count).
        let viewport_height = if render_active {
            ad.viewport_height.max(1)
        } else {
            pane.viewport_height.max(1)
        };
        // Folds must be resolved BEFORE the visible walk: a closed
        // fold changes which source lines occupy the viewport, so the
        // walk has to skip its body rather than spend viewport slots on
        // it. Shared with the TUI peer.
        let (pane_folds, pane_foldenable) = rs_guard.folds_for_buffer(pane.buffer_id);
        let fold_index = lattice_host::folds::FoldIndex::from_folds(&pane_folds, pane_foldenable);

        // 5.8.O + fold fix (2026-08-09): the visible set is bounded by
        // DISPLAY ROWS, not by a source-line window. This used to be
        // `[scroll, scroll + viewport_height)` with the fold interiors
        // filtered out afterwards — so every collapsed line still
        // consumed one of the window's slots and the pane under-filled
        // the moment a fold closed. With a few headings folded, a
        // half-empty screen stopped at whatever source line happened to
        // sit `viewport_height` below the scroll, and everything past it
        // (further headings, the cursor) was simply never considered.
        // The TUI has always walked it this way: take source lines from
        // `scroll` until `viewport_height` VISIBLE ones are collected,
        // stepping over a closed fold's body in one jump.
        //
        // CV.2: bounded in CONTENT space. `total_lines_u32` is ropey's
        // raw count and stays that way for the gutter (which must keep
        // matching the host's `cells_worker::gutter_cols`), but a
        // file's terminating `\n` must not earn a painted row — it
        // showed as a numbered blank line 220 on a 219-line file.
        let visible_lines = lattice_host::folds::visible_source_lines(
            &fold_index,
            pane_scroll,
            viewport_height,
            snapshot.buffer.content_line_count(),
        );

        // Stage A.1: materialise only visible lines into a small
        // Vec<String>. Indexed by POSITION IN `visible_lines` (not by
        // `line_idx - scroll`) — with folds the visible set is no longer
        // contiguous. `gutter_meta` and the per-row tint arrays below
        // are built in the same order so one index serves all four.
        let raw_lines: Vec<String> = visible_lines
            .iter()
            .map(|li| snapshot.buffer.line(*li).unwrap_or_default())
            .collect();
        let cursor_shape = if render_active {
            Some(CursorShape::for_mode(ad.modal))
        } else {
            None
        };

        // Slice X3.full.2: the element always paints the active
        // pane's `visible_spans`. Inactive panes whose buffer
        // differs from the active doc currently paint with the
        // active spans (visually-stale highlights) -- the
        // pre-existing slice 1 limitation; the per-pane span
        // cache resync into the element is a follow-up slice.
        let total_lines_for_gutter = total_lines.max(1);
        // PU.1b-1a: reserve line-number digits only when `number` is set;
        // gutterless buffers (help / dashboard) get 0 (matches the TUI gate).
        //
        // Resolved against THIS PANE's buffer (PI.4's `resolved_option_for`),
        // not the active document. Reading `active_document.option_cache` here
        // gave every pane the focused buffer's gutter: a magit view sitting
        // beside a focused file grew line numbers its own mode turns off, and
        // a file beside a focused magit view lost them. The TUI has resolved
        // this per pane since M.4 (`FrameView::for_buffer`); this is the peer
        // half of that seam, which PI.4 built and never finished wiring.
        let pane_options = crate::pane_options::PaneOptions::for_pane(&rs_guard, pane.buffer_id);
        let show_line_numbers = pane_options.show_line_numbers;
        let gutter_width = if show_line_numbers {
            total_lines_for_gutter.to_string().len()
        } else {
            0
        };

        // MO.4.a: URI + render_state used by the gutter-decoration
        // pre-loop below to inject LspDiagnosticsData service.
        let uri = rs_guard.buffers.uris.get(&pane.buffer_id);
        // Slice 3c.final.E.swap: render_state via App's own Arc.
        let render_state = self.app.render_state.load_full();

        // T.6.t: the severity glyph reads from the published
        // typed-options registry (`ui.diagnostic-*-glyph`); `:set`
        // overrides flow through identically for both renderer peers.
        // The deleted host `Theme` carried the glyph char; the *style*
        // still resolves through the table below.
        let config = render_state.options.config.clone();
        // T.4 (theme-system): the resolved read table + builtin ids,
        // snapshotted into `RenderState`. GPUI has no native theme
        // cache — it adapts inline via `to_rgb_u32` per read — so the
        // migrated diagnostic styles read `resolved.get(ids.x)` here.
        let resolved_theme = rs_guard.resolved_theme.clone();
        let theme_ids = rs_guard.theme_ids;

        // Phase 5.8.AF.5 / Slice X3.full.2 + 3c.final.B (group 2):
        // gather per-row gutter metadata for the visible window.
        // Caller does the LSP / fold lookups so the element holds
        // only owned values. Folds + foldenable now come from
        // `rs_guard.active_document` rather than `editor.X` — the
        // predicate is inlined here since the published `Arc<[Fold]>`
        // doesn't carry the helper methods. Behaviour matches
        // `Editor::line_inside_closed_fold` + `fold_start_at`
        // (both gate on `option_cache.foldenable`).
        // Perf plan C: build a fold lookup index once per pane (build
        // cost O(folds), typically <1 µs). The two predicates below
        // used to walk the entire fold list per visible line —
        // O(rows × folds) per pane per frame. The index drops the
        // per-line check to a partition-point binary search with a
        // constant-time fast path for non-overlapping folds.
        // Fold-bleed fix (2026-06-30): fold elision must use THIS pane's
        // buffer's folds, not the active doc's. Previously every pane built
        // its index from `active_document.folds`, so folding buffer A elided
        // lines in an inactive pane showing buffer B. `folds_for_buffer`
        // resolves the per-buffer list (active → live `self.folds`; other →
        // published `cells.panes` entry). Shared with the TUI peer.
        // (`pane_folds` / `fold_index` are resolved above — the visible
        // walk needs them before it can size the viewport.)
        // K.4.6 follow-up (2026-06-02): cache the
        // display_line_numbers map outside the per-row closure.
        // None for regular Documents (gutter shows composed-row
        // identity); Some(arr) for Multibuffer where
        // arr[composed_row] is the source line in the original
        // file. Substrate-published via the Document trait
        // method; renderer just consumes. TUI/GPUI parity per
        // [[feedback_tui_gpui_parity]].
        // 2026-06-02: per-pane mapping, not active-doc mapping.
        // Loaded above from the same handle that backed
        // `snapshot`. None for regular Documents (gutter shows
        // composed-row identity); Some(arr) for Multibuffer.
        let display_line_numbers_for_meta = pane_display_line_numbers.clone();
        // `relativenumber`, per pane: measured from THIS pane's cursor (an
        // inactive pane's own, not the focused one's). Off on a multibuffer,
        // as in the TUI — a distance across non-contiguous source rows is not
        // a count `5j` could use.
        let relative_numbers =
            pane_options.relative_line_numbers && pane_display_line_numbers.is_none();
        // MO.4.a: gutter-decoration pre-loop. Walk active modes for this
        // pane's buffer once; accumulate GutterDecoration contributions into
        // per-line maps. Replaces per-line render_state reads inside gutter_meta.
        // SG.4b: ONE map per gutter column, indexed by column position —
        // lockstep with the TUI peer. Nothing here knows what a diagnostic or
        // a hunk mark is any more; they are signs whose definitions name a
        // column, exactly like a plugin's.
        let (sign_gutter, signs_state) = {
            use lattice_mode::{DecorationCtx, GutterDecoration, ServiceRegistry, SignId};
            let mut services = ServiceRegistry::new();
            // D-fix.3b: per-pane gutter signs — register THIS pane's buffer's
            // sign map (proposed→current-side, baseline→baseline-side) so both
            // panes of a side-by-side diff show signs, not just the active one.
            if let Some(sign_map) = rs_guard.diff.sign_maps.get(&pane.buffer_id) {
                services.register(lattice_host::diff::mode::DiffDecorationData {
                    sign_map: sign_map.clone(),
                });
            }
            // LspDiagnosticsData: inject when URI resolves (lsp-mode gate is
            // implicit — LspMode::gutter_decorations returns empty when service absent).
            {
                let diagnostics =
                    uri.and_then(|u| render_state.diagnostics.layer.diagnostics_arc(u));
                services.register(lattice_lsp::modes::LspDiagnosticsData { diagnostics });
            }
            // CM.3c: inject the `*compilation*` buffer's severity index (the
            // off-thread compilation drain → `render_state.compilation_severity`
            // slot → here). Lockstep with the TUI peer: the renderer only reads
            // the slot and registers the carrier — no `lattice-compilation`
            // dependency, no paint-time scan. `CompilationMode::gutter_decorations`
            // maps it to `Severity` marks in the same gutter column as LSP.
            if let Some(entries) = rs_guard.compilation_severity.get(&pane.buffer_id) {
                services.register(lattice_mode::CompilationSeverityData {
                    entries: entries.clone(),
                });
            }
            // SG.4b: the interned built-in sign ids, so a producer emitting a
            // mark per visible line names it by field rather than by string.
            services.register(rs_guard.signs.builtin);
            let deco_ctx = DecorationCtx::new(pane.buffer_id, &services);
            // SG.2b: one cell holds one sign, so contention is resolved here
            // as placements arrive rather than by whoever paints last.
            // `winning_sign` breaks equal priorities on name, so the glyph a
            // line shows does not depend on which producer the mode walk
            // reached first. Lockstep with the TUI peer's `place_sign`.
            let signs_rs = rs_guard.signs.clone();
            let mut columns: Vec<std::collections::HashMap<u32, SignId>> =
                vec![Default::default(); lattice_mode::BUILTIN_SIGN_COLUMNS.len()];
            fn place_sign(
                registry: &lattice_mode::SignRegistry,
                columns: &mut [std::collections::HashMap<u32, SignId>],
                line: u32,
                sign: SignId,
            ) {
                // A retired id resolves to nothing and must not displace a
                // live sign on the same line.
                let Some(incoming) = registry.get(sign) else {
                    return;
                };
                // A definition naming a column the host does not paint lands
                // in the leftmost one rather than vanishing.
                let col = lattice_mode::BUILTIN_SIGN_COLUMNS
                    .iter()
                    .position(|c| *c == incoming.column)
                    .unwrap_or(0);
                let map = &mut columns[col];
                let held = map.get(&line).and_then(|id| registry.get(*id));
                let takes_it = match held {
                    Some(held) => {
                        std::sync::Arc::ptr_eq(lattice_mode::winning_sign(held, incoming), incoming)
                    }
                    None => true,
                };
                if takes_it {
                    map.insert(line, sign);
                }
            }
            if let Some(active) = rs_guard.modes.map.get(&pane.buffer_id) {
                let registry = &rs_guard.modes.mode_registry;
                let mut all_ids: Vec<lattice_mode::ModeId> = Vec::new();
                if let Some(major) = active.major() {
                    all_ids.push(major);
                }
                all_ids.extend_from_slice(active.minors());
                for id in all_ids {
                    if let Some(mode) = registry.get(id) {
                        for deco in mode.gutter_decorations(&deco_ctx) {
                            match deco {
                                GutterDecoration::Sign { line, sign } => {
                                    place_sign(&signs_rs.registry, &mut columns, line, sign);
                                }
                            }
                        }
                    }
                }
            }
            // PL8.E: merge WASM plugin gutter decorations (host-cached, read
            // wait-free) into the SAME partition. Never runs WASM at paint
            // time — the producer wrote this cache off the render path; the
            // renderer only reads it, so plugin marks paint through the
            // identical glyph/tint mapping below. Lockstep with the TUI peer.
            {
                use lattice_host::per_buffer_cache::PerBufferCacheExt;
                if let Some(cache) = rs_guard.wasm_gutter_decorations.get_for(pane.buffer_id) {
                    for deco in &cache.decorations {
                        match deco {
                            GutterDecoration::Sign { line, sign } => {
                                place_sign(&signs_rs.registry, &mut columns, *line, *sign);
                            }
                        }
                    }
                }
            }
            (columns, signs_rs)
        };
        // T.6.t: the four severity glyphs + colours, resolved once per
        // frame. Every consumer below reads through this rather than
        // calling the config registry, whose `get_typed` takes a mutex
        // (paramount #1: no lock per diagnostic on the paint path).
        let diagnostic_glyphs = DiagnosticGlyphs::resolve(&config, &resolved_theme, &theme_ids);
        // SG.2b: hoisted out of the per-line closure — the palette is a
        // property of the session, not of a row, and re-reading it per
        // visible line would put a typed-option lookup on the paint path
        // for a value that cannot change within a frame.
        let nerd_fonts = config
            .get_typed::<lattice_host::ui::theme_options::UiNerdFonts>()
            .map(|v| *v)
            .unwrap_or(false);
        // Fold-marker colours, resolved once per pane from the theme.
        // Muted by cross-editor convention (open dimmer than closed);
        // the defaults mirror the `overlay` / `subtext` palette tones so
        // a theme with an unset element still reads sensibly.
        let fold_open_color = resolved_theme
            .get(theme_ids.gutter_fold_open)
            .fg
            .map(|c| c.to_rgb_u32(0x6c7086))
            .unwrap_or(0x6c7086);
        let fold_closed_color = resolved_theme
            .get(theme_ids.gutter_fold_closed)
            .fg
            .map(|c| c.to_rgb_u32(0x9399b2))
            .unwrap_or(0x9399b2);
        // `gutter.fold.summary` — the trailer's tone, same element the
        // TUI peer resolves. Falls back to the dim `overlay` tone.
        let fold_summary_color = resolved_theme
            .get(theme_ids.gutter_fold_summary)
            .fg
            .map(|c| c.to_rgb_u32(0x6c7086))
            .unwrap_or(0x6c7086);
        // Total buffer lines, for `folded_line_span`'s forward walk over
        // sibling folds whose own heading is hidden by this one.
        // CV.3: content space — folds span real lines.
        let total_lines_for_folds = snapshot.buffer.content_line_count();
        // Built over the fold-aware `visible_lines` walk (which already
        // skipped collapsed bodies) rather than a source-line range, so
        // the pane fills to `viewport_height` rows however much is
        // folded above.
        let gutter_meta: Vec<crate::editor_element::GutterLineMeta> = visible_lines
            .iter()
            .map(|l| *l as usize)
            .map(|line_idx| {
                // Show a marker on every foldable head (open or closed)
                // when foldenable is on, matching the TUI peer — `▾`
                // expanded, `▸` collapsed — each in its themed colour.
                let fold_marker = fold_index.fold_start_kind_at(line_idx as u32).map(|kind| {
                    use lattice_host::folds::FoldMarker;
                    match kind {
                        FoldMarker::Open => {
                            (crate::editor_element::FOLD_GLYPH_OPEN, fold_open_color)
                        }
                        FoldMarker::Closed => {
                            (crate::editor_element::FOLD_GLYPH_CLOSED, fold_closed_color)
                        }
                    }
                });
                // SG.4b: one cell per gutter column, each showing that column's
                // winning sign. Nothing here knows what a diagnostic or a hunk
                // mark IS — they are signs whose definitions carry the glyph,
                // the theme element and the column. Lockstep with the TUI
                // peer's `render_sign_cell`.
                //
                // The two named slots on `GutterLineMeta` are POSITIONAL now:
                // `severity` is column 0 and `diff_sign` is column 1. They keep
                // their names because the element paints them at fixed offsets;
                // a third registered column needs a third slot here, which is
                // why `BUILTIN_SIGN_COLUMNS` is the single place the count
                // lives.
                let cell = |col: usize| -> Option<(char, u32)> {
                    let id = sign_gutter.get(col)?.get(&(line_idx as u32)).copied()?;
                    // A retired id paints nothing rather than some later
                    // sign's glyph.
                    let def = signs_state.registry.get(id)?;
                    // An unregistered element falls back to `gutter.sign`
                    // rather than to no style: a sign was placed to say
                    // something, and painting it invisibly loses that entirely
                    // rather than showing it in the wrong tone.
                    let element = signs_state
                        .elements
                        .get(&id)
                        .copied()
                        .unwrap_or(theme_ids.gutter_sign);
                    let color = resolved_theme
                        .get(element)
                        .fg
                        .map(|c| c.to_rgb_u32(0x9399b2))
                        .unwrap_or(0x9399b2);
                    Some((def.glyph_char(nerd_fonts), color))
                };
                let severity = cell(0);
                let diff_sign = cell(1);
                let display_line = display_line_numbers_for_meta
                    .as_ref()
                    .and_then(|m| m.get(line_idx).copied())
                    .unwrap_or(line_idx as u32);
                // The ` ⋯ N lines` trailer for a collapsed head row.
                // `folded_line_span` + `fold_summary_text` are the
                // shared helpers the TUI peer calls, so both renderers
                // report the same count in the same words. Built here
                // (not in the element) to keep paint-time free of fold
                // lookups, like every other pre-resolved gutter field.
                let fold_summary =
                    fold_index
                        .closed_fold_at(line_idx as u32)
                        .map(|(start, end)| {
                            let n = lattice_host::folds::folded_line_span(
                                &pane_folds,
                                start,
                                end,
                                total_lines_for_folds,
                            );
                            (
                                lattice_host::folds::fold_summary_text(n),
                                fold_summary_color,
                            )
                        });
                crate::editor_element::GutterLineMeta {
                    line_idx: line_idx as u32,
                    display_line,
                    fold_marker,
                    fold_summary,
                    severity,
                    diff_sign,
                    is_virtual: false,
                    relative: relative_numbers
                        .then(|| (line_idx as u32).abs_diff(cursor.line))
                        .filter(|distance| *distance != 0),
                }
            })
            .collect();

        // Per-visible-row diff tint, in the order of `gutter_meta`, so
        // `rel_row` indexes both arrays. Reads `line_tints` and not the
        // `sign_maps` the gutter reads: a buffer can have signs and plain
        // text, and the host has already decided which
        // (`Editor::diff_line_tints`). Each pane reads its own buffer, so a
        // side-by-side diff colours both sides. `None` ⇒ no tints.
        let pane_tints = rs_guard.diff.line_tints.get(&pane.buffer_id).cloned();
        let diff_tint_per_row: Vec<Option<u32>> = visible_lines
            .iter()
            .map(|l| *l as usize)
            .map(|line_idx| {
                pane_tints
                    .as_ref()
                    .and_then(|tints| tints.sign_at(line_idx as u32))
                    .and_then(|kind| {
                        use lattice_host::diff::overlay::DiffSignKind;
                        // T.4.b: read line tint colours from the resolved
                        // table's `bg` channel (`None` ⇒ no tint).
                        match kind {
                            DiffSignKind::Add => resolved_theme
                                .get(theme_ids.diff_add_line)
                                .bg
                                .map(|c| c.to_rgb_u32(0)),
                            DiffSignKind::Change => resolved_theme
                                .get(theme_ids.diff_change_line)
                                .bg
                                .map(|c| c.to_rgb_u32(0)),
                            // D-fix.3b: baseline removed lines tint red.
                            DiffSignKind::Remove => resolved_theme
                                .get(theme_ids.diff_remove_line)
                                .bg
                                .map(|c| c.to_rgb_u32(0)),
                            // D.6.f (2026-05-31): three-way Conflict tint.
                            DiffSignKind::Conflict => resolved_theme
                                .get(theme_ids.diff_conflict_line)
                                .bg
                                .map(|c| c.to_rgb_u32(0)),
                            // A mark beside deleted lines: the line itself
                            // did not change.
                            DiffSignKind::RemovedBelow | DiffSignKind::RemovedAbove => None,
                        }
                    })
            })
            .collect();
        // CM.3d (2026-07-22): compilation location-line bg tint,
        // computed from the render-state location-line index.
        // Same shape as diff tint above.
        let compilation_location_tint_per_row: Vec<Option<u32>> = visible_lines
            .iter()
            .map(|l| *l as usize)
            .map(|line_idx| {
                rs_guard
                    .compilation_location_lines
                    .get(&pane.buffer_id)
                    .and_then(|lines| lines.binary_search(&(line_idx as u32)).ok())
                    .map(|_| rs_guard.compilation_location_bg)
            })
            .collect();
        // MC.3: fenced/indented code-block bg tint, from the render-state
        // code-block line set (sorted, so `binary_search` is O(log n)). Same
        // shape as the diff / compilation tints above.
        // A mode's row tint (a chat's turn-label band) rides the same per-row
        // lane, and wins over the code-block tint on the rows it covers: the
        // more specific owner. Read from the display row built with this
        // text, so it never lands on a line from an older one — parity with
        // the TUI peer's `mode_tint`.
        let mode_rows = {
            let cells = rs_guard.cells.load();
            cells
                .display_matrix_for_pane(pane.id)
                .map(|cell| cell.load_full())
                .filter(|m| m.version.text == snapshot.text_version)
        };
        let code_block_tint_per_row = row_tints(
            &visible_lines,
            mode_rows.as_deref(),
            rs_guard
                .code_block_lines
                .get(&pane.buffer_id)
                .map(|lines| lines.as_slice()),
            &resolved_theme,
            theme_ids.syntax_code_block,
        );

        // Active-pane cursor state. `None` on inactive panes so the
        // element doesn't paint a cursor marker there.
        //
        // Issue #19/#21 (2026-05-22): also `None` when active_buffer
        // is Help (State B: popup focused). The document pane is
        // still painted, but the cursor is "inside" the popup
        // conceptually. Hiding the document cursor signals to the
        // user that focus has shifted, complementing the popup
        // border-color change above.
        let cursor_state = match (render_active, cursor_shape) {
            (true, Some(shape)) => {
                // 2026-05-26: read the cursor's source line from
                // the document snapshot. `EditorElement.text` was
                // zeroed in slice A.4 (`1e1da8d`) so the element
                // can't recover the cursor's line text itself —
                // pass it via `CursorState.line_text` here.
                // Safety net (TUI parity): a cursor sitting inside a
                // closed fold's hidden body projects onto the fold's
                // head — the visible row standing for that range — so
                // the user always sees a caret on a real row. The
                // element matches `line_idx` against the visible gutter
                // exactly, so an unprojected hidden line yields NO
                // cursor at all; the TUI's caret walk has done this
                // projection from the start.
                //
                // `snap_cursor_past_closed_folds` is supposed to keep
                // the cursor out of hidden regions, and a bug there
                // (fixed 2026-08-09) is how this surfaced — but the
                // projection stays as defence in depth, exactly as it
                // is documented to be on the TUI side: any code path
                // that sets a cursor without snapping lands here.
                let visible_cursor_line = fold_index
                    .enclosing_closed_fold(cursor.line)
                    .map(|(start, _)| start)
                    .unwrap_or(cursor.line);
                let line_text = snapshot
                    .buffer
                    .line(visible_cursor_line)
                    .unwrap_or_default();
                Some(crate::editor_element::CursorState {
                    line: visible_cursor_line,
                    byte: if visible_cursor_line == cursor.line {
                        cursor.byte
                    } else {
                        // Projected onto a different line — the original
                        // byte offset means nothing there.
                        0
                    },
                    shape,
                    line_text,
                })
            }
            _ => None,
        };

        // Slice X3.full.3 decoration data. All `Range`s in host
        // state are utf-8 byte coordinates; the lone exception is
        // LSP document-highlights (utf-16 columns) -- we convert
        // them here against actual line text so the element sees
        // only utf-8.
        // Slice 3c.final.B (group 2): visual_range / current_match /
        // all_matches / substitute_preview read through the published
        // `rs_guard.active_document` snapshot instead of `editor.X`.
        let visual_range = if render_active {
            rs_guard.active_document.load().visual_range
        } else {
            None
        };
        // 2026-05-27: Visual(Blockwise) rectangle published by the
        // host. Element-side paints a per-line column band instead
        // of the linear visual_range.
        let visual_block_extents = if render_active {
            rs_guard.active_document.load().visual_block_extents
        } else {
            None
        };
        // MB.5: while the `/`·`?` search line is open, the document pane
        // renders via the inactive path, but hlsearch / current-match
        // overlays must still paint so the user sees live matches.
        let render_overlays = render_active || ad.search_line_active;
        let current_match = if render_overlays {
            rs_guard.active_document.load().current_match
        } else {
            None
        };
        let all_matches: Vec<lattice_core::protocol::position::Range> = if render_overlays {
            rs_guard.active_document.load().all_matches.to_vec()
        } else {
            Vec::new()
        };
        // SI.12: the active buffer's mode range highlights (a snippet's
        // placeholders) — active pane only, like the selection.
        let mode_highlights: std::sync::Arc<[lattice_host::render_state::ModeHighlightSpan]> =
            if render_active {
                rs_guard.active_document.load().mode_highlights.clone()
            } else {
                std::sync::Arc::from(Vec::new())
            };
        let substitute_matches: Vec<lattice_core::protocol::position::Range> = if render_active {
            rs_guard
                .active_document
                .load()
                .substitute_preview
                .as_ref()
                .map(|p| p.matches.to_vec())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        // LSP document-highlights: utf-16 columns at the protocol
        // boundary; convert to utf-8 byte offsets against the
        // hit's host line text. Painted on any pane sharing the
        // highlighted buffer (the per-buffer pump model).
        let rs_for_dh = self.app.render_state.load_full();
        let dh_guard = rs_for_dh.lsp.document_highlights.load_full();
        let doc_highlights: Vec<lattice_host::render_state::DocHighlightSpan> = dh_guard
            .as_deref()
            .filter(|cache| cache.buffer_id == pane.buffer_id)
            .map(|cache| {
                cache
                    .highlights
                    .iter()
                    .map(|h| {
                        let start_line = h.range.start.line;
                        let end_line = h.range.end.line;
                        let start_text = if (start_line as usize) < total_lines {
                            snapshot.buffer.line(start_line).unwrap_or_default()
                        } else {
                            String::new()
                        };
                        let end_text = if (end_line as usize) < total_lines {
                            snapshot.buffer.line(end_line).unwrap_or_default()
                        } else {
                            String::new()
                        };
                        let start_byte = lattice_lsp::position::utf16_column_to_utf8_byte(
                            &start_text,
                            h.range.start.character,
                        );
                        let end_byte = lattice_lsp::position::utf16_column_to_utf8_byte(
                            &end_text,
                            h.range.end.character,
                        );
                        lattice_host::render_state::DocHighlightSpan {
                            range: lattice_core::protocol::position::Range {
                                start: lattice_core::protocol::position::Position {
                                    line: start_line,
                                    byte: start_byte,
                                },
                                end: lattice_core::protocol::position::Position {
                                    line: end_line,
                                    byte: end_byte,
                                },
                            },
                            kind: lattice_host::render_state::DocHighlightKind::from_lsp(h.kind),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Cursorline bg: host_theme drives `:set ui.cursor-line-bg`
        // overrides. Fallback Catppuccin surface0.
        // Slice 3c.final.B (group 6): reuse `host_theme` bound
        // above from `rs_guard.theme`.
        // T.4.d: current-line tint from the resolved table's `bg`
        // channel (legacy `Color::Indexed(236)` → the 0x313244
        // fallback, matching prior behaviour since Indexed has no Rgb).
        let cursorline_bg = resolved_theme
            .get(theme_ids.editor_cursor_line)
            .bg
            .map(|c| c.to_rgb_u32(0x313244))
            .unwrap_or(0x313244);
        // Gate the cursorline quad on `:set cursorline`
        // (`current-line-highlight`, default off) — same active-document
        // option-cache seam the TUI reads (`render.rs` cursorline path)
        // and the same seam used for `foldenable` above. Without this the
        // GPUI peer painted the cursorline unconditionally.
        // PI.4: resolved from the DISPLAYED buffer through the
        // renderer-agnostic seam (the same `RenderState` method the TUI peer
        // calls), so a pane keeps its own cursorline.
        //
        // The `is_previewing()` branch is gone rather than extended: it was
        // the one case where a pane's own buffer was known to differ from the
        // active document, so it alone got the per-buffer answer. That is true
        // of EVERY pane whose buffer is not the focused one, which is what
        // made a `cursorline = false` buffer (magit) paint one anyway while
        // sitting next to a focused file. One rule for every pane is both
        // simpler and the correct one.
        let cursorline_enabled = pane_options.cursorline;

        // Slice X3.full.4: gather LSP inlay hints + diagnostic
        // underline ranges for this pane's buffer. Both arrive
        // in LSP coordinates (utf-16 character columns) and are
        // converted to utf-8 bytes against the buffer's actual
        // line text here, at the boundary. The element only sees
        // utf-8.
        let inlay_hints: Vec<crate::editor_element::InlayHintRow> = render_state
            .lsp
            .inlay_hints
            .get_for(pane.buffer_id)
            .map(|cache| {
                cache
                    .hints
                    .iter()
                    .map(|h| {
                        let line_idx = h.position.line;
                        let line_text = if (line_idx as usize) < total_lines {
                            snapshot.buffer.line(line_idx).unwrap_or_default()
                        } else {
                            String::new()
                        };
                        let byte = lattice_lsp::position::utf16_column_to_utf8_byte(
                            &line_text,
                            h.position.character,
                        );
                        let mut text = lattice_lsp::inlay_hint_label_text(&h.label);
                        if h.padding_left.unwrap_or(false) {
                            text.insert(0, ' ');
                        }
                        if h.padding_right.unwrap_or(false) {
                            text.push(' ');
                        }
                        crate::editor_element::InlayHintRow {
                            line: line_idx,
                            byte,
                            text,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        // Diagnostic underlines: pull `Arc<[Diagnostic]>` for the
        // pane's URI (`None` => unsaved scratch / no LSP /
        // disabled). For each diagnostic, convert utf-16 → utf-8
        // against the corresponding line, resolve severity →
        // color via `DiagnosticGlyphs::for_severity`.
        let diagnostic_underlines: Vec<crate::editor_element::DiagnosticUnderline> = uri
            .and_then(|u| render_state.diagnostics.layer.diagnostics_arc(u))
            .map(|diags| {
                diags
                    .iter()
                    .map(|d| {
                        let start_line = d.range.start.line;
                        let end_line = d.range.end.line;
                        let start_text = if (start_line as usize) < total_lines {
                            snapshot.buffer.line(start_line).unwrap_or_default()
                        } else {
                            String::new()
                        };
                        let end_text = if (end_line as usize) < total_lines {
                            snapshot.buffer.line(end_line).unwrap_or_default()
                        } else {
                            String::new()
                        };
                        let start_byte = lattice_lsp::position::utf16_column_to_utf8_byte(
                            &start_text,
                            d.range.start.character,
                        );
                        let end_byte = lattice_lsp::position::utf16_column_to_utf8_byte(
                            &end_text,
                            d.range.end.character,
                        );
                        let color = d
                            .severity
                            .map(|s| diagnostic_glyphs.for_severity(s).1)
                            // Unknown severity: fall back to overlay2
                            // (matches `DiagnosticGlyphs`' own fallback).
                            .unwrap_or(0x9399b2);
                        crate::editor_element::DiagnosticUnderline {
                            range: lattice_core::protocol::position::Range {
                                start: lattice_core::protocol::position::Position {
                                    line: start_line,
                                    byte: start_byte,
                                },
                                end: lattice_core::protocol::position::Position {
                                    line: end_line,
                                    byte: end_byte,
                                },
                            },
                            color,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        // L4a.3 (lsp-architecture.md §15): inline cursor-line diagnostic
        // summary. The host idle gate (L4a.2) publishes `(line, summary)`
        // for the ACTIVE buffer's cursor line; resolve it only on the
        // active pane (the summary tracks the focused cursor). The
        // severity rank maps to the same host-theme colour the gutter
        // glyph + underline use, via `DiagnosticGlyphs::for_severity`.
        let diag_mode_on = render_state
            .translator
            .active_minor_modes
            .iter()
            .any(|m| *m == lattice_lsp::modes::LspDiagnosticsMode::mode_id());
        // Ghost text, on the focused pane's cursor line: the host decides
        // whether there is any.
        let ghost_text: Option<(u32, u32, String, u32)> = render_state
            .completion
            .ghost
            .as_ref()
            .filter(|_| is_active)
            .map(|ghost| {
                let color = resolved_theme
                    .get(theme_ids.ghost_text)
                    .fg
                    .map_or(0x6c7086, |c| c.to_rgb_u32(0x6c7086));
                (ghost.line, ghost.byte, ghost.first.to_string(), color)
            });
        let inline_diag_summary: Option<crate::editor_element::InlineDiagSummary> =
            if is_active && diag_mode_on {
                render_state
                    .diagnostics
                    .inline_summary
                    .as_ref()
                    .map(|(line, summary)| {
                        let severity = match summary.severity_rank {
                            0 => lattice_lsp::DiagnosticSeverity::ERROR,
                            1 => lattice_lsp::DiagnosticSeverity::WARNING,
                            2 => lattice_lsp::DiagnosticSeverity::INFORMATION,
                            _ => lattice_lsp::DiagnosticSeverity::HINT,
                        };
                        let color = diagnostic_glyphs.for_severity(severity).1;
                        crate::editor_element::InlineDiagSummary {
                            line: *line,
                            text: format!("    {}", summary.text),
                            color,
                        }
                    })
            } else {
                None
            };

        // T.6: inlay color resolves from the `inlay.hint` element
        // (shared with the TUI peer's `inlay_hint_style`).
        let inlay_color: u32 = resolved_theme
            .get(theme_ids.inlay_hint)
            .fg
            .map(|c| c.to_rgb_u32(0x7f849c))
            .unwrap_or(0x7f849c);

        // ML.2: the per-pane modeline is built by `Self::modeline_row`
        // (zone / per-Span flex row) from the SHARED host resolver
        // (`lattice_host::modeline`) at the `pane_chrome` call below —
        // identical content to the TUI peer, only the paint differs. The
        // old inline modal-label + path + mode-items + lang assembly (and
        // its `PENDING`/`COMMAND` drift from the host `O-PEND`/`CMD`) is
        // gone; the host resolver is the single source.

        // Phase 5.8.AF.5 / Slice X3.full.2: pane body is one
        // `EditorElement` that shapes + paints visible lines
        // directly via `WindowTextSystem::shape_line` +
        // `ShapedLine::paint`. The legacy `rows` Vec construction
        // (one Div per cell, per line) was deleted in this slice;
        // gutter + cursor moved into the element. Decoration
        // backgrounds (selection / hlsearch / doc-highlight /
        // cursorline / substitute) restore in slice X3.full.3;
        // inlay-hint virtual text + per-cell diagnostic
        // underlines restore in slice X3.full.4.
        let editor_element = crate::editor_element::EditorElement {
            // MO.2: this pane is a click target.
            mouse: Some(crate::editor_element::MouseTarget {
                pane_id: pane.id,
                view: cx.entity().downgrade(),
            }),
            media_pixels: self.media_pixels.clone(),
            text_origin_out: render_active.then(|| self.text_origin.clone()),
            pane_idx,
            theme: theme.clone(),
            // 2026-05-26: pass the visible-window text joined so
            // EditorElement's `raw_lines.split('\n')` recovers the
            // visible lines. Slice A.4 (`1e1da8d`) zeroed this
            // field to stop materialising the FULL document text
            // — but the prepaint loop still indexes `raw_lines`
            // by absolute line_idx for the body+row_meta source,
            // and for synthetic buffers (*lsp* / *messages*) the
            // worker prepaint isn't populated so `shape_row`'s
            // line-text fallback fell to `""` and rendered empty.
            // The element subtracts `scroll` from line_idx to
            // index this visible-window subset.
            text: std::sync::Arc::new(raw_lines.join("\n")),
            // display-line B4.2: the `visible_spans` field was deleted
            // from `EditorElement`. Both active and inactive panes
            // render syntax colour from their per-pane `DisplayMatrix`
            // (`cell_matrix` / `display_matrix` below, built by the
            // cells worker for every visible pane); rows the matrix
            // doesn't yet cover render default-styled.
            // Perf plan B.2 slice B.2.a: active pane consumes the
            // worker's static-overlay bucket; inactive panes keep
            // the per-frame `push_range_quads` path (only
            // doc_highlight is painted there and N is small).
            worker_static_overlay_quads: if render_active {
                Some((*active_overlay_quads_guard).clone())
            } else {
                None
            },
            diff_tint_per_row,
            compilation_location_tint_per_row,
            code_block_tint_per_row,
            // D.3.b.1.gpui (2026-05-29): snapshot the virtual-
            // row matrix from RenderState — the prepaint walk
            // interleaves Above- and Below-anchored virtual
            // rows around each visible doc line.
            //
            // K.4.6 c.ii (2026-06-02, FIXED 2026-06-02): per-pane
            // matrix lookup, NO fallback to the single-cell
            // virtual_rows.matrix. The fallback (originally
            // intended for transient races during pane teardown)
            // actually leaks the LAST active pane's writes into
            // panes that should have no virtual rows, because
            // virtual_rows.matrix shares Arc identity with the
            // active-pane-at-publish-time cell and is never
            // cleared on activate_document. TUI/GPUI parity per
            // [[feedback_tui_gpui_parity]].
            virtual_rows: rs_guard
                .virtual_rows
                .matrix_for_pane(pane.id)
                .map(|cell| cell.load_full())
                .unwrap_or_else(|| std::sync::Arc::new(lattice_cells::VirtualRowMatrix::empty())),
            // TC.3b: same pane-keyed lookup shape as `virtual_rows` above.
            sticky_context: rs_guard
                .cells
                .load()
                .sticky_context_for_pane(pane.id)
                .map(|cell| cell.load_full())
                .unwrap_or_else(|| {
                    std::sync::Arc::new(lattice_host::sticky_context::StickyContext::empty())
                }),
            scroll: pane_scroll,
            leftcol: pane_leftcol,
            viewport_height,
            gutter: gutter_meta,
            gutter_width,
            // PU.1b-1a (`signcolumn`): reserve the sign columns per the
            // resolved option of the buffer THIS pane shows. The comment that
            // stood here admitted the limitation — "inactive panes inherit the
            // active value" — and it is now closed through PI.4's seam, which
            // exists precisely so both peers stop reading the active
            // document's `option_cache` for per-pane questions.
            // TUI peer: `FrameView::sign_column`.
            sign_column: pane_options.sign_column,
            // PI.0: centring pad follows the *rendered* buffer's
            // `CenterContentWidth` local + this pane's width, not the
            // active-buffer identity — so the dashboard keeps its centring
            // even when a picker preview swaps `document_buffer_id` to the
            // previewed file. Shared resolver with the TUI peer.
            content_left_pad: rs_guard.content_left_pad_for(pane.buffer_id),
            show_line_numbers,
            cursor: cursor_state,
            is_active: render_active,
            visual_range,
            visual_block_extents,
            current_match,
            all_matches,
            mode_highlights,
            substitute_matches,
            doc_highlights,
            cursorline_bg,
            cursorline_enabled,
            // T.4.b: resolve deletion-block backdrop colour from the
            // resolved table's `bg` channel so the paint pass doesn't
            // need to hold a Theme reference.
            diff_deletion_block_bg: resolved_theme
                .get(theme_ids.diff_deletion_block)
                .bg
                .map(|c| c.to_rgb_u32(0))
                .unwrap_or(0),
            inlay_hints,
            diagnostic_underlines,
            inlay_color,
            inline_diag_summary,
            ghost_text,
            // S4.1 (2026-05-27): active pane consumes the cell
            // matrix published by the cell-builder worker;
            // inactive panes pass `None` (mirrors `visible_rows`
            // — the cells worker only publishes for the active
            // document). The `prepaint` body branches use this
            // as the first try in a `cells → prepaint → legacy`
            // fallback chain; folded rows / boot frames / the
            // brief buffer-switch gap fall through to the
            // existing prepaint and legacy paths.
            // 2026-06-02 stale-matrix guard (parity with TUI): the
            // cells worker is async. After `apply_edit` publishes
            // a new snapshot, the worker rebuilds on a background
            // task. Until it finishes the matrix has cells
            // matching the PRE-edit content. Skip the matrix
            // when `version.text` lags `snapshot.text_version` so
            // EditorElement falls back to the legacy `shape_row`
            // path with `snapshot.buffer.line(...)` — user sees
            // the new char immediately, syntax styling catches
            // up next frame.
            // DR.2 (decoration-retention): read THIS pane's cell matrix
            // by id, for active and inactive alike. The active pane's
            // `pane_matrices` entry shares Arc identity with the
            // top-level `matrix` (dispatch.rs derives both from the same
            // per-buffer registry cell), so this is behaviour-preserving
            // for the active pane while giving inactive panes the same
            // retained, fully-styled matrix instead of the lesser span
            // fallback. `snapshot` is THIS pane's buffer, so the stale
            // guard is correct per pane. No focus-keyed branch
            // [[feedback_buffers_no_special_case]].
            // W.4.t.2 (parity with the TUI's `display_stale`): the
            // whitespace axis joins the guard. The builder bakes
            // `display.whitespace.*` markers into the cells, so a matrix
            // whose stamp disagrees with the live options was emitted
            // under a different config — after `:set nolist` it would keep
            // painting glyphs the user just turned off. Skipping it drops
            // to the plain `shape_row` path for the frame or two until the
            // worker rebuilds (the differing axis is what triggers that
            // rebuild), same trade-off the text axis already makes.
            cell_matrix: {
                let cells = rs_guard.cells.load();
                let ws = cells.whitespace_version_for_pane(pane.id);
                // NO fold axis — see `display_matrix` below for the full
                // rationale. In short: the row→source-line mapping comes from
                // the live, fold-aware `visible_source_lines` walk
                // (`self.gutter`), not from the matrix; the matrix is consumed
                // only as a per-source-line styling lookup
                // (`row_at_source_line`), whose result is fold-independent.
                cells
                    .matrix_for_pane(pane.id)
                    .map(|cell| cell.load_full())
                    .filter(|m| {
                        m.version.text == snapshot.text_version && m.version.whitespace == ws
                    })
            },
            // B3 (2026-06-04): the canonical DisplayMatrix is the GPU's
            // primary shaping source (cell_matrix above now feeds only the
            // experimental per-glyph paint_cells path). Same active-pane +
            // stale guard as cell_matrix; B2.3 rebuilds version.text
            // synchronously in the publish tail, so on a single-keystroke
            // edit it is already current and the guard does NOT fire — that
            // retires the GPU whole-viewport flicker. The guard still fires
            // for publishes the sync path skips (multi-edit, doc switch),
            // where EditorElement falls back to the legacy shape_row path.
            // DR.2 (decoration-retention): per-pane display matrix, same
            // rationale as `cell_matrix`. The canonical DisplayMatrix is
            // the GPU's primary shaping source; reading it per-pane is
            // what makes inactive panes paint full syntax through the
            // shared path. Same per-pane stale guard.
            // CV.4: live per-pane wrap width, authoritative over the
            // matrices' asynchronously-written stamps. Same two published
            // inputs the cells worker stamps from, so this is the value the
            // matrix will carry — just available a frame earlier.
            wrap_width_live: rs_guard.cells.load().wrap_width_for_pane(pane.id),
            display_matrix: {
                let cells = rs_guard.cells.load();
                let ws = cells.whitespace_version_for_pane(pane.id);
                // The fold axis is deliberately NOT in this guard (parity with
                // the TUI peer, which never gated on it).
                //
                // Commit 39fd5379 once added it to fix a real "fold a hunk and
                // half the viewport stops painting" bug — but that bug lived in
                // a paint path that trusted the MATRIX's row geometry for the
                // physical-line→visible-row mapping. The display-line / gutter
                // rework since then made both renderers walk the host's live,
                // fold-aware `visible_source_lines` (`self.gutter`) for that
                // mapping instead. The matrix is now consumed ONLY as a
                // per-source-line styling lookup
                // (`DisplayMatrix::row_at_source_line`), which binary-searches
                // by `source_line` and returns that line's style or `None` —
                // never a different line's, and never a value that depends on
                // which OTHER regions are folded. A source line's syntax colour
                // is fold-independent.
                //
                // So gating the whole matrix on the fold hash is unsound: it
                // buys no mapping correctness (the mapping is already live) and
                // it drops EVERY row to the empty-span `build_line_with_inlays`
                // fallback — a whole-viewport restyle to plain text — the moment
                // any edit shifts a fold's line numbers (`compute_fold_hash`
                // includes start/end lines). That violates the keystroke UX
                // contract (only the edited line may change) and
                // `feedback_decorations_update_in_place`. Worst case without it:
                // a line just revealed by an opened fold isn't in the (older)
                // matrix yet, so `row_at_source_line` returns `None` and THAT
                // row alone falls back for a frame until the worker republishes
                // — the same bounded, self-healing trade-off the text axis makes.
                //
                // `text` and `whitespace` stay: those invalidate every row of
                // the matrix uniformly (stale line text everywhere; wrong
                // whitespace glyphs everywhere).
                cells
                    .display_matrix_for_pane(pane.id)
                    .map(|cell| cell.load_full())
                    .filter(|m| {
                        m.version.text == snapshot.text_version && m.version.whitespace == ws
                    })
            },
            // IG.4 (2026-08-16): this pane's indentation guides. No stale
            // guard here — the layer carries the stamp of the matrix built
            // beside it, so the guards on `cell_matrix` / `display_matrix`
            // above already cover it: a pane that falls back to `shape_row`
            // paints no guides for that frame because the body it is
            // painting is not the one they were computed against.
            indent_guides: {
                let cells = rs_guard.cells.load();
                cells
                    .indent_guides_for_pane(pane.id)
                    .map(|cell| cell.load_full())
                    .unwrap_or_default()
            },
            // IG.4: the active block, picked from THIS pane's cursor line —
            // so a split highlights each pane's own enclosing block, and a
            // cursor move restyles one column without waking the worker.
            indent_guide_active: {
                let cells = rs_guard.cells.load();
                let guides = cells
                    .indent_guides_for_pane(pane.id)
                    .map(|cell| cell.load_full())
                    .unwrap_or_default();
                // Per-pane like its neighbours above: the active block is a
                // property of the buffer being painted, not of the focused
                // one.
                pane_options
                    .indent_guides_active
                    .then(|| guides.active_block(pane.cursor.line))
                    .flatten()
            },
            // T.5.b: the resolved table + builtin ids the display-line
            // path resolves syntax styles through (`resolve_syntax_style`),
            // replacing the `host_theme.syntax_style` read. Reuses the
            // T.4 locals bound from `rs_guard` above.
            resolved_theme: resolved_theme.clone(),
            theme_ids,
            // S4.final.b (2026-05-27): per-window glyph-id
            // cache. Always carries the shared resolver from
            // `EditorView`; consumption is gated on
            // `paint_cells_enabled()` in `EditorElement::paint`.
            // Sharing across panes means a buffer-switch keeps
            // the cache warm.
            glyph_resolver: self.glyph_resolver.clone(),
        };

        let status_row = Self::modeline_row(pane, render_active, &rs_guard, cx);
        // MO.2: the wheel over this pane. No hit-testing needed on this
        // peer — the element IS the pane, so the listener closes over its
        // id rather than resolving one from a coordinate. Same
        // `cx.listener` routing the modeline and tabline clicks use.
        //
        // Attached to the whole chrome rather than the body alone: a
        // wheel over a pane's status row still means that pane, and
        // carving the row out would create a dead strip for no gain.
        let wheel_pane = pane.id;
        Self::pane_chrome(
            editor_element.into_any_element(),
            status_row,
            render_active,
            inactive_pane_opacity(&self.app, pane_options.dim_inactive),
        )
        .on_scroll_wheel(cx.listener(
            move |this, ev: &gpui::ScrollWheelEvent, _window, cx| {
                // GPUI reports a positive y when the content moves DOWN
                // — i.e. the user scrolled up — for both delta flavours.
                // A pixel delta is converted by the same `row_px` the
                // layout was measured with, so a trackpad notch and a
                // wheel notch travel the same distance.
                let dy = match ev.delta {
                    gpui::ScrollDelta::Lines(p) => p.y,
                    gpui::ScrollDelta::Pixels(p) => f32::from(p.y) / row_px.max(1.0),
                };
                if dy == 0.0 {
                    return;
                }
                this.app
                    .dispatch_action(lattice_host::action::Action::MouseScroll {
                        pane: wheel_pane,
                        down: dy < 0.0,
                    });
                cx.notify();
            },
        ))
    }

    fn build_terminal_inner(
        &self,
        pane: &PaneState,
        rs_guard: &lattice_host::render_state::RenderState,
        theme: &GpuiTheme,
        insert_active: bool,
        is_active: bool,
        rows: RowBand,
    ) -> AnyElement {
        let RowBand {
            row_px,
            count: pane_rows,
        } = rows;
        // ML.2: returns the inner content only; the per-pane modeline row
        // is built uniformly by `Self::modeline_row` at the call site (no
        // kind-specific status, `feedback_buffers_no_special_case`).
        let snap_opt = rs_guard
            .buffers
            .registry
            .with_terminal(pane.buffer_id, |t| {
                (
                    t.snapshot.load_full(),
                    t.current_match,
                    t.visual,
                    t.all_matches.clone(),
                    t.nav_cursor,
                )
            });
        let Some((snap, current_match, mut visual, all_matches, mut nav_cursor)) = snap_opt else {
            return div()
                .bg(rgb(theme.background))
                .text_color(rgb(theme.foreground))
                .child(format!("(terminal #{} unavailable)", pane.buffer_id.0))
                .into_any_element();
        };
        // T-clean-1 Phase A.2 (2026-05-28): active pane reads
        // cursor + visual from the publisher's derived render-
        // state fields (computed from doc-space `self.cursor`
        // + `synthetic.origin_top_line`). Inactive panes keep
        // their `with_terminal` reads — those carry the
        // last-known cell coords from when the pane was last
        // active, which is the intentional cross-pane
        // preservation behaviour.
        if is_active {
            if rs_guard
                .active_document
                .load()
                .terminal_nav_cursor
                .is_some()
            {
                nav_cursor = rs_guard.active_document.load().terminal_nav_cursor;
            }
            if rs_guard.active_document.load().terminal_visual.is_some() {
                visual = rs_guard.active_document.load().terminal_visual;
            }
        }
        tracing::trace!(
            target: "lattice_gpui::terminal",
            buf_id = pane.buffer_id.0,
            rows = snap.rows,
            cols = snap.cols,
            seq = snap.seq,
            "build_terminal_inner: loaded snapshot",
        );
        // Status label format matches the document path's
        // `  {path}   L:{row}  C:{col}` shape so the per-pane
        // bar reads the same regardless of buffer kind. 2026-05-25:
        // prefer the registry `name` slot ("[zsh]", "[bash]", …)
        // populated at spawn time, falling back to the legacy
        // `terminal #N` form when the buffer hasn't been named.
        // Used only by the seq==0 placeholder below; the per-pane status
        // bar (terminal name + position) is built by `Self::modeline_row`
        // via the shared resolver (`core.path` reads this same name slot).
        let name_label = rs_guard
            .buffers
            .registry
            .name_of(pane.buffer_id)
            .unwrap_or_else(|| format!("[terminal #{}]", pane.buffer_id.0));
        // Diagnostic placeholder while the reader hasn't
        // published its first frame: a string of spaces renders
        // as nothing visible, so the user perceives a fully
        // blank pane and can't tell whether the spawn worked,
        // the reader's still warming up, or the renderer's
        // off-path. Show a single status line so the spawn is
        // visible; the actual cell grid replaces it on the
        // first non-zero seq.
        if snap.seq == 0 {
            let placeholder = div()
                .bg(rgb(theme.background))
                .text_color(rgb(theme.foreground))
                .font_family(theme.font_family.clone())
                .child(format!(
                    "{name_label} — {}×{} — waiting for first output",
                    snap.rows, snap.cols,
                ))
                .into_any_element();
            return placeholder;
        }
        // T2 substrate swap (2026-05-25): per-cell SGR colors from
        // alacritty's grid. The 16-colour ANSI palette is sourced from the
        // active theme's `terminal.ansi.*` roles (each maps to a palette
        // accent), so a `:colorscheme` swap recolours the terminal and the
        // colours are readable on dark backgrounds — replacing the old
        // hardcoded dim-VGA xterm palette (`0xcd0000` / `0x0000ee` …).
        use lattice_terminal::{CellAttrs, NamedColor as TermNamed, TerminalColor};
        let default_fg = theme.foreground;
        let default_bg = theme.background;
        let ansi_palette: [u32; 16] = std::array::from_fn(|i| {
            rs_guard
                .resolved_theme
                .get(rs_guard.theme_ids.terminal_ansi[i])
                .fg
                .map(|c| c.to_rgb_u32(default_fg))
                .unwrap_or(default_fg)
        });
        // Map `TerminalColor::Indexed(16..=255)` (the xterm
        // 256-colour palette beyond the 16 named entries) to its
        // RGB approximation per the xterm spec: indices 16..=231
        // form a 6×6×6 cube; 232..=255 a 24-step grayscale ramp.
        // Indices 0..=15 fall back to the themed `ansi` palette.
        fn indexed_to_rgb(i: u8, ansi: &[u32; 16]) -> u32 {
            if (i as usize) < ansi.len() {
                return ansi[i as usize];
            }
            if i >= 232 {
                let lvl = 8 + 10 * (i - 232) as u32;
                return (lvl << 16) | (lvl << 8) | lvl;
            }
            let n = (i - 16) as u32;
            let r = (n / 36) % 6;
            let g = (n / 6) % 6;
            let b = n % 6;
            let scale = |v: u32| if v == 0 { 0 } else { 55 + 40 * v };
            (scale(r) << 16) | (scale(g) << 8) | scale(b)
        }
        let term_to_rgb = move |c: TerminalColor, is_fg: bool| -> u32 {
            match c {
                TerminalColor::Default => {
                    if is_fg {
                        default_fg
                    } else {
                        default_bg
                    }
                }
                TerminalColor::Named(n) => {
                    let idx = match n {
                        TermNamed::Black => 0,
                        TermNamed::Red => 1,
                        TermNamed::Green => 2,
                        TermNamed::Yellow => 3,
                        TermNamed::Blue => 4,
                        TermNamed::Magenta => 5,
                        TermNamed::Cyan => 6,
                        TermNamed::White => 7,
                        TermNamed::BrightBlack => 8,
                        TermNamed::BrightRed => 9,
                        TermNamed::BrightGreen => 10,
                        TermNamed::BrightYellow => 11,
                        TermNamed::BrightBlue => 12,
                        TermNamed::BrightMagenta => 13,
                        TermNamed::BrightCyan => 14,
                        TermNamed::BrightWhite => 15,
                    };
                    ansi_palette[idx]
                }
                TerminalColor::Indexed(i) => indexed_to_rgb(i, &ansi_palette),
                TerminalColor::Rgb(r, g, b) => ((r as u32) << 16) | ((g as u32) << 8) | (b as u32),
            }
        };
        // Coalesce adjacent cells with identical (fg, bg, attrs)
        // into a single styled `div` per run. Saves the GPU
        // shaping engine from running once per cell when the
        // shell paints in uniform blocks (which is the common
        // case — the prompt, output text, etc.).
        // 2026-05-25: nav_cursor overrides the PTY cursor in
        // Normal-in-terminal so the user sees where j / k / etc.
        // is moving. Matches the TUI peer's logic.
        // 2026-05-27: only paint the terminal cursor when the pane
        // is active. Document panes already do this (cursor is
        // active-only); the terminal kept its PTY cursor visible on
        // every inactive split, breaking the "inactive panes don't
        // own input" visual cue.
        let (cursor_row, cursor_col, cursor_visible) = if !is_active {
            (0, 0, false)
        } else if let Some((nav_l, nav_c)) = nav_cursor {
            let off = snap.scroll_offset as i32;
            let row = nav_l + off;
            if (0..snap.rows as i32).contains(&row) && nav_c < snap.cols {
                (row as u16, nav_c, true)
            } else {
                (0, 0, false)
            }
        } else {
            let r = snap.cursor_row;
            let c = snap.cursor_col;
            let v = snap.cursor_visible && r < snap.rows && c < snap.cols;
            (r, c, v)
        };
        #[derive(Clone, Copy, PartialEq, Eq)]
        struct CellStyle {
            fg: u32,
            bg: u32,
            attrs: CellAttrs,
            cursor: bool, // true = cursor cell (forces its own run)
            highlight: TermHighlight,
        }
        // T3.b.3: translate the current_match's alacritty grid
        // line into the visible-window row coords. Same shape
        // as the TUI peer's `match_overlay`.
        let match_overlay = current_match.and_then(|h| {
            let row = h.line + snap.scroll_offset as i32;
            if (0..snap.rows as i32).contains(&row) {
                let c_start = h.column;
                let c_end = h
                    .column
                    .saturating_add(h.len.min(u16::MAX as u32) as u16)
                    .min(snap.cols);
                Some((row as u16, c_start, c_end))
            } else {
                None
            }
        });
        // T3.b.2 / T3.b.2.b: Visual selection predicate. Same
        // shape as the TUI peer.
        let visual_state = visual;
        // Never paint more rows than the pane allocates. The terminal grid is
        // sized by the PTY, NOT the pane, so a pane shorter than the grid (the
        // classic case: a HORIZONTAL split halves the height while the grid
        // still has its full row count) would otherwise paint `flex_shrink_0`
        // rows past `pane_chrome`'s clip and shove the per-pane modeline — then
        // the global cmdline + sibling panes — off-screen. Bound to the pane's
        // published row budget and show the BOTTOM rows (recent output + the
        // cursor), the same O(viewport) discipline oil / file-tree use. A
        // vertical split keeps full height, so this is a no-op there.
        let row_start = terminal_row_start(snap.rows, pane_rows);
        let mut rows: Vec<gpui::Div> = Vec::with_capacity((snap.rows - row_start) as usize);
        for r in row_start..snap.rows {
            // 2026-05-27: lock each terminal row to the editor's
            // row_px metric (font_size × 1.3). Without this, default
            // GPUI text rendering used a larger line-height (~20px
            // for text-sm) per row; `snap.rows × 20px` exceeded the
            // pane's allocated height and pushed the modeline /
            // cmdline siblings off-screen when terminal was one of
            // a vsplit pair. `.flex_shrink_0()` prevents flex from
            // squishing the row below `row_px`.
            let mut row_div = div().flex().flex_row().h(px(row_px)).flex_shrink_0();
            let mut run_text = String::with_capacity(snap.cols as usize);
            let mut run_style: Option<CellStyle> = None;
            let flush =
                |row_div: gpui::Div, text: &mut String, style: Option<CellStyle>| -> gpui::Div {
                    if text.is_empty() {
                        return row_div;
                    }
                    let style = style.unwrap_or(CellStyle {
                        fg: default_fg,
                        bg: default_bg,
                        attrs: CellAttrs::default(),
                        cursor: false,
                        highlight: TermHighlight::None,
                    });
                    // Build the styled run div. Cursor cells get
                    // shape-specific treatment (block vs beam); every other
                    // run paints what `terminal_run_paint` resolves — the
                    // cell's SGR attributes and any highlight over it.
                    let mut span = div();
                    if style.cursor && insert_active {
                        // Beam cursor: vertical bar on the left edge
                        // of the cell.
                        span = span.border_l_2().border_color(rgb(style.fg));
                    } else if style.cursor {
                        // Block cursor: swap fg/bg.
                        span = span.bg(rgb(style.fg)).text_color(rgb(style.bg));
                    } else {
                        let paint = terminal_run_paint(
                            style.fg,
                            style.bg,
                            default_bg,
                            style.attrs,
                            style.highlight,
                        );
                        span = span.text_color(rgb(paint.fg));
                        if let Some(bg) = paint.bg {
                            span = span.bg(rgb(bg));
                        }
                        if paint.bold {
                            span = span.font_weight(gpui::FontWeight::BOLD);
                        }
                        if paint.italic {
                            span = span.italic();
                        }
                        if paint.underline {
                            span = span.underline();
                        }
                        if paint.strikethrough {
                            span = span.line_through();
                        }
                    }
                    let final_div = span.child(SharedString::from(std::mem::take(text)));
                    row_div.child(final_div)
                };
            for c in 0..snap.cols {
                let cell = snap.cell_at(r, c);
                // Width contract: a wide glyph owns its two display columns via
                // GPUI's own shaping; its trailing `wide_spacer` cell must NOT
                // be emitted as a stray space (that pushes the row one column
                // wide per glyph). Skip it so grid col stays 1:1 with display
                // col. See docs/dev/audit/terminal-wide-char-ghosting.md.
                if cell.wide_spacer {
                    continue;
                }
                let is_cursor = cursor_visible && r == cursor_row && c == cursor_col;
                let mut fg_color = term_to_rgb(cell.fg, true);
                let mut bg_color = term_to_rgb(cell.bg, false);
                if cell.attrs.reverse {
                    std::mem::swap(&mut fg_color, &mut bg_color);
                }
                let highlight_match = match_overlay
                    .map(|(m_row, c_start, c_end)| r == m_row && c >= c_start && c < c_end)
                    .unwrap_or(false);
                // T3.b.3 hlsearch: any of the all_matches whose
                // grid line maps to this visible row. Softer
                // highlight than `current_match` — we use a
                // less aggressive bg tint (currently same as
                // match for v1; theme-slot polish later).
                let highlight_hlsearch = !all_matches.is_empty() && {
                    let off = snap.scroll_offset as i32;
                    let cell_line = r as i32 - off;
                    all_matches.iter().any(|h| {
                        if h.line != cell_line {
                            return false;
                        }
                        let c_start = h.column;
                        let c_end = h.column.saturating_add(h.len.min(u16::MAX as u32) as u16);
                        c >= c_start && c < c_end
                    })
                };
                let highlight_visual = visual_state
                    .map(|v| {
                        use lattice_terminal::VisualKind as Vk;
                        let off = snap.scroll_offset as i32;
                        let cell_line = r as i32 - off;
                        match v.kind {
                            Vk::Line => {
                                let (lo, hi) = v.line_range();
                                cell_line >= lo && cell_line <= hi
                            }
                            Vk::Block => {
                                let (lo, hi) = v.line_range();
                                let (lo_c, hi_c) = v.block_col_range();
                                cell_line >= lo && cell_line <= hi && c >= lo_c && c <= hi_c
                            }
                            Vk::Char => {
                                let ((sl, sc), (el, ec)) = v.char_endpoints();
                                if sl == el {
                                    cell_line == sl && c >= sc && c <= ec
                                } else if cell_line == sl {
                                    c >= sc
                                } else if cell_line == el {
                                    c <= ec
                                } else {
                                    cell_line > sl && cell_line < el
                                }
                            }
                        }
                    })
                    .unwrap_or(false);
                let highlight =
                    terminal_highlight(highlight_match, highlight_visual, highlight_hlsearch);
                let style = CellStyle {
                    fg: fg_color,
                    bg: bg_color,
                    attrs: cell.attrs,
                    cursor: is_cursor,
                    highlight,
                };
                if Some(style) == run_style {
                    run_text.push(cell.ch);
                } else {
                    row_div = flush(row_div, &mut run_text, run_style);
                    run_text.push(cell.ch);
                    run_style = Some(style);
                }
            }
            row_div = flush(row_div, &mut run_text, run_style);
            rows.push(row_div);
        }
        let mut col = div()
            .flex()
            .flex_col()
            .flex_grow()
            .overflow_hidden()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground))
            // Inherit the GPUI theme's font_family (the root
            // sets it too). Hardcoding "monospace" was wrong:
            // GPUI resolves font_family against the app's
            // registered font set; "monospace" is not a
            // CSS-style generic — it's an exact family lookup.
            .font_family(theme.font_family.clone());
        for row in rows {
            col = col.child(row);
        }
        // Text being composed goes at the program's cursor. `render` draws it
        // for every other kind of text entry, at the editor's cursor.
        if insert_active
            && self.composition.is_active()
            && !self.app.ad().picker_open
            && let Some((row, cell)) = terminal_composition_cell(&snap, row_start)
            && let Some((_, col_px)) = self.last_cell_metrics
        {
            let at = text_cell_px(Some((0.0, 0.0)), (0.0, 0.0), cell, row, col_px, row_px);
            col = col.relative().child(composition_preview(
                self.composition.marked(),
                at,
                row_px,
                theme,
            ));
        }
        col.into_any_element()
    }
}

/// The window as the platform's text-input client.
///
/// The platform calls these for keys `on_key_down` left unhandled (see
/// `text_input::route_key`). The document it thinks it is editing is just
/// the open composition: ranges are in UTF-16 units from the start of the
/// in-progress text, and the buffer itself is never exposed — committed
/// text goes to the editor as typed chords.
impl gpui::EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        _range: std::ops::Range<usize>,
        _adjusted_range: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        // No surrounding text is offered, so the platform's "reconvert"
        // of already-committed text is not available.
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<gpui::UTF16Selection> {
        // `None` outside text entry tells the platform there is nowhere
        // to type: no composition starts in Normal mode.
        if !self.app.input_state().text_entry {
            return None;
        }
        let at = self.composition.utf16_len();
        Some(gpui::UTF16Selection {
            range: at..at,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        self.composition
            .is_active()
            .then(|| 0..self.composition.utf16_len())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.composition.clear() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composition.clear();
        let typed = self.app.commit_text(text);
        cx.notify();
        if typed {
            self.quit_if_requested(cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<std::ops::Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let taken = self.composition.set(self.app.input_state(), new_text);
        tracing::debug!(text = new_text, taken, "lattice-gpui: composing");
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        _element_bounds: Bounds<gpui::Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<gpui::Pixels>> {
        // Where the candidate list goes: the caret's cell, moved right by
        // the part of the composition before the asked-for range.
        let (top, left, row_px, col_px) = self.caret_px?;
        Some(Bounds::new(
            gpui::point(px(left + range_utf16.start as f32 * col_px), px(top)),
            size(px(col_px), px(row_px)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<gpui::Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A title the repaint wake found changed. One platform call, and only
        // when the active buffer's name actually changed.
        if let Some(title) = self.pending_title.take() {
            window.set_window_title(&title);
            self.shown_title = title;
        }
        // Phase 5.8.AF.5 / Slice 3c.atomic.L: per-frame budget
        // breakdown on the `lattice_gpui::perf` tracing target.
        // Enable with `RUST_LOG=lattice_gpui::perf=info`. Emits
        // one info-line per frame summarising the time spent in
        // each phase (viewport, ensure_cursor, highlights, tick,
        // paint). One per-pane debug-line covers the document
        // text materialisation cost (`snapshot.text()` +
        // line split) -- the prime suspect for per-frame waste.
        #[cfg(feature = "profile-frames")]
        let frame_start = std::time::Instant::now();
        // Read `picker.display` early so the viewport-height
        // recompute below can subtract the picker strip's rows
        // from the buffer area when the picker is open in
        // minibuffer mode. Re-derived later in the same render
        // body for the overlay-vs-strip branch.
        let picker_use_minibuffer = picker_display_is_minibuffer(&self.app);
        // 5.8.T: per-frame viewport-height recompute from the
        // window's current pixel bounds. The row height MUST
        // match what `EditorElement` actually paints with
        // (`font_size * 1.3`) — using a smaller estimate
        // overcounts visible rows, making `viewport_height` too
        // large, which lets the cursor scroll past the visible
        // area before the host's clamp triggers (Phase 5.8.AF.6
        // QoL fix: cursor disappearing off the bottom edge).
        //
        // `text_sm` in GPUI is 0.875 rem and EditorElement uses
        // a 1.3 line-height multiplier; deriving from
        // `window.rem_size()` keeps the estimate in sync if the
        // user later changes the rem base.
        //
        // `chrome_rows` shrinks the buffer area by however many
        // non-buffer rows the column carries: the status row at
        // the bottom is always 1; the picker minibuffer strip
        // (prompt + candidate band) adds more rows when the
        // user has `picker.display = "minibuffer"` and the
        // picker is open.
        let viewport_px = window.viewport_size();
        let rem = f32::from(window.rem_size());
        let font_size_px = rem * 0.875; // text_sm()
        let estimated_row_px = font_size_px * 1.3; // matches EditorElement::line_height
        let total_rows = (f32::from(viewport_px.height) / estimated_row_px).floor() as i32;
        // 2026-05-27 popup geometry. Locked to a window-relative
        // size so the popup container never grows with content. Both
        // dimensions and the integer row count derived from the
        // inner body area are used in three places this frame:
        //   1. The viewport-height override below (popup-focused
        //      motion clamps against `popup_inner_rows`).
        //   2. `.take(MAX_POPUP_LINES)` in the popup overlay paint
        //      (caps how many body rows the flex_col emits).
        //   3. The popup container's `.min_w()/.max_w()` +
        //      `.min_h()/.max_h()` lock so width never jumps when
        //      a long line scrolls into view.
        // WK.5: a `MinibufferBand` popup (which-key) sizes to its content and
        // spans the viewport; every other placement keeps the window-ratio
        // box. Computed here rather than in the placement match below
        // because `popup_inner_rows` feeds the motion clamp and the paint's
        // row cap, and those must agree with whatever box is drawn.
        let popup_rs = self.app.render_state.load();
        // WK.13: the two slots are independent host-side, and this peer now
        // paints BOTH — a which-key band under an open popup, as the TUI
        // draws them. Each surface carries its own geometry, because their
        // boxes are sized by different rules (a band is content-height and
        // viewport-wide; a popup is a window-ratio box), and each is built by
        // the same builder over its own pane id.
        let popup_sub = popup_rs.popup.clone();
        let band_sub = popup_rs.band.clone();
        // A surface's outer box. `MinibufferBand` sizes to its content rows,
        // read from the registry Document the paint reads its body from, so
        // the box drawn and the rows painted cannot disagree.
        let dims_of = |sub: &lattice_host::render_state::PopupRenderState| {
            let rows = sub
                .buffer_id
                .and_then(|id| popup_rs.buffers.registry.document_handle(id))
                .map(|h| h.snapshot().buffer.content_line_count().max(1))
                .unwrap_or(1);
            surface_box_px(
                sub.placement,
                rows,
                f32::from(viewport_px.width),
                f32::from(viewport_px.height),
                rem,
                estimated_row_px,
            )
        };
        let (popup_w_px, popup_h_px) = dims_of(&popup_sub);
        let (band_w_px, band_h_px) = dims_of(&band_sub);
        let popup_inner_rows = popup_inner_height_rows(popup_h_px, rem, estimated_row_px);
        let band_inner_rows = popup_inner_height_rows(band_h_px, rem, estimated_row_px);
        // 2026-05-27: lock the body div's height too. With only the
        // outer popup container size locked, the body's flex-grown
        // content could (under-estimated chrome) render more rows
        // than visually fit, and the popup's overflow_hidden would
        // clip the bottom — the cursor's last visible row would be
        // physically painted but invisible. Setting min_h == max_h
        // on the body forces flex to size it exactly to
        // `popup_inner_rows × row_px` so the row count is the
        // single source of truth for both painting and cursor
        // clamping.
        let band_body_h_px = popup_body_h_px(band_h_px, rem, estimated_row_px);
        let popup_body_h_px = popup_body_h_px(popup_h_px, rem, estimated_row_px);
        // Issue #17 (2026-05-22): the previous calc subtracted
        // exactly 1 row for the modeline/cmdline bottom strip and
        // ignored every other piece of non-buffer chrome — `.p_3()`
        // on the pane content (1.5rem top+bottom), `.py_1()` on
        // the per-pane status row (~0.5rem), the status text line
        // itself (~1 row), and `.py_1()` on the global bottom row
        // (~0.5rem). Net: ~4 rows of chrome were billed as ~1.
        // The buffer area over-claimed ~3 rows, so cursor jumps
        // past G/}/etc. parked the cursor on rows actually painted
        // under the modeline / pane status.
        //
        // Compute chrome in pixels (the honest unit) and convert
        // to a row-equivalent via ceil() so we round up to a
        // safe-but-snug viewport. Per-pane chrome scales with
        // pane count via `flex_grow()` — each split pane carries
        // its own .p_3 + status — but the global bottom row is
        // single. For multi-pane, each pane's own chrome shrinks
        // its rendered buffer area; this calculation reserves
        // chrome for the active pane's view height.
        let pane_padding_v_px = rem * 0.75 * 2.0; // .p_3() top + bottom = 1.5rem
        let pane_padding_h_px = rem * 0.75 * 2.0; // .p_3() left + right = 1.5rem
        let pane_status_padding_px = rem * 0.25 * 2.0; // .py_1() = 0.5rem
        // 2026-07-02 (regression #3 of the same class as Issue #17 and the
        // popup fix, d7c5f450): see `default_ui_row_px`'s doc — the
        // modeline/status row and the global cmdline row resolve to GPUI's
        // default line height (phi), not `estimated_row_px`'s 1.3x.
        let default_row_px: f32 = default_ui_row_px(window.rem_size());
        let pane_status_row_px = default_row_px; // status text line
        let global_bottom_padding_px = rem * 0.25 * 2.0; // .py_1() = 0.5rem
        let global_bottom_row_px = default_row_px; // cmdline-only content (Option-A: modal moved to per-pane)
        let per_leaf_v_chrome_px = pane_padding_v_px + pane_status_padding_px + pane_status_row_px;
        let per_leaf_h_chrome_px = pane_padding_h_px;
        let global_chrome_v_px = global_bottom_padding_px + global_bottom_row_px;
        // Slice 3c.final.B (group 3): picker read via published
        // substate. Bind the Arc so the `as_deref()` borrow lives
        // for the closure.
        let picker_substate = self.app.render_state.load().picker.clone();
        // MG.41b: resolved once per frame, shared by the layout
        // reservation below and both transient builders — the TUI peer
        // reads the same `ui.transient.max-rows`.
        let transient_max_rows = transient_max_rows_gpui(&self.app);
        // Slice 3c.gpui-cmdline-completion: cmdline-completion strip
        // shares the same screen area as the picker minibuffer and
        // honors the same `picker.display` setting. The two are
        // mutually exclusive (picker doesn't activate during `:`
        // typing). The strip has NO separate prompt row — the
        // cmdline itself (bottom row) is the prompt.
        let completion_substate = self.app.render_state.load().completion.clone();
        let picker_strip_rows: i32 = if picker_use_minibuffer {
            picker_substate
                .state
                .as_deref()
                .map(|p| {
                    // Fold audit fix: a transient has no `candidates`
                    // (always 0 here before this fix), so the strip's
                    // actual row count — `transient_minibuffer`'s
                    // title row + up to `TRANSIENT_MAX_VISIBLE_ROWS`
                    // group/item rows — went unaccounted for, and the
                    // viewport never shrank to make room for it.
                    match p.transient.as_deref() {
                        Some(spec) => {
                            let total_items: usize =
                                spec.groups.iter().map(|g| g.items.len()).sum();
                            let row_count = total_items + spec.groups.len();
                            1 + row_count.min(transient_max_rows) as i32
                        }
                        None => 1 + p.candidates.len().min(10) as i32, // 1 prompt + up to 10 cands
                    }
                })
                .unwrap_or(0)
        } else {
            0
        };
        let cmdline_completion_strip_rows: i32 = if picker_use_minibuffer {
            completion_substate
                .state
                .as_deref()
                .filter(|s| !s.candidates.is_empty())
                .map(|s| s.candidates.len().min(10) as i32) // candidates only; cmdline is the prompt
                .unwrap_or(0)
        } else {
            0
        };
        // Issue #25 (2026-05-22): per-pane viewport_height +
        // viewport_width via `collect_pane_geometries`. Replaces
        // the prior single-global `set_viewport_height` call.
        // Each leaf gets its own geometry; the host mirrors the
        // active leaf's height into `Editor::viewport_height`
        // for cursor-clamp + highlights worker.
        //
        // Available height for the pane tree subtracts BOTH the
        // global bottom chrome (modeline + py_1) AND the picker /
        // cmdline-completion strips (which sit above the
        // modeline when minibuffer-mode picker is open).
        // Measure the actual cell advance by shaping a reference
        // character; GPUI's LineLayoutCache makes it O(1) after the
        // first frame. Used both for pane column geometry and
        // cursor-anchored popup placement so the two are consistent.
        // Clone font family before the block so the immutable borrow of
        // self.app drops before the mutable borrows below.
        let font_family_for_advance = self.app.theme.font_family.clone();
        let ligatures_enabled = self.app.theme.ligatures;
        let glyph_advance_px = {
            let mut ref_font = font(font_family_for_advance);
            if !ligatures_enabled {
                ref_font.features = FontFeatures::disable_ligatures();
            }
            let ref_run = TextRun {
                len: 1,
                font: ref_font,
                color: gpui::Rgba::default().into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            f32::from(
                window
                    .text_system()
                    .shape_line(SharedString::from("M"), px(font_size_px), &[ref_run], None)
                    .width,
            )
        };
        let strip_rows_px =
            (picker_strip_rows + cmdline_completion_strip_rows) as f32 * estimated_row_px;
        // Issue #29 (2026-05-22): tabline claims one row at the
        // top when visible — subtract from available so per-pane
        // geometries see the correct buffer height.
        let tabline_visible = self.app.render_state.load().tabs.visible;
        let tabline_h_px = if tabline_visible {
            estimated_row_px
        } else {
            0.0
        };
        let avail_h_px =
            (f32::from(viewport_px.height) - global_chrome_v_px - strip_rows_px - tabline_h_px)
                .max(0.0);
        let avail_w_px = f32::from(viewport_px.width);
        // ZP.3: `render_root` — the zoomed leaf when a pane is zoomed,
        // the real root otherwise. Zoom has to be honoured HERE and not
        // just in the paint walk below: this is the loop that fires
        // `set_pane_viewport` per leaf, which resizes a terminal pane's
        // alacritty grid and PTY. Sizing hidden panes against the split
        // layout while the zoomed one gets the full window would leave a
        // zoomed terminal wrapped to a fraction of its visible width.
        let pane_tree_root = self
            .app
            .render_state
            .load()
            .panes
            .tree
            .render_root()
            .into_owned();
        let mut pane_geometries: Vec<(usize, u32, u32)> = Vec::new();
        collect_pane_geometries(
            &pane_tree_root,
            avail_w_px,
            avail_h_px,
            LeafMetrics {
                per_leaf_v_chrome_px,
                per_leaf_h_chrome_px,
                row_px: estimated_row_px,
                col_px: glyph_advance_px,
            },
            &mut pane_geometries,
        );
        // Issue #27 (2026-05-22): fire `set_pane_viewport` per
        // leaf ONLY when the geometry actually changes vs. what's
        // already published. The unconditional per-frame fire
        // (the prior shape) sent N actor RPCs per frame, each
        // calling `publish_render_state`. At 60fps with 1 pane
        // that's 60 publishes/sec for no reason; with 4 panes,
        // 240/sec. The flood blocked the GPUI main thread —
        // mouse click no longer focused the window, drag /
        // maximize stopped working, alt+tab was the only way
        // in. Diff-then-send fixes it: in steady state (no
        // resize) the loop fires 0 commands.
        let current_rs = self.app.render_state.load();
        let current_leaves = current_rs.panes.tree.leaves();
        for (idx, rows, cols) in &pane_geometries {
            let needs_update = current_leaves
                .get(*idx)
                .map(|l| l.viewport_height != *rows || l.viewport_width != *cols)
                .unwrap_or(true);
            if needs_update {
                self.app.set_pane_viewport(*idx, *rows, *cols);
            }
        }
        // IM.7a: publish this peer's CELL geometry, so the host can size an
        // inline media block. `block_geometry` wants a line height and a pane
        // width in pixels; the host has neither (`terminal_width` is columns,
        // `viewport_height` is rows), and combining these two scalars with
        // the pane column count just published above gives it both.
        //
        // AFTER the pane loop, deliberately: the host multiplies `col_px` by
        // the pane's column count, so sending the metrics first would size
        // one refresh against the previous frame's pane width.
        //
        // The TUI publishes nothing here and is meant not to — it draws alt
        // text, so the host reserves one alt-text row and reads no
        // image header at all.
        // The window's width in text columns, for the host's pane geometry.
        // Sent when it changes — a resize, or a font-size change — not per
        // frame.
        let window_columns = (f32::from(viewport_px.width) / glyph_advance_px.max(1.0))
            .floor()
            .clamp(1.0, f32::from(u16::MAX)) as u16;
        if self.last_window_columns != Some(window_columns) {
            self.app.set_window_columns(window_columns);
            self.last_window_columns = Some(window_columns);
        }
        let cell_metrics = (estimated_row_px, glyph_advance_px);
        if self.last_cell_metrics != Some(cell_metrics) {
            self.app
                .dispatch_action(lattice_host::action::Action::SetCellMetrics {
                    row_px: cell_metrics.0,
                    col_px: cell_metrics.1,
                });
            self.last_cell_metrics = Some(cell_metrics);
        }
        // total_rows + the old chrome_rows / new_viewport
        // arithmetic retires; `set_pane_viewport` carries the
        // per-pane truth.
        let _ = total_rows;
        #[cfg(feature = "profile-frames")]
        let after_viewport = std::time::Instant::now();
        // 2026-05-27: per-frame viewport override matching what the
        // motion engine should clamp against.
        //
        // When a help/hover popup is focused (State B), motion writes
        // against `Editor::cursor` and scroll clamp reads
        // `Editor::viewport_height`. The pane-viewport loop above
        // sets that height to the active pane's row count, but the
        // popup overlay only paints `POPUP_INNER_HEIGHT_ROWS` body
        // rows — anything past that is invisible, so `j` would walk
        // the cursor off the popup without bumping scroll. Override
        // to the popup's inner height while focused so
        // the next dispatch tail's clamp scrolls correctly.
        //
        // On the way back (popup dismissed): the diff-then-send loop
        // skips `set_pane_viewport` when the pane's leaf rows are
        // unchanged, so `editor.viewport_height` would stay stuck at
        // the popup's inner height. Restore from the active leaf's
        // published row count here too. Mirrors TUI's
        // `App::active_pane_content_height` -> `set_viewport_height`
        // per-frame update; diff-then-send keeps churn down.
        let rs_for_popup = self.app.render_state.load();
        let popup_focused = rs_for_popup.active_document.load().popup_focused;
        let target_height = if popup_focused {
            popup_inner_rows
        } else {
            rs_for_popup.panes.tree.active().viewport_height.max(1)
        };
        if rs_for_popup.active_document.load().viewport_height != target_height {
            drop(rs_for_popup);
            self.app.set_viewport_height(target_height);
        }
        // PU.2: floating-popup inner-geometry hand-off — the GPUI peer of
        // the TUI runtime's `popup_feedback_inner_dims` → `set_popup_viewport`.
        // The renderer is the sizing authority, so it pushes the popup's
        // resolved inner `(rows, cols)` to the host; `build_cells_panes`
        // reads `popup_viewport_{height,width}` to build the synthetic
        // `PaneId::POPUP` matrix the interior `EditorElement` paints from.
        // Gated identically to the TUI: a floating popup is open AND help is
        // NOT an in-pane leaf (that case is a real pane the loop above already
        // covers). `popup_inner_rows` / `popup_inner_cols` are the SAME inner
        // dims the chrome locks the body to (`popup_body_h_px`, `inner_cols`),
        // so the matrix width and the painted body agree. Diff-then-send via
        // `self.last_popup_dims` keeps a steady-state popup at zero RPCs and
        // pushes once on dismiss (the gate flips to `None`, but we only send
        // on `Some` — the synthetic pane simply stops being built host-side).
        // WK.13: BOTH surfaces are sized, each from its own box, because both
        // can paint in one frame. Sizing only the one being painted left the
        // other's matrix unbuilt, and an unsized pane paints unstyled fallback
        // text.
        let (popup_dims, band_dims) = {
            let rs = self.app.render_state.load();
            let in_pane_help = matches!(
                rs.panes.tree.active().buffer,
                lattice_core::BufferKind::Help
            );
            let dims = |open: bool, rows: u32, w_px: f32| {
                (open && !in_pane_help)
                    .then(|| (rows, popup_inner_cols(w_px, rem, glyph_advance_px)))
            };
            (
                dims(rs.popup.is_open(), popup_inner_rows, popup_w_px),
                dims(rs.band.is_open(), band_inner_rows, band_w_px),
            )
        };
        if self.last_popup_dims != popup_dims {
            if let Some((rows, cols)) = popup_dims {
                self.app.set_popup_viewport(rows, cols);
            }
            self.last_popup_dims = popup_dims;
        }
        if self.last_band_dims != band_dims {
            if let Some((rows, cols)) = band_dims {
                self.app.set_band_viewport(rows, cols);
            }
            self.last_band_dims = band_dims;
        }
        // PU.5d: completion-docs popup geometry hand-off (peer of the
        // floating-popup feedback above). Shown when completion is open with
        // a resolved non-empty doc body AND the host has created the
        // ephemeral docs buffer. GPUI's candidate popup is a fixed top-right
        // box, so the docs popup is a fixed-width box to its left; its inner
        // cols drive the `PaneId::COMPLETION_DOCS` matrix wrap, rows the
        // viewport (grown to the body, capped). Diff-then-send.
        let completion_docs_dims = {
            let rs = self.app.render_state.load();
            let comp = &rs.completion;
            let body_lines = comp
                .insert
                .as_deref()
                .and_then(|ic| ic.doc_popup.as_ref())
                .and_then(|d| d.body.as_ref())
                .filter(|b| !b.is_empty())
                .map(|b| b.lines().count().max(1) as u32);
            match (body_lines, comp.docs_buffer_id) {
                (Some(lines), Some(_)) => Some((
                    lines.clamp(1, COMPLETION_DOCS_MAX_ROWS),
                    popup_inner_cols(COMPLETION_DOCS_W_PX, rem, glyph_advance_px),
                )),
                _ => None,
            }
        };
        if self.last_completion_docs_dims != completion_docs_dims {
            if let Some((rows, cols)) = completion_docs_dims {
                self.app.set_completion_docs_viewport(rows, cols);
            }
            self.last_completion_docs_dims = completion_docs_dims;
        }
        // No cursor-visibility work here. `render` used to dispatch
        // `EnsureCursorVisible` whenever the cursor, scroll or viewport had
        // changed since the last frame — which is every frame after a motion —
        // and a dispatch is a blocking actor round-trip with the tick drain on
        // its tail, on the UI thread. The dispatch tail keeps the cursor in
        // view now (`GpuiApp::dispatch_action`), and a resize does through
        // `set_viewport_height` / `set_pane_viewport` above; between them
        // every way the cursor or the viewport moves is covered, as in the
        // TUI, which has never had a per-frame clamp.
        // 2026-05-27 viewport-invariant probe. Opt-in via
        //   RUST_LOG=lattice_gpui::viewport=debug
        // Fires every frame, logging the chrome math + the
        // viewport_height vs. cursor-state values needed to
        // triangulate "cursor goes past last visible row" reports.
        // Compares the row count motion clamps against
        // (`viewport_height`) with the painted pixel area
        // (`leaf_h_px = leaf rows * estimated_row_px`) and the
        // global geometry that fed `collect_pane_geometries`.
        if tracing::enabled!(target: "lattice_gpui::viewport", tracing::Level::DEBUG) {
            let rs_probe = self.app.render_state.load();
            let active_leaf = rs_probe.panes.tree.active();
            let cursor = rs_probe.active_document.load().cursor;
            let scroll = rs_probe.active_document.load().scroll;
            let vh = rs_probe.active_document.load().viewport_height;
            let bot_visible = scroll.saturating_add(vh.saturating_sub(1));
            let cursor_past_bot = cursor.line > bot_visible;
            let leaf_h_px = active_leaf.viewport_height as f32 * estimated_row_px;
            tracing::debug!(
                target: "lattice_gpui::viewport",
                viewport_h_px = f32::from(viewport_px.height),
                avail_h_px,
                global_chrome_v_px,
                tabline_h_px,
                strip_rows_px,
                per_leaf_v_chrome_px,
                pane_padding_v_px,
                pane_status_row_px,
                pane_status_padding_px,
                estimated_row_px,
                rem,
                leaf_rows = active_leaf.viewport_height,
                leaf_h_px,
                ad_viewport_height = vh,
                cursor_line = cursor.line,
                scroll,
                bot_visible,
                cursor_past_bot,
                active_buffer_kind = ?rs_probe.active_document.load().buffer_kind,
                "viewport-invariant probe"
            );
        }
        #[cfg(feature = "profile-frames")]
        let after_ensure = std::time::Instant::now();
        // Phase 5.8.AF.5 / Slice X2.5: the per-frame
        // `self.app.refresh_highlights()` call has been removed.
        // display-line B-series: active-pane syntax colour is now
        // produced by the cells worker into the `DisplayMatrix`
        // substrate; overlay backgrounds by the
        // `lattice_host::overlay_worker` (woken via
        // `Editor::overlay_wake`). `paint_pane` reads the matrix via
        // `rs_guard.cells.display_matrix`; B4.2 deleted the old
        // worker span cell (`visible_spans`). Pre-X2 cost: ~178µs at
        // 80 lines per frame; now zero UI-thread parse cost. Goal #1
        // violation B1 closed for the GPUI peer.
        // DR.2 (decoration-retention): the per-frame
        // `RefreshPaneHighlights` dispatch is gone. Inactive panes now
        // read their own retained per-pane `DisplayMatrix` (built by the
        // cells worker for every visible pane), so there is nothing to
        // re-slice on focus change — the redundant `pane_highlights`
        // producer is retired. Removing this dispatch is the perf half
        // of DR.2: zero decoration recompute on a pure focus toggle.
        #[cfg(feature = "profile-frames")]
        let after_highlights = std::time::Instant::now();
        // Phase 5.8.AF.5 / Slice X1: `run_tick_pending` no longer
        // runs in the renderer body. The drain moved to
        // `GpuiApp::dispatch_action`'s tail so it fires on the
        // keystroke that caused the work, not in `Render::render`.
        // Paramount goal #1 forbids I/O / event drain on the UI
        // thread. With X1 landed, `tick_us` in `lattice_gpui::perf`
        // should be ~0; if it ever climbs back, something has
        // re-introduced the violation -- audit per
        // `docs/dev/operations/render-thread-discipline-remediation.md`
        // §7 before merging.
        #[cfg(feature = "profile-frames")]
        let after_tick = std::time::Instant::now();
        // Phase 5.8.AA.p/r/t: every per-tick drain (hover,
        // definitions, code-actions, live-picker, ...) is now
        // folded into `run_tick_pending` above; no per-paint
        // catch-up calls remain.
        // 3c.atomic.H: modeline label read through the published
        // render-state. Paint-time read; the apply loop above
        // has already published any modal change.
        let ad = self.app.ad();
        let modal = ad.modal;

        drop(ad);
        // 5.8.C / 5.8.H: bottom global row. In Command/Search modes
        // it shows the in-progress `:cmd` / `/pattern` minibuffer;
        // otherwise it is empty — the modal indicator moved to each
        // pane's own status footer (Option-A modeline overhaul, MO.4.b).
        // Slice 3c.final.B.7: cmdline + search-line via published
        // `modeline()` sub-state — wait-free Arc clones.
        let modeline = self.app.modeline();
        let messages = self.app.messages();
        // Bottom global row: the in-progress `:`/`/` minibuffer while
        // typing, otherwise the last echo message — a `:set foo?` value,
        // a command error, or the `-- INSERT --` showmode (ML.5d). This
        // is vim's shared bottom line; GPUI previously left it blank
        // outside Command/Search, so echoes the TUI peer shows were
        // invisible here. `bottom_echo_level` colours errors / warnings.
        let (bottom_row, bottom_echo_level) = bottom_row_content(modal, &modeline, &messages);
        let bottom_is_minibuffer = matches!(modal, ModalState::Command | ModalState::Search(_));

        let theme = self.app.theme.clone();
        // 5.8.H: render the pane tree. `paint_pane_tree` walks
        // `rs.panes.tree.root()` recursively; each leaf paints
        // via `paint_pane` with active/inactive style. The active
        // leaf gets the refreshed `visible_highlights` cache + a
        // visible cursor; inactive leaves show plain text + no
        // cursor (their own stashed `PaneState::cursor` is read
        // for the per-pane status coords but no visible marker is
        // painted).
        //
        // Slice 3c.final.B (group 1): pane tree read through
        // the published `RenderState` instead of `editor.pane_tree`
        // directly. `paint_pane` loads its own `rs_guard` for
        // per-pane access; this load drives the recursion entry
        // point and shares the same Arc across the render body.
        // Slice 3c.final.E.5j: render-state load via App's own Arc
        // (cloned from `editor.render_state` at construction time).
        let render_state = self.app.render_state.load_full();
        // T.6: the resolved theme table + ids for completion-annotation
        // base colors (`paint_candidate_row` → `annotation_color_rgb`).
        let resolved_theme = render_state.resolved_theme.clone();
        let theme_ids = render_state.theme_ids;
        let active_idx = render_state.panes.tree.active_index();
        // THIS frame's freshly-computed per-pane row budget, keyed by leaf
        // index. `pane.viewport_height` (published) lags by a frame because
        // `set_pane_viewport` rides the actor — so a terminal pane reading it
        // during paint would size against the PRE-split height and never
        // converge. The fresh map bounds the terminal to its current pane.
        let pane_row_map: std::collections::HashMap<usize, u32> = pane_geometries
            .iter()
            .map(|(idx, rows, _)| (*idx, *rows))
            .collect();
        let document_area = self
            .paint_pane_tree(
                // ZP.3: zoom, expressed as "for painting, the tree is
                // one leaf" — the recursion below stays untouched.
                &render_state.panes.tree.render_root(),
                &theme,
                active_idx,
                PaneSpace {
                    width_px: avail_w_px,
                    height_px: avail_h_px,
                    row_px: estimated_row_px,
                    col_px: glyph_advance_px,
                },
                &pane_row_map,
                cx,
            )
            .flex_grow()
            // Defensive: never let pane content (a terminal's flex_shrink_0
            // rows) force the document area to grow and push the global
            // cmdline off-screen.
            .min_h(px(0.0));
        #[cfg(feature = "profile-frames")]
        let after_paint = std::time::Instant::now();

        // Slice 3c.final.E.5j: insert-completion via the published
        // `completion().insert` sub-state (Arc-bump clone).
        let insert_completion = self.app.render_state.load().completion.insert.clone();
        let completion_overlay: Option<gpui::Div> = insert_completion
            .as_deref()
            .filter(|ic| !ic.rendered.is_empty())
            .map(|ic| {
                let max_visible = COMPLETION_MAX_VISIBLE;
                let total = ic.rendered.len();
                let window_start = ic
                    .selected
                    .saturating_sub(max_visible / 2)
                    .min(total.saturating_sub(max_visible.min(total)));
                let window_end = (window_start + max_visible).min(total);
                // 2026-05-27: insert-completion now routes through
                // the shared `paint_candidate_row` so the kind
                // glyph + right-aligned annotation column behaviour
                // matches the picker and cmdline-completion paths.
                // Previously had its own inline row builder that
                // ignored `cand.annotations` entirely — column data
                // (LSP detail, doc snippet, etc.) wasn't shown.
                // 2026-05-27: column-align annotations. Compute
                // widest display across the visible candidates so
                // every row's annotation lands at the same x.
                let display_col_chars = ic.rendered[window_start..window_end]
                    .iter()
                    .map(|c| c.raw.display.chars().count())
                    .max()
                    .unwrap_or(0);
                // MARG.5: per-category column layout across the
                // visible candidate set — each row's annotation
                // cells render against this so columns align
                // vertically even when some rows have keybindings
                // and others don't.
                let columns = lattice_completion::AnnotationColumns::from_visible(
                    ic.rendered[window_start..window_end].iter(),
                );
                let visible: Vec<gpui::Div> = ic.rendered[window_start..window_end]
                    .iter()
                    .enumerate()
                    .map(|(i, cand)| {
                        let abs_idx = window_start + i;
                        paint_candidate_row(
                            cand,
                            abs_idx == ic.selected,
                            &theme,
                            false,
                            display_col_chars,
                            &columns,
                            &resolved_theme,
                            &theme_ids,
                        )
                    })
                    .collect();
                // 2026-05-27: filter-chord footer mirrors the
                // TUI peer. Width budget approximated from the
                // popup max_w (360px ≈ 45 cells at 8px/char).
                // Adaption: full form → compact `[b]uf` → prune.
                // Also surface the active filter when set.
                let approx_cols: u16 = 45;
                let footer_text = if let Some(active) = ic.source_filter.as_ref() {
                    let label = lattice_completion::source_label(active.as_str());
                    let raw = format!(" source: {label} │ <C-Space> all ");
                    if raw.chars().count() > approx_cols as usize {
                        raw.chars().take(approx_cols as usize).collect::<String>()
                    } else {
                        raw
                    }
                } else {
                    let sources_present: std::collections::BTreeSet<&str> = ic
                        .raw
                        .iter()
                        .filter_map(|r| r.source.as_ref().map(|s| s.as_str()))
                        .collect();
                    let entries = gpui_filter_chord_entries(&sources_present);
                    gpui_render_filter_chord_footer(&entries, approx_cols)
                };
                let nav_hint = format!(
                    " {} of {} │ <Tab>/<CR> accept │ <Esc> cancel ",
                    if total == 0 { 0 } else { ic.selected + 1 },
                    total,
                );
                div()
                    .flex()
                    .flex_col()
                    .max_w(px(COMPLETION_W_PX))
                    .p_2()
                    .bg(rgb(theme.popup_background))
                    .text_color(rgb(theme.foreground))
                    .border_2()
                    .border_color(rgb(theme.popup_border))
                    .children(visible)
                    .child(
                        div()
                            .pt_1()
                            .text_color(rgb(theme.popup_border))
                            .child(nav_hint),
                    )
                    .child(div().text_color(rgb(theme.popup_border)).child(footer_text))
            });

        // PU.5d: completion-docs side popup. GPUI had no docs popup before
        // this slice; it now renders the focused candidate's documentation
        // through the SAME `EditorElement` + `PaneId::COMPLETION_DOCS` matrix
        // as the floating popup (markdown colour + link styling + soft-wrap),
        // in a fixed-width box placed to the left of the top-right candidate
        // popup. Shown only once the host created the ephemeral docs buffer
        // (`reconcile_completion_docs_buffer`) and fed back geometry; one
        // un-sized frame falls back to the matrix-less plain text (eventual
        // consistency, same as the floating popup).
        let docs_resolved = self.app.render_state.load().resolved_theme.clone();
        let docs_ids = self.app.render_state.load().theme_ids;
        let completion_docs_overlay: Option<gpui::Div> = {
            let rs = self.app.render_state.load();
            let comp = rs.completion.clone();
            let doc_popup = comp.insert.as_deref().and_then(|ic| ic.doc_popup.as_ref());
            let body_present = doc_popup
                .and_then(|d| d.body.as_ref())
                .is_some_and(|b| !b.is_empty());
            match (comp.docs_buffer_id, doc_popup) {
                (Some(docs_id), Some(doc_popup)) if body_present => {
                    let scroll = doc_popup.scroll;
                    let content_snap = rs
                        .buffers
                        .registry
                        .document_handle(docs_id)
                        .map(|h| h.snapshot());
                    let text_version = content_snap.as_ref().map(|s| s.text_version).unwrap_or(0);
                    let body_string = content_snap
                        .as_ref()
                        .map(|s| s.buffer.as_string())
                        .unwrap_or_default();
                    let inner_rows = (body_string.split('\n').count().max(1) as u32)
                        .min(COMPLETION_DOCS_MAX_ROWS);
                    // Visible window from `scroll` (the gutter-less walk
                    // indexes `text` by `line_idx - scroll`).
                    let window_text: String = body_string
                        .split('\n')
                        .skip(scroll as usize)
                        .collect::<Vec<_>>()
                        .join("\n");
                    let cells = rs.cells.load();
                    let pane = lattice_core::ui::pane::PaneId::COMPLETION_DOCS;
                    let display_matrix = cells
                        .display_matrix_for_pane(pane)
                        .map(|c| c.load_full())
                        .filter(|m| m.version.text == text_version);
                    let cell_matrix = cells
                        .matrix_for_pane(pane)
                        .map(|c| c.load_full())
                        .filter(|m| m.version.text == text_version);
                    let editor_element = crate::editor_element::EditorElement {
                        // MO.2: a popup body is not a pane, so it is not a
                        // click target.
                        mouse: None,
                        media_pixels: self.media_pixels.clone(),
                        text_origin_out: None,
                        // CV.4: live wrap width for this pseudo-pane; `0`
                        // when it has no published entry, which falls back
                        // to the matrix stamp exactly as before.
                        wrap_width_live: cells.wrap_width_for_pane(pane),
                        // `usize::MAX - 1`: distinct ElementId from the
                        // floating popup (`usize::MAX`) and every real pane.
                        pane_idx: usize::MAX - 1,
                        // IG.4: this pseudo-pane's guide layer, read like
                        // any other pane's. Whether it has guides is the
                        // buffer's `display.indent-guides` — help-mode
                        // turns them off — NOT a renderer branch on what
                        // kind of thing is being painted. Hardcoding it
                        // here is what made this peer disagree with the
                        // TUI, which reads the layer and paints it.
                        indent_guides: cells
                            .indent_guides_for_pane(pane)
                            .map(|c| c.load_full())
                            .unwrap_or_default(),
                        indent_guide_active: None,
                        theme: theme.clone(),
                        text: std::sync::Arc::new(window_text),
                        scroll,
                        leftcol: 0,
                        viewport_height: inner_rows,
                        // help-flavoured ephemeral buffer ⇒ nonu /
                        // signcolumn=no ⇒ empty gutter (text-only walk).
                        gutter: Vec::new(),
                        gutter_width: 0,
                        content_left_pad: 0,
                        show_line_numbers: false,
                        sign_column: false,
                        // Docs popup is never focused — no cursor / overlays.
                        cursor: None,
                        is_active: false,
                        visual_range: None,
                        visual_block_extents: None,
                        current_match: None,
                        all_matches: Vec::new(),
                        mode_highlights: std::sync::Arc::from(Vec::new()),
                        substitute_matches: Vec::new(),
                        doc_highlights: Vec::new(),
                        worker_static_overlay_quads: None,
                        virtual_rows: std::sync::Arc::new(lattice_cells::VirtualRowMatrix::empty()),
                        sticky_context: Default::default(),
                        diff_tint_per_row: Vec::new(),
                        compilation_location_tint_per_row: Vec::new(),
                        code_block_tint_per_row: Vec::new(),
                        cursorline_bg: 0,
                        cursorline_enabled: false,
                        diff_deletion_block_bg: 0,
                        inlay_hints: Vec::new(),
                        diagnostic_underlines: Vec::new(),
                        inlay_color: 0,
                        inline_diag_summary: None,
                        ghost_text: None,
                        cell_matrix,
                        display_matrix,
                        resolved_theme: docs_resolved.clone(),
                        theme_ids: docs_ids,
                        glyph_resolver: self.glyph_resolver.clone(),
                    };
                    let docs_body_h_px = inner_rows as f32 * estimated_row_px;
                    let docs_h_px = popup_chrome_v_px(rem, estimated_row_px) + docs_body_h_px;
                    Some(
                        div()
                            .flex()
                            .flex_col()
                            .min_w(px(COMPLETION_DOCS_W_PX))
                            .max_w(px(COMPLETION_DOCS_W_PX))
                            .min_h(px(docs_h_px))
                            .max_h(px(docs_h_px))
                            .overflow_hidden()
                            .p_4()
                            .bg(rgb(theme.popup_background))
                            .text_color(rgb(theme.foreground))
                            .border_2()
                            .border_color(rgb(theme.popup_border))
                            .child(
                                // Same header treatment as the main popup:
                                // bold, larger title; no `───` separator.
                                div().flex().flex_row().pb_2().child(
                                    div()
                                        .h(px(estimated_row_px * POPUP_TITLE_SCALE))
                                        .flex_shrink_0()
                                        .text_size(px(font_size_px * POPUP_TITLE_SCALE))
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(rgb(theme.popup_title))
                                        .child(" docs ".to_string()),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_h(px(docs_body_h_px))
                                    .max_h(px(docs_body_h_px))
                                    .overflow_hidden()
                                    .child(editor_element.into_any_element()),
                            ),
                    )
                }
                _ => None,
            }
        };

        // `picker.display` selects the picker UI shape. `"popup"`
        // floats a centred overlay over the buffer area; the
        // default `"minibuffer"` mirrors the TUI vertico layout:
        // the candidate band sits at the very bottom with the
        // prompt row directly above it, both *below* the status
        // row (the GPUI equivalent of the TUI mode-line / cmdline
        // pair). The two modes are mutually exclusive -- only the
        // one matching the config gets built and inserted into
        // the root. `picker_use_minibuffer` was already computed
        // at the top of `render` so the viewport-height
        // recompute could subtract the strip's rows.
        // Slice 3c.final.B (group 3): picker via published
        // substate; reuse `picker_substate` bound at top of render.
        // PICK.1: transient overlay — rendered when the picker is in
        // transient mode (grouped action menu). Skip the normal picker
        // overlay when transient is active.
        //
        // Fold audit fix: this used to build unconditionally,
        // regardless of `picker_use_minibuffer` — a transient always
        // rendered as a floating popup even with `picker.display =
        // "minibuffer"`, ignoring the setting every other picker
        // surface (`picker_minibuffer`, `cmdline_completion_minibuffer`)
        // already respects. Now gated the same way `picker_overlay`
        // is: only in popup mode. `transient_minibuffer` (below)
        // handles the minibuffer-mode case.
        let transient_overlay: Option<gpui::Div> = (!picker_use_minibuffer)
            .then(|| picker_substate.state.as_deref())
            .flatten()
            .and_then(|p| p.transient.as_ref().map(|spec| (p, spec)))
            .map(|(p, spec)| {
                build_transient_gpui(
                    spec,
                    p,
                    &theme,
                    &TransientPalette::resolve(&docs_resolved, &docs_ids, theme.foreground),
                    transient_max_rows,
                )
            });

        let picker_overlay: Option<gpui::Div> = if transient_overlay.is_some() {
            None
        } else {
            (!picker_use_minibuffer)
                .then(|| picker_substate.state.as_deref())
                .flatten()
                .map(|picker| {
                    let max_visible = 30usize;
                    let total = picker.candidates.len();
                    let window_start = picker
                        .selected
                        .saturating_sub(max_visible / 2)
                        .min(total.saturating_sub(max_visible.min(total)));
                    let window_end = (window_start + max_visible).min(total);
                    // 5.8.AB.1: paint matched bytes in cursor_background
                    // so the user can see *why* each row matched their
                    // query. The TUI peer can't easily render styled
                    // per-character spans mid-row; GPUI walks the byte
                    // sequence and emits one cell-div per char with the
                    // matched ones tinted. `match_ranges` is half-open
                    // Slice 3c.unify.gpui-annotation-render: rows now flow
                    // through the shared `paint_candidate_row` helper that
                    // also paints the right-aligned annotations column.
                    // `padded: false` — the overlay container below
                    // applies its own `.p_2()`.
                    let display_col_chars = picker.candidates[window_start..window_end]
                        .iter()
                        .map(|c| c.raw.display.chars().count())
                        .max()
                        .unwrap_or(0);
                    // MARG.5: per-category column layout — see the
                    // first call site upstream for full rationale.
                    let columns = lattice_completion::AnnotationColumns::from_visible(
                        picker.candidates[window_start..window_end].iter(),
                    );
                    let visible_candidates: Vec<gpui::Div> = picker.candidates
                        [window_start..window_end]
                        .iter()
                        .enumerate()
                        .map(|(i, cand)| {
                            let abs_idx = window_start + i;
                            paint_candidate_row(
                                cand,
                                abs_idx == picker.selected,
                                &theme,
                                false,
                                display_col_chars,
                                &columns,
                                &resolved_theme,
                                &theme_ids,
                            )
                        })
                        .collect();
                    // Width sizing: file pickers carry long paths (often
                    // 60+ chars) and `:picker grep` adds a path:line
                    // prefix column. The previous 720px cap clipped both.
                    // Targeting ~80% of typical window width with a
                    // generous min_w keeps annotation columns (kind /
                    // detail) visible without dominating the screen on
                    // ultrawides.
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(720.0))
                        .w(px(1200.0))
                        .max_w(px(1400.0))
                        .max_h(px(640.0))
                        .p_4()
                        .bg(rgb(theme.popup_background))
                        .text_color(rgb(theme.foreground))
                        .border_2()
                        .border_color(rgb(theme.popup_border))
                        .child(
                            // PP.2c: three roles, three spans. They used to be
                            // one `format!` in `popup_border`, which made the
                            // title, the root and the count a single flat run
                            // — the overlay's version of the same collision
                            // the minibuffer prompt had. Split so each resolves
                            // its own element, and so a theme reaches this
                            // surface as well as the other one.
                            div()
                                .flex()
                                .flex_row()
                                .pb_1()
                                .child(
                                    div()
                                        .text_color(rgb(theme.picker_title))
                                        .child(format!(" {}", picker.title)),
                                )
                                // PP.2: a rooted picker names the root it is
                                // operating on. This overlay puts the title on
                                // its own header row, so the root rides there
                                // rather than beside the `>`.
                                .children(picker.root_label.as_deref().map(|r| {
                                    div()
                                        .text_color(rgb(theme.picker_root))
                                        .child(format!("  {r}"))
                                }))
                                .child(div().text_color(rgb(theme.picker_count)).child(format!(
                                    " ({} / {}){} ",
                                    if total == 0 { 0 } else { picker.selected + 1 },
                                    total,
                                    if picker.loading { " searching…" } else { "" },
                                ))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .pb_2()
                                .child(div().text_color(rgb(theme.picker_prompt)).child("> "))
                                .child(div().child(picker.query.clone()))
                                .child(
                                    div()
                                        .border_l_2()
                                        .border_color(rgb(theme.cursor_background))
                                        .child(" "),
                                ),
                        )
                        .child(div().child("───────────────".to_string()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .children(visible_candidates),
                        )
                        .child(div().pt_2().text_color(rgb(theme.popup_border)).child(
                            "[ <C-n>/<C-p> navigate · <CR> accept · <Esc> cancel ]".to_string(),
                        ))
                })
        };

        // Vertico-style minibuffer strip (matches TUI when
        // `picker.display = "minibuffer"`). Two rows below the
        // status line: prompt on top, candidate band below.
        // Selected candidate sits at the top of the band so the
        // eye path matches the TUI's prompt → selection
        // adjacency. Built as a normal flex_col child (not an
        // absolute overlay) so it claims layout space rather
        // than floating over the buffer.
        // Slice 3c.final.B (group 3): picker via published substate.
        let picker_minibuffer: Option<gpui::Div> = picker_use_minibuffer
            .then(|| picker_substate.state.as_deref())
            .flatten()
            // Fold audit fix: a transient has no `candidates` (it has
            // `groups`/`items` instead), so without this filter an
            // active transient in minibuffer mode rendered THIS as an
            // always-empty "(no matches)" strip, in addition to
            // whatever `transient_overlay`/`transient_minibuffer` drew
            // — mutually exclusive with the transient's own strip
            // below, matching how `transient_overlay`/`picker_overlay`
            // are already mutually exclusive.
            .filter(|p| p.transient.is_none())
            .map(|picker| {
                const MAX_VISIBLE: usize = 10;
                let total = picker.candidates.len();
                let visible_count = total.clamp(1, MAX_VISIBLE);
                let scroll = if picker.selected < visible_count {
                    0
                } else {
                    picker.selected + 1 - visible_count
                };
                let window_end = (scroll + visible_count).min(total);
                // Slice 3c.unify.gpui-annotation-render: minibuffer
                // strip rows go through the shared
                // `paint_candidate_row` helper. `padded: true` —
                // strip has no surrounding container with its own
                // horizontal padding.
                let cand_rows: Vec<gpui::Div> = if total == 0 {
                    vec![
                        div()
                            .px_2()
                            .text_color(rgb(theme.popup_border))
                            .child("  (no matches)".to_string()),
                    ]
                } else {
                    let display_col_chars = picker.candidates[scroll..window_end]
                        .iter()
                        .map(|c| c.raw.display.chars().count())
                        .max()
                        .unwrap_or(0);
                    // MARG.5: per-category column layout — see the
                    // first call site upstream for full rationale.
                    let columns = lattice_completion::AnnotationColumns::from_visible(
                        picker.candidates[scroll..window_end].iter(),
                    );
                    picker.candidates[scroll..window_end]
                        .iter()
                        .enumerate()
                        .map(|(i, cand)| {
                            let abs_idx = scroll + i;
                            paint_candidate_row(
                                cand,
                                abs_idx == picker.selected,
                                &theme,
                                true,
                                display_col_chars,
                                &columns,
                                &resolved_theme,
                                &theme_ids,
                            )
                        })
                        .collect()
                };

                let count = format!(
                    "  ({} / {}){}",
                    if total == 0 { 0 } else { picker.selected + 1 },
                    total,
                    if picker.loading { " searching…" } else { "" },
                );
                let prompt_row = div()
                    .px_2()
                    .flex()
                    .flex_row()
                    .bg(rgb(theme.background))
                    .text_color(rgb(theme.foreground))
                    .child(
                        div()
                            .text_color(rgb(theme.picker_title))
                            .child(picker.title.clone()),
                    )
                    // PP.2 / PP.2b: the root between the source and the `>`.
                    // Padded on BOTH sides so it reads as a field rather than
                    // as a suffix of the title — it used to abut the `>`
                    // (`project-files ~/src/lattice> `), one run of punctuation
                    // with the prompt lost inside it. Coloured from its own
                    // `picker.root` slot rather than sharing `popup_border`
                    // with the `(n/m)` count, which made the prompt's one piece
                    // of context the dimmest thing on the line. Emitted only
                    // when the picker has a root, so nothing about an unrooted
                    // prompt moves. Mirrors the TUI's `draw_picker_prompt`.
                    .children(picker.root_label.as_deref().map(|root| {
                        div()
                            .text_color(rgb(theme.picker_root))
                            .child(format!("  {root}  "))
                    }))
                    .child(div().text_color(rgb(theme.picker_prompt)).child("> "))
                    .child(div().child(picker.query.clone()))
                    .child(
                        div()
                            .border_l_2()
                            .border_color(rgb(theme.cursor_background))
                            .child(" "),
                    )
                    .child(div().text_color(rgb(theme.picker_count)).child(count));

                div().flex().flex_col().child(prompt_row).child(
                    div()
                        .flex()
                        .flex_col()
                        .bg(rgb(theme.background))
                        .children(cand_rows),
                )
            });

        // Fold audit fix: transient's minibuffer-mode strip — the
        // counterpart `picker_minibuffer` filtered out above. Same
        // title-row-then-band shape, windowed by
        // `transient_row_count`/`TRANSIENT_MAX_VISIBLE_ROWS` the same
        // way `build_transient_gpui`'s popup box is (see there for
        // why GPUI uses a fixed row budget rather than a measured
        // one), just flowed into a claimed-layout-space strip instead
        // of an absolute overlay.
        let transient_minibuffer: Option<gpui::Div> = picker_use_minibuffer
            .then(|| picker_substate.state.as_deref())
            .flatten()
            .and_then(|p| p.transient.as_deref().map(|spec| (p, spec)))
            .map(|(p, spec)| {
                build_transient_minibuffer_gpui(
                    spec,
                    p,
                    &theme,
                    &TransientPalette::resolve(&docs_resolved, &docs_ids, theme.foreground),
                    transient_max_rows,
                )
            });

        // Slice 3c.gpui-cmdline-completion: cmdline-completion
        // minibuffer strip. Mirrors the picker minibuffer's shape
        // (vertico-style candidate band) but omits the title /
        // prompt row — the cmdline (`:cmd`) is the prompt. Honors
        // the same `picker.display` setting so the two completion
        // surfaces feel like one UI family.
        let cmdline_completion_minibuffer: Option<gpui::Div> = picker_use_minibuffer
            .then(|| completion_substate.state.as_deref())
            .flatten()
            .filter(|s| !s.candidates.is_empty())
            .map(|state| {
                const MAX_VISIBLE: usize = 10;
                let total = state.candidates.len();
                let visible_count = total.clamp(1, MAX_VISIBLE);
                // Picker keeps the selected row at the top of the
                // band; cmdline completion uses the same convention
                // so the eye path is identical across the two
                // surfaces.
                let scroll = if state.selected < visible_count {
                    0
                } else {
                    state.selected + 1 - visible_count
                };
                let window_end = (scroll + visible_count).min(total);
                // Slice 3c.unify.gpui-annotation-render: shared row
                // builder. `padded: true` for the minibuffer
                // strip variant.
                let display_col_chars = state.candidates[scroll..window_end]
                    .iter()
                    .map(|c| c.raw.display.chars().count())
                    .max()
                    .unwrap_or(0);
                // MARG.5: per-category column layout — see the
                // first call site upstream for full rationale.
                let columns = lattice_completion::AnnotationColumns::from_visible(
                    state.candidates[scroll..window_end].iter(),
                );
                let cand_rows: Vec<gpui::Div> = state.candidates[scroll..window_end]
                    .iter()
                    .enumerate()
                    .map(|(i, cand)| {
                        let abs_idx = scroll + i;
                        paint_candidate_row(
                            cand,
                            abs_idx == state.selected,
                            &theme,
                            true,
                            display_col_chars,
                            &columns,
                            &resolved_theme,
                            &theme_ids,
                        )
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .bg(rgb(theme.background))
                    .children(cand_rows)
            });

        // Slice 3c.gpui-cmdline-completion: cmdline-completion
        // popup overlay. Mirrors the picker overlay's centered
        // float; activates when `picker.display = "popup"`. The
        // band content is identical to the minibuffer variant.
        let cmdline_completion_overlay: Option<gpui::Div> = (!picker_use_minibuffer)
            .then(|| completion_substate.state.as_deref())
            .flatten()
            .filter(|s| !s.candidates.is_empty())
            .map(|state| {
                const MAX_VISIBLE: usize = 30;
                let total = state.candidates.len();
                let window_start = state
                    .selected
                    .saturating_sub(MAX_VISIBLE / 2)
                    .min(total.saturating_sub(MAX_VISIBLE.min(total)));
                let window_end = (window_start + MAX_VISIBLE).min(total);
                // Slice 3c.unify.gpui-annotation-render: shared row
                // builder. `padded: false` — overlay container
                // applies its own `.p_2()`.
                let display_col_chars = state.candidates[window_start..window_end]
                    .iter()
                    .map(|c| c.raw.display.chars().count())
                    .max()
                    .unwrap_or(0);
                // MARG.5: per-category column layout — see the
                // first call site upstream for full rationale.
                let columns = lattice_completion::AnnotationColumns::from_visible(
                    state.candidates[window_start..window_end].iter(),
                );
                let visible_candidates: Vec<gpui::Div> = state.candidates[window_start..window_end]
                    .iter()
                    .enumerate()
                    .map(|(i, cand)| {
                        let abs_idx = window_start + i;
                        paint_candidate_row(
                            cand,
                            abs_idx == state.selected,
                            &theme,
                            false,
                            display_col_chars,
                            &columns,
                            &resolved_theme,
                            &theme_ids,
                        )
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .min_w(px(320.0))
                    .max_w(px(720.0))
                    .max_h(px(480.0))
                    .p_2()
                    .bg(rgb(theme.popup_background))
                    .border_1()
                    .border_color(rgb(theme.popup_border))
                    .children(visible_candidates)
            });

        // Phase 5.8.AE + Slice 3c.final.B (group 3): read popup state via
        // the published substate. PU.1b-4b: the popup is gated on
        // `popup_substate.buffer_id`; its CONTENT / TITLE / line-count come
        // from the registry Document at that id (single source), and its
        // State-A scroll from `popup_substate.scroll`. No popup-side
        // `HelpBuffer` snapshot is published anymore. (Help syntax / link
        // styling rides the live cells-worker `DisplayMatrix`.)
        let popup_substate = popup_sub.clone();
        // T.5.b: the popup-overlay cell renderer resolves syntax
        // styles through the active theme's resolved table (loaded
        // once; captured by the popup closure below).
        let popup_resolved = self.app.render_state.load().resolved_theme.clone();
        let popup_ids = self.app.render_state.load().theme_ids;
        // WK.13: one builder, called once per open surface. Everything that
        // differs between a popup and a band arrives as a parameter — the
        // buffer, the synthetic pane its matrix is built under, the box, and
        // whether it has focus — so the two cannot drift apart the way a
        // copied closure would.
        let build_overlay = |sub: &lattice_host::render_state::PopupRenderState,
                             popup_id: lattice_core::BufferId,
                             popup_pane: lattice_core::ui::pane::PaneId,
                             popup_w_px: f32,
                             popup_h_px: f32,
                             popup_inner_rows: u32,
                             popup_body_h_px: f32,
                             popup_focused: bool|
         -> gpui::Div {
            let popup_substate = sub;
            // PU.2: the popup CONTENT renders through the shared document
            // `EditorElement` reading the synthetic `PaneId::POPUP`
            // `DisplayMatrix` (markdown colour from PU.1b-1, link styling
            // from the PU.1b-2a `ExtraHighlights` merge, soft-wrap from the
            // matrix `wrap_width`, h-scroll / folds for free) — the GPUI peer
            // of the TUI's `draw_help_overlay` compose flip (PU.1b-3). Only
            // the box (border + title + separator) below stays
            // popup-specific chrome. A help popup is now pixel-equivalent to
            // a `:set nonu signcolumn=no` document in a box, wrapping or
            // h-scrolling as its buffer's `wrap` says (K.4 /
            // `feedback_render_is_option_derived`).
            //
            // PU.1b-4b: title + content + line-count are sourced from the
            // registry Document at `popup_id` (single source); State-A
            // scroll from the published `popup_substate.scroll`. No
            // popup-side `HelpBuffer` snapshot.
            let ad = self.app.ad();
            let rs = self.app.render_state.load();
            // Title = the popup buffer's registry name.
            let title = rs.buffers.registry.name_of(popup_id).unwrap_or_default();
            // Snapshot from the registry handle: the popup is a registry
            // Document never `activate_document`'d as `self.document`
            // (PU.1a), so its content must come from the handle — the same
            // source the host builds the POPUP matrix from
            // (`build_one_pane_cells_input`, `is_active_buffer=false`).
            let content_snap = rs
                .buffers
                .registry
                .document_handle(popup_id)
                .map(|h| h.snapshot());
            let text_version = content_snap.as_ref().map(|s| s.text_version).unwrap_or(0);
            let body_string = content_snap
                .as_ref()
                .map(|s| s.buffer.as_string())
                .unwrap_or_default();
            // Scroll anchor by focus state — the SAME choice the host makes
            // when building the POPUP matrix (`build_cells_panes`): State B →
            // live `ad.scroll`; State A → the published popup view scroll.
            // Matching it keeps the matrix rows and the painted window aligned.
            let popup_scroll: u32 = if popup_focused {
                ad.scroll
            } else {
                popup_substate.scroll
            };
            // `EditorElement.text` carries the VISIBLE WINDOW from
            // `scroll` (the gutter-less walk indexes it by
            // `line_idx - scroll`); matrix lookups stay keyed by absolute
            // source line, so colour stays aligned with the text.
            let window_text: String = body_string
                .split('\n')
                .skip(popup_scroll as usize)
                .collect::<Vec<_>>()
                .join("\n");
            // State B paints a block cursor inside the popup; State A
            // none (focus is on the doc beneath). `line_text` comes from
            // the content snapshot (the element's windowed `text` can't
            // recover an arbitrary cursor line — same contract as
            // `paint_pane`).
            //
            // …and NOT the editor's modal shape when a minibuffer owns the
            // caret. `ad.modal` is global, so opening `/` over a focused
            // popup turned this caret into the Bar `ModalState::Search`
            // implies — a read-only popup rendered as though it had entered
            // Insert, which is what the report described. The popup's own
            // state is Normal while a readline surface has input, so it keeps
            // the Block that says "here is where you are". The TUI peer
            // resolves the same question by declining to place the single
            // hardware caret at all; that divergence is the substrate's (one
            // caret vs. painted elements), not a behavioural one.
            let cursor = if popup_focused {
                let line_text = content_snap
                    .as_ref()
                    .and_then(|s| s.buffer.line(ad.cursor.line))
                    .unwrap_or_default();
                let shape = if lattice_host::cursor_shape::minibuffer_owns_caret(ad.modal) {
                    CursorShape::Block
                } else {
                    CursorShape::for_mode(ad.modal)
                };
                Some(crate::editor_element::CursorState {
                    line: ad.cursor.line,
                    byte: ad.cursor.byte,
                    shape,
                    line_text,
                })
            } else {
                None
            };
            // The synthetic `PaneId::POPUP` matrices the cells worker
            // built off the geometry fed at the top of `render`
            // (`set_popup_viewport`). Same `version.text` stale guard as
            // every pane (`paint_pane`): a lagging matrix falls back to
            // default-styled windowed text for a frame, colour catches up.
            let cells = rs.cells.load();
            let display_matrix = cells
                .display_matrix_for_pane(popup_pane)
                .map(|c| c.load_full())
                .filter(|m| m.version.text == text_version);
            let cell_matrix = cells
                .matrix_for_pane(popup_pane)
                .map(|c| c.load_full())
                .filter(|m| m.version.text == text_version);
            let editor_element = crate::editor_element::EditorElement {
                // MO.2: a popup body is not a pane, so it is not a
                // click target.
                mouse: None,
                media_pixels: self.media_pixels.clone(),
                text_origin_out: None,
                // CV.4: live wrap width for the popup pseudo-pane; `0`
                // when it has no published entry, which falls back to the
                // matrix stamp exactly as before.
                wrap_width_live: cells.wrap_width_for_pane(popup_pane),
                // `usize::MAX`: a stable `ElementId` distinct from every
                // real pane index (0, 1, 2, …) so GPUI tracks the popup
                // element across frames without colliding.
                pane_idx: usize::MAX,
                // IG.4: see the sibling pseudo-pane above — the layer is
                // read, and the mode's option decides whether it is empty.
                indent_guides: cells
                    .indent_guides_for_pane(popup_pane)
                    .map(|c| c.load_full())
                    .unwrap_or_default(),
                indent_guide_active: None,
                theme: theme.clone(),
                text: std::sync::Arc::new(window_text),
                scroll: popup_scroll,
                // Focused (State B): the popup IS the active buffer, so the
                // live `leftcol` is its horizontal scroll (help-mode is
                // `nowrap`; under wrap the host pins it to 0). State A has no
                // cursor in the popup to follow, so it shows the left edge —
                // the TUI's `draw_help_overlay` makes the same split.
                leftcol: if popup_focused { ad.leftcol } else { 0 },
                viewport_height: popup_inner_rows,
                // Empty gutter → the text-only walk. Help-mode is `nonu`
                // + `signcolumn=no`, so there is no gutter to paint.
                gutter: Vec::new(),
                gutter_width: 0,
                content_left_pad: 0,
                show_line_numbers: false,
                sign_column: false,
                cursor,
                is_active: popup_focused,
                // A help overlay carries no selection / search / diff /
                // inlay / diagnostic decoration — all empty / None.
                visual_range: None,
                visual_block_extents: None,
                current_match: None,
                all_matches: Vec::new(),
                mode_highlights: std::sync::Arc::from(Vec::new()),
                substitute_matches: Vec::new(),
                doc_highlights: Vec::new(),
                worker_static_overlay_quads: None,
                virtual_rows: std::sync::Arc::new(lattice_cells::VirtualRowMatrix::empty()),
                // The help popup is a pseudo-pane with no context producer, so
                // an empty strip — the same shape the docs popup above uses.
                sticky_context: Default::default(),
                diff_tint_per_row: Vec::new(),
                compilation_location_tint_per_row: Vec::new(),
                code_block_tint_per_row: Vec::new(),
                cursorline_bg: 0,
                cursorline_enabled: false,
                diff_deletion_block_bg: 0,
                inlay_hints: Vec::new(),
                diagnostic_underlines: Vec::new(),
                inlay_color: 0,
                inline_diag_summary: None,
                ghost_text: None,
                cell_matrix,
                display_matrix,
                resolved_theme: popup_resolved.clone(),
                theme_ids: popup_ids,
                glyph_resolver: self.glyph_resolver.clone(),
            };

            // An unfocused popup is an inactive pane: it dims like one — the
            // TUI composes it with `is_active = popup_focused` and applies the
            // same dim — unless its buffer opts out. `hover-mode` does, so a
            // hover read with the cursor still in the document is not greyed.
            let body_opacity = if popup_focused {
                1.0
            } else {
                let dim = *rs.resolved_option_for::<lattice_config::UiDimInactive>(popup_id);
                inactive_pane_opacity(&self.app, dim)
            };
            let border_color = if popup_focused {
                rgb(theme.cursor_background)
            } else {
                rgb(theme.popup_border)
            };
            let header_hint = if popup_focused {
                " Esc to dismiss"
            } else {
                " K to focus · Esc to dismiss"
            };
            // 2026-05-27: lock the popup to the per-frame computed
            // outer dimensions. min == max prevents the flex layout
            // from shrinking on short content or growing on long
            // lines (the prior `max_w(px(900))` with no `min_w`
            // caused the popup width to visibly jump when a long
            // line scrolled into view).
            div()
                .flex()
                .flex_col()
                .min_w(px(popup_w_px))
                .max_w(px(popup_w_px))
                .min_h(px(popup_h_px))
                .max_h(px(popup_h_px))
                .overflow_hidden()
                .p_4()
                .bg(rgb(theme.popup_background))
                .text_color(rgb(theme.foreground))
                .border_2()
                .border_color(border_color)
                .child(
                    // Header: a BOLD, larger (`POPUP_TITLE_SCALE`) title in
                    // the accent colour + a dim hint, on one baseline-aligned
                    // row. No `───` separator — the title styling + the
                    // `.pb_2()` gap separate it from the body. The title
                    // row's height is locked to `estimated_row_px *
                    // POPUP_TITLE_SCALE` (the larger font's line height),
                    // exactly what `popup_chrome_v_px` reserves, so the body
                    // geometry stays precise.
                    div()
                        .flex()
                        .flex_row()
                        .pb_2()
                        .child(
                            div()
                                .h(px(estimated_row_px * POPUP_TITLE_SCALE))
                                .flex_shrink_0()
                                .text_size(px(font_size_px * POPUP_TITLE_SCALE))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(rgb(theme.popup_title))
                                .child(format!(" {title} ")),
                        )
                        .child(
                            // Push the smaller hint DOWN by the title-vs-hint
                            // height difference (`row_px * (scale - 1)`) so
                            // its bottom lines up with the title's bottom
                            // rather than floating up at the top. (gpui's flex
                            // `items_end`/`justify_end` didn't land the text
                            // where its bottom meets the title; an explicit
                            // top offset is deterministic.)
                            div()
                                .flex_shrink_0()
                                .pt(px(estimated_row_px * (POPUP_TITLE_SCALE - 1.0)))
                                .text_color(rgb(theme.popup_hint))
                                .child(header_hint),
                        ),
                )
                .child(
                    // PU.2: body height locked to `popup_inner_rows ×
                    // row_px` so flex can't oversize the body; the
                    // `EditorElement` flex-grows to fill it and paints
                    // exactly `viewport_height` (= `popup_inner_rows`)
                    // display rows from the synthetic POPUP matrix.
                    div()
                        .flex()
                        .flex_col()
                        .min_h(px(popup_body_h_px))
                        .max_h(px(popup_body_h_px))
                        .overflow_hidden()
                        .opacity(body_opacity)
                        .child(editor_element.into_any_element()),
                )
        };
        // Suppress the floating popup when help lives in a real pane
        // (active-pane or split). `popup_buffer` is set even for in-pane help
        // (host `activate_help_in_pane` mirrors it), so without this gate the
        // split / active pane AND a floating popup both paint — the reported
        // "shows both popup and split pane" GPUI symptom. The TUI gates its
        // overlay identically (`render.rs` `active_pane_kind != Help`), and
        // this renderer already gates popup SIZING on the same `in_pane_help`
        // condition above; this brings the PAINT site into line so the two
        // cannot disagree (sizing off + paint on is exactly the empty-box
        // symptom).
        let in_pane_help = matches!(
            self.app.render_state.load().panes.tree.active().buffer,
            lattice_core::BufferKind::Help
        );
        let popup_overlay: Option<gpui::Div> =
            popup_sub.buffer_id.filter(|_| !in_pane_help).map(|id| {
                build_overlay(
                    &popup_sub,
                    id,
                    lattice_core::ui::pane::PaneId::POPUP,
                    popup_w_px,
                    popup_h_px,
                    popup_inner_rows,
                    popup_body_h_px,
                    self.app.ad().popup_focused,
                )
            });
        // The band is advisory and never takes focus — `popup_focused` names
        // the popup slot, so passing it here would draw a focused border
        // around a hint nobody is in.
        //
        // A band whose buffer is not in the registry paints NOTHING, as the
        // TUI's `band_row_count` decides. `dims_of` sizes a missing buffer
        // as one row, so this used to draw an empty strip over the modeline
        // and the `:` line whenever the slot named a dead buffer.
        let band_overlay: Option<gpui::Div> = band_sub
            .buffer_id
            .filter(|id| popup_rs.buffers.registry.document_handle(*id).is_some())
            .map(|id| {
                build_overlay(
                    &band_sub,
                    id,
                    lattice_core::ui::pane::PaneId::MINIBUFFER_BAND,
                    band_w_px,
                    band_h_px,
                    band_inner_rows,
                    band_body_h_px,
                    false,
                )
            });

        // Issue #29 (2026-05-22): tabline strip. Visibility is
        // resolved by the publisher's `build_tabs_render_state`
        // based on `tabline.show` × tabs.len(). When visible,
        // the strip sits ABOVE document_area; the row's vertical
        // cost is accounted for in `collect_pane_geometries`
        // via `tabline_h_px`.
        let tabs_rs = self.app.render_state.load().tabs.clone();
        let tabline_element = if tabs_rs.visible {
            let mut row = div()
                .flex()
                .flex_row()
                .bg(rgb(theme.status_background))
                .text_color(rgb(theme.status_foreground));
            for (idx, item) in tabs_rs.items.iter().enumerate() {
                let label = item.tabline_text(idx);
                // Slice 3 (2026-05-22): mouse click → switch
                // tab. The click handler dispatches
                // `Action::GoToTab(idx + 1)` so the same
                // semantic path used by `{N}gt` flows through
                // the host's `do_goto_tab`. Per-cell click
                // listener — no global tabline event-routing
                // needed.
                let target_n = (idx + 1) as u32;
                let mut cell = if idx == tabs_rs.active {
                    div()
                        .bg(rgb(theme.cursor_background))
                        .text_color(rgb(theme.cursor_foreground))
                } else {
                    div()
                };
                cell = cell.child(label).on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _event, _window, cx| {
                        this.app
                            .dispatch_action(lattice_host::action::Action::GoToTab(target_n));
                        cx.notify();
                    }),
                );
                row = row.child(cell);
            }
            Some(row)
        } else {
            None
        };

        // When the picker is open in minibuffer mode it carries its OWN
        // prompt row (built into `picker_minibuffer` below). The picker
        // prompt must claim the bottom slot — exactly as the TUI peer's
        // `draw_picker_prompt` draws into the cmdline row instead of
        // `draw_command_or_echo`. Rendering the global cmdline/echo row
        // *and* the picker's prompt would leave an empty cmdline row
        // wedged between the modeline and the picker prompt (the GPUI gap
        // this fixes). cmdline-completion is unaffected: it has no prompt
        // of its own (the `:cmd` bottom row IS its prompt), so the bottom
        // row stays for that path.
        let render_global_bottom_row =
            global_bottom_row_visible(picker_use_minibuffer, picker_substate.state.is_some());

        let mut root = div()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_drop(cx.listener(Self::on_files_dropped))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground))
            .text_sm()
            .font_family(theme.font_family.clone());
        if let Some(tabline) = tabline_element {
            root = root.child(tabline);
        }
        root = root.child(document_area);
        if render_global_bottom_row {
            root = root.child({
                // MB.2: the expanded tier-2 band draws each line of the
                // multi-line command line as its own row (flex-col), so the
                // bottom row grows in place and pushes the panes + their
                // mode-lines up (GPUI peer of the TUI band).
                // Level-coloured echo (errors red + bold, warnings
                // yellow) to match the TUI echo line; cmdline / search /
                // Info fall through to the default status foreground.
                // GD.5b: a minibuffer row shows WHERE you are typing. The
                // caret is the focused editing buffer's cursor (`ad.cursor`,
                // the `*command-line*` / `*prompt-line*` buffer), drawn as a
                // bar between the text before and after it. The window drew
                // the text and no caret at all.
                let ad_row = self.app.ad();
                let caret_color = theme.status_foreground;
                let dim_fg = lattice_host::ui::theme::resolve_syntax_style(
                    &resolved_theme,
                    &theme_ids,
                    lattice_cells::style::Style::Comment,
                )
                .fg
                .map(|c| c.to_rgb_u32(0x006c_7086))
                .unwrap_or(0x006c_7086);
                let error_fg = lattice_host::ui::theme::resolve_syntax_style(
                    &resolved_theme,
                    &theme_ids,
                    lattice_cells::style::Style::DiagnosticError,
                )
                .fg
                .map(|c| c.to_rgb_u32(0x00f3_8ba8))
                .unwrap_or(0x00f3_8ba8);
                // The `:` line's decoration spans (byte ranges into its
                // first line) in theme colours. Used by the one-row line
                // and by the first row of the expanded band.
                let cmdline_spans: Vec<(std::ops::Range<usize>, u32)> = {
                    let default_fg = theme.status_foreground;
                    modeline
                        .cmdline_decorations
                        .as_ref()
                        .map(|d| {
                            d.spans
                                .iter()
                                .map(|sp| {
                                    let fg = lattice_host::ui::theme::resolve_syntax_style(
                                        &resolved_theme,
                                        &theme_ids,
                                        sp.style,
                                    )
                                    .fg
                                    .map(|c| c.to_rgb_u32(default_fg))
                                    .unwrap_or(default_fg);
                                    (sp.range.clone(), fg)
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let mut msg = if modeline.cmdline_expanded {
                    // MB.2 band: one row per line; the prompt character is
                    // on the first, and the caret on the cursor's line.
                    // GD.5c: the first line is coloured by the decoration
                    // spans, as the terminal's band is; they describe the
                    // command and its arguments, which are on that line.
                    let mut col = div().flex().flex_col();
                    for (i, line) in bottom_row.split('\n').enumerate() {
                        let (prefix, typed) = if i == 0 {
                            let mut chars = line.chars();
                            let p = chars.next().map(String::from).unwrap_or_default();
                            (p, chars.as_str().to_string())
                        } else {
                            (String::new(), line.to_string())
                        };
                        let caret = (ad_row.cursor.line as usize == i).then(|| {
                            lattice_host::cmdline_row::caret_byte(
                                &typed,
                                ad_row.cursor.byte as usize,
                            )
                        });
                        let segments = if i == 0 {
                            decorated_segments(&typed, &cmdline_spans)
                        } else {
                            vec![(typed, None)]
                        };
                        col = col.child(typed_row(prefix, segments, caret, caret_color));
                    }
                    col
                } else if matches!(modal, lattice_grammar::ModalState::Command) {
                    // MB.4: colour the `:` line per the published decoration
                    // spans (byte ranges into `cmdline_text`; the `:` prompt
                    // is separate), then the trailing hints the host decides
                    // (`cmdline_row::trailing_hints`) — the same ones the
                    // terminal shows.
                    let line: &str = modeline.cmdline_text.as_ref();
                    let deco = modeline.cmdline_decorations.as_ref();
                    let caret =
                        lattice_host::cmdline_row::caret_byte(line, ad_row.cursor.byte as usize);
                    let mut row = typed_row(
                        ":".to_string(),
                        decorated_segments(line, &cmdline_spans),
                        Some(caret),
                        caret_color,
                    );
                    let completion = self.app.render_state.load().completion.clone();
                    for hint in lattice_host::cmdline_row::trailing_hints(
                        modeline.cmdline_more_lines,
                        modeline.auto_submit_hint,
                        ad_row.chord_capture,
                        completion
                            .state
                            .as_deref()
                            .map(|s| (s.selected, s.candidates.len())),
                        deco,
                    ) {
                        use lattice_host::cmdline_row::HintKind;
                        let fg = match hint.kind {
                            HintKind::Error => error_fg,
                            HintKind::Cue | HintKind::Count | HintKind::Param | HintKind::More => {
                                dim_fg
                            }
                        };
                        row = row.child(div().text_color(rgb(fg)).child(hint.text));
                    }
                    row
                } else if let lattice_grammar::ModalState::Search(dir) = modal {
                    // The search line is typed at its end.
                    let prefix = match dir {
                        lattice_grammar::SearchDirection::Forward => "/",
                        lattice_grammar::SearchDirection::Backward => "?",
                    };
                    let pattern = modeline.search_pattern.as_deref().unwrap_or("").to_string();
                    let caret = pattern.len();
                    typed_row(
                        prefix.to_string(),
                        vec![(pattern, None)],
                        Some(caret),
                        caret_color,
                    )
                } else if matches!(modal, lattice_grammar::ModalState::Prompt) {
                    // MG.51: the label is the echo, the typed text the
                    // `*prompt-line*` buffer.
                    let label = messages
                        .last
                        .as_deref()
                        .map(|m| m.text.clone())
                        .unwrap_or_default();
                    let typed = modeline.prompt_text.to_string();
                    let caret =
                        lattice_host::cmdline_row::caret_byte(&typed, ad_row.cursor.byte as usize);
                    let mut row = typed_row(label, vec![(typed, None)], Some(caret), caret_color);
                    // A prompt that completes shows the `:` line's `(n/m)`.
                    let completion = self.app.render_state.load().completion.clone();
                    for hint in lattice_host::cmdline_row::trailing_hints(
                        0,
                        false,
                        false,
                        completion
                            .state
                            .as_deref()
                            .map(|s| (s.selected, s.candidates.len())),
                        None,
                    ) {
                        row = row.child(div().text_color(rgb(dim_fg)).child(hint.text));
                    }
                    row
                } else {
                    div().child(bottom_row)
                };
                match bottom_echo_level {
                    Some(lattice_host::action::EchoLevel::Error) => {
                        let fg = resolved_theme
                            .get(theme_ids.diagnostic_error)
                            .fg
                            .map(|c| c.to_rgb_u32(0x00f3_8ba8))
                            .unwrap_or(0x00f3_8ba8);
                        msg = msg.text_color(rgb(fg)).font_weight(gpui::FontWeight::BOLD);
                    }
                    Some(lattice_host::action::EchoLevel::Warn) => {
                        let fg = resolved_theme
                            .get(theme_ids.diagnostic_warning)
                            .fg
                            .map(|c| c.to_rgb_u32(0x00f9_e2af))
                            .unwrap_or(0x00f9_e2af);
                        msg = msg.text_color(rgb(fg));
                    }
                    _ => {}
                }
                let mut row = div()
                    .bg(rgb(theme.status_background))
                    .text_color(rgb(theme.status_foreground))
                    .px_2()
                    .py_1()
                    .flex()
                    .flex_row()
                    .child(msg);
                // MB.2e: honor `command-line.expand-height` — reserve at
                // least that many rows for the expanded band (peer of the
                // TUI's fixed band), so a short command still opens the
                // configured height and the panes above flex-shrink up. A
                // longer command grows past it (content-driven), matching
                // the TUI band scrolling within its reserved region.
                if modeline.cmdline_expanded {
                    let band_rows = modeline
                        .cmdline_expand_height
                        .rows(total_rows.max(1) as u16);
                    row = row
                        .min_h(px(band_rows as f32 * estimated_row_px))
                        .flex_shrink_0();
                }
                if bottom_is_minibuffer {
                    row.child(
                        div()
                            .border_l_2()
                            .border_color(rgb(theme.cursor_background))
                            .child(" "),
                    )
                } else {
                    row
                }
            });
        }

        if let Some(strip) = picker_minibuffer {
            root = root.child(strip);
        }
        if let Some(strip) = transient_minibuffer {
            root = root.child(strip);
        }
        // Slice 3c.gpui-cmdline-completion: minibuffer strip + overlay.
        // Mutually exclusive with the picker (the picker doesn't
        // activate while typing in `:`).
        if let Some(strip) = cmdline_completion_minibuffer {
            root = root.child(strip);
        }

        // NOTIF.1c: built from the SAME `RenderState` field the TUI
        // reads, so the two peers cannot disagree about what is up.
        let notifications_overlay: Option<gpui::Div> = {
            let n = &render_state.notifications;
            if n.visible.is_empty() {
                None
            } else {
                let mut stack = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(theme.background))
                    .border_1()
                    .border_color(rgb(theme.cursor_background));
                // Read once per frame, and only while something is up —
                // an idle corner costs no option lookup.
                let nerd_fonts = render_state
                    .options
                    .config
                    .get_typed::<lattice_host::ui::theme_options::UiNerdFonts>()
                    .map(|v| *v)
                    .unwrap_or(false);
                for item in &n.visible {
                    stack = stack.child(notification_row(item, &theme, nerd_fonts));
                }
                if n.queued > 0 {
                    // Named rather than dropped: a burst that silently
                    // discarded its tail would be the invisible-work
                    // bug again.
                    stack = stack.child(
                        div()
                            .text_color(rgb(theme.foreground))
                            .child(format!("+{} more", n.queued)),
                    );
                }
                Some(stack)
            }
        };

        if let Some(overlay) = transient_overlay.or(picker_overlay) {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(overlay),
            );
        }
        if let Some(overlay) = cmdline_completion_overlay {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(overlay),
            );
        }
        // The caret's cell, for the composition overlay and for the
        // platform's candidate window. On the `:` line and in a search the
        // caret is on the bottom row, whose column this does not track;
        // the row's left edge is close enough to place a candidate list.
        {
            let ad = self.app.ad();
            let pane_pad = rem * 0.75;
            let on_bottom_row = matches!(
                ad.modal,
                lattice_grammar::ModalState::Command
                    | lattice_grammar::ModalState::Search(_)
                    | lattice_grammar::ModalState::Prompt
            );
            let (top, left) = if on_bottom_row {
                (
                    f32::from(viewport_px.height) - estimated_row_px - pane_pad,
                    pane_pad,
                )
            } else {
                text_cell_px(
                    self.text_origin.get(),
                    (pane_pad, tabline_h_px + pane_pad),
                    ad.cursor.byte.saturating_sub(ad.leftcol),
                    ad.cursor.line.saturating_sub(ad.scroll),
                    glyph_advance_px,
                    estimated_row_px,
                )
            };
            self.caret_px = Some((top, left, estimated_row_px, glyph_advance_px));
            // A terminal draws its own, at its program's cursor.
            let in_terminal = ad.terminal_insert_active && !ad.picker_open;
            if self.composition.is_active() && !in_terminal {
                root = root.child(
                    composition_preview(
                        self.composition.marked(),
                        (top, left),
                        estimated_row_px,
                        &theme,
                    )
                    .text_size(px(font_size_px)),
                );
            }
        }
        // Register this view as the window's text input for the frame.
        // `handle_input` must be called during paint, which is what the
        // canvas is for; it draws nothing and takes no mouse events.
        //
        // Wherever keys are left to the platform this must be registered
        // too, or the text they type is lost.
        if crate::text_input::Composer::CURRENT != crate::text_input::Composer::None {
            let focus = self.focus_handle.clone();
            let view = cx.entity();
            root = root.child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        window.handle_input(
                            &focus,
                            gpui::ElementInputHandler::new(bounds, view),
                            cx,
                        );
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        // GD.5a: the candidate popup sits at the text it completes, not in a
        // corner of the window. Anchored to the completion's ANCHOR (where the
        // replaced text starts), not the live cursor, so the box does not
        // slide right with every character typed. Same placement rule as the
        // hover popup: below the row, above when it does not fit, kept inside
        // the window.
        //
        // The popup's size is not known until layout, so it is estimated:
        // the candidate rows it shows plus its two footer lines and padding,
        // at its maximum width. An over-estimate only flips it above a row or
        // pulls it left a little early.
        let completion_origin: Option<(f32, f32)> = insert_completion
            .as_deref()
            .filter(|ic| !ic.rendered.is_empty())
            .map(|ic| {
                let ad = self.app.ad();
                let pane_pad = rem * 0.75;
                // GD.5c: from where the pane's text was last painted, so
                // the gutter and a split pane's offset are included.
                let (row_top, cell_left) = text_cell_px(
                    self.text_origin.get(),
                    (pane_pad, tabline_h_px + pane_pad),
                    ic.anchor.byte.saturating_sub(ad.leftcol),
                    ic.anchor.line.saturating_sub(ad.scroll),
                    glyph_advance_px,
                    estimated_row_px,
                );
                let rows = ic.rendered.len().min(COMPLETION_MAX_VISIBLE) as f32;
                let height = (rows + 2.0) * estimated_row_px + rem * 1.5;
                anchored_popup_origin(
                    row_top,
                    estimated_row_px,
                    cell_left,
                    (COMPLETION_W_PX, height),
                    (f32::from(viewport_px.width), f32::from(viewport_px.height)),
                )
            });
        if let (Some(overlay), Some((top_px, left_px))) = (completion_overlay, completion_origin) {
            root = root.child(
                div()
                    .absolute()
                    .top(px(top_px))
                    .left(px(left_px))
                    .child(overlay),
            );
        }
        // NOTIF.1c: the notification stack, bottom-right, attached LAST
        // so nothing can cover it — a notification hidden exactly when
        // the user is busy is the case it exists for. Peer of the TUI's
        // `draw_notifications`; §5.9.9's corner and ordering.
        if let Some(stack) = notifications_overlay {
            // `bottom_8` clears the status row the same way the TUI
            // peer reserves one — the modeline is how you stay oriented
            // while a transient notification is up, so it must never be
            // occluded.
            root = root.child(div().absolute().bottom_8().right_4().child(stack));
        }
        // PU.5d / GD.5a: the docs popup beside the candidate popup, level
        // with it — to its right when there is room, otherwise to its left.
        if let (Some(overlay), Some((top_px, left_px))) =
            (completion_docs_overlay, completion_origin)
        {
            let docs_left = side_panel_left(
                left_px,
                COMPLETION_W_PX,
                COMPLETION_DOCS_W_PX,
                8.0,
                f32::from(viewport_px.width),
            );
            root = root.child(
                div()
                    .absolute()
                    .top(px(top_px))
                    .left(px(docs_left))
                    .child(overlay),
            );
        }
        // WK.13: the band first, so a popup the user is reading is painted
        // OVER the hint rather than under it. It is bottom-anchored and
        // full-width, the same arm `MinibufferBand` takes below.
        if let Some(overlay) = band_overlay {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .child(overlay),
            );
        }
        if let Some(overlay) = popup_overlay {
            // Issue #18 (2026-05-22): respect
            // `popup_substate.placement` — the host already publishes
            // Centered vs CursorAnchored per-popup (hover/sigHelp
            // use CursorAnchored; `:describe-*` / `:lsp-status`
            // etc. use Centered). The old code unconditionally
            // centered every popup, which broke hover (`K`) UX:
            // the docs appeared in the middle of the screen
            // instead of next to the symbol under the cursor.
            //
            // For CursorAnchored: compute pixel position from the
            // cursor's (line - scroll, byte) screen coordinates +
            // the pane's `.p_3()` padding. Uses the same
            // `glyph_advance_px` measured above so popup x aligns
            // with the character columns EditorElement paints.
            let placement = popup_substate.placement;
            use lattice_core::ui::popup::PopupPlacement;
            root = match placement {
                // WK.5: flush to the bottom edge, full width. Bottom-anchored
                // full-width is what emacs `which-key` and `which-key.nvim`
                // both do; the TUI's `position_help_popup` branch is the peer
                // of this arm.
                PopupPlacement::MinibufferBand => root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .justify_end()
                        .child(overlay),
                ),
                PopupPlacement::Centered => root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .justify_center()
                        .items_center()
                        .child(overlay),
                ),
                PopupPlacement::CursorAnchored => {
                    // 2026-05-22 popup-anchor: use the cursor
                    // SNAPSHOT captured at popup-open time
                    // (`popup_substate.anchor`) instead of the
                    // live `ad.cursor`. Otherwise the popup
                    // follows cursor motions (regression
                    // reported in third triage round). Fall
                    // back to `ad.cursor` defensively for the
                    // pre-anchor-field state (None when boot is
                    // still mid-publish).
                    let ad = self.app.ad();
                    let anchor = popup_substate.anchor.unwrap_or(ad.cursor);
                    // Use doc_scroll_at_anchor (fixed at popup-open time)
                    // rather than ad.scroll: in State B, ad.scroll is the
                    // POPUP's scroll, causing a frame-jump on second K.
                    let cursor_screen_row = anchor
                        .line
                        .saturating_sub(popup_substate.doc_scroll_at_anchor);
                    // 2026-05-27: the popup is positioned relative
                    // to the WINDOW (root container's top-left),
                    // not relative to the document area. Account
                    // for everything between the window top and
                    // the first painted document row: the tabline
                    // (when visible) and the pane's `.p_3()` top
                    // padding. The horizontal anchor uses the
                    // pane's left padding only.
                    let pane_pad_v = rem * 0.75;
                    let pane_pad_h = rem * 0.75;
                    // GD.5c: the pane's painted text origin when there is
                    // one (it carries the gutter and a split's offset);
                    // the single-pane estimate otherwise.
                    let (cursor_row_top, cursor_left) = text_cell_px(
                        self.text_origin.get(),
                        (pane_pad_h, tabline_h_px + pane_pad_v),
                        anchor.byte.saturating_sub(ad.leftcol),
                        cursor_screen_row,
                        glyph_advance_px,
                        estimated_row_px,
                    );
                    let (top_px, left_px) = anchored_popup_origin(
                        cursor_row_top,
                        estimated_row_px,
                        cursor_left,
                        (popup_w_px, popup_h_px),
                        (f32::from(viewport_px.width), f32::from(viewport_px.height)),
                    );
                    root.child(
                        div()
                            .absolute()
                            .top(px(top_px))
                            .left(px(left_px))
                            .child(overlay),
                    )
                }
            };
        }
        // Phase 5.8.AF.5 / Slice 3c.atomic.L: per-frame budget log.
        // `after_paint` was captured immediately after
        // `paint_pane_tree` returned; the remaining work (overlay
        // assembly + return) is folded into the `tail_us` bucket.
        //
        // Perf plan A.4: the timing captures + the `tracing::debug!`
        // emission are gated behind the `profile-frames` cargo
        // feature so default release builds skip both the
        // `clock_gettime` syscalls and the format machinery. Build
        // with `--features profile-frames` and
        // `RUST_LOG=lattice_gpui::perf=debug` when capturing a trace.
        #[cfg(feature = "profile-frames")]
        {
            let frame_us = frame_start.elapsed().as_micros() as u64;
            tracing::debug!(
                target: "lattice_gpui::perf",
                frame_us,
                viewport_us = (after_viewport - frame_start).as_micros() as u64,
                ensure_us = (after_ensure - after_viewport).as_micros() as u64,
                highlights_us = (after_highlights - after_ensure).as_micros() as u64,
                tick_us = (after_tick - after_highlights).as_micros() as u64,
                paint_us = (after_paint - after_tick).as_micros() as u64,
                tail_us = (frame_start.elapsed() - (after_paint - frame_start)).as_micros() as u64,
                "frame budget"
            );
        }
        root
    }
}

/// Open a GPUI window backed by [`EditorView`] and drive the
/// event loop until the editor signals quit. Synchronous —
/// blocks the calling thread for the lifetime of the window
/// (same shape as [`lattice_ui_tui::run`] for symmetry).
///
/// Phase 5.9: the body of `fn main` from the old `lattice-gpui`
/// binary, lifted into the lib so `lattice-cli` can route
/// `lattice --gpu <file>` through this single entry. The
/// `lattice-gpui` binary keeps a thin shim that calls this.
pub fn run(document: Document, startup_lesson: Option<Option<u32>>) -> Result<()> {
    let open_requests = std::sync::Arc::new(OpenRequests::default());
    let application = Application::new();
    // Must be registered before `run`: macOS delivers the file a launch was
    // for ("Open With", `open -a Lattice notes.md`) during startup.
    {
        let open_requests = open_requests.clone();
        application.on_open_urls(move |urls| open_requests.push_urls(urls));
    }
    application.run(move |cx| {
        // Resolve `ui.window.*` before open_window. The editor boots inside the
        // builder closure below (too late for WindowOptions), so parse the default
        // config paths into a throwaway registry now. Both are registered scalar
        // options, so no structural prefixes are needed.
        let (decorations, start_maximized) = {
            let reg = lattice_config::ConfigRegistry::new();
            reg.init_from_linkme();
            let root = lattice_core::project::root_from_cwd();
            let _ = lattice_config::load_default_paths(&reg, root.as_deref(), &[]);
            let decorations = reg
                .get_typed::<lattice_config::WindowDecorationsOption>()
                .map(|v| *v)
                .unwrap_or_default();
            let start_maximized = reg
                .get_typed::<lattice_config::StartMaximized>()
                .map(|v| *v)
                .unwrap_or(false);
            (decorations, start_maximized)
        };
        let (titlebar, window_decorations) = crate::window_chrome::window_chrome(decorations);
        let default_bounds = Bounds::centered(None, size(px(720.0), px(480.0)), cx);
        // ui.window.start-maximized: the maximize strategy depends on whether the
        // window is resizable, which depends on `decorations`.
        //
        // - Decorated (`full`) windows ARE resizable, so GPUI's
        //   `WindowBounds::Maximized` (macOS zoom / X11 maximized state / Windows
        //   SW_MAXIMIZE) works — GPUI applies it during window construction.
        // - Borderless (`none`) windows are NON-resizable on macOS: `titlebar:
        //   None` drops `NSResizableWindowMask`, so `zoom()` is a no-op AND even
        //   AX tools (Raycast/yabai) get their `setFrame` rejected. We therefore
        //   cannot rely on a maximize/zoom action; instead we open the window
        //   already sized to the full display, since the creation-time frame is
        //   honored regardless of later resizability. (On Linux/Windows borderless
        //   windows stay resizable, but opening at display size fills the screen
        //   there too, so this branch is correct cross-platform.)
        let window_bounds = if start_maximized {
            if decorations.is_borderless() {
                let full = cx
                    .primary_display()
                    .map(|d| d.bounds())
                    .unwrap_or(default_bounds);
                WindowBounds::Windowed(full)
            } else {
                WindowBounds::Maximized(default_bounds)
            }
        } else {
            WindowBounds::Windowed(default_bounds)
        };
        let window = cx.open_window(
            WindowOptions {
                window_bounds: Some(window_bounds),
                titlebar,
                // XDG app-id for Linux desktop environments (Wayland /
                // X11) so the window groups correctly with any .desktop
                // launcher that references "com.lattice-editor.lattice".
                app_id: Some("com.lattice-editor.lattice".to_string()),
                window_decorations,
                ..Default::default()
            },
            move |_window, cx| {
                cx.new(|cx| EditorView::new(document, startup_lesson, open_requests, cx))
            },
        );
        let window = match window {
            Ok(w) => w,
            Err(e) => {
                tracing::error!(error = ?e, "lattice-gpui: failed to open editor window");
                return;
            }
        };
        // Focus + activation has to run AFTER `open_window`
        // returns -- calling `window.focus(...)` from inside the
        // builder closure runs before gpui has fully initialised
        // the window's focus tree, and the focus call is silently
        // dropped. The `window.update(cx, ...)` re-entry hands
        // back a real window context where focus actually sticks
        // (this is the pattern gpui's own `examples/input.rs`
        // uses).
        // Quit, from the keyboard and the menu. Both go through the editor's
        // own guard; neither closes anything if a buffer is unsaved.
        cx.on_action(move |_: &Quit, cx| {
            let may_quit = window
                .update(cx, |view, _window, cx| view.request_close(cx))
                .unwrap_or(true);
            if may_quit {
                cx.quit();
            }
        });
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        // GD.8c: the Edit menu. Each item is the vim command it names
        // (`crate::edit_menu_actions`), run through the editor's own
        // dispatch.
        fn on_edit<A: gpui::Action>(
            cx: &mut App,
            window: gpui::WindowHandle<EditorView>,
            item: crate::EditMenuItem,
        ) {
            cx.on_action(move |_: &A, cx| {
                let _ = window.update(cx, |view, _window, cx| {
                    view.app.edit_menu(item);
                    view.refresh_title();
                    cx.notify();
                });
            });
        }
        on_edit::<EditUndo>(cx, window, crate::EditMenuItem::Undo);
        on_edit::<EditRedo>(cx, window, crate::EditMenuItem::Redo);
        on_edit::<EditCut>(cx, window, crate::EditMenuItem::Cut);
        on_edit::<EditCopy>(cx, window, crate::EditMenuItem::Copy);
        on_edit::<EditPaste>(cx, window, crate::EditMenuItem::Paste);
        // The Cmd shortcuts are bound on macOS only: elsewhere the
        // platform key is Super, there is no menu bar to advertise them,
        // and a user's `<D-…>` bindings should reach the editor.
        if cfg!(target_os = "macos") {
            cx.bind_keys([
                KeyBinding::new("cmd-z", EditUndo, None),
                KeyBinding::new("cmd-shift-z", EditRedo, None),
                KeyBinding::new("cmd-x", EditCut, None),
                KeyBinding::new("cmd-c", EditCopy, None),
                KeyBinding::new("cmd-v", EditPaste, None),
            ]);
        }
        cx.set_menus(vec![
            Menu {
                name: "Lattice".into(),
                items: vec![MenuItem::action("Quit Lattice", Quit)],
            },
            Menu {
                name: "Edit".into(),
                items: vec![
                    MenuItem::action("Undo", EditUndo),
                    MenuItem::action("Redo", EditRedo),
                    MenuItem::separator(),
                    MenuItem::action("Cut", EditCut),
                    MenuItem::action("Copy", EditCopy),
                    MenuItem::action("Paste", EditPaste),
                ],
            },
        ]);
        // One window: when it is gone, so is the application. Without this
        // macOS keeps a windowless process alive in the Dock.
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let focus_result = window.update(cx, |view, window, cx| {
            // The close button asks the editor first.
            let this = cx.entity().downgrade();
            window.on_window_should_close(cx, move |_window, cx| {
                this.update(cx, |view, cx| view.request_close(cx))
                    .unwrap_or(true)
            });
            window.focus(&view.focus_handle.clone());
            cx.activate(true);
            // ui.window.decorations = transparent: hide the traffic-light buttons
            // now that the window exists. `setHidden:` (inside hide_traffic_lights)
            // keeps their Accessibility geometry intact, so Raycast/yabai can still
            // drive the window — unlike moving them off-screen. No-op off macOS.
            if matches!(decorations, lattice_config::Decorations::Transparent) {
                crate::window_chrome::hide_traffic_lights(window);
            }
        });
        if let Err(e) = focus_result {
            tracing::error!(error = ?e, "lattice-gpui: failed to focus editor window");
        }
    });
    Ok(())
}

/// Open a [`Document`] from `path`, with friendly error
/// context. Available for callers that want to pre-open a
/// document before handing it to [`run`].
pub fn document_from_path(path: &std::path::Path) -> Result<Document> {
    Document::open(path).with_context(|| format!("opening {}", path.display()))
}

// 5.8.N: cursor-shape tests live host-side in
// `lattice_host::cursor_shape::tests`; the GPUI peer's local
// duplicates were removed. Window-side tests (popup focus, dispatch
// integration) still live in `crate::tests` at the lib's root.

/// PICK.1: build the GPUI transient overlay div tree — grouped
/// action menu with section headers, key+label rows, flag
/// indicators, and optional preview + footer.
/// Row budget for [`build_transient_gpui`]'s windowing — the TUI
/// peer derives its equivalent from the actual terminal area
/// (`draw_transient_overlay`'s `inner.height`); GPUI has no
/// comparably cheap "how many rows fit" query at this call site, so
/// this is a fixed, generous budget instead. What matters for
/// parity is that BOTH peers stop rendering once a bounded number of
/// rows is reached and window on the same selection — not that the
/// exact row count matches to the pixel.
const TRANSIENT_MAX_VISIBLE_ROWS_DEFAULT: usize = 20;

/// MG.41b: the transient row budget, from `ui.transient.max-rows` —
/// the SAME option the TUI peer reads, so the two renderers stay in
/// step when a user widens it.
///
/// GPUI still cannot measure "how many rows fit" cheaply at these call
/// sites (see the note above), so this remains a budget rather than a
/// derived height. What changed is that the budget is no longer a
/// private constant each peer picked independently — it was 24 here
/// and 10 in the TUI, which is exactly the divergence the
/// cross-renderer rule exists to prevent.
fn transient_max_rows_gpui(app: &GpuiApp) -> usize {
    app.options()
        .config
        .get_typed::<lattice_config::TransientMaxRows>()
        .map(|arc| *arc)
        .unwrap_or(TRANSIENT_MAX_VISIBLE_ROWS_DEFAULT as i64)
        .max(1) as usize
}

/// The scroll-windowed group/item rows a transient renders — the
/// ONE place that walks `spec.groups`, applies the offset
/// `TransientSpec::scroll_for` derives from `transient_selected`,
/// and stops at `TRANSIENT_MAX_VISIBLE_ROWS`. Deciding *where* these
/// rows go (a floating popup vs. a bottom strip) is `picker.display`'s
/// call, made once by the caller in `render()` — a transient's own
/// job stops at "what are the visible rows", so both
/// [`build_transient_gpui`] (popup) and
/// [`build_transient_minibuffer_gpui`] (minibuffer strip) call this
/// and differ only in the outer container they wrap it in. Before
/// this extraction each had its own copy of the windowing loop —
/// exactly the kind of duplication that let the minibuffer copy go
/// unwritten (and the scroll-respecting behavior go unimplemented in
/// GPUI entirely) in the first place.
/// The transient menu's colours, resolved from the theme.
///
/// The peer of the TUI's `TransientPalette`, and it exists for the same
/// reason. This used to borrow `popup_border` and `cursor_background`
/// for five different roles, which left **keys and flags the same
/// colour** and painted descriptions in the border tone — so a row read
/// as undifferentiated text where the TUI showed three columns. Naming
/// the roles lets one palette drive both peers and lets a theme retune
/// it.
#[derive(Clone, Copy)]
pub(crate) struct TransientPalette {
    title: u32,
    title_bold: bool,
    group: u32,
    group_bold: bool,
    key: u32,
    key_inactive: u32,
    description: u32,
    value: u32,
    border: u32,
}

impl TransientPalette {
    fn resolve(
        resolved: &lattice_host::ui::theme::ResolvedTheme,
        ids: &lattice_host::ui::theme::BuiltinElementIds,
        fallback_fg: u32,
    ) -> Self {
        let c = |id| {
            resolved
                .get(id)
                .fg
                .map(|c| c.to_rgb_u32(fallback_fg))
                .unwrap_or(fallback_fg)
        };
        let bold = |id| resolved.get(id).modifiers.bold;
        Self {
            title: c(ids.transient_title),
            title_bold: bold(ids.transient_title),
            group: c(ids.transient_group),
            group_bold: bold(ids.transient_group),
            key: c(ids.transient_key),
            key_inactive: c(ids.transient_key_inactive),
            description: c(ids.transient_description),
            value: c(ids.transient_value),
            border: c(ids.transient_border),
        }
    }
}

fn transient_rows_gpui(
    spec: &lattice_picker::TransientSpec,
    picker: &lattice_picker::Picker,
    palette: &TransientPalette,
    max_rows: usize,
) -> Vec<gpui::Div> {
    // Derived from the selection every frame rather than from a stored
    // offset — the shared `scroll_for` on `TransientSpec` also counts
    // the per-group header and separator, which both peers previously
    // did by hand and both got wrong the same way.
    let selected = picker.transient_selected;
    let scroll = spec.scroll_for(selected, max_rows);
    let mut ln: usize = 0;
    let mut rendered: usize = 0;
    let mut item_index: usize = 0;
    let mut rows: Vec<gpui::Div> = Vec::new();

    for group in &spec.groups {
        if ln >= scroll && rendered < max_rows {
            // `  ▸ ` — the TUI peer's indent. GPUI had no indent here
            // while its ITEMS carried `pl_4`, so the header sat left of
            // its own group instead of above it.
            let header = div()
                .text_color(rgb(palette.group))
                .child(format!("  ▸ {}", group.label));
            rows.push(if palette.group_bold {
                header.font_weight(gpui::FontWeight::BOLD)
            } else {
                header
            });
            rendered += 1;
        }
        ln += 1;

        for item in &group.items {
            let show = ln >= scroll && rendered < max_rows;
            let is_selected = item_index == selected;
            ln += 1;
            item_index += 1;
            if !show {
                continue;
            }
            rendered += 1;
            let key = format!("[{}]", item.key.join("/"));
            let flag = match &item.kind {
                lattice_picker::TransientItemKind::Flag { name, .. } => {
                    let v = picker
                        .transient_state
                        .get(name)
                        .and_then(|v| match v {
                            lattice_picker::TransientValue::Bool(b) => Some(*b),
                            _ => None,
                        })
                        .unwrap_or(false);
                    if v {
                        "[x]".to_string()
                    } else {
                        "[ ]".to_string()
                    }
                }
                // MG.43g: the TUI peer's variable rendering, in
                // lockstep. Three states — `…` (not read yet) is not
                // the same claim as `unset`.
                lattice_picker::TransientItemKind::Variable { key, value, .. } => {
                    let shown = match value.as_deref() {
                        None => "…".to_string(),
                        Some("") => "unset".to_string(),
                        Some(v) => v.to_string(),
                    };
                    format!("{key} = {shown}")
                }
                _ => String::new(),
            };
            // The same caret + bold-label marker the TUI peer paints —
            // a transient stays key-driven, so the marker says where
            // `<CR>` would land without competing with the key column.
            let marker = if is_selected { "❯ " } else { "  " };
            // ...and the same dimming for rows a part-typed multi-key
            // row has ruled out. Both peers, per the lockstep rule.
            let reachable =
                lattice_picker::TransientSpec::item_matches_prefix(item, &picker.transient_prefix);
            let key_color = if reachable {
                palette.key
            } else {
                palette.key_inactive
            };
            // `{:<20}` — the TUI peer's label column. It was `{:<16}`
            // here, so the description column started at a different
            // place in each renderer.
            let label = div().child(format!("{:<20}", item.label));
            let label = if is_selected {
                label.font_weight(gpui::FontWeight::BOLD)
            } else {
                label
            };
            let label = if reachable {
                label
            } else {
                // One tone for a ruled-out row, matching the TUI: it
                // should read as "not this one", not as a row whose key
                // merely changed colour.
                label.text_color(rgb(palette.key_inactive))
            };
            rows.push(
                div()
                    .flex()
                    .flex_row()
                    .pl_4()
                    .child(
                        div()
                            .text_color(rgb(key_color))
                            .child(format!("{marker}{:<6}", key)),
                    )
                    .child(label)
                    .child(
                        div()
                            .text_color(rgb(if reachable {
                                palette.description
                            } else {
                                palette.key_inactive
                            }))
                            .child(item.description.clone()),
                    )
                    .child(
                        div()
                            .text_color(rgb(palette.value))
                            .child(format!("  {}", flag)),
                    ),
            );
        }

        // Blank line between groups — windowed like any other row, or
        // scrolling drifts against the TUI peer, which counts it.
        if ln >= scroll && rendered < max_rows {
            rows.push(div().h_1());
            rendered += 1;
        }
        ln += 1;
    }
    rows
}

fn build_transient_gpui(
    spec: &lattice_picker::TransientSpec,
    picker: &lattice_picker::Picker,
    theme: &GpuiTheme,
    palette: &TransientPalette,
    max_rows: usize,
) -> gpui::Div {
    let mut container = div()
        .flex()
        .flex_col()
        .min_w(px(480.0))
        .max_w(px(960.0))
        .max_h(px(720.0))
        // Fold audit fix: every sibling popup in this file
        // (docs popup, picker overlay) clips its content —
        // this one didn't, so a transient with enough items
        // to exceed `max_h` bled past the bordered box onto
        // whatever was underneath instead of scrolling.
        .overflow_hidden()
        .p_4()
        .bg(rgb(theme.popup_background))
        .text_color(rgb(theme.foreground))
        .border_2()
        .border_color(rgb(palette.border));

    // Title. Was `popup_border` — the BORDER colour as heading text,
    // and not bold, so the title read as chrome rather than as the
    // name of the menu you just opened.
    let title = div()
        .text_color(rgb(palette.title))
        .pb_1()
        .child(format!(" {} ", spec.title));
    container = container.child(if palette.title_bold {
        title.font_weight(gpui::FontWeight::BOLD)
    } else {
        title
    });

    container = container.children(transient_rows_gpui(spec, picker, palette, max_rows));

    // Preview
    if let Some(ref preview_fn) = spec.preview {
        // A real 1px rule that spans the box, not `"─".repeat(60)`.
        // The container is flexibly sized (min 480px, max 960px), so a
        // fixed character count was either short of the edge or past
        // it, and never right at two different widths. The TUI peer
        // repeats to its OWN inner width, which it knows; here the
        // layout can do it.
        container = container.child(div().mt_2().h(px(1.0)).w_full().bg(rgb(palette.border)));
        let text = (preview_fn)(&picker.transient_state);
        container = container.child(
            div()
                .pt_1()
                .text_color(rgb(palette.description))
                .child(format!("  {}", text)),
        );
    }

    // Footer
    if let Some(ref footer) = spec.footer {
        container = container.child(
            div()
                .pt_1()
                .text_color(rgb(palette.description))
                .child(format!("  {}", footer)),
        );
    }

    container
}

/// Fold audit fix: minibuffer-mode rendering for a transient — a
/// title row (mirrors `draw_transient_minibuffer_prompt`/the regular
/// picker minibuffer's prompt row) followed by [`transient_rows_gpui`]'s
/// windowed group/item band, instead of [`build_transient_gpui`]'s
/// bordered floating popup. No preview or footer — the same omission
/// the regular picker's minibuffer strip makes (it never shows a
/// preview pane either); there's no room for them in a
/// claimed-layout-space strip the way there is in a popup box.
fn build_transient_minibuffer_gpui(
    spec: &lattice_picker::TransientSpec,
    picker: &lattice_picker::Picker,
    theme: &GpuiTheme,
    palette: &TransientPalette,
    max_rows: usize,
) -> gpui::Div {
    let title_row = div()
        .px_2()
        .bg(rgb(theme.background))
        .text_color(rgb(palette.title))
        .child(format!("{} ", spec.title));

    div().flex().flex_col().child(title_row).child(
        div()
            .px_2()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .children(transient_rows_gpui(spec, picker, palette, max_rows)),
    )
}

/// One background per visible row, for the element's full-row lane: a mode's
/// row tint where its row has one (read through the same
/// [`DisplayMatrix::row_tint_bg`](lattice_host::display_matrix::DisplayMatrix::row_tint_bg)
/// the TUI peer reads), otherwise the code-block tint on a code-block line.
/// The mode's wins because it is the more specific owner of the row.
fn row_tints(
    visible_lines: &[u32],
    mode_rows: Option<&lattice_host::display_matrix::DisplayMatrix>,
    code_block_lines: Option<&[u32]>,
    theme: &lattice_host::ui::theme::ResolvedTheme,
    code_block: lattice_host::ui::theme::ElementId,
) -> Vec<Option<u32>> {
    visible_lines
        .iter()
        .map(|&line| {
            mode_rows
                .and_then(|m| m.row_tint_bg(line, theme))
                .or_else(|| {
                    code_block_lines
                        .filter(|lines| lines.binary_search(&line).is_ok())
                        .and_then(|_| theme.get(code_block).bg)
                })
                .map(|c| c.to_rgb_u32(0))
        })
        .collect()
}

#[cfg(test)]
mod row_tint_tests {
    #![allow(clippy::unwrap_used)]
    use super::row_tints;
    use lattice_host::editor::Editor;
    use std::sync::Arc;

    /// Gives line 0 a row tint of `band`.
    #[derive(Debug)]
    struct FirstLine(lattice_host::ui::theme::ElementId);

    impl lattice_mode::StyleSource for FirstLine {
        fn styles(
            &self,
            _cx: &lattice_mode::StyleContext<'_>,
            lines: std::ops::Range<u32>,
        ) -> Vec<lattice_mode::LineStyle> {
            lines
                .filter(|&l| l == 0)
                .map(|line| lattice_mode::LineStyle {
                    line,
                    spans: Vec::new(),
                    row: Some(self.0),
                })
                .collect()
        }
    }

    /// The lane carries the mode's band on its row, the code-block tint on a
    /// code line without one, and the mode's over the code-block's where a
    /// row has both: the same rows the TUI peer tints, from the same rows.
    #[test]
    fn a_mode_band_takes_its_row_and_wins_over_the_code_block_tint() {
        let mut editor = Editor::boot(lattice_core::Document::from_text("you:\nfn x() {}\nhi\n"));
        editor.viewport_height = 10;
        // The theme ids are captured into the render state by a publish.
        editor.publish_render_state();
        let band = editor.render_state.load().theme_ids.search_current;
        let sources = editor
            .services
            .get::<lattice_mode::StyleSourcesHandle>()
            .unwrap();
        sources.set(
            editor.active_buffer_id(),
            lattice_mode::ModeId::new("test-mode"),
            Arc::new(FirstLine(band)),
        );
        editor.publish_render_state();
        lattice_host::cells_worker::recompute(&editor.render_state);
        let rs = editor.render_state.load_full();
        let pane = editor.pane_tree.active().id;
        let matrix = rs
            .cells
            .load()
            .display_matrix_for_pane(pane)
            .map(|c| c.load_full())
            .unwrap();
        let theme = &rs.resolved_theme;
        let rgb = |id| {
            theme
                .get(id)
                .bg
                .map(|c: lattice_host::ui::theme::Color| c.to_rgb_u32(0))
        };
        let code = rs.theme_ids.syntax_code_block;

        // Lines 0 and 1 are both code lines here, so line 0 has both tints.
        let lanes = row_tints(&[0, 1, 2], Some(&matrix), Some(&[0, 1]), theme, code);
        assert!(rgb(band).is_some(), "the band's element has a background");
        assert_ne!(rgb(band), rgb(code), "the two tints can be told apart");
        assert_eq!(lanes[0], rgb(band), "the band wins on its row");
        assert_eq!(lanes[1], rgb(code), "a code line without a band");
        assert_eq!(lanes[2], None, "neither");

        let without = row_tints(&[0], None, None, theme, code);
        assert_eq!(without, vec![None], "no rows, no band");
    }
}

#[cfg(test)]
mod popup_geometry_tests {
    use super::{
        default_ui_row_px, popup_band_dims_px, popup_body_h_px, popup_chrome_v_px,
        popup_inner_height_rows, surface_box_px,
    };

    /// WK.5: a `MinibufferBand` popup spans the viewport and sizes to its
    /// content — the GPUI peer of the TUI's bottom-edge anchor.
    #[test]
    fn pane_bottom_popup_spans_the_width_and_fits_its_rows() {
        let (rem, row_px) = (16.0_f32, 18.0_f32);
        let (w, h) = popup_band_dims_px(1200.0, 800.0, 6, rem, row_px);
        assert_eq!(w, 1200.0, "full viewport width");
        assert!(
            popup_inner_height_rows(h, rem, row_px) >= 6,
            "the box must hold the 6 rows the grid laid out"
        );
    }

    /// WK.13: each open surface is sized by its OWN rule, so a band and a
    /// popup in the same frame get different boxes.
    ///
    /// GPUI used to paint one surface per frame and size only that one; the
    /// other's matrix was never built, so it painted unstyled fallback text.
    /// With both boxes computed, the band still spans the viewport and the
    /// popup keeps its ratio box.
    #[test]
    fn a_band_and_a_popup_are_sized_by_their_own_rules() {
        use lattice_core::ui::popup::PopupPlacement;
        let (rem, row_px) = (16.0_f32, 18.0_f32);
        let (band_w, band_h) = surface_box_px(
            PopupPlacement::MinibufferBand,
            3,
            1200.0,
            800.0,
            rem,
            row_px,
        );
        let (popup_w, popup_h) =
            surface_box_px(PopupPlacement::Centered, 3, 1200.0, 800.0, rem, row_px);
        assert_eq!(band_w, 1200.0, "the band spans the viewport");
        assert!(
            popup_w < band_w,
            "the popup keeps its ratio box: {popup_w} vs {band_w}"
        );
        assert!(
            band_h < popup_h,
            "a three-row hint is shorter than a ratio-box popup: {band_h} vs {popup_h}"
        );
        // Every other placement is the popup box — a band is the one shape
        // that differs, and it differs by placement rather than by which slot
        // happens to be open.
        for placement in [PopupPlacement::Centered, PopupPlacement::CursorAnchored] {
            assert_eq!(
                surface_box_px(placement, 3, 1200.0, 800.0, rem, row_px),
                (popup_w, popup_h),
                "{placement:?} is sized as a popup"
            );
        }
    }

    /// …and never more than half the viewport, however many
    /// continuations a prefix has.
    #[test]
    fn pane_bottom_popup_is_capped_at_half_the_viewport() {
        let (rem, row_px) = (16.0_f32, 18.0_f32);
        let (_w, h) = popup_band_dims_px(1200.0, 800.0, 500, rem, row_px);
        assert!(
            h <= 400.0,
            "a hint that covers the buffer it describes has defeated itself: {h}"
        );
    }

    /// The popup body div must hold every inner row WITH slack, and never
    /// overflow the popup. Regression guard for the "last line partially
    /// behind on G" bug: flooring the body to `inner_rows × row_px` left
    /// zero slack, so the EditorElement's per-row pixel rounding pushed the
    /// last row past the locked body (clipped by `overflow_hidden`).
    #[test]
    fn popup_body_carries_row_rounding_slack_without_overflow() {
        let rem = 16.0;
        for &row_px in &[16.0_f32, 18.2, 20.0] {
            for &h in &[240.0_f32, 400.0, 600.0] {
                let rows = popup_inner_height_rows(h, rem, row_px);
                let body = popup_body_h_px(h, rem, row_px);
                // Holds every inner row...
                assert!(
                    body >= rows as f32 * row_px,
                    "body {body} must fit {rows} rows ({}) @ row_px={row_px} h={h}",
                    rows as f32 * row_px
                );
                // ...and never overflows the popup's outer height (body +
                // chrome ≤ popup height).
                assert!(
                    body + popup_chrome_v_px(rem, row_px) <= h + 0.01,
                    "body+chrome must fit popup h={h}"
                );
            }
        }
        // With a non-row-aligned height there is genuine slack (the floor
        // remainder) — what absorbs the EditorElement's rounding.
        let body = popup_body_h_px(600.0, rem, 18.0);
        let rows = popup_inner_height_rows(600.0, rem, 18.0);
        assert!(
            body > rows as f32 * 18.0,
            "expected rounding slack; re-flooring the body would regress the clip"
        );
    }

    /// Regression guard for the "last line behind the modeline" bug
    /// (independent of the tabline, GPUI-only): the modeline/status row
    /// and the global cmdline row resolve to GPUI's DEFAULT `TextStyle`
    /// line height (phi, the golden ratio ≈1.618×), not `EditorElement`'s
    /// own 1.3× content-row multiplier. A prior version of this file
    /// reused the 1.3× estimate for these UI rows, undercounting their
    /// real height and reserving too little chrome — the pane geometry
    /// computed one row too many, and the extra row was clipped by
    /// `overflow_hidden` right under the modeline. This pins the
    /// default-row measurement to the actual golden-ratio formula so a
    /// future edit can't silently reintroduce the 1.3× estimate here.
    #[test]
    fn default_ui_row_px_uses_golden_ratio_not_content_row_multiplier() {
        let rem = gpui::px(16.0);
        let font_size_px = 16.0 * 0.875; // text_sm()
        let content_row_px = font_size_px * 1.3; // EditorElement::line_height
        let ui_row_px = default_ui_row_px(rem);

        // GPUI's default TextStyle::line_height is phi() ≈ 1.618×, which
        // is meaningfully taller than EditorElement's 1.3× — the two must
        // NOT collapse to the same value, or this fix has regressed.
        assert!(
            ui_row_px > content_row_px * 1.1,
            "default UI row height ({ui_row_px}) must exceed the content \
             row estimate ({content_row_px}) by a wide margin — reusing \
             the content-row multiplier here is exactly the bug this \
             guards against"
        );
        // Sanity bound: phi × font_size, rounded to the nearest pixel.
        let expected = (font_size_px * 1.618_034).round();
        assert!(
            (ui_row_px - expected).abs() < 1.0,
            "expected ~{expected}px (phi × font_size), got {ui_row_px}"
        );
    }
}

#[cfg(test)]
mod pane_geometry_split_tests {
    use super::{LeafMetrics, collect_pane_geometries, default_ui_row_px};
    use lattice_core::ui::pane::{
        PaneNode, PaneRect, PaneState, PaneTree, SplitChild, SplitOrientation, SplitSize,
    };

    /// A pinned pane is as many columns in the window as in the terminal,
    /// at every window width: both peers size a split through
    /// `SplitSize::first_share`, the window in pixels and the terminal in
    /// cells, so a sidebar does not change width between them.
    #[test]
    fn a_pinned_pane_gets_the_same_columns_as_in_the_terminal() {
        let root = PaneNode::VerticalSplit {
            left: Box::new(PaneNode::Leaf(0)),
            right: Box::new(PaneNode::Leaf(1)),
            size: SplitSize::Pinned {
                child: SplitChild::First,
                cells: 30,
            },
        };
        let tree = PaneTree::from_parts(root.clone(), vec![PaneState::default(); 2], 0).unwrap();
        let (row_px, col_px) = (20.0_f32, 8.0_f32);
        for cols in [80_u16, 200, 60, 35] {
            let mut gpui = Vec::new();
            collect_pane_geometries(
                &root,
                f32::from(cols) * col_px,
                800.0,
                LeafMetrics {
                    per_leaf_v_chrome_px: 0.0,
                    per_leaf_h_chrome_px: 0.0,
                    row_px,
                    col_px,
                },
                &mut gpui,
            );
            let mut tui = tree.compute_rects(PaneRect {
                x: 0,
                y: 0,
                width: cols,
                height: 40,
            });
            tui.sort_by_key(|(idx, _)| *idx);
            let tui_cols: Vec<u32> = tui.iter().map(|(_, r)| u32::from(r.width)).collect();
            let gpui_cols: Vec<u32> = gpui.iter().map(|(_, _, c)| *c).collect();
            assert_eq!(gpui_cols, tui_cols, "at {cols} columns");
            assert_eq!(gpui_cols[0], 30, "at {cols} columns");
        }
    }

    /// ZP.3: the GPUI half of the zoom contract. This peer does not
    /// call `compute_rects` — it recurses over `PaneNode` itself — so
    /// "the TUI honours zoom" says nothing about it. What makes the
    /// two agree is that both start from the tree's `render_root`.
    ///
    /// Asserted on `collect_pane_geometries` specifically, because it
    /// is the loop that fires `set_pane_viewport` per leaf and so
    /// resizes a terminal pane's alacritty grid and PTY. A zoom
    /// honoured only in the paint walk would leave a zoomed terminal
    /// still wrapped to its unzoomed width.
    #[test]
    fn zoom_hands_the_gpui_walk_a_single_full_size_leaf() {
        let mut tree = PaneTree::single(PaneState::default());
        let right = tree.split_active(SplitOrientation::Vertical);
        tree.set_active(right);

        let (w, h, row_px, col_px) = (1200.0_f32, 800.0_f32, 20.0_f32, 8.0_f32);
        let geoms = |root: &PaneNode| {
            let mut out = Vec::new();
            collect_pane_geometries(
                root,
                w,
                h,
                LeafMetrics {
                    per_leaf_v_chrome_px: 0.0,
                    per_leaf_h_chrome_px: 0.0,
                    row_px,
                    col_px,
                },
                &mut out,
            );
            out
        };

        let unzoomed = geoms(&tree.render_root());
        assert_eq!(unzoomed.len(), 2, "sanity: both panes sized when split");

        assert!(tree.toggle_zoom());
        let zoomed = geoms(&tree.render_root());
        assert_eq!(
            zoomed,
            vec![(right, (h / row_px) as u32, (w / col_px) as u32)],
            "zoomed: one leaf, the active one, sized to the whole area"
        );

        assert!(tree.toggle_zoom());
        assert_eq!(geoms(&tree.render_root()), unzoomed, "restored verbatim");
    }

    fn leaf(idx: usize) -> PaneNode {
        PaneNode::Leaf(idx)
    }

    fn hsplit(top: PaneNode, bottom: PaneNode) -> PaneNode {
        PaneNode::HorizontalSplit {
            top: Box::new(top),
            bottom: Box::new(bottom),
            size: SplitSize::Ratio(0.5),
        }
    }

    fn vsplit(left: PaneNode, right: PaneNode) -> PaneNode {
        PaneNode::VerticalSplit {
            left: Box::new(left),
            right: Box::new(right),
            size: SplitSize::Ratio(0.5),
        }
    }

    /// Generalises the "last line behind the modeline" fix from "one pane"
    /// to ARBITRARY split trees and ARBITRARY viewport sizes — the
    /// `per_leaf_v_chrome_px` (built from `default_ui_row_px`, not the
    /// content-row estimate) must apply correctly at every leaf regardless
    /// of split depth, and `collect_pane_geometries` must never silently
    /// drop a leaf or double/under-count a split's share.
    ///
    /// `collect_pane_geometries` is a pure recursive function of `(tree,
    /// available px, chrome px, row/col px)` — it has no notion of "the
    /// user resized" or "the user split N times"; every call re-derives
    /// geometry from scratch off whatever the CURRENT tree and CURRENT
    /// viewport pixels are. So this test doesn't assume any particular
    /// window size or split shape reflects real usage — it sweeps a
    /// deliberately wide matrix (1-way through 4-way splits, both split
    /// orientations, viewport sizes from small to large) and asserts the
    /// per-leaf INVARIANT holds identically at every point, rather than
    /// spot-checking one shape and generalising by assumption.
    #[test]
    fn per_leaf_chrome_applies_correctly_across_arbitrary_splits_and_sizes() {
        let trees: Vec<(&str, PaneNode)> = vec![
            ("1-way", leaf(0)),
            ("2-way h", hsplit(leaf(0), leaf(1))),
            ("2-way v", vsplit(leaf(0), leaf(1))),
            ("3-way", hsplit(leaf(0), vsplit(leaf(1), leaf(2)))),
            (
                "4-way",
                hsplit(vsplit(leaf(0), leaf(1)), vsplit(leaf(2), leaf(3))),
            ),
        ];

        // Viewport sizes standing in for "the user resized the GPUI
        // window" — including sizes small enough that some leaves clamp
        // to the `.max(1.0)` floor.
        let viewport_sizes: &[(f32, f32)] = &[
            (1200.0, 800.0),
            (800.0, 600.0),
            (400.0, 300.0),
            (200.0, 120.0),
            (100.0, 60.0),
        ];

        let rem = 16.0_f32;
        let font_size_px = rem * 0.875;
        let row_px = font_size_px * 1.3; // EditorElement's own content row height
        let col_px = font_size_px * 0.6; // monospace glyph advance approximation
        // Mirrors window.rs's real per_leaf_v_chrome_px composition, using
        // the FIXED default_ui_row_px (not the content-row estimate) —
        // this is the exact value under test.
        let pane_padding_v_px = rem * 0.75 * 2.0;
        let pane_status_padding_px = rem * 0.25 * 2.0;
        let default_row_px = default_ui_row_px(gpui::px(rem));
        let per_leaf_v_chrome_px = pane_padding_v_px + pane_status_padding_px + default_row_px;
        let per_leaf_h_chrome_px = rem * 0.75 * 2.0;

        for (tree_name, tree) in &trees {
            let expected_leaf_count = match tree_name {
                &"1-way" => 1,
                &"2-way h" | &"2-way v" => 2,
                &"3-way" => 3,
                &"4-way" => 4,
                _ => unreachable!(),
            };
            for &(avail_w, avail_h) in viewport_sizes {
                let mut out = Vec::new();
                collect_pane_geometries(
                    tree,
                    avail_w,
                    avail_h,
                    LeafMetrics {
                        per_leaf_v_chrome_px,
                        per_leaf_h_chrome_px,
                        row_px,
                        col_px,
                    },
                    &mut out,
                );

                assert_eq!(
                    out.len(),
                    expected_leaf_count,
                    "{tree_name} at ({avail_w}x{avail_h}): every leaf must get a \
                     geometry entry — none dropped, none duplicated"
                );

                // Every leaf gets at least 1 row/col (the `.max(1.0)`
                // floor) even when its allocated split share is smaller
                // than one row/col of chrome + content — never zero,
                // never negative (usize can't go negative, but a
                // mis-derived huge value would also be wrong).
                for (idx, rows, cols) in &out {
                    assert!(
                        *rows >= 1 && *cols >= 1,
                        "{tree_name} leaf {idx} at ({avail_w}x{avail_h}): rows={rows} \
                         cols={cols} must both be >= 1"
                    );
                    // Upper bound sanity: a leaf can never claim more rows
                    // than the WHOLE viewport could hold at this row_px,
                    // regardless of split depth — proves chrome is being
                    // subtracted somewhere in the chain, not lost.
                    let max_possible_rows = (avail_h / row_px).ceil() as u32 + 1;
                    assert!(
                        *rows <= max_possible_rows,
                        "{tree_name} leaf {idx} at ({avail_w}x{avail_h}): rows={rows} \
                         exceeds what the whole viewport could hold ({max_possible_rows}) \
                         — chrome subtraction is being lost across the split recursion"
                    );
                }
            }
        }
    }

    /// Pins the specific regression this whole fix addresses, but at EVERY
    /// leaf of a 4-way split rather than just a single pane: using the
    /// (wrong) content-row estimate for `per_leaf_v_chrome_px` instead of
    /// `default_ui_row_px` under-reserves chrome enough that some
    /// split configurations compute one MORE row than the correct chrome
    /// value would — the off-by-one that clips the last line under the
    /// modeline. This must hold for every leaf, not just an unsplit pane.
    #[test]
    fn wrong_chrome_estimate_would_overcount_rows_at_every_split_leaf() {
        let rem = 16.0_f32;
        let font_size_px = rem * 0.875;
        let row_px = font_size_px * 1.3;
        let col_px = font_size_px * 0.6;
        let pane_padding_v_px = rem * 0.75 * 2.0;
        let pane_status_padding_px = rem * 0.25 * 2.0;

        let correct_chrome =
            pane_padding_v_px + pane_status_padding_px + default_ui_row_px(gpui::px(rem));
        // The bug: reusing the content-row estimate instead of the real
        // (larger, golden-ratio) default UI row height.
        let wrong_chrome = pane_padding_v_px + pane_status_padding_px + row_px;
        assert!(
            wrong_chrome < correct_chrome,
            "sanity: the bug under-reserves chrome relative to the fix"
        );

        let tree = hsplit(vsplit(leaf(0), leaf(1)), vsplit(leaf(2), leaf(3)));
        let avail_w = 1000.0_f32;

        // The correct-vs-wrong chrome delta (~4.8px here) is smaller than
        // one row (~18.2px), so whether it crosses an integer-row boundary
        // depends on the fractional remainder of `usable_h / row_px` at
        // the exact height — it won't trigger at every height. Rather than
        // assume any ONE particular window size happens to expose it
        // (exactly the kind of external-factor assumption to avoid), sweep
        // a dense, deterministic range of viewport heights and require
        // that the invariant (`wrong_rows >= correct_rows` everywhere) holds
        // at EVERY size tried, while confirming the regression is exercised
        // by AT LEAST ONE size in the swept range.
        let mut saw_overcount = false;
        for avail_h_int in (100..=1000).step_by(2) {
            let avail_h = avail_h_int as f32;
            let mut correct_out = Vec::new();
            collect_pane_geometries(
                &tree,
                avail_w,
                avail_h,
                LeafMetrics {
                    per_leaf_v_chrome_px: correct_chrome,
                    per_leaf_h_chrome_px: 0.0,
                    row_px,
                    col_px,
                },
                &mut correct_out,
            );
            let mut wrong_out = Vec::new();
            collect_pane_geometries(
                &tree,
                avail_w,
                avail_h,
                LeafMetrics {
                    per_leaf_v_chrome_px: wrong_chrome,
                    per_leaf_h_chrome_px: 0.0,
                    row_px,
                    col_px,
                },
                &mut wrong_out,
            );
            correct_out.sort_by_key(|(idx, _, _)| *idx);
            wrong_out.sort_by_key(|(idx, _, _)| *idx);

            for ((idx, correct_rows, _), (_, wrong_rows, _)) in correct_out.iter().zip(&wrong_out) {
                assert!(
                    wrong_rows >= correct_rows,
                    "leaf {idx} at avail_h={avail_h}: the under-reserving estimate must \
                     never compute FEWER rows than the fix (it only ever over-counts or \
                     matches) — got wrong={wrong_rows} correct={correct_rows}"
                );
                if wrong_rows > correct_rows {
                    saw_overcount = true;
                }
            }
        }
        assert!(
            saw_overcount,
            "expected at least one viewport height in the swept range where the wrong \
             estimate over-counts rows by at least one — otherwise this test doesn't \
             exercise the regression"
        );
    }
}

#[cfg(test)]
mod modeline_tests {
    use lattice_host::ui::theme::{BuiltinElementIds, InMemoryThemeRegistry, ThemeRegistry as _};

    /// MR.2: a styled marginalia segment resolves its slot through the
    /// theme on the GPUI peer — perm.write = red, perm.exec = green —
    /// and an unknown slot falls back to the custom annotation color.
    /// Parity with the TUI peer's per-segment resolution.
    #[test]
    fn styled_segment_color_resolves_slot_on_gpui() {
        let reg = InMemoryThemeRegistry::with_defaults();
        let resolved = reg.resolved();
        let ids = BuiltinElementIds::capture(&reg);
        assert_eq!(
            super::styled_segment_color_rgb("completion.annotation.perm.write", &resolved, &ids),
            0xf38ba8, // red
        );
        assert_eq!(
            super::styled_segment_color_rgb("completion.annotation.perm.exec", &resolved, &ids),
            0xa6e3a1, // green
        );
        // Unknown slot → custom annotation element (blue), never a panic.
        let custom = resolved
            .get(ids.completion_annotation_custom)
            .fg
            .map(|c| c.to_rgb_u32(0x89b4fa))
            .unwrap_or(0x89b4fa);
        assert_eq!(
            super::styled_segment_color_rgb("nope.unknown", &resolved, &ids),
            custom,
        );
    }

    /// MR.4: a theme change recolors styled marginalia on the GPUI peer
    /// — overriding the `perm.write` element changes the resolved
    /// segment color through the same path `paint_candidate_row` uses.
    #[test]
    fn styled_segment_color_follows_colorscheme_on_gpui() {
        use lattice_host::ui::theme::{ElementName, StyleSpec, ThemeRegistry as _};
        let reg = InMemoryThemeRegistry::with_defaults();
        let ids = BuiltinElementIds::capture(&reg);
        let before = super::styled_segment_color_rgb(
            "completion.annotation.perm.write",
            &reg.resolved(),
            &ids,
        );
        reg.set_override(
            ElementName::from_static("completion.annotation.perm.write"),
            StyleSpec::new().fg("green"),
        );
        let after = super::styled_segment_color_rgb(
            "completion.annotation.perm.write",
            &reg.resolved(),
            &ids,
        );
        assert_ne!(
            before, after,
            "styled marginalia tracks the active theme on GPUI"
        );
    }

    /// PH.1: GPUI per-char preview composition — match-highlight
    /// wins over the syntax overlay, else syntax color, else row
    /// fg. Parity with the TUI peer's `push_preview_run` (same
    /// `resolve_syntax_style` seam).
    #[test]
    fn preview_char_color_composes_match_over_syntax_on_gpui() {
        let reg = InMemoryThemeRegistry::with_defaults();
        let resolved = reg.resolved();
        let ids = BuiltinElementIds::capture(&reg);
        let spans = vec![lattice_completion::DisplaySpan {
            range: 0..4,
            style: lattice_cells::style::Style::Keyword,
        }];
        let matches = vec![0..2usize];
        const ROW: u32 = 0x0011_1111;
        const MATCH: u32 = 0x00fa_b387;
        let keyword = resolved.get(ids.syntax_keyword).fg.unwrap().to_rgb_u32(ROW);

        // byte 0: in match AND keyword span → match wins.
        assert_eq!(
            super::preview_char_color_rgb(0, &matches, &spans, &resolved, &ids, ROW, MATCH),
            MATCH,
            "match wins on overlap"
        );
        // byte 2: keyword span only → syntax color.
        assert_eq!(
            super::preview_char_color_rgb(2, &matches, &spans, &resolved, &ids, ROW, MATCH),
            keyword,
        );
        // byte 9 (uncovered) → row fg (plain preview).
        assert_eq!(
            super::preview_char_color_rgb(9, &matches, &spans, &resolved, &ids, ROW, MATCH),
            ROW,
        );
    }

    /// PH.1: GPUI preview syntax color tracks `:colorscheme` —
    /// overriding `syntax.keyword` recolors the resolved span.
    #[test]
    fn preview_char_color_follows_colorscheme_on_gpui() {
        use lattice_host::ui::theme::{ElementName, StyleSpec, ThemeRegistry as _};
        let reg = InMemoryThemeRegistry::with_defaults();
        let ids = BuiltinElementIds::capture(&reg);
        let spans = vec![lattice_completion::DisplaySpan {
            range: 0..2,
            style: lattice_cells::style::Style::Keyword,
        }];
        let no_match: Vec<std::ops::Range<usize>> = vec![];
        let before =
            super::preview_char_color_rgb(0, &no_match, &spans, &reg.resolved(), &ids, 0, 0);
        reg.set_override(
            ElementName::from_static("syntax.keyword"),
            StyleSpec::new().fg("green"),
        );
        let after =
            super::preview_char_color_rgb(0, &no_match, &spans, &reg.resolved(), &ids, 0, 0);
        assert_ne!(
            before, after,
            "preview syntax color tracks the active theme on GPUI"
        );
    }

    /// ML.2: the `modeline.*` elements GPUI's `modeline_row` paints through
    /// resolve to the expected u32 colours under the default palette —
    /// pinning the exact `resolved.get(id).fg.to_rgb_u32` adaptation the
    /// row uses. CONTENT parity with the TUI is guaranteed by construction
    /// (both peers call the same `lattice_host::modeline` resolver), so
    /// this covers the GPUI-specific colour path.
    #[test]
    fn modeline_elements_resolve_to_gpui_colours() {
        let reg = InMemoryThemeRegistry::with_defaults();
        let resolved = reg.resolved();
        let ids = BuiltinElementIds::capture(&reg);

        let mode = resolved.get(ids.modeline_mode);
        assert_eq!(
            mode.fg.unwrap().to_rgb_u32(0),
            0x0089_b4fa,
            "mode fg = blue"
        );
        assert!(mode.modifiers.bold, "mode is bold");
        assert_eq!(
            resolved.get(ids.modeline_active).bg.unwrap().to_rgb_u32(0),
            0x0045_475a,
            "active bar bg = surface1"
        );
        let inactive = resolved.get(ids.modeline_inactive);
        assert_eq!(
            inactive.bg.unwrap().to_rgb_u32(0),
            0x0031_3244,
            "inactive bar = surface0"
        );
        assert_eq!(
            inactive.fg.unwrap().to_rgb_u32(0),
            0x006c_7086,
            "inactive fg = overlay"
        );
    }

    /// The bottom global row shows the in-progress `:` minibuffer in
    /// Command mode, but otherwise falls back to the last echo message
    /// (e.g. a `:set wrap?` value) — the parity gap with the TUI peer
    /// this fixes. `super::bottom_row_content` is the pure selector.
    #[test]
    fn bottom_row_falls_back_to_echo_outside_minibuffer() {
        use lattice_grammar::ModalState;
        use lattice_host::action::{EchoLevel, EchoMessage};
        use lattice_host::render_state::{MessagesRenderState, ModelineRenderState};
        use std::sync::Arc;

        let echo = MessagesRenderState {
            last: Some(Arc::new(EchoMessage {
                text: "wrap=false".to_string(),
                level: EchoLevel::Info,
            })),
        };
        let modeline = ModelineRenderState::default();

        // Normal mode → the echo (this is what GPUI used to drop).
        let (row, level) = super::bottom_row_content(ModalState::Normal, &modeline, &echo);
        assert_eq!(row, "wrap=false");
        assert!(matches!(level, Some(EchoLevel::Info)));

        // MG.51: Prompt mode → the LABEL (echo) *and* the typed text.
        //
        // Falling through to the echo arm drew the label alone, so a
        // magit branch-checkout prompt looked like a dead input that
        // nonetheless submitted. Both peers read the same published
        // `prompt_text`, so TUI and GPUI cannot disagree about it.
        let prompt = ModelineRenderState {
            prompt_text: Arc::from("feature/x"),
            ..Default::default()
        };
        let label = MessagesRenderState {
            last: Some(Arc::new(EchoMessage {
                text: "Checkout branch/revision: ".to_string(),
                level: EchoLevel::Info,
            })),
        };
        let (row, _) = super::bottom_row_content(ModalState::Prompt, &prompt, &label);
        assert_eq!(
            row, "Checkout branch/revision: feature/x",
            "the prompt row is the label followed by what has been typed"
        );

        // Command mode → the `:` minibuffer wins over any pending echo.
        let cmd = ModelineRenderState {
            cmdline_text: Arc::from("set wrap?"),
            ..Default::default()
        };
        let (row, level) = super::bottom_row_content(ModalState::Command, &cmd, &echo);
        assert_eq!(row, ":set wrap?");
        assert!(level.is_none(), "cmdline carries no echo level");

        // Normal mode, no message → blank row.
        let empty = MessagesRenderState { last: None };
        let (row, _) = super::bottom_row_content(ModalState::Normal, &modeline, &empty);
        assert!(row.is_empty());

        // MB.2: the expanded band wins over the (real Insert / Normal)
        // modal and shows the full multi-line command line, `:`-prefixed.
        let expanded = ModelineRenderState {
            cmdline_expanded: true,
            cmdline_full_text: Arc::from("e foo\nbar baz"),
            ..Default::default()
        };
        let (row, level) = super::bottom_row_content(ModalState::Insert, &expanded, &echo);
        assert_eq!(row, ":e foo\nbar baz");
        assert!(level.is_none());
    }

    /// GD.5b: the caret splits the typed text where it is, and a
    /// coloured token it falls inside keeps its colour on both sides.
    #[test]
    fn the_typed_text_splits_at_the_caret() {
        use super::{TypedSeg, split_segments_at_caret};
        let segs = || {
            vec![
                ("set".to_string(), Some(0xff0000)),
                (" ".to_string(), None),
                ("wrap".to_string(), Some(0x00ff00)),
            ]
        };
        let text = |v: &[TypedSeg]| v.iter().map(|(t, _)| t.as_str()).collect::<String>();

        let (b, a) = split_segments_at_caret(segs(), 0);
        assert!(b.is_empty());
        assert_eq!(text(&a), "set wrap");

        let (b, a) = split_segments_at_caret(segs(), 3);
        assert_eq!((text(&b).as_str(), text(&a).as_str()), ("set", " wrap"));

        // Inside `wrap`: both halves are still that token's colour.
        let (b, a) = split_segments_at_caret(segs(), 6);
        assert_eq!((text(&b).as_str(), text(&a).as_str()), ("set wr", "ap"));
        assert_eq!(b.last().unwrap().1, Some(0x00ff00));
        assert_eq!(a.first().unwrap().1, Some(0x00ff00));

        let (b, a) = split_segments_at_caret(segs(), 99);
        assert_eq!(text(&b), "set wrap");
        assert!(a.is_empty());

        // Never inside a character.
        let (b, a) = split_segments_at_caret(vec![("café".to_string(), None)], 4);
        assert_eq!((text(&b).as_str(), text(&a).as_str()), ("caf", "é"));
    }

    /// GD.5b: decoration spans colour their tokens; the text between
    /// them is left to the row. A span that overlaps the one before it,
    /// or runs past the line, is not allowed to corrupt the text.
    #[test]
    fn decoration_spans_become_coloured_segments() {
        use super::{TypedSeg, decorated_segments};
        let segs = decorated_segments("set wrap", &[(0..3, 1), (4..8, 2)]);
        assert_eq!(
            segs,
            vec![
                ("set".to_string(), Some(1)),
                (" ".to_string(), None),
                ("wrap".to_string(), Some(2)),
            ]
        );
        let text = |v: &[TypedSeg]| v.iter().map(|(t, _)| t.as_str()).collect::<String>();
        assert_eq!(text(&decorated_segments("set wrap", &[])), "set wrap");
        assert_eq!(
            text(&decorated_segments(
                "set wrap",
                &[(0..3, 1), (2..5, 2), (6..99, 3)]
            )),
            "set wrap"
        );
    }

    /// The global cmdline/echo row is painted in every state EXCEPT a
    /// picker open in minibuffer mode — there the picker's own prompt row
    /// claims the bottom slot (like the TUI's `draw_picker_prompt`), so
    /// painting the cmdline row too would leave an empty row between the
    /// modeline and the picker prompt (the GPUI gap this guards). This
    /// pins the full truth table.
    #[test]
    fn global_bottom_row_suppressed_only_for_minibuffer_picker() {
        // Picker open in minibuffer mode → suppress (picker prompt is the row).
        assert!(!super::global_bottom_row_visible(true, true));
        // Picker open but in popup mode → keep (echo shows under the overlay).
        assert!(super::global_bottom_row_visible(false, true));
        // No picker, minibuffer display configured (e.g. cmdline-completion,
        // plain editing) → keep (the `:cmd`/echo line IS the bottom row).
        assert!(super::global_bottom_row_visible(true, false));
        // No picker at all → keep.
        assert!(super::global_bottom_row_visible(false, false));
    }

    /// GD.5a — a cursor-anchored popup goes below its row, above when it
    /// must, and stays inside the window.
    ///
    /// The insert-completion popup used to sit in the window's top-right
    /// corner whatever was being completed. It shares this placement with
    /// the hover popup now.
    #[test]
    fn an_anchored_popup_goes_below_then_above_and_stays_in_the_window() {
        use super::anchored_popup_origin;
        const ROW: f32 = 20.0;
        let popup = (300.0, 200.0);
        let viewport = (1000.0, 600.0);

        assert_eq!(
            anchored_popup_origin(100.0, ROW, 50.0, popup, viewport),
            (120.0, 50.0),
            "room below: directly under the row, at the cell"
        );
        assert_eq!(
            anchored_popup_origin(500.0, ROW, 50.0, popup, viewport),
            (300.0, 50.0),
            "no room below: its bottom edge on the row's top"
        );
        assert_eq!(
            anchored_popup_origin(100.0, ROW, 900.0, popup, viewport),
            (120.0, 700.0),
            "near the right edge: pulled left to fit"
        );
        // Taller than either side: pinned to the roomier one, never off-window.
        let tall = (300.0, 550.0);
        assert_eq!(
            anchored_popup_origin(100.0, ROW, 50.0, tall, viewport).0,
            50.0
        );
        assert_eq!(
            anchored_popup_origin(500.0, ROW, 50.0, tall, viewport).0,
            0.0
        );
        // A popup wider than the window starts at its left edge.
        assert_eq!(
            anchored_popup_origin(100.0, ROW, 50.0, (1200.0, 100.0), viewport).1,
            0.0
        );
    }

    /// GD.5a — the docs panel sits beside the candidate box, on whichever
    /// side has room.
    #[test]
    fn the_docs_panel_sits_beside_the_candidates_where_there_is_room() {
        use super::side_panel_left;
        assert_eq!(side_panel_left(100.0, 360.0, 360.0, 8.0, 1000.0), 468.0);
        assert_eq!(
            side_panel_left(600.0, 360.0, 360.0, 8.0, 1000.0),
            232.0,
            "no room on the right: to the left"
        );
        assert_eq!(
            side_panel_left(200.0, 360.0, 360.0, 8.0, 700.0),
            0.0,
            "no room on either side: against the left edge"
        );
    }

    /// GD.7a — every SGR attribute a terminal cell carries is painted.
    ///
    /// This peer honoured reverse and underline and dropped the rest, so a
    /// prompt's bold segment and `git log`'s italics came out plain.
    #[test]
    fn a_terminal_run_paints_every_attribute_it_carries() {
        use super::{TermHighlight, TermRunPaint, terminal_run_paint};
        use lattice_terminal::CellAttrs;
        const FG: u32 = 0x00ff_ffff;
        const BG: u32 = 0x0010_2030;
        const DEFAULT_BG: u32 = 0x0000_0000;

        let plain = terminal_run_paint(
            FG,
            DEFAULT_BG,
            DEFAULT_BG,
            CellAttrs::default(),
            TermHighlight::None,
        );
        assert_eq!(
            plain,
            TermRunPaint {
                fg: FG,
                bg: None,
                bold: false,
                italic: false,
                underline: false,
                strikethrough: false,
            },
            "a default cell leaves the pane's background showing"
        );

        let attrs = CellAttrs {
            bold: true,
            italic: true,
            underline: true,
            strikethrough: true,
            ..CellAttrs::default()
        };
        let styled = terminal_run_paint(FG, BG, DEFAULT_BG, attrs, TermHighlight::None);
        assert!(styled.bold && styled.italic && styled.underline && styled.strikethrough);
        assert_eq!(styled.bg, Some(BG), "an explicit background is painted");

        let dim = CellAttrs {
            dim: true,
            ..CellAttrs::default()
        };
        assert_eq!(
            terminal_run_paint(FG, DEFAULT_BG, DEFAULT_BG, dim, TermHighlight::None).fg,
            crate::cells_paint::dim_channel(FG),
            "dim is the document painter's shade, not a second one"
        );
    }

    /// GD.7a — a search hit, the current match and a selection are told
    /// apart.
    ///
    /// All three were one fg/bg swap, so with `hlsearch` on every hit looked
    /// like the one `n` would jump to. As in the TUI: hits are underlined,
    /// and the current match and the Visual selection invert.
    #[test]
    fn terminal_search_hits_differ_from_the_current_match_and_selection() {
        use super::{TermHighlight, terminal_highlight, terminal_run_paint};
        use lattice_terminal::CellAttrs;
        const FG: u32 = 0x00ff_ffff;
        const BG: u32 = 0x0000_0000;

        assert_eq!(terminal_highlight(false, false, false), TermHighlight::None);
        assert_eq!(
            terminal_highlight(false, false, true),
            TermHighlight::Search
        );
        assert_eq!(
            terminal_highlight(true, false, true),
            TermHighlight::Inverted,
            "the current match outranks being a hit"
        );
        assert_eq!(
            terminal_highlight(false, true, true),
            TermHighlight::Inverted
        );

        let hit = terminal_run_paint(FG, BG, BG, CellAttrs::default(), TermHighlight::Search);
        assert!(hit.underline, "a hit is underlined");
        assert_eq!((hit.fg, hit.bg), (FG, None), "and keeps its colours");

        let current = terminal_run_paint(FG, BG, BG, CellAttrs::default(), TermHighlight::Inverted);
        assert_eq!(
            (current.fg, current.bg),
            (BG, Some(FG)),
            "the current match inverts"
        );
        assert!(!current.underline);
    }

    #[test]
    fn composing_text_is_drawn_at_a_terminals_own_cursor() {
        let mut snap = lattice_terminal::TerminalSnapshot::empty_sized(50, 80);
        snap.cursor_row = 30;
        snap.cursor_col = 7;
        snap.cursor_visible = false;
        assert_eq!(super::terminal_composition_cell(&snap, 0), Some((30, 7)));
        assert_eq!(
            super::terminal_composition_cell(&snap, 26),
            Some((4, 7)),
            "a short pane shows only the bottom rows"
        );
        assert_eq!(super::terminal_composition_cell(&snap, 31), None);
        snap.scroll_offset = 1;
        assert_eq!(super::terminal_composition_cell(&snap, 0), None);
    }

    /// `icon_color_to_rgb` maps the renderer-neutral named `IconColor`s
    /// (the non-`Rgb` devicon fallbacks) to the default GPUI palette, and
    /// passes `Rgb(_)` through untouched. `Reset` defers to the supplied
    /// document foreground. Pins the colour adapter the oil / file-tree
    /// builders use for regular-file devicon hues.
    #[test]
    fn terminal_row_start_clips_to_pane_height_from_the_bottom() {
        // Grid taller than the pane (e.g. a horizontal split halved the
        // height while the PTY still holds 50 rows) → show the BOTTOM 24
        // (start at row 26), so the terminal never overflows its pane and
        // shoves the modeline / cmdline off-screen.
        assert_eq!(super::terminal_row_start(50, 24), 26);
        // Pane ≥ grid → no clip (vertical split keeps full height).
        assert_eq!(super::terminal_row_start(24, 50), 0);
        assert_eq!(super::terminal_row_start(24, 24), 0);
        // Pane height not published yet (0) → no clip (paint the whole grid).
        assert_eq!(super::terminal_row_start(50, 0), 0);
    }

    /// The oil / file-tree builders colour directories and dotfiles from
    /// the shared `file_tree.dir` / `file_tree.hidden` theme roles (so
    /// built-in themes drive them and TUI/GPUI agree). This pins that the
    /// roles exist and are themed under the default palette — dir is blue +
    /// bold, hidden is dim grey, and regular `file_tree.file` carries no
    /// override (regular files keep their devicon hue).
    #[test]
    fn file_tree_entry_roles_are_themed_in_default_palette() {
        let reg = InMemoryThemeRegistry::with_defaults();
        let resolved = reg.resolved();
        let ids = BuiltinElementIds::capture(&reg);

        let dir = resolved.get(ids.file_tree_dir);
        assert!(dir.fg.is_some(), "file_tree.dir must carry a themed fg");
        assert!(dir.modifiers.bold, "file_tree.dir is bold");

        let hidden = resolved.get(ids.file_tree_hidden);
        assert!(
            hidden.fg.is_some(),
            "file_tree.hidden must carry a themed fg"
        );
        assert_ne!(
            dir.fg.unwrap().to_rgb_u32(0),
            hidden.fg.unwrap().to_rgb_u32(0),
            "dir and hidden resolve to distinct hues"
        );

        // Regular files carry no override — the devicon hue shows through.
        assert!(resolved.get(ids.file_tree_file).fg.is_none());
    }
}

#[cfg(test)]
mod matrix_staleness_guard_tests {
    /// **Every invalidation axis the worker honours must also appear in
    /// the renderer's refusal-to-paint.**
    ///
    /// The worker treating an axis as invalidating only forces it to
    /// rebuild; it does not stop this peer painting the matrix the
    /// rebuild superseded. The two halves have to be added together, and
    /// the fold axis is the case that proves they were not: the worker
    /// refused its incremental path on `version.folds`, both guards here
    /// compared only `text` and `whitespace`, and folding a hunk in a
    /// commit view left half the viewport unpainted with the caret free
    /// to walk into it. `G` appeared to fix it because the rebuild it
    /// forced happened to line up; scrolling back reproduced it.
    ///
    /// Asserted against the SOURCE because the paint path needs a live
    /// GPUI window to exercise, and the defect is a missing conjunct in
    /// a filter — visible in the text, invisible to any test that can
    /// run headless. Both guards are checked: they are copies of each
    /// other, so an axis added to one and not the other is exactly how
    /// this recurs.
    #[test]
    fn both_matrix_guards_compare_matrix_wide_axes_only() {
        let src = include_str!("window.rs");
        // Axes on which a stale matrix is wrong for EVERY row uniformly:
        // `text` (each line's characters) and `whitespace` (each line's
        // baked display markers). Both guards must refuse the matrix when
        // either disagrees, or the peer paints stale text / wrong glyphs.
        const MATRIX_WIDE_AXES: &[&str] = &["text", "whitespace"];
        // `folds` is deliberately NOT a guard axis. The row→source-line
        // mapping comes from the live, fold-aware `visible_source_lines`
        // walk, and the matrix is a per-source-line styling lookup whose
        // result is fold-independent — so gating on the fold hash buys no
        // correctness and would drop the whole viewport to plain text on
        // any fold-shifting edit. (`syntax` / `inlay_hints` / `theme` are
        // absent for the original reason: they go visually behind for a
        // frame, which the incremental path is designed to tolerate.)
        const FORBIDDEN_AXES: &[&str] = &["folds"];

        // Bound each guard's body by the field that follows it, so the scan
        // does not depend on the (comment-length-sensitive) distance to the
        // `.filter(` — and cannot bleed into the next guard.
        for (guard, next_field) in [
            ("cell_matrix: {", "display_matrix: {"),
            ("display_matrix: {", "indent_guides: {"),
        ] {
            let idx = src
                .find(guard)
                .unwrap_or_else(|| panic!("`{guard}` not found — renamed?"));
            let end = src[idx + guard.len()..]
                .find(next_field)
                .map(|e| idx + guard.len() + e)
                .unwrap_or(src.len());
            let body = &src[idx..end];
            let filter = body
                .find(".filter(")
                .map(|f| &body[f..])
                .unwrap_or_else(|| panic!("`{guard}` has no `.filter(` staleness guard"));
            for axis in MATRIX_WIDE_AXES {
                assert!(
                    filter.contains(&format!("m.version.{axis}")),
                    "`{guard}` does not compare `m.version.{axis}`. The worker \
                     invalidates on it, so this peer would paint a matrix the \
                     rebuild superseded — and a stale `{axis}` is wrong for \
                     every row of the matrix.",
                );
            }
            for axis in FORBIDDEN_AXES {
                assert!(
                    !filter.contains(&format!("m.version.{axis}")),
                    "`{guard}` gates on `m.version.{axis}`, but the fold axis \
                     must NOT gate the matrix: the fold-aware row mapping is \
                     live (`visible_source_lines`), styling is a fold-independent \
                     per-source-line lookup, and refusing the matrix on a fold \
                     shift drops the whole viewport to plain text. See the guard \
                     comment.",
                );
            }
        }
    }
}

#[cfg(test)]
mod diagnostic_glyph_tests {
    use super::*;
    use lattice_host::ui::theme::{BuiltinElementIds, InMemoryThemeRegistry, ThemeRegistry as _};
    use lattice_lsp::DiagnosticSeverity as Sev;

    fn glyphs() -> (
        DiagnosticGlyphs,
        std::sync::Arc<lattice_host::ui::theme::ResolvedTheme>,
    ) {
        let reg = InMemoryThemeRegistry::with_defaults();
        let resolved = reg.resolved();
        let ids = BuiltinElementIds::capture(&reg);
        let config = lattice_config::ConfigRegistry::new();
        config.init_from_linkme();
        (
            DiagnosticGlyphs::resolve(&config, &resolved, &ids),
            resolved,
        )
    }

    /// Each severity keeps its own glyph. The defaults are the ones the
    /// deleted host `Theme` carried (`■▲●·`), so a theme that sets none
    /// still renders four distinguishable marks.
    #[test]
    fn each_severity_resolves_its_own_default_glyph() {
        let (g, _) = glyphs();
        assert_eq!(g.for_severity(Sev::ERROR).0, '■');
        assert_eq!(g.for_severity(Sev::WARNING).0, '▲');
        assert_eq!(g.for_severity(Sev::INFORMATION).0, '●');
        assert_eq!(g.for_severity(Sev::HINT).0, '·');
    }

    /// …and its own colour, resolved from the theme rather than from a
    /// literal. Asserted as "all four differ" rather than against four
    /// hex values, so a theme change does not break the test that exists
    /// to prove severities stay distinguishable.
    #[test]
    fn each_severity_resolves_a_distinct_colour() {
        let (g, _) = glyphs();
        let colours = [
            g.for_severity(Sev::ERROR).1,
            g.for_severity(Sev::WARNING).1,
            g.for_severity(Sev::INFORMATION).1,
            g.for_severity(Sev::HINT).1,
        ];
        let distinct: std::collections::HashSet<u32> = colours.iter().copied().collect();
        assert_eq!(
            distinct.len(),
            4,
            "four severities must be four colours; got {colours:?}"
        );
    }

    /// An unrecognised severity reads as INFORMATION — the behaviour the
    /// per-call helper this replaced had, kept verbatim: the LSP spec
    /// leaves the value open, and the neutral level beats dropping the
    /// mark.
    ///
    /// Asserted through the four documented severities rather than by
    /// constructing an out-of-spec one, because `DiagnosticSeverity`'s
    /// inner `i32` is private in `lsp-types` and the only ways in are a
    /// serde round-trip (not a dependency here) or the associated
    /// consts. What is checkable without either is that the `_` arm's
    /// target is the INFORMATION entry and not, say, a fifth default
    /// nobody set — so a future edit that points it elsewhere has to
    /// change this line.
    #[test]
    fn the_unknown_severity_fallback_is_the_information_entry() {
        let (g, _) = glyphs();
        assert_eq!(g.info, g.for_severity(Sev::INFORMATION));
        assert_ne!(
            g.info, g.error,
            "the fallback must be a real severity's entry, distinct from ERROR"
        );
    }

    /// **The property the whole change is for: resolving is separable
    /// from reading.** `for_severity` is a match over `Copy` data, so it
    /// can be called per diagnostic without touching the config
    /// registry — whose `get_typed` takes a mutex. That the struct is
    /// `Copy` is what makes "read once, use many" enforceable rather
    /// than a convention someone has to remember, and it is what the
    /// previous shape (a `(config, theme, ids, severity)` helper) could
    /// not offer.
    #[test]
    fn the_resolved_set_is_copy_so_it_cannot_re_read_config() {
        let (g, _) = glyphs();
        fn takes_copy<T: Copy>(_: T) {}
        takes_copy(g);
        // Using it after the move proves the copy, and proves a caller
        // can hold one across a loop without borrowing anything.
        let mut seen = Vec::new();
        for sev in [Sev::ERROR, Sev::WARNING, Sev::INFORMATION, Sev::HINT] {
            seen.push(g.for_severity(sev));
        }
        assert_eq!(seen.len(), 4);
    }
}

#[cfg(test)]
mod text_cell_tests {
    use super::text_cell_px;

    /// GD.5c: a popup's cell is measured from where the pane's text was
    /// painted, so a gutter and a split's offset move it; before the first
    /// paint the single-pane estimate stands in.
    #[test]
    fn a_text_cell_is_measured_from_the_panes_painted_origin() {
        // Text starts 300px in (a split on the right, plus its gutter)
        // and 40px down. Column 4, row 2, 10px cells, 20px rows.
        assert_eq!(
            text_cell_px(Some((300.0, 40.0)), (12.0, 12.0), 4, 2, 10.0, 20.0),
            (80.0, 340.0)
        );
        // Nothing painted yet: the fallback origin.
        assert_eq!(
            text_cell_px(None, (12.0, 30.0), 4, 2, 10.0, 20.0),
            (70.0, 52.0)
        );
    }
}
