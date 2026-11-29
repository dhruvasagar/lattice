//! `:diffsplit` leaves the file it was run from where it was.
//!
//! Splitting copies the pane's saved cursor, and focus then moves to the
//! new pane. A cursor not saved first is lost, and the file jumps to
//! wherever it was when its pane last lost focus.

#![allow(clippy::unwrap_used)]

use lattice_core::Document as CoreDocument;
use lattice_host::editor::Editor;
use lattice_protocol::position::Position;

#[tokio::test(flavor = "multi_thread")]
async fn the_pane_a_diffsplit_is_run_from_keeps_its_cursor() {
    let dir = tempfile::TempDir::new().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "one\ntwo\nthree\n").unwrap();
    std::fs::write(&b, "one\n2\nthree\n").unwrap();

    let mut editor = Editor::boot(CoreDocument::open(&a).unwrap());
    let origin = editor.pane_tree.active().id;
    editor.cursor = Position::new(2, 3);

    editor.do_diffsplit(b, None);
    assert_ne!(
        editor.pane_tree.active().id,
        origin,
        "precondition: the diff focuses the new pane"
    );

    let idx = editor.pane_tree.index_of(origin).unwrap();
    editor.activate_pane(idx);
    assert_eq!(editor.cursor, Position::new(2, 3));
}
