//! The jump list's landing effects, applied by the host.
//!
//! Design: `docs/dev/architecture/jump-list.md` §4. `Effect::ShowJump` shows
//! a buffer of any kind at a position, `Effect::ViewBack` steps the focused
//! view's own back trail, and the `JumpViews` service tells the jump list
//! what it cannot read itself: a view's anchor and how deep its trail is.

use lattice_core::{BufferId, Document as CoreDocument};
use lattice_grammar::Effect;
use lattice_host::editor::Editor;
use lattice_host::popup::PopupPlacement;
use lattice_mode::modes::jump_list::JumpViewsHandle;
use lattice_protocol::position::Position;

/// An editor on a four-line document, then a second file opened over it.
/// Returns the two buffer ids, first and second; the second is focused.
fn two_buffers() -> (Editor, tempfile::TempDir, BufferId, BufferId) {
    let mut editor = Editor::boot(CoreDocument::from_text("a0\na1\na2\na3\n"));
    let first = editor.document_buffer_id;
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("second.txt");
    std::fs::write(&path, "b0\nb1\n").expect("write the second file");
    editor.do_edit(Some(path), false);
    let second = editor.document_buffer_id;
    assert_ne!(first, second, "test premise: `:e` opened a second buffer");
    (editor, dir, first, second)
}

fn views(editor: &Editor) -> JumpViewsHandle {
    editor
        .services
        .get::<JumpViewsHandle>()
        .map(|handle| (*handle).clone())
        .expect("the host registers JumpViews at boot")
}

#[test]
fn show_jump_brings_the_buffer_back_at_the_position() {
    let (mut editor, _dir, first, _second) = two_buffers();

    editor.handle_effect(Effect::ShowJump {
        target: first,
        position: Position::new(2, 1),
        anchor: 0,
    });

    assert_eq!(editor.document_buffer_id, first);
    assert_eq!(editor.active_pane_buffer_id(), first);
    assert_eq!(editor.cursor, Position::new(2, 1));
}

#[test]
fn show_jump_clamps_a_position_the_buffer_no_longer_has() {
    let (mut editor, _dir, first, _second) = two_buffers();

    editor.handle_effect(Effect::ShowJump {
        target: first,
        position: Position::new(99, 0),
        anchor: 0,
    });

    assert_eq!(editor.document_buffer_id, first);
    assert_eq!(
        editor.cursor,
        Position::new(3, 0),
        "the cursor is clamped to the buffer's last line"
    );
}

/// A jump whose buffer was closed is dropped: nothing moves.
#[test]
fn show_jump_to_a_buffer_that_is_gone_does_nothing() {
    let (mut editor, _dir, _first, second) = two_buffers();
    let cursor = editor.cursor;

    editor.handle_effect(Effect::ShowJump {
        target: BufferId(u32::MAX),
        position: Position::new(1, 0),
        anchor: 0,
    });

    assert_eq!(editor.document_buffer_id, second);
    assert_eq!(editor.cursor, cursor);
}

#[test]
fn view_back_without_a_trail_does_nothing() {
    let (mut editor, _dir, _first, second) = two_buffers();
    let cursor = editor.cursor;

    editor.handle_effect(Effect::ViewBack);

    assert_eq!(editor.document_buffer_id, second);
    assert_eq!(editor.cursor, cursor);
}

/// A popup that swaps its content in place records the frame it left; the
/// trail's depth is published for the popup buffer and no other, and
/// `ViewBack` steps it.
#[test]
fn the_popup_trail_is_published_and_view_back_steps_it() {
    let mut editor = Editor::boot(CoreDocument::from_text("hello\n"));
    let doc = editor.document_buffer_id;
    let views = views(&editor);

    let page =
        |title: &str| lattice_help::HelpContent::from_lines(title, vec![format!("{title} body")]);
    editor.open_popup(page("first"), PopupPlacement::Centered);
    let popup = editor.popup_buffer.expect("a popup opened");
    assert_eq!(views.back_depth(popup), 0, "a fresh popup has no trail");
    // Opening from inside the focused popup swaps its content in place, as
    // following a help link does.
    editor.open_popup(page("second"), PopupPlacement::Centered);
    assert_eq!(
        editor.popup_buffer,
        Some(popup),
        "the popup swapped in place"
    );

    assert_eq!(views.back_depth(popup), 1);
    assert_eq!(views.back_depth(doc), 0, "the trail is the popup's alone");

    editor.handle_effect(Effect::ViewBack);
    assert_eq!(views.back_depth(popup), 0);
    assert_eq!(
        editor.buffers.name_of(popup).as_deref(),
        Some("first"),
        "stepping back restores the page the link was followed from"
    );
}

/// Landing on a document while a popup is focused leaves the popup, so the
/// cursor is restored in the document and clamped against it, not against
/// the popup's text.
#[test]
fn show_jump_leaves_a_focused_popup_for_a_document() {
    let (mut editor, _dir, first, _second) = two_buffers();
    editor.open_popup(
        lattice_help::HelpContent::from_lines("page", vec!["one line".to_string()]),
        PopupPlacement::Centered,
    );
    assert!(editor.popup_focused, "test premise: the popup has focus");

    editor.handle_effect(Effect::ShowJump {
        target: first,
        position: Position::new(3, 1),
        anchor: 0,
    });

    assert!(!editor.popup_focused, "the popup was left");
    assert_eq!(editor.document_buffer_id, first);
    assert_eq!(editor.cursor, Position::new(3, 1));
}

#[test]
fn a_document_has_no_anchor() {
    let (editor, _dir, first, second) = two_buffers();
    let views = views(&editor);

    assert_eq!(views.anchor(first), 0);
    assert_eq!(views.anchor(second), 0);
}
