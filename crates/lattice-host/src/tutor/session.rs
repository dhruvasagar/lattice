//! Tutor lesson data: exercises, the practice blocks they check, and the
//! per-buffer session.
//!
//! Pure data with no dependency on the mode infrastructure. The engine
//! (`engine.rs`) keeps a [`TutorSession`] as a buffer-local and evaluates the
//! current exercise against the lesson buffer's text and cursor.

use serde::Deserialize;

pub const MAX_LIVES: u8 = 3;

/// High-level game state for the tutor session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TutorGameState {
    /// Normal play: lives > 0, exercises remaining.
    Active,
    /// Player ran out of lives on the current exercise.
    GameOver,
    /// All lessons in the build are complete.
    AllComplete,
}

// ---- Practice blocks -------------------------------------------------

/// Where an exercise sits in the lesson text, found by its label.
///
/// The block is every line after the label up to the next stop line, with
/// blank lines trimmed from both ends. A stop line is a `---` rule or another
/// label (`--->`, or `// --->` / `// ---` in a lesson written as code).
/// Headings are deliberately not stop lines: practice text may start with
/// `#`. Found by text rather than line number, so edits elsewhere in the
/// lesson never move an exercise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PracticeBlock {
    /// Line index of the label.
    pub label_line: usize,
    /// First line of the block (inclusive).
    pub start: usize,
    /// One past the last line of the block. `start == end` for an empty
    /// block, which then sits just below the label.
    pub end: usize,
}

impl PracticeBlock {
    /// The block's lines.
    pub fn lines<'a>(&self, lines: &[&'a str]) -> Vec<&'a str> {
        lines[self.start..self.end].to_vec()
    }

    /// The block's lines joined with `\n`.
    pub fn text(&self, lines: &[&str]) -> String {
        lines[self.start..self.end].join("\n")
    }
}

fn is_label(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("--->") || t.starts_with("// --->")
}

fn is_stop(line: &str) -> bool {
    let t = line.trim();
    t == "---" || t == "// ---" || is_label(line)
}

/// Line index of `label`, matched with surrounding whitespace trimmed.
pub fn find_label(lines: &[&str], label: &str) -> Option<usize> {
    let label = label.trim();
    lines.iter().position(|l| l.trim() == label)
}

/// The practice block under `label`, or `None` when the label is gone.
pub fn practice_block(lines: &[&str], label: &str) -> Option<PracticeBlock> {
    let label_line = find_label(lines, label)?;
    let after = label_line + 1;
    let stop = lines[after.min(lines.len())..]
        .iter()
        .position(|l| is_stop(l))
        .map_or(lines.len(), |i| after + i);
    let mut start = after.min(stop);
    let mut end = stop;
    while start < end && lines[start].trim().is_empty() {
        start += 1;
    }
    while end > start && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    if start == end {
        start = after.min(lines.len());
        end = start;
    }
    Some(PracticeBlock {
        label_line,
        start,
        end,
    })
}

// ---- Done conditions --------------------------------------------------

/// What must hold for an exercise to count as done. Every condition that is
/// set must hold; `manual` stands alone and means nothing can be checked.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Done {
    /// The practice block reads exactly this.
    #[serde(default)]
    pub text: Option<String>,
    /// The block contains every one of these.
    #[serde(default)]
    pub contains: Vec<String>,
    /// The block contains none of these.
    #[serde(default)]
    pub lacks: Vec<String>,
    /// The cursor sits inside the first occurrence of this in the block.
    #[serde(default)]
    pub cursor_on: Option<String>,
    /// Nothing can be checked: the exercise is skip-only and scores nothing.
    #[serde(default)]
    pub manual: bool,
}

impl Done {
    fn has_conditions(&self) -> bool {
        self.text.is_some()
            || !self.contains.is_empty()
            || !self.lacks.is_empty()
            || self.cursor_on.is_some()
    }

    /// Whether every condition holds. `cursor` is `(line, byte)` in the
    /// lesson buffer, or `None` when that buffer is not the one focused, in
    /// which case a cursor condition cannot hold. Always `false` for a
    /// `manual` exercise.
    pub fn holds(
        &self,
        lines: &[&str],
        block: &PracticeBlock,
        cursor: Option<(usize, usize)>,
    ) -> bool {
        if self.manual {
            return false;
        }
        let text = block.text(lines);
        if let Some(expected) = &self.text
            && text != *expected
        {
            return false;
        }
        if !self.contains.iter().all(|s| text.contains(s.as_str())) {
            return false;
        }
        if self.lacks.iter().any(|s| text.contains(s.as_str())) {
            return false;
        }
        if let Some(target) = &self.cursor_on {
            let Some((line, byte)) = cursor else {
                return false;
            };
            let found = (block.start..block.end)
                .find_map(|i| lines[i].find(target.as_str()).map(|b| (i, b)));
            match found {
                Some((i, b)) if i == line && (b..b + target.len()).contains(&byte) => {}
                _ => return false,
            }
        }
        true
    }
}

// ---- Exercise descriptor ----------------------------------------------

/// One exercise in a tutor lesson, as the sidecar declares it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TutorExercise {
    /// Short identifier, e.g. `"2.3"`.
    pub id: String,
    /// One-line title shown in the headerline.
    pub title: String,
    /// The `--->` line that marks the exercise. Unique in the lesson.
    pub label: String,
    /// Reference key sequence, replayed by the lesson test from the
    /// exercise's start position.
    #[serde(default)]
    pub solution: String,
    /// Moves the reference solution takes.
    #[serde(default)]
    pub par: u32,
    /// Shown in the headerline when the exercise is going badly.
    #[serde(default)]
    pub hint: String,
    /// What counts as done.
    pub done: Done,
}

impl TutorExercise {
    /// `true` when nothing about the exercise can be checked.
    pub fn is_manual(&self) -> bool {
        self.done.manual
    }
}

// ---- Sidecar TOML wire format -----------------------------------------

/// Top-level shape of `lesson-N.exercises.toml`.
#[derive(Debug, Deserialize)]
struct ExerciseSidecar {
    exercises: Vec<TutorExercise>,
}

// ---- Session ----------------------------------------------------------

/// Per-tutor-buffer state.  Stored as a `BufferLocal` by `TutorMode`.
#[derive(Debug, Clone)]
pub struct TutorSession {
    pub lesson: u32,
    /// Total lesson count in this build.
    pub total_lessons: u32,
    pub exercises: Vec<TutorExercise>,
    /// Index of the current exercise.
    pub current: usize,
    /// Failed-attempt count since the last advance/retreat.
    /// Used to gate hint display (shows after ≥ 2).
    pub attempt_count: usize,
    /// Last buffer version seen by the post-dispatch watcher.
    pub last_version: u64,
    /// Lives remaining for the current exercise.
    pub lives: u8,
    /// Cumulative score across all passed exercises this session.
    pub score: u32,
    /// Wall-clock start time for the current exercise; used for speed bonuses.
    pub exercise_started_at: Option<std::time::Instant>,
    /// High-level game state.
    pub state: TutorGameState,
    /// All-time high score for this lesson loaded from disk at session
    /// start.  Shown in the HUD as `HI:`.
    pub high_score: u32,
}

impl TutorSession {
    /// Build a `TutorSession` by parsing the exercise sidecar and checking
    /// each exercise against the lesson text.
    ///
    /// Returns `Err` (human-readable) if the sidecar is malformed, a label is
    /// missing or appears more than once, or an exercise has no `done`
    /// condition and is not `manual` (or is `manual` and has one).
    pub fn load(
        lesson: u32,
        total_lessons: u32,
        lesson_text: &str,
        exercises_toml: &str,
    ) -> Result<Self, String> {
        let sidecar: ExerciseSidecar = toml::from_str(exercises_toml)
            .map_err(|e| format!("tutor: lesson {lesson} exercises malformed: {e}"))?;

        let lines: Vec<&str> = lesson_text.lines().collect();
        for ex in &sidecar.exercises {
            let id = &ex.id;
            let count = lines.iter().filter(|l| l.trim() == ex.label.trim()).count();
            match count {
                0 => {
                    return Err(format!(
                        "tutor: lesson {lesson} exercise '{id}': label not found: {:?}",
                        ex.label
                    ));
                }
                1 => {}
                n => {
                    return Err(format!(
                        "tutor: lesson {lesson} exercise '{id}': label appears {n} times: {:?}",
                        ex.label
                    ));
                }
            }
            if !is_label(&ex.label) {
                return Err(format!(
                    "tutor: lesson {lesson} exercise '{id}': a label starts with --->: {:?}",
                    ex.label
                ));
            }
            match (ex.done.manual, ex.done.has_conditions()) {
                (false, false) => {
                    return Err(format!(
                        "tutor: lesson {lesson} exercise '{id}': `done` has no condition"
                    ));
                }
                (true, true) => {
                    return Err(format!(
                        "tutor: lesson {lesson} exercise '{id}': a manual exercise has no other condition"
                    ));
                }
                _ => {}
            }
        }

        Ok(Self {
            lesson,
            total_lessons,
            exercises: sidecar.exercises,
            current: 0,
            attempt_count: 0,
            last_version: 0,
            lives: MAX_LIVES,
            score: 0,
            exercise_started_at: Some(std::time::Instant::now()),
            state: TutorGameState::Active,
            high_score: 0,
        })
    }

    /// `true` when all exercises in this lesson have been advanced past.
    pub fn is_complete(&self) -> bool {
        self.current >= self.exercises.len()
    }

    /// The current exercise, or `None` if the lesson is complete.
    pub fn current_exercise(&self) -> Option<&TutorExercise> {
        self.exercises.get(self.current)
    }

    /// Exercise `index`'s practice block in `lines`, or `None` when the
    /// index is out of range or its label is gone.
    pub fn block(&self, index: usize, lines: &[&str]) -> Option<PracticeBlock> {
        practice_block(lines, &self.exercises.get(index)?.label)
    }

    /// Where the cursor goes when exercise `index` begins: column 0 of the
    /// block's first line, or of the line below the label when the block is
    /// empty.
    pub fn start_position(&self, index: usize, lines: &[&str]) -> Option<(usize, usize)> {
        self.block(index, lines).map(|b| (b.start, 0))
    }

    /// Whether exercise `index` is done in `lines` with the cursor at
    /// `cursor`. `false` for a manual exercise, an index out of range, or a
    /// label that is gone.
    pub fn exercise_done(
        &self,
        index: usize,
        lines: &[&str],
        cursor: Option<(usize, usize)>,
    ) -> bool {
        let Some(ex) = self.exercises.get(index) else {
            return false;
        };
        self.block(index, lines)
            .is_some_and(|b| ex.done.holds(lines, &b, cursor))
    }

    /// Auto-detect pass/fail against live buffer lines.  Awards score
    /// on pass (base + first-try bonus + speed bonus).  Increments
    /// `attempt_count` on failure.  Does NOT drain lives — that only
    /// happens on explicit `<CR>` presses via `drain_life`.
    ///
    /// Returns `false` when the session is not `Active` or the lesson
    /// is already complete.
    pub fn check(&mut self, lines: &[&str], cursor: Option<(usize, usize)>) -> bool {
        if self.state != TutorGameState::Active || self.is_complete() {
            return false;
        }
        if self.exercise_done(self.current, lines, cursor) {
            let base = 100u32;
            let first_try = if self.attempt_count == 0 { 50 } else { 0 };
            let speed = self
                .exercise_started_at
                .map(|t| {
                    let s = t.elapsed().as_secs();
                    if s < 10 {
                        100
                    } else if s < 30 {
                        50
                    } else if s < 60 {
                        25
                    } else {
                        0
                    }
                })
                .unwrap_or(0);
            self.score = self.score.saturating_add(base + first_try + speed);
            true
        } else {
            self.attempt_count += 1;
            false
        }
    }

    /// Peek: is the current exercise done?  Pure read — no side effects.
    /// Used by `do_tutor_advance` to decide whether an explicit `<CR>`
    /// press is a valid advance or a penalised miss.
    pub fn is_condition_met(&self, lines: &[&str], cursor: Option<(usize, usize)>) -> bool {
        self.exercise_done(self.current, lines, cursor)
    }

    /// Drain one life on an explicit wrong attempt (`<CR>` press when
    /// the condition is not met).  Increments `attempt_count` and
    /// transitions to `GameOver` when lives reach zero.
    pub fn drain_life(&mut self) {
        self.attempt_count += 1;
        self.lives = self.lives.saturating_sub(1);
        if self.lives == 0 {
            self.state = TutorGameState::GameOver;
        }
    }

    /// Advance to the next exercise; resets lives, attempt_count, and
    /// restarts the exercise timer.  Returns the new current exercise,
    /// or `None` if the lesson is now complete.
    pub fn advance(&mut self) -> Option<&TutorExercise> {
        self.current += 1;
        self.attempt_count = 0;
        self.lives = MAX_LIVES;
        self.state = TutorGameState::Active;
        self.exercise_started_at = Some(std::time::Instant::now());
        self.exercises.get(self.current)
    }

    /// Return to the previous exercise; resets lives, attempt_count,
    /// and clears any GameOver state.
    pub fn retreat(&mut self) {
        if self.current > 0 {
            self.current -= 1;
        }
        self.attempt_count = 0;
        self.lives = MAX_LIVES;
        self.state = TutorGameState::Active;
        self.exercise_started_at = Some(std::time::Instant::now());
    }
}

// ---- BufferLocal impl -------------------------------------------------

impl lattice_mode::BufferLocal for TutorSession {
    const NAME: &'static str = "tutor-mode.session";
    const DOC: &'static str = "Active tutor session: current lesson, exercise index, \
         anchor line positions, attempt count.";
    const OWNER_MODE: &'static str = "tutor-mode";

    fn describe(&self) -> String {
        if self.is_complete() {
            format!("lesson {} complete", self.lesson)
        } else {
            format!(
                "lesson {}/{} exercise {}/{}",
                self.lesson,
                self.total_lessons,
                self.current + 1,
                self.exercises.len()
            )
        }
    }
}

// ---- Tests ------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const TOTAL: u32 = 7;

    // Every shipped sidecar parses and every label is in its lesson, once.
    macro_rules! sidecar_roundtrip {
        ($name:ident, $n:literal) => {
            #[test]
            fn $name() {
                let lesson_text =
                    include_str!(concat!("../../../../docs/user/tutor/lesson-", $n, ".md"));
                let exercises_toml = include_str!(concat!(
                    "../../../../docs/user/tutor/lesson-",
                    $n,
                    ".exercises.toml"
                ));
                if let Err(e) = TutorSession::load($n, TOTAL, lesson_text, exercises_toml) {
                    panic!("lesson-{} sidecar: {e}", $n);
                }
            }
        };
    }

    sidecar_roundtrip!(all_labels_found_lesson1, 1);
    sidecar_roundtrip!(all_labels_found_lesson2, 2);
    sidecar_roundtrip!(all_labels_found_lesson3, 3);
    sidecar_roundtrip!(all_labels_found_lesson4, 4);
    sidecar_roundtrip!(all_labels_found_lesson5, 5);
    sidecar_roundtrip!(all_labels_found_lesson6, 6);
    sidecar_roundtrip!(all_labels_found_lesson7, 7);

    const LESSON: &str = "\
# Lesson

Some explanation.

---> Fix it

HELL0 WORLD

---

More prose.

---> Delete args
result = compute(some, args) + offset;
---> Empty

---
";

    const EXERCISES: &str = r#"
[[exercises]]
id    = "1"
title = "Fix it"
label = "---> Fix it"
[exercises.done]
text = "HELLO WORLD"

[[exercises]]
id    = "2"
title = "Delete args"
label = "---> Delete args"
[exercises.done]
lacks = ["some, args"]
cursor_on = "result"

[[exercises]]
id    = "3"
title = "Empty"
label = "---> Empty"
[exercises.done]
manual = true
"#;

    fn lines(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn a_block_runs_from_its_label_to_the_next_rule_trimmed() {
        let l = lines(LESSON);
        let b = practice_block(&l, "---> Fix it").unwrap();
        assert_eq!(b.label_line, 4);
        assert_eq!(b.text(&l), "HELL0 WORLD");
    }

    #[test]
    fn a_label_ends_the_block_above_it() {
        let l = lines(LESSON);
        let b = practice_block(&l, "---> Delete args").unwrap();
        assert_eq!(b.text(&l), "result = compute(some, args) + offset;");
    }

    #[test]
    fn an_empty_block_sits_below_its_label() {
        let l = lines(LESSON);
        let b = practice_block(&l, "---> Empty").unwrap();
        assert_eq!(b.start, b.label_line + 1);
        assert_eq!(b.start, b.end);
    }

    #[test]
    fn a_heading_does_not_end_a_block() {
        let l = lines("---> Prefix\nitem\n## item\n---\n");
        assert_eq!(
            practice_block(&l, "---> Prefix").unwrap().text(&l),
            "item\n## item"
        );
    }

    #[test]
    fn a_code_lesson_uses_comment_labels_and_rules() {
        let l = lines("// ---> One\nfn a() {}\n// ---> Two\nfn b() {}\n// ---\n");
        assert_eq!(
            practice_block(&l, "// ---> One").unwrap().text(&l),
            "fn a() {}"
        );
        assert_eq!(
            practice_block(&l, "// ---> Two").unwrap().text(&l),
            "fn b() {}"
        );
    }

    #[test]
    fn a_missing_label_has_no_block() {
        assert!(practice_block(&lines(LESSON), "---> Gone").is_none());
    }

    #[test]
    fn edits_above_an_exercise_do_not_move_it() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        let edited = LESSON.replacen("Some explanation.\n", "", 1);
        let edited = edited.replacen("HELL0", "HELLO", 1);
        assert!(s.exercise_done(0, &lines(&edited), None));
    }

    #[test]
    fn text_must_match_the_whole_block() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        assert!(!s.exercise_done(0, &lines(LESSON), None));
        let close = LESSON.replacen("HELL0 WORLD", "HELLO WORLD!", 1);
        assert!(!s.exercise_done(0, &lines(&close), None));
    }

    #[test]
    fn every_condition_must_hold() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        let edited = LESSON.replacen("(some, args)", "", 1);
        let l = lines(&edited);
        let row = find_label(&l, "---> Delete args").unwrap() + 1;
        assert!(
            !s.exercise_done(1, &l, None),
            "a cursor condition fails when the lesson is not focused"
        );
        assert!(
            !s.exercise_done(1, &l, Some((row, 7))),
            "cursor past the word"
        );
        assert!(s.exercise_done(1, &l, Some((row, 3))));
        assert!(
            !s.exercise_done(1, &lines(LESSON), Some((row, 3))),
            "text still has the args"
        );
    }

    #[test]
    fn a_manual_exercise_is_never_done() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        assert!(s.exercises[2].is_manual());
        assert!(!s.exercise_done(2, &lines(LESSON), Some((0, 0))));
    }

    #[test]
    fn the_start_is_the_first_line_of_the_block() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        let l = lines(LESSON);
        assert_eq!(s.start_position(0, &l), Some((6, 0)));
        let empty = s.block(2, &l).unwrap();
        assert_eq!(s.start_position(2, &l), Some((empty.label_line + 1, 0)));
    }

    #[test]
    fn load_rejects_a_missing_or_repeated_label() {
        let missing = EXERCISES.replacen("---> Fix it", "---> Not there", 1);
        assert!(TutorSession::load(1, TOTAL, LESSON, &missing).is_err());
        let twice = format!("{LESSON}---> Fix it\n");
        let err = TutorSession::load(1, TOTAL, &twice, EXERCISES).unwrap_err();
        assert!(err.contains("2 times"), "{err}");
    }

    #[test]
    fn load_rejects_a_done_with_nothing_to_check() {
        let bare = r#"
[[exercises]]
id = "1"
title = "t"
label = "---> Fix it"
[exercises.done]
"#;
        let err = TutorSession::load(1, TOTAL, LESSON, bare).unwrap_err();
        assert!(err.contains("no condition"), "{err}");
    }

    #[test]
    fn load_rejects_a_manual_exercise_with_conditions() {
        let both = EXERCISES.replacen("manual = true", "manual = true\nlacks = [\"x\"]", 1);
        assert!(TutorSession::load(1, TOTAL, LESSON, &both).is_err());
    }

    #[test]
    fn advance_and_retreat_move_the_current_exercise() {
        let mut s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        s.retreat();
        assert_eq!(s.current, 0);
        s.advance();
        s.advance();
        assert_eq!(s.current, 2);
        s.retreat();
        assert_eq!(s.current, 1);
        s.advance();
        s.advance();
        assert!(s.is_complete());
        assert!(s.current_exercise().is_none());
    }
}
