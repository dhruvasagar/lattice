//! `Editor::dispatch_chord` runs operators and counts, as a pressed key does.
//!
//! ## The trap this closes
//!
//! `d`, `y`, `c` and the other operators arm operator-pending by extending
//! the editor's own partial chord. Both renderers resolve the next key
//! against that, but `dispatch_chord` resolved it against the vector its
//! caller passed in, which never saw the operator. So through
//! `dispatch_chord`, `diw` ran as `d`, then `i` (Insert), then a typed `w`, and
//! `yy` was two lone `y`s. It also passed no count, so `3dw` lost its 3.
//! Every test and plugin harness that drives keys this way was blind to
//! operators, and the tutor's lesson test was the first to notice.
//!
//! A caller that passes a fresh vector per key has to work too: the editor
//! holds the prefix, and the caller's vector only mirrors it.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_grammar::ModalState;
use lattice_host::editor::Editor;

fn text(editor: &Editor) -> String {
    editor.document.snapshot().buffer.as_string()
}

/// One vector shared across the sequence, as most harnesses do.
fn press(editor: &mut Editor, keys: &str) {
    let mut partial = Vec::new();
    for chord in lattice_protocol::parse_chord_sequence(keys).unwrap() {
        let _ = editor.dispatch_chord(chord, &mut partial);
    }
}

/// A fresh vector for every key.
fn press_each_fresh(editor: &mut Editor, keys: &str) {
    for chord in lattice_protocol::parse_chord_sequence(keys).unwrap() {
        let _ = editor.dispatch_chord(chord, &mut Vec::new());
    }
}

#[test]
fn an_operator_takes_a_text_object() {
    let mut editor = Editor::boot(CoreDocument::from_text("The quick brown fox.\n"));
    press(&mut editor, "wdiw");
    assert_eq!(editor.modal, ModalState::Normal, "diw never enters Insert");
    assert_eq!(text(&editor), "The  brown fox.\n");
}

#[test]
fn a_doubled_operator_is_linewise() {
    let mut editor = Editor::boot(CoreDocument::from_text("one\ntwo\n"));
    press(&mut editor, "yyp");
    assert_eq!(text(&editor), "one\none\ntwo\n");
}

#[test]
fn a_count_reaches_the_operator() {
    let mut editor = Editor::boot(CoreDocument::from_text("one two three four\n"));
    press(&mut editor, "3dw");
    assert_eq!(text(&editor), "four\n");
}

#[test]
fn a_register_prefix_reaches_the_yank_and_the_paste() {
    let mut editor = Editor::boot(CoreDocument::from_text("keep\nother\n"));
    press(&mut editor, "\"ayyjddk\"ap");
    assert_eq!(text(&editor), "keep\nkeep\n");
}

#[test]
fn a_fresh_vector_per_key_still_completes_the_sequence() {
    let mut editor = Editor::boot(CoreDocument::from_text("alpha beta\n"));
    press_each_fresh(&mut editor, "wdiw");
    assert_eq!(text(&editor), "alpha \n");
    assert_eq!(editor.modal, ModalState::Normal);
}

#[test]
fn the_callers_vector_mirrors_the_pending_prefix() {
    let mut editor = Editor::boot(CoreDocument::from_text("alpha\n"));
    let mut partial = Vec::new();
    let d = lattice_protocol::parse_chord_sequence("d").unwrap()[0];
    let _ = editor.dispatch_chord(d, &mut partial);
    assert_eq!(
        partial, editor.partial_chord,
        "operator-pending shows in the caller's copy"
    );
    assert!(!partial.is_empty());
}
