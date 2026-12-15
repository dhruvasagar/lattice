//! Every checked tutor exercise can be done, and is not done before you try.
//!
//! For each lesson, each exercise with a reference `solution` is replayed from
//! the position the tutor starts it at. The exercise must not be done before
//! the keys and must be done after them, and the keys must leave the editor in
//! Normal mode, where the tutor counts an exercise as done.
//!
//! ## The trap this closes
//!
//! Nothing drove a lesson before this test. Exercise 1.7 checked the
//! instruction line instead of the `HELL0 WORLD` line under it, so doing it
//! right could never pass. Exercise 2.4 checked for text that was already
//! there, so it passed before you started. Both shipped, because the only test
//! was that the sidecars parse.
//!
//! Manual exercises replay their solution too, when they have one, because a
//! later exercise can depend on it: 3.2.2 pastes what 3.2.1 yanked.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_grammar::ModalState;
use lattice_host::editor::Editor;
use lattice_host::tutor::TutorSession;
use lattice_protocol::position::Position;

fn press(editor: &mut Editor, keys: &str) {
    let chords = lattice_protocol::parse_chord_sequence(keys)
        .unwrap_or_else(|e| panic!("key sequence {keys:?} does not parse: {e:?}"));
    let mut partial = Vec::new();
    for chord in chords {
        let _ = editor.dispatch_chord(chord, &mut partial);
    }
}

fn text(editor: &Editor) -> String {
    editor.document.snapshot().buffer.as_string()
}

fn cursor(editor: &Editor) -> Option<(usize, usize)> {
    Some((editor.cursor.line as usize, editor.cursor.byte as usize))
}

fn solve(lesson: u32) {
    let mut editor = Editor::boot(CoreDocument::from_text(""));
    editor.do_tutor(Some(lesson));
    let session = editor
        .buffer_locals
        .get(&editor.document_buffer_id)
        .and_then(|l| l.get::<TutorSession>())
        .cloned()
        .unwrap_or_else(|| panic!("lesson {lesson} opened without a tutor session"));

    for (i, ex) in session.exercises.iter().enumerate() {
        let id = &ex.id;
        if ex.solution.is_empty() {
            assert!(
                ex.is_manual(),
                "exercise {id} is checked but has no solution"
            );
            continue;
        }
        let before = text(&editor);
        let lines: Vec<&str> = before.lines().collect();
        let (line, col) = session
            .start_position(i, &lines)
            .unwrap_or_else(|| panic!("exercise {id}: label {:?} is gone", ex.label));
        editor.set_cursor(Position::new(line as u32, col as u32));
        assert!(
            !session.exercise_done(i, &lines, cursor(&editor)),
            "exercise {id} is done before its solution"
        );

        press(&mut editor, &ex.solution);
        assert_eq!(
            editor.modal,
            ModalState::Normal,
            "exercise {id}: {:?} must end in Normal mode",
            ex.solution
        );
        if ex.is_manual() {
            continue;
        }
        let after = text(&editor);
        let lines: Vec<&str> = after.lines().collect();
        let block = session
            .block(i, &lines)
            .map(|b| b.text(&lines))
            .unwrap_or_default();
        assert!(
            session.exercise_done(i, &lines, cursor(&editor)),
            "exercise {id}: after {:?} the block reads {block:?}, cursor {:?}",
            ex.solution,
            editor.cursor
        );
    }
}

#[test]
fn lesson_1_solves() {
    solve(1);
}

#[test]
fn lesson_2_solves() {
    solve(2);
}

#[test]
fn lesson_3_solves() {
    solve(3);
}

#[test]
fn lesson_4_solves() {
    solve(4);
}

#[test]
fn lesson_5_solves() {
    solve(5);
}

#[test]
fn lesson_6_solves() {
    solve(6);
}

#[test]
fn lesson_7_solves() {
    solve(7);
}
