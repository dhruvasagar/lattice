//! Where each kind of host-chosen output lands with no user rule: help pages,
//! describe and apropos views, listings and `:lsp-status` in a focused popup
//! centred over the buffers; hover and the line-diagnostics popup floating
//! at the cursor with focus left in the document; a picker's result in the
//! active pane.
//!
//! Written before the display categories became placement sources, and kept
//! green through that change: out of the box, nothing moves. Each case runs
//! the real producer and lands its display through the host, as the editor
//! actor does for output that arrives off a keystroke.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_core::ui::popup::PopupPlacement;
use lattice_grammar::Effect;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;

fn editor() -> Editor {
    Editor::boot(CoreDocument::from_text("fn main() {\n    work();\n}\n"))
}

/// Run `line` as an ex-command and land what it displays.
fn ex(editor: &mut Editor, line: &str) {
    let mut out = DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
    let _ = editor.absorb_async_display_signals(out.renderer_signals);
}

/// Where a popup sits and whether it took focus, or `None` for no popup.
fn popup(editor: &Editor) -> Option<(PopupPlacement, bool)> {
    editor
        .popup_buffer
        .map(|_| (editor.popup_placement, editor.popup_focused))
}

fn assert_focused_centred_popup(editor: &Editor, what: &str) {
    assert_eq!(
        popup(editor),
        Some((PopupPlacement::Centered, true)),
        "{what}: a focused popup, centred"
    );
    assert_eq!(editor.pane_tree.leaves().len(), 1, "{what}: no split");
}

#[tokio::test]
async fn help_topics_open_in_a_focused_centred_popup() {
    let mut e = editor();
    let signals = e.do_open_help_topic(None);
    let _ = e.absorb_async_display_signals(signals);
    assert_focused_centred_popup(&e, ":help");
}

#[tokio::test]
async fn describe_views_open_in_a_focused_centred_popup() {
    let mut e = editor();
    ex(&mut e, "describe-buffer");
    assert_focused_centred_popup(&e, ":describe-buffer");
}

#[tokio::test]
async fn apropos_opens_in_a_focused_centred_popup() {
    let mut e = editor();
    ex(&mut e, "apropos buffer");
    assert_focused_centred_popup(&e, ":apropos");
}

#[tokio::test]
async fn listings_open_in_a_focused_centred_popup() {
    for line in ["keymap", "options"] {
        let mut e = editor();
        ex(&mut e, line);
        assert_focused_centred_popup(&e, line);
    }
}

#[tokio::test]
async fn lsp_status_opens_in_a_focused_centred_popup() {
    let mut e = editor();
    let signals = e.do_lsp_status();
    let _ = e.absorb_async_display_signals(signals);
    assert_focused_centred_popup(&e, ":lsp-status");
}

#[tokio::test]
async fn hover_floats_at_the_cursor_and_leaves_focus() {
    let mut e = editor();
    let buffer = e.active_buffer_id();
    let signals = e.do_open_hover("`work()` does the work");
    let _ = e.absorb_async_display_signals(signals);
    assert_eq!(popup(&e), Some((PopupPlacement::CursorAnchored, false)));
    assert_eq!(e.active_buffer_id(), buffer, "the document keeps focus");
}

#[tokio::test]
async fn line_diagnostics_float_at_the_cursor_and_leave_focus() {
    let mut e = editor();
    let out = e.handle_effect(Effect::ShowDiagnosticsPopup {
        lines: vec![("unused variable".to_string(), 1)],
    });
    let _ = e.absorb_async_display_signals(out.renderer_signals);
    assert_eq!(popup(&e), Some((PopupPlacement::CursorAnchored, false)));
}

#[tokio::test]
async fn a_picker_result_lands_in_the_active_pane() {
    let mut e = editor();
    e.prepare_pane_for_picker_result();
    assert_eq!(e.pane_tree.leaves().len(), 1, "no split before the open");
}
