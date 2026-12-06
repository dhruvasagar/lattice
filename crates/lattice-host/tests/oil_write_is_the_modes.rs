//! `:w` in an oil listing is oil-mode's: its `write_action` applies the
//! listing's edits to the directory, through the same seam any form buffer
//! uses, rather than through a branch on the buffer's kind inside the host's
//! file write.
//!
//! Driven through the real `:w` (an ex line), because the seam is what decides
//! between "apply this form" and "write this text to a file". The re-list that
//! follows an apply is an effect the renderer peers apply; the peer-conformance
//! scenario `oil_w_applies_the_listing_and_lists_the_directory_again` runs that
//! half through each peer.

#![allow(clippy::unwrap_used)]

use lattice_core::Document as CoreDocument;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;
use lattice_protocol::edit::Edit;
use lattice_protocol::position::{Position, Range};

fn boot() -> Editor {
    lattice_plugin_loader::disable_autoload();
    Editor::boot(CoreDocument::from_text("scratch\n"))
}

fn ex(editor: &mut Editor, line: &str) -> DispatchOutcome {
    let mut out = DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
    out
}

fn listing_text(editor: &Editor) -> String {
    editor.document.snapshot().buffer.as_string()
}

fn echo(editor: &Editor) -> String {
    editor
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

/// A listing of a directory holding `a.txt` and `b.txt`, with `a.txt` (line 0)
/// renamed to `c.txt` in the text and the cursor on it.
fn listing_with_a_rename(dir: &std::path::Path) -> Editor {
    std::fs::write(dir.join("a.txt"), "kept\n").unwrap();
    std::fs::write(dir.join("b.txt"), "").unwrap();
    let mut editor = boot();
    editor.do_open_oil(Some(dir.to_path_buf()));
    assert_eq!(listing_text(&editor), "a.txt\nb.txt");
    let first = Range::new(Position::new(0, 0), Position::new(0, 5));
    lattice_runtime::block_on(editor.document.apply_edit(Edit::replace(first, "c.txt"))).unwrap();
    editor.cursor = Position::new(0, 0);
    editor
}

#[test]
fn w_applies_the_listing_and_asks_for_it_listed_again_on_its_entry() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = listing_with_a_rename(dir.path());

    let out = ex(&mut editor, "w");

    assert!(!dir.path().join("a.txt").exists(), "{}", echo(&editor));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("c.txt")).unwrap(),
        "kept\n",
        "a rename keeps the file's content"
    );
    assert_eq!(
        echo(&editor),
        format!("oil: applied changes in {}", dir.path().display())
    );
    // The directory is listed again with the cursor on the entry it was on,
    // which the sort may move: `c.txt` now sorts after `b.txt`.
    let relist = out.effects.iter().find_map(|e| match e {
        lattice_grammar::Effect::OilNavigate { dir: d, focus, .. } => {
            Some((d.clone(), focus.clone()))
        }
        _ => None,
    });
    assert_eq!(
        relist,
        Some((dir.path().to_path_buf(), Some("c.txt".to_string()))),
        "{:?}",
        out.effects
    );
}

#[test]
fn w_with_a_path_writes_a_copy_of_the_listing_and_applies_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let copy = out.path().join("listing.txt");
    let mut editor = listing_with_a_rename(dir.path());

    let _ = ex(&mut editor, &format!("w {}", copy.display()));

    assert!(
        dir.path().join("a.txt").exists() && !dir.path().join("c.txt").exists(),
        "`:w <path>` is not the form's submit: the directory is untouched"
    );
    assert_eq!(
        std::fs::read_to_string(&copy).unwrap().trim_end(),
        "c.txt\nb.txt"
    );
}

/// A listing of a directory holding `a.txt` and a directory `sub`, with the
/// `sub` row (line 0, directories sort first) deleted. `sub` holds a file
/// when `full`.
fn listing_with_a_directory_deleted(dir: &std::path::Path, full: bool) -> Editor {
    std::fs::create_dir(dir.join("sub")).unwrap();
    if full {
        std::fs::write(dir.join("sub").join("keep.txt"), "precious\n").unwrap();
    }
    std::fs::write(dir.join("a.txt"), "").unwrap();
    let mut editor = boot();
    editor.do_open_oil(Some(dir.to_path_buf()));
    assert_eq!(listing_text(&editor), "sub\na.txt");
    let row = Range::new(Position::new(0, 0), Position::new(1, 0));
    lattice_runtime::block_on(editor.document.apply_edit(Edit::delete(row))).unwrap();
    editor.cursor = Position::new(0, 0);
    editor
}

fn dialog_open(editor: &Editor) -> bool {
    editor
        .picker
        .as_ref()
        .is_some_and(|p| p.transient.is_some())
}

fn key(editor: &mut Editor, chord: lattice_protocol::chord::KeyChord) {
    let mut partial = Vec::new();
    let _ = editor.dispatch_chord(chord, &mut partial);
}

#[test]
fn w_asks_before_deleting_a_directory_that_holds_something() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = listing_with_a_directory_deleted(dir.path(), true);

    let _ = ex(&mut editor, "w");

    assert!(
        dialog_open(&editor),
        "`:w` asks first; echo: {}",
        echo(&editor)
    );
    assert!(
        dir.path().join("sub/keep.txt").exists(),
        "nothing is deleted before the answer"
    );
    key(&mut editor, lattice_protocol::chord::KeyChord::char('y'));
    assert!(
        !dir.path().join("sub").exists(),
        "`y` deletes it; echo: {}",
        echo(&editor)
    );
}

#[test]
fn escaping_the_question_deletes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = listing_with_a_directory_deleted(dir.path(), true);

    let _ = ex(&mut editor, "w");
    assert!(dialog_open(&editor));
    key(
        &mut editor,
        lattice_protocol::chord::KeyChord::special(lattice_protocol::chord::SpecialKey::Esc),
    );

    assert!(!dialog_open(&editor));
    assert!(dir.path().join("sub/keep.txt").exists());
}

#[test]
fn w_deletes_an_empty_directory_without_asking() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = listing_with_a_directory_deleted(dir.path(), false);

    let _ = ex(&mut editor, "w");

    assert!(!dialog_open(&editor));
    assert!(!dir.path().join("sub").exists(), "{}", echo(&editor));
}

#[test]
fn with_confirm_delete_off_w_does_not_ask() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = listing_with_a_directory_deleted(dir.path(), true);
    let _ = ex(&mut editor, "set nooil.confirm-delete");

    let _ = ex(&mut editor, "w");

    assert!(!dialog_open(&editor));
    assert!(!dir.path().join("sub").exists(), "{}", echo(&editor));
}
