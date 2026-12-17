//! Every tutor lesson can be played through, the way a user plays it.
//!
//! The lesson is played in its section view, one section at a time. For each
//! exercise: `<C-j>` brings its section on screen once the one before is
//! clear, the tutor has put the cursor on its practice text, the exercise is
//! not done yet, and typing its reference `solution` completes it in exactly
//! `par` moves, so the tutor records it as done. A manual exercise is marked
//! done with `<C-s>`, after replaying its solution when it has one (a later
//! exercise can depend on it: 3.2.2 pastes what 3.2.1 yanked). At the end the
//! lesson is complete.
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
use lattice_protocol::position::Position;

fn press(editor: &mut Editor, keys: &str) {
    let chords = lattice_protocol::parse_chord_sequence(keys)
        .unwrap_or_else(|e| panic!("key sequence {keys:?} does not parse: {e:?}"));
    let mut partial = Vec::new();
    for chord in chords {
        let _ = editor.dispatch_chord(chord, &mut partial);
    }
}

/// The lesson's text, from the lesson buffer whichever pane shows it.
fn text(editor: &Editor) -> String {
    let source = editor.tutor_buffer.expect("a lesson is open");
    editor
        .buffers
        .document_handle(source)
        .expect("the lesson buffer has a document")
        .snapshot()
        .buffer
        .as_string()
}

/// The first lesson line the focused pane shows: the section view's
/// excerpt start, or 0 on the whole document.
fn offset(editor: &Editor) -> u32 {
    let Some(view) = editor
        .tutor_view
        .filter(|v| *v == editor.active_pane_buffer_id())
    else {
        return 0;
    };
    editor
        .services
        .get::<lattice_multibuffer::MultibufferRegistryHandle>()
        .and_then(|reg| reg.handle(view))
        .and_then(|h| h.excerpts().first().map(|e| e.start_line))
        .unwrap_or(0)
}

/// The cursor, as a position in the lesson.
fn cursor(editor: &Editor) -> Option<(usize, usize)> {
    let line = editor.cursor.line + offset(editor);
    Some((line as usize, editor.cursor.byte as usize))
}

/// Put the cursor at lesson line `line`, in the focused pane's coordinates.
fn put_cursor(editor: &mut Editor, line: usize) {
    let at = (line as u32).saturating_sub(offset(editor));
    editor.set_cursor(Position::new(at, 0));
}

fn live(editor: &Editor) -> TutorSession {
    editor
        .tutor_buffer
        .and_then(|b| editor.buffer_locals.get(&b))
        .and_then(|l| l.get::<TutorSession>())
        .cloned()
        .expect("a live tutor session")
}

/// Whether the current exercise is in the section on screen.
fn on_screen(editor: &Editor) -> bool {
    let s = live(editor);
    let now = text(editor);
    let lines: Vec<&str> = now.lines().collect();
    let secs = s.sections(&lines);
    s.exercise_section(s.current, &lines, &secs) == Some(s.section)
}

/// Press `<C-j>` until the current exercise is on screen, as a player does
/// at each cleared section.
fn enter(editor: &mut Editor) {
    for _ in 0..64 {
        if live(editor).is_complete() || on_screen(editor) {
            return;
        }
        press(editor, "<C-j>");
    }
    panic!("<C-j> never reached exercise {}", live(editor).current);
}

/// An editor with lesson `lesson` open in its section view, keeping high
/// scores in a scratch file so the test never writes the user's.
fn open_raw(lesson: u32) -> (Editor, tempfile::TempDir) {
    let (mut editor, dir) = bare_editor();
    editor.do_tutor(Some(lesson));
    (editor, dir)
}

/// An editor for the tutor, keeping high scores in a scratch file so the test
/// never writes the user's.
fn bare_editor() -> (Editor, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let editor = editor_in(dir.path());
    (editor, dir)
}

/// An editor keeping the tutor's scores and progress in `dir`: a second one
/// on the same `dir` is the editor started again.
fn editor_in(dir: &std::path::Path) -> Editor {
    let mut editor = Editor::boot(CoreDocument::from_text(""));
    editor.tutor_scores_path = Some(dir.join("tutor-scores.toml"));
    // Tall enough that a section's heading and its practice text share
    // the screen, as they do in a terminal.
    editor.viewport_height = 40;
    editor
}

/// As [`open_raw`], on the first exercise.
fn open(lesson: u32) -> (Editor, tempfile::TempDir) {
    let (mut editor, dir) = open_raw(lesson);
    enter(&mut editor);
    (editor, dir)
}

fn solve(lesson: u32) {
    // `:search` spawns its scan on the ambient runtime, as it does in the
    // editor.
    let _runtime = lattice_runtime::shared_runtime().enter();
    let (mut editor, _scores) = open(lesson);
    let exercises = live(&editor).exercises;
    // Every par that does not match its solution, so one run reports them all.
    let mut wrong_par = Vec::new();

    for (i, ex) in exercises.iter().enumerate() {
        let id = &ex.id;
        enter(&mut editor);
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
            !session.exercise_done(i, &lines, cursor(&editor), &editor.tutor_world()),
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
                    ex.solution,
                    cursor(&editor)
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

// ---- One section at a time ---------------------------------------------

/// The text the focused pane shows.
fn pane_text(editor: &Editor) -> String {
    editor.document.snapshot().buffer.as_string()
}

#[test]
fn a_lesson_opens_on_its_first_section_alone() {
    let (editor, _scores) = open_raw(2);
    assert_eq!(editor.active_pane_buffer_id(), editor.tutor_view.unwrap());
    let shown = pane_text(&editor);
    assert!(shown.starts_with("# Lesson 2"), "{shown}");
    assert!(!shown.contains("## 2.1"), "only the introduction: {shown}");
    assert!(
        text(&editor).contains("## 2.1"),
        "the lesson itself is whole"
    );
}

#[test]
fn ctrl_j_goes_on_once_the_section_is_clear() {
    let (mut editor, _scores) = open(2);
    let shown = pane_text(&editor);
    assert!(shown.starts_with("## 2.1"), "{shown}");
    assert!(!shown.contains("## 2.2"), "{shown}");
    press(&mut editor, "<C-j>");
    assert!(
        pane_text(&editor).starts_with("## 2.1"),
        "2.1 is not done yet"
    );
    assert_eq!(live(&editor).results[0], None, "and <C-j> did not skip it");
    press(&mut editor, "wdiw");
    assert_eq!(live(&editor).results[0].map(|o| o.stars()), Some(3));
    assert!(
        pane_text(&editor).starts_with("## 2.1"),
        "the view stays on a cleared section"
    );
    assert!(
        headerline(&editor).contains("<C-j> next section"),
        "{}",
        headerline(&editor)
    );
    press(&mut editor, "<C-j>");
    let shown = pane_text(&editor);
    assert!(shown.starts_with("## 2.2 The Operators"), "{shown}");
    assert_eq!(editor.scroll, 0, "the heading is at the top");
    let s = live(&editor);
    let lines_now = text(&editor);
    let lines: Vec<&str> = lines_now.lines().collect();
    assert_eq!(cursor(&editor), s.start_position(s.current, &lines));
}

#[test]
fn ctrl_k_goes_back_a_section_and_ctrl_j_returns() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "wdiw<C-j>");
    assert!(pane_text(&editor).starts_with("## 2.2"));
    press(&mut editor, "<C-k>");
    assert!(pane_text(&editor).starts_with("## 2.1"));
    assert_eq!(
        live(&editor).results[0].map(|o| o.stars()),
        Some(3),
        "going back resets nothing"
    );
    press(&mut editor, "<C-k><C-k>");
    assert!(
        pane_text(&editor).starts_with("# Lesson 2"),
        "back to the introduction"
    );
    press(&mut editor, "<C-j><C-j>");
    assert!(
        pane_text(&editor).starts_with("## 2.2"),
        "every section behind is clear"
    );
}

#[test]
fn a_skip_that_clears_a_section_goes_on() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "<C-s>");
    let s = live(&editor);
    assert_eq!(s.results[0], Some(Outcome::Skipped));
    assert_eq!(s.score(), 0);
    assert!(
        pane_text(&editor).starts_with("## 2.2"),
        "{}",
        pane_text(&editor)
    );
    assert_eq!(s.current, 1);
}

#[test]
fn growing_a_practice_block_keeps_the_section_in_view() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "wdiw<C-j>");
    // 2.2.1 is "duplicate this line": `yyp` adds a line to the section.
    let before = pane_text(&editor).lines().count();
    press(&mut editor, "yyp");
    let after = pane_text(&editor);
    assert_eq!(after.lines().count(), before + 1, "{after}");
    assert!(
        after.contains("Uppercase \"wrong\""),
        "the rest of the section is still shown: {after}"
    );
}

#[test]
fn widening_keeps_the_lesson_playable() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, ":widen<CR>");
    assert_eq!(editor.active_pane_buffer_id(), editor.tutor_buffer.unwrap());
    let s = live(&editor);
    let now = text(&editor);
    let lines: Vec<&str> = now.lines().collect();
    put_cursor(&mut editor, s.start_position(0, &lines).unwrap().0);
    press(&mut editor, "wdiw");
    assert!(
        matches!(live(&editor).results[0], Some(Outcome::Done { .. })),
        "{:?}",
        live(&editor).results[0]
    );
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
    // The next move clears the flash.
    press(&mut editor, "l");
    assert_eq!(live(&editor).flash, None);
}

/// A section holding two exercises, which no shipped lesson has.
const TWO_IN_ONE: lattice_host::tutor::ShippedLesson = lattice_host::tutor::ShippedLesson {
    text: "# Two\n\n## T.1 Both\n\n---> First\n\nfirst\n\n---> Second\n\nsecond\n\n---\n",
    exercises: r#"
[[exercises]]
id       = "T.1.1"
title    = "First"
label    = "---> First"
solution = "x"
par      = 1
[exercises.done]
text = "irst"

[[exercises]]
id       = "T.1.2"
title    = "Second"
label    = "---> Second"
solution = "x"
par      = 1
[exercises.done]
text = "econd"
"#,
    extension: "md",
};

#[test]
fn the_next_exercise_in_a_section_is_seated() {
    let (mut editor, _scores) = bare_editor();
    editor.do_tutor_lesson(99, &TWO_IN_ONE);
    enter(&mut editor);
    press(&mut editor, "x");
    // T.1.1 is done; T.1.2 is in the same section.
    let s = live(&editor);
    assert_eq!(s.exercises[s.current].id, "T.1.2");
    let now = text(&editor);
    let lines: Vec<&str> = now.lines().collect();
    assert_eq!(cursor(&editor), s.start_position(s.current, &lines));
}

#[test]
fn tutor_prev_goes_back_and_restores_the_practice_text() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "wdiw<C-j>");
    assert_eq!(live(&editor).current, 1);
    press(&mut editor, ":tutor-prev<CR>");
    let s = live(&editor);
    assert_eq!(s.current, 0);
    assert_eq!(s.results[0], None);
    assert_eq!(block_text(&editor, 0), QUICK);
    assert!(
        pane_text(&editor).starts_with("## 2.1"),
        "its section is shown"
    );
    let start = s.start_position(0, &text(&editor).lines().collect::<Vec<_>>());
    assert_eq!(cursor(&editor), start);
    // And it can be done again.
    press(&mut editor, "wdiw");
    assert_eq!(live(&editor).results[0].map(|o| o.stars()), Some(3));
    assert_eq!(live(&editor).score(), 300, "at par again");
}

#[test]
fn tutor_prev_restore_is_one_undo() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "wdiw<C-j>:tutor-prev<CR>");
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
    // Widen to read ahead, and do 2.2 (uppercase "wrong") while 2.1 is
    // still current.
    press(&mut editor, ":widen<CR>");
    let now = text(&editor);
    let lines: Vec<&str> = now.lines().collect();
    let (line, _) = live(&editor).start_position(1, &lines).unwrap();
    put_cursor(&mut editor, line);
    press(&mut editor, "wgUiw");
    assert_eq!(live(&editor).current, 0, "2.1 is still current");
    // Then do 2.1: the tutor finds 2.2 done and goes past it.
    let now = text(&editor);
    let lines: Vec<&str> = now.lines().collect();
    let (line, _) = live(&editor).start_position(0, &lines).unwrap();
    put_cursor(&mut editor, line);
    press(&mut editor, "wdiw");
    let s = live(&editor);
    assert_eq!(s.results[1], Some(Outcome::DoneEarly));
    assert_eq!(s.current, 2);
}

#[test]
fn a_section_cleared_by_playing_waits_for_ctrl_j() {
    let (mut editor, _scores) = open(2);
    press(&mut editor, "wdiw");
    assert!(pane_text(&editor).starts_with("## 2.1"));
    assert_eq!(live(&editor).current, 1, "the next exercise is in 2.2");
}

#[test]
fn moving_between_sections_costs_no_moves() {
    let (mut editor, _scores) = open(2);
    let before = editor.moves;
    press(&mut editor, "<C-j><C-k><C-j>");
    assert_eq!(editor.moves, before);
}

/// In a lesson `<CR>` declines, so it does what it does in any other buffer.
/// It does not skip the exercise.
#[test]
fn enter_does_not_skip_in_a_lesson() {
    let (mut editor, _scores) = open(2);
    let mut plain = Editor::boot(CoreDocument::from_text(pane_text(&editor)));
    plain.set_cursor(editor.cursor);
    let before = (editor.moves, plain.moves);
    press(&mut editor, "<CR>");
    press(&mut plain, "<CR>");
    assert_eq!(
        editor.moves - before.0,
        plain.moves - before.1,
        "<CR> costs the moves it costs outside the tutor, not one more for declining"
    );
    assert_eq!(
        editor.cursor, plain.cursor,
        "<CR> moves as it does outside the tutor"
    );
    assert_eq!(live(&editor).current, 0, "<CR> does not skip");
    assert_eq!(live(&editor).results[0], None);
}

#[test]
fn enter_on_the_lesson_card_opens_the_next_lesson() {
    let (mut editor, _scores) = open(2);
    finish_by_skipping(&mut editor);
    press(&mut editor, "<CR>");
    let s = live(&editor);
    assert_eq!(s.lesson, 3);
    assert_eq!(s.current, 0);
}

/// `<C-s>` to the end of the lesson. A section with no exercise left on
/// screen takes a press of its own, to go on.
fn finish_by_skipping(editor: &mut Editor) {
    for _ in 0..200 {
        if live(editor).is_complete() {
            return;
        }
        press(editor, "<C-s>");
    }
    panic!("<C-s> never finished the lesson");
}

#[test]
fn a_completed_lesson_saves_its_high_score() {
    let (mut editor, scores) = open(2);
    press(&mut editor, "wdiw");
    finish_by_skipping(&mut editor);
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
    enter(&mut editor);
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
fn a_slower_run_earns_fewer_diamonds() {
    let (mut editor, _scores) = open(2);
    // 2.7 is `3dw`, par 3; `dwdwdw` gets there in twice that. Skips that
    // clear a section go on to the next, so six reach it.
    for _ in 0..6 {
        press(&mut editor, "<C-s>");
    }
    assert_eq!(live(&editor).exercises[live(&editor).current].id, "2.7");
    press(&mut editor, "dwdwdw");
    let s = live(&editor);
    assert_eq!(
        s.flash.map(|f| f.outcome),
        Some(Outcome::Done { moves: 6, par: 3 })
    );
    assert_eq!(s.score(), 200, "twice par is two diamonds");
    assert!(
        headerline(&editor).starts_with(" ✓ ◆◆◇ 6/3"),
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

// ---- Celebrations ------------------------------------------------------

/// Skip to the lesson card.
fn skip_to_card(editor: &mut Editor) {
    for _ in 0..200 {
        if live(editor).is_complete() {
            return;
        }
        press(editor, "<C-s>");
    }
    panic!("<C-s> never reached the lesson card");
}

/// Every virtual row on the section view, as text: the headerline first,
/// then whatever else is painted above its first line.
fn painted_rows(editor: &Editor) -> Vec<String> {
    let view = editor.tutor_view.expect("a section view");
    editor
        .virtual_row_providers
        .snapshot(view)
        .iter()
        .flat_map(|p| p.collect())
        .map(|row| {
            row.cells
                .iter()
                .filter_map(|c| char::from_u32(c.codepoint))
                .collect::<String>()
        })
        .collect()
}

/// Play a celebration to its end the way the editor actor does, firing the
/// gate whenever it is due, with no key pressed. Returns the frames fired.
fn play_out(editor: &Editor) -> u32 {
    let gates = editor
        .services
        .get::<lattice_mode::idle_gate::IdleGateRegistryHandle>()
        .expect("the idle-gate registry");
    let mut fired = 0;
    while gates.earliest().is_some() {
        gates.fire_elapsed(tokio::time::Instant::now() + std::time::Duration::from_secs(60));
        fired += 1;
        assert!(fired < 100, "the celebration never ends");
    }
    fired
}

/// A scores file that says lessons `lessons` are finished.
fn seed_scores(editor: &Editor, lessons: std::ops::RangeInclusive<u32>) {
    let path = editor.tutor_scores_path.clone().unwrap();
    let body: String = lessons.map(|n| format!("\"{n}\" = 100\n")).collect();
    std::fs::write(path, format!("[lessons]\n{body}")).unwrap();
}

#[test]
fn a_finished_lesson_twinkles_then_settles() {
    let (mut editor, _scores) = open(1);
    skip_to_card(&mut editor);
    let first = painted_rows(&editor)[0].clone();
    assert!(first.contains("LESSON 1 CLEAR"), "{first}");
    assert!(
        !first.contains("***") && first.contains('✦'),
        "the banner twinkles at once: {first}"
    );
    let frames = play_out(&editor);
    assert!(frames >= 10, "it plays a while, not one frame: {frames}");
    let settled = painted_rows(&editor);
    assert!(
        settled[0].contains(" *** LESSON 1 CLEAR *** "),
        "and settles on the plain banner: {}",
        settled[0]
    );
    assert_eq!(settled.len(), 1, "one lesson earns no fireworks");
}

#[test]
fn finishing_the_tutor_sets_off_fireworks() {
    let (mut editor, _scores) = open_raw(7);
    seed_scores(&editor, 1..=6);
    enter(&mut editor);
    skip_to_card(&mut editor);
    let rows = painted_rows(&editor);
    assert_eq!(
        rows.len(),
        9,
        "the headerline and eight rows of sky: {rows:#?}"
    );
    assert!(
        rows.iter().any(|r| r.contains('|')),
        "a rocket goes up: {rows:#?}"
    );
    assert_eq!(
        editor.cursor,
        Position::new(0, 0),
        "the view shows its top, where the sky is"
    );
    play_out(&editor);
    let sky = painted_rows(&editor).join("\n");
    assert!(sky.contains("YOU FINISHED THE LATTICE TUTOR"), "{sky}");
    assert!(sky.contains("7 lessons · 600 points"), "{sky}");
}

#[test]
fn finishing_an_earlier_lesson_again_sets_off_none() {
    let (mut editor, _scores) = open_raw(3);
    seed_scores(&editor, 1..=7);
    enter(&mut editor);
    skip_to_card(&mut editor);
    assert_eq!(
        painted_rows(&editor).len(),
        1,
        "only the last lesson replays them"
    );
}

#[test]
fn the_last_lesson_alone_sets_off_none() {
    let (mut editor, _scores) = open(7);
    skip_to_card(&mut editor);
    assert_eq!(
        painted_rows(&editor).len(),
        1,
        "lessons 1-6 are not finished, so the tutor is not"
    );
}

#[test]
fn without_animations_each_shows_its_last_frame() {
    let (mut editor, _scores) = open_raw(7);
    editor
        .config
        .set_typed::<lattice_host::tutor::TutorAnimations>(false)
        .unwrap();
    seed_scores(&editor, 1..=6);
    enter(&mut editor);
    skip_to_card(&mut editor);
    assert_eq!(play_out(&editor), 0, "nothing to play");
    let rows = painted_rows(&editor);
    assert!(
        rows[0].contains(" *** ALL LESSONS CLEAR *** "),
        "{}",
        rows[0]
    );
    assert!(rows.join("\n").contains("YOU FINISHED THE LATTICE TUTOR"));
}

#[test]
fn opening_a_lesson_takes_the_fireworks_down() {
    let (mut editor, _scores) = open_raw(7);
    seed_scores(&editor, 1..=6);
    enter(&mut editor);
    skip_to_card(&mut editor);
    assert_eq!(painted_rows(&editor).len(), 9);
    editor.do_tutor(Some(1));
    assert_eq!(
        painted_rows(&editor).len(),
        1,
        "{:#?}",
        painted_rows(&editor)
    );
    assert_eq!(play_out(&editor), 0, "and stops the gate");
}

#[test]
fn tutor_fireworks_plays_over_any_window_then_comes_down() {
    let (mut editor, _scores) = bare_editor();
    press(&mut editor, ":tutor-fireworks<CR>");
    let buffer = editor.active_pane_buffer_id();
    let rows = || -> usize {
        editor
            .virtual_row_providers
            .snapshot(buffer)
            .iter()
            .map(|p| p.collect().len())
            .sum()
    };
    assert_eq!(rows(), 8, "the sky is up at once");
    let frames = play_out(&editor);
    assert!(frames > 30, "it plays, holds, then stops: {frames}");
    assert_eq!(rows(), 0, "and leaves nothing behind");
}

/// `:tutor N` on a lesson you have edited puts back its text exactly. The
/// reset stopped one line short of the end, keeping the old final newline
/// beside the lesson's own, so each restart grew the lesson by a blank line.
#[test]
fn restarting_an_edited_lesson_puts_its_text_back_exactly() {
    let (mut editor, _dir) = open(2);
    press(&mut editor, "Oan edit<Esc>");
    assert!(text(&editor).contains("an edit"));
    editor.do_tutor(Some(2));
    editor.do_tutor(Some(2));
    assert_eq!(
        text(&editor),
        lattice_host::tutor::shipped_lesson(2).unwrap().text
    );
}

// ---- Resuming ---------------------------------------------------------

/// Play the current exercise with its reference solution, as `solve` does.
fn play_current(editor: &mut Editor) {
    enter(editor);
    let session = live(editor);
    let ex = session
        .current_exercise()
        .expect("an exercise to play")
        .clone();
    press(editor, &ex.solution);
    if ex.is_manual() {
        press(editor, "<C-s>");
    }
    assert_eq!(
        live(editor).current,
        session.current + 1,
        "exercise {} is played",
        ex.id
    );
}

fn progress(dir: &tempfile::TempDir) -> Option<lattice_host::tutor::TutorProgress> {
    lattice_host::tutor::TutorProgress::load(&lattice_host::tutor::progress_path(
        &dir.path().join("tutor-scores.toml"),
    ))
}

fn message(editor: &Editor) -> String {
    editor
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

#[test]
fn the_first_bare_tutor_opens_lesson_1() {
    let (mut editor, _dir) = bare_editor();
    editor.do_tutor(None);
    let s = live(&editor);
    assert_eq!((s.lesson, s.current), (1, 0));
}

/// The trap: a lesson that resumes at the right exercise on the lesson as
/// shipped would pass a test that checks only the exercise. The text the
/// player left must come back too, and the cursor must be on the exercise.
#[test]
fn bare_tutor_carries_on_where_the_last_editor_left_off() {
    let (mut first, dir) = open(2);
    play_current(&mut first);
    play_current(&mut first);
    let left = live(&first);
    let left_text = text(&first);
    assert_ne!(
        left_text,
        lattice_host::tutor::shipped_lesson(2).unwrap().text,
        "playing changed the lesson"
    );
    drop(first);

    let mut editor = editor_in(dir.path());
    editor.do_tutor(None);
    let s = live(&editor);
    assert_eq!((s.lesson, s.current, s.section), (2, 2, left.section));
    assert_eq!(s.results, left.results, "the results so far come back");
    assert_eq!(s.score(), left.score());
    assert_eq!(text(&editor), left_text, "and the lesson as it was played");
    let id = &s.exercises[2].id;
    assert!(
        message(&editor).contains(&format!("back at lesson 2, exercise {id}")),
        "{}",
        message(&editor)
    );
    enter(&mut editor);
    let now = text(&editor);
    let lines: Vec<&str> = now.lines().collect();
    assert_eq!(
        cursor(&editor),
        live(&editor).start_position(2, &lines),
        "the cursor is on the exercise's practice text"
    );
    play_current(&mut editor);
}

#[test]
fn bare_tutor_while_playing_keeps_the_unfinished_edit() {
    let (mut editor, _dir) = open(2);
    play_current(&mut editor);
    enter(&mut editor);
    // An edit that is not the answer: a line opened above the practice text.
    press(&mut editor, "Onote to self<Esc>");
    let current = live(&editor).current;
    let edited = text(&editor);
    assert!(edited.contains("note to self"));

    // What `:tutor` runs; the effect is the renderer's to route.
    editor.do_tutor(None);
    assert_eq!(live(&editor).current, current);
    assert_eq!(text(&editor), edited, "the edit is still there");
}

#[test]
fn a_finished_lesson_resumes_at_the_next() {
    let (mut first, dir) = open(1);
    skip_to_card(&mut first);
    drop(first);
    let mut editor = editor_in(dir.path());
    editor.do_tutor(None);
    let s = live(&editor);
    assert_eq!((s.lesson, s.current), (2, 0));
}

#[test]
fn finishing_the_last_lesson_starts_the_tutor_over() {
    let (mut first, dir) = open(7);
    skip_to_card(&mut first);
    assert_eq!(progress(&dir), None, "the record is cleared");
    drop(first);
    let mut editor = editor_in(dir.path());
    editor.do_tutor(None);
    assert_eq!(live(&editor).lesson, 1);
}

/// A release that changed the lesson: the saved text no longer fits it, so
/// the lesson resumes at the same exercise on its fresh text.
#[test]
fn a_changed_lesson_resumes_its_exercise_on_fresh_text() {
    let (mut first, dir) = open(2);
    play_current(&mut first);
    play_current(&mut first);
    drop(first);
    let mut record = progress(&dir).expect("a record");
    record.shipped = "0000000000000000".into();
    record.text = "a lesson from another release\n".into();
    record.save(&lattice_host::tutor::progress_path(
        &dir.path().join("tutor-scores.toml"),
    ));

    let mut editor = editor_in(dir.path());
    editor.do_tutor(None);
    assert_eq!(live(&editor).current, 2);
    assert_eq!(
        text(&editor),
        lattice_host::tutor::shipped_lesson(2).unwrap().text
    );
    assert!(message(&editor).contains("changed"), "{}", message(&editor));
}

#[test]
fn tutor_n_starts_afresh_and_the_record_follows() {
    let (mut editor, dir) = open(2);
    play_current(&mut editor);
    assert_eq!(
        progress(&dir).and_then(|p| p.exercise),
        Some(live(&editor).exercises[1].id.clone())
    );
    editor.do_tutor(Some(2));
    let s = live(&editor);
    assert_eq!((s.current, s.score()), (0, 0));
    assert_eq!(
        text(&editor),
        lattice_host::tutor::shipped_lesson(2).unwrap().text
    );
    let record = progress(&dir).unwrap();
    assert_eq!(record.exercise, Some(s.exercises[0].id.clone()));
    assert!(record.results.is_empty());
}

/// Each editor plays its lessons in a file of its own: two editors on the
/// shared temp file would each open on the text the other wrote last.
#[test]
fn a_lesson_is_played_in_a_file_beside_the_scores() {
    let (editor, dir) = open_raw(3);
    let path = editor
        .buffers
        .document_path(editor.tutor_buffer.unwrap())
        .expect("the lesson has a file");
    assert!(path.starts_with(dir.path()), "{}", path.display());
}
