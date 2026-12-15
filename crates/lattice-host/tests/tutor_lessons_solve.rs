//! Every tutor lesson can be played through, the way a user plays it.
//!
//! For each exercise: the tutor has put the cursor on its practice text, the
//! exercise is not done yet, and typing its reference `solution` completes it
//! in exactly `par` moves, so the tutor records it as done and moves to the
//! next. A manual exercise
//! is skipped with `<C-s>`, after replaying its solution when it has one (a
//! later exercise can depend on it: 3.2.2 pastes what 3.2.1 yanked). At the
//! end the lesson is complete.
//!
//! ## The trap this closes
//!
//! Nothing drove a lesson before this test. Exercise 1.7 checked the
//! instruction line instead of the `HELL0 WORLD` line under it, so doing it
//! right could never pass. Exercise 2.4 checked for text that was already
//! there, so it passed before you started. The headerline moved on while the
//! cursor stayed put. All of it shipped, because the only test was that the
//! sidecars parse. Replaying the solutions also found `dispatch_chord`
//! dropping operators.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_grammar::ModalState;
use lattice_host::editor::Editor;
use lattice_host::tutor::{Outcome, TutorSession};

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

fn live(editor: &Editor) -> TutorSession {
    editor
        .tutor_buffer
        .and_then(|b| editor.buffer_locals.get(&b))
        .and_then(|l| l.get::<TutorSession>())
        .cloned()
        .expect("a live tutor session")
}

/// An editor with lesson `lesson` open, keeping high scores in a scratch
/// file so the test never writes the user's.
fn open(lesson: u32) -> (Editor, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = Editor::boot(CoreDocument::from_text(""));
    editor.tutor_scores_path = Some(dir.path().join("tutor-scores.toml"));
    editor.do_tutor(Some(lesson));
    (editor, dir)
}

fn solve(lesson: u32) {
    let (mut editor, _scores) = open(lesson);
    let exercises = live(&editor).exercises;
    // Every par that does not match its solution, so one run reports them all.
    let mut wrong_par = Vec::new();

    for (i, ex) in exercises.iter().enumerate() {
        let id = &ex.id;
        let session = live(&editor);
        assert_eq!(
            session.current, i,
            "the tutor should be on exercise {id}; results so far {:?}",
            session.results
        );
        let before = text(&editor);
        let lines: Vec<&str> = before.lines().collect();
        let start = session
            .start_position(i, &lines)
            .unwrap_or_else(|| panic!("exercise {id}: label {:?} is gone", ex.label));
        assert_eq!(
            cursor(&editor),
            Some(start),
            "exercise {id}: the cursor is put on its practice text"
        );
        assert!(
            !session.exercise_done(i, &lines, cursor(&editor)),
            "exercise {id} is done before its solution"
        );

        if ex.is_manual() {
            if !ex.solution.is_empty() {
                press(&mut editor, &ex.solution);
            }
            press(&mut editor, "<C-s>");
            assert_eq!(live(&editor).results[i], Some(Outcome::Marked), "{id}");
            continue;
        }
        assert!(
            !ex.solution.is_empty(),
            "exercise {id} is checked but has no solution"
        );
        press(&mut editor, &ex.solution);
        assert_eq!(
            editor.modal,
            ModalState::Normal,
            "exercise {id}: {:?} must end in Normal mode",
            ex.solution
        );
        let after = live(&editor);
        match after.results[i] {
            Some(Outcome::Done { moves, par }) if moves == par => {}
            Some(Outcome::Done { moves, par }) => {
                wrong_par.push(format!("{id}: par = {moves} (sidecar says {par})"));
            }
            other => {
                let now = text(&editor);
                let lines: Vec<&str> = now.lines().collect();
                let block = after.block(i, &lines).map(|b| b.text(&lines));
                panic!(
                    "exercise {id}: after {:?} it is {other:?}; the block reads {block:?}, cursor {:?}",
                    ex.solution, editor.cursor
                );
            }
        }
    }
    assert!(live(&editor).is_complete(), "lesson {lesson} ends complete");
    assert!(
        wrong_par.is_empty(),
        "lesson {lesson}: par is the moves its solution takes:\n{}",
        wrong_par.join("\n")
    );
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

// ---- Moving through a lesson -------------------------------------------

/// Lesson 2's first block: `The quick brown fox …`.
const QUICK: &str = "The quick brown fox jumps over the lazy dog.";

fn block_text(editor: &Editor, index: usize) -> String {
    let now = text(editor);
    let lines: Vec<&str> = now.lines().collect();
    live(editor)
        .block(index, &lines)
        .map(|b| b.text(&lines))
        .unwrap_or_default()
}

#[test]
fn an_edit_that_is_not_the_answer_does_not_advance() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "wdw");
    assert_eq!(
        block_text(&editor, 0),
        "The brown fox jumps over the lazy dog."
    );
    let s = live(&editor);
    assert_eq!(s.current, 0);
    assert_eq!(s.results[0], None);
}

#[test]
fn the_answer_moves_on_and_flashes_the_result() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "wdiw");
    let s = live(&editor);
    assert_eq!(s.current, 1);
    assert_eq!(s.score(), 300, "four moves, par four");
    assert!(
        matches!(
            s.flash.map(|f| f.outcome),
            Some(Outcome::Done { moves: 4, .. })
        ),
        "w d i w is four moves: {:?}",
        s.flash
    );
    let header = s.exercises[1].label.clone();
    assert!(
        text(&editor).lines().nth(editor.cursor.line as usize - 2) == Some(header.as_str()),
        "the cursor sits on 2.2.1's practice line, two below its label"
    );
    // The next move clears the flash.
    press(&mut editor, "l");
    assert_eq!(live(&editor).flash, None);
}

#[test]
fn the_next_section_heading_is_at_the_top_of_the_view() {
    let (mut editor, _scores) = open(2);
    editor.viewport_height = 40;
    press(&mut editor, "wdiw");
    let now = text(&editor);
    let top = now.lines().nth(editor.scroll as usize).unwrap();
    assert_eq!(top, "## 2.2 The Operators");
}

#[test]
fn ctrl_s_skips_for_no_points() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "<C-s>");
    let s = live(&editor);
    assert_eq!(s.current, 1);
    assert_eq!(s.results[0], Some(Outcome::Skipped));
    assert_eq!(s.score(), 0);
    assert_eq!(
        block_text(&editor, 0),
        QUICK,
        "skipping leaves the text alone"
    );
}

#[test]
fn ctrl_k_goes_back_and_restores_the_practice_text() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "wdiw");
    assert_eq!(live(&editor).current, 1);
    press(&mut editor, "<C-k>");
    let s = live(&editor);
    assert_eq!(s.current, 0);
    assert_eq!(s.results[0], None);
    assert_eq!(block_text(&editor, 0), QUICK);
    let start = s.start_position(0, &text(&editor).lines().collect::<Vec<_>>());
    assert_eq!(cursor(&editor), start);
    // And it can be done again.
    press(&mut editor, "wdiw");
    assert_eq!(live(&editor).current, 1);
    assert_eq!(live(&editor).score(), 300, "at par again");
}

#[test]
fn ctrl_k_restore_is_one_undo() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "wdiw<C-k>");
    assert_eq!(block_text(&editor, 0), QUICK);
    press(&mut editor, "u");
    assert_eq!(
        block_text(&editor, 0),
        "The  brown fox jumps over the lazy dog."
    );
}

#[test]
fn an_exercise_done_while_reading_ahead_counts_as_done_early() {
    let (mut editor, _scores) = open(2);
    // Do 2.2.2 (uppercase "wrong") while still on 2.1, then 2.1.
    let now = text(&editor);
    let lines: Vec<&str> = now.lines().collect();
    let (line, _) = live(&editor).start_position(2, &lines).unwrap();
    editor.set_cursor(lattice_protocol::position::Position::new(line as u32, 0));
    press(&mut editor, "wgUiw");
    assert_eq!(live(&editor).current, 0, "2.1 is still current");
    let (line, _) = live(&editor).start_position(0, &lines).unwrap();
    editor.set_cursor(lattice_protocol::position::Position::new(line as u32, 0));
    press(&mut editor, "wdiw");
    // 2.2.1 (duplicate a line) is manual, so the tutor waits there.
    let s = live(&editor);
    assert_eq!(s.current, 1);
    press(&mut editor, "<C-s>");
    let s = live(&editor);
    assert_eq!(s.results[2], Some(Outcome::DoneEarly));
    assert_eq!(s.current, 3);
}

/// In a lesson `<CR>` and `<C-j>` decline, so they do what they do in any
/// other buffer. Neither skips the exercise.
#[test]
fn enter_does_not_skip_in_a_lesson() {
    let (mut editor, _scores) = open(2);
    let mut plain = Editor::boot(CoreDocument::from_text(text(&editor)));
    plain.set_cursor(editor.cursor);
    for key in ["<CR>", "<C-j>"] {
        let before = (editor.moves, plain.moves);
        press(&mut editor, key);
        press(&mut plain, key);
        assert_eq!(
            editor.moves - before.0,
            plain.moves - before.1,
            "{key} costs the moves it costs outside the tutor, not one more for declining"
        );
        assert_eq!(
            editor.cursor, plain.cursor,
            "{key} moves as it does outside the tutor"
        );
        assert_eq!(
            text(&editor),
            text(&plain),
            "{key} edits as it does outside the tutor"
        );
        assert_eq!(live(&editor).current, 0, "{key} does not skip");
        assert_eq!(live(&editor).results[0], None);
    }
}

#[test]
fn enter_on_the_lesson_card_opens_the_next_lesson() {
    let (mut editor, _scores) = open(2);
    let n = live(&editor).exercises.len();
    for _ in 0..n {
        press(&mut editor, "<C-s>");
    }
    assert!(live(&editor).is_complete());
    press(&mut editor, "<CR>");
    let s = live(&editor);
    assert_eq!(s.lesson, 3);
    assert_eq!(s.current, 0);
}

#[test]
fn a_completed_lesson_saves_its_high_score() {
    let (mut editor, scores) = open(2);
    press(&mut editor, "wdiw");
    let n = live(&editor).exercises.len();
    for _ in 1..n {
        press(&mut editor, "<C-s>");
    }
    assert!(live(&editor).is_complete());
    let saved =
        lattice_host::tutor::TutorScores::load_or_default(&scores.path().join("tutor-scores.toml"));
    assert_eq!(saved.high_score(2), 300);
    // A reopened lesson shows it.
    editor.do_tutor(Some(2));
    assert_eq!(live(&editor).high_score, 300);
}

/// `:tutor N` restarts the lesson, from fresh text, whether it is the lesson
/// on screen (edited, so unsaved) or one left open in another buffer.
#[test]
fn reopening_a_lesson_restarts_it() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "wdiw");
    editor.do_tutor(Some(2));
    assert_eq!(live(&editor).current, 0, "the same lesson, edited");
    assert_eq!(block_text(&editor, 0), QUICK);

    press(&mut editor, "wdiw");
    editor.do_tutor(Some(3));
    editor.do_tutor(Some(2));
    assert_eq!(live(&editor).lesson, 2, "a lesson left in another buffer");
    assert_eq!(live(&editor).current, 0);
    assert_eq!(block_text(&editor, 0), QUICK);
}

// ---- Moves, par and the hint -------------------------------------------

/// The headerline the live session draws.
fn headerline(editor: &Editor) -> String {
    let mut view = lattice_host::tutor::TutorViewState::default();
    view.update_for_display(&live(editor));
    view.text()
}

#[test]
fn a_slower_run_earns_fewer_stars() {
    let (mut editor, _scores) = open(2);
    // 2.4 is `3dw`, par 3; `dwdwdw` gets there in twice that.
    for _ in 0..6 {
        press(&mut editor, "<C-s>");
    }
    assert_eq!(live(&editor).exercises[live(&editor).current].id, "2.4");
    press(&mut editor, "dwdwdw");
    let s = live(&editor);
    assert_eq!(
        s.flash.map(|f| f.outcome),
        Some(Outcome::Done { moves: 6, par: 3 })
    );
    assert_eq!(s.score(), 200, "twice par is two stars");
    assert!(
        headerline(&editor).starts_with(" ✓ ★★☆ 6/3"),
        "{}",
        headerline(&editor)
    );
}

#[test]
fn the_hint_shows_once_an_exercise_passes_twice_par() {
    let (mut editor, _scores) = open(2);
    // 2.1, par 4: eight moves that change nothing keep the hint away.
    press(&mut editor, "llllhhhh");
    assert!(
        !headerline(&editor).contains("Hint:"),
        "{}",
        headerline(&editor)
    );
    press(&mut editor, "l");
    assert!(
        headerline(&editor).contains("Hint:"),
        "{}",
        headerline(&editor)
    );
    assert!(
        !headerline(&editor).contains("SCORE"),
        "the hint replaces the score"
    );
}

#[test]
fn a_macro_replay_costs_the_keys_that_start_it() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "qallllq");
    let before = editor.moves;
    press(&mut editor, "@a");
    // `@`, `a`, and the replay action `@a` queues; not the four `l`s.
    assert_eq!(editor.moves - before, 3);
    let before = editor.moves;
    press(&mut editor, "@@");
    assert_eq!(editor.moves - before, 3);
    assert_eq!(editor.unmoved_actions, 0, "the budget is spent");
}

#[test]
fn renderer_housekeeping_is_not_a_move() {
    let (mut editor, _scores) = open(2);
    let before = editor.moves;
    for _ in 0..10 {
        let _ = editor.dispatch(lattice_host::action::Action::EnsureCursorVisible);
    }
    assert_eq!(editor.moves, before);
    assert!(!headerline(&editor).contains("Hint:"));
}
