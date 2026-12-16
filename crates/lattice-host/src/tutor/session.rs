//! Tutor lesson data: exercises, the practice blocks they check, and the
//! per-buffer session.
//!
//! Pure data with no dependency on the mode infrastructure. The engine
//! (`engine.rs`) keeps a [`TutorSession`] as a buffer-local and evaluates the
//! current exercise against the lesson buffer's text and cursor.

use std::collections::BTreeMap;
use std::sync::Arc;

use lattice_grammar::CommandId;

use serde::{Deserialize, Serialize};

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
    /// Each of these commands, by registry name (`ex:set`), ran since the
    /// exercise began. Names are checked when the lesson opens.
    #[serde(default)]
    pub used: Vec<String>,
    /// Each option resolves to this value, written as `:set name?` shows
    /// it (`true`, `4`). Names are checked when the lesson opens.
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    /// At least this many panes are open.
    #[serde(default)]
    pub panes: Option<usize>,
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
            || !self.used.is_empty()
            || !self.options.is_empty()
            || self.panes.is_some()
    }

    /// Whether every condition holds. `cursor` is `(line, byte)` in the
    /// lesson buffer, or `None` when that buffer is not the one focused, in
    /// which case a cursor condition cannot hold. `used` holds the
    /// `CommandId`s the `used` names resolved to, in order; the editor's
    /// state comes from `world`. Always `false` for a `manual` exercise.
    pub fn holds(
        &self,
        lines: &[&str],
        block: &PracticeBlock,
        cursor: Option<(usize, usize)>,
        used: &[CommandId],
        world: &dyn World,
    ) -> bool {
        if self.manual {
            return false;
        }
        // Unresolved names never hold: a lesson that skipped `resolve`
        // cannot pass an exercise it could not check.
        if used.len() != self.used.len() || !used.iter().all(|id| world.ran(*id)) {
            return false;
        }
        if !self
            .options
            .iter()
            .all(|(name, value)| world.option(name).as_deref() == Some(value.as_str()))
        {
            return false;
        }
        if self.panes.is_some_and(|n| world.panes() < n) {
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
            // `$` leaves the cursor one past the line's end, where Normal
            // mode draws it on the last character.
            let byte = lines
                .get(line)
                .map_or(byte, |l| byte.min(l.len().saturating_sub(1)));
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

/// What a check is keyed on: the exercise is checked again only when one of
/// these has moved since the last check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckKey {
    /// The focused pane's text version. It moves with each edit at once,
    /// where the lesson buffer's lags the section view.
    pub text: u64,
    /// The cursor in lesson coordinates, `(line, byte)`.
    pub cursor: (u32, u32),
    /// Commands run since the exercise began: `:set` or `:help` can be the
    /// whole of an answer and change no text.
    pub commands: usize,
    /// Panes open: `<C-w>v` is a window action, not a command.
    pub panes: usize,
    /// The editor's resolved-options version: options can change without a
    /// command, from a picker say.
    pub options: u64,
}

/// The editor state a check reads beyond the lesson's text.
pub trait World {
    /// Command `id` ran since the current exercise began.
    fn ran(&self, id: CommandId) -> bool;
    /// Option `name`'s value in the focused pane, as `:set name?` shows it.
    fn option(&self, name: &str) -> Option<String>;
    /// Panes open.
    fn panes(&self) -> usize;
}

/// A world where nothing has run, no option is known and one pane is open:
/// enough for checks that read only the text.
pub struct TextOnly;

impl World for TextOnly {
    fn ran(&self, _id: CommandId) -> bool {
        false
    }
    fn option(&self, _name: &str) -> Option<String> {
        None
    }
    fn panes(&self) -> usize {
        1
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

// ---- Sections ---------------------------------------------------------

/// A lesson section: lines `start..end` of the lesson, shown by itself in the
/// section view. A section runs from one of the lesson's level-2 headings to
/// the line before the next; the lines above the first heading are a section
/// of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section {
    /// The heading line, or 0 for the preamble.
    pub start: usize,
    /// One past the section's last line worth showing: blank lines and a
    /// `---` rule before the next heading are left out, except where they
    /// are an exercise's room to type into.
    pub end: usize,
    /// Which of the lesson's headings starts it; `None` for the preamble.
    pub heading: Option<usize>,
}

impl Section {
    /// `true` when the section's heading has been deleted: it then has no
    /// lines, and no exercise is in it.
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// `true` for a level-2 heading: `## ` in markdown, `// ## ` in a lesson
/// written as code.
fn is_section_heading(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("## ") || t.starts_with("// ## ")
}

/// The heading's text, without its `##` marker.
pub fn section_title(line: &str) -> &str {
    let t = line.trim_start();
    t.strip_prefix("// ## ")
        .or_else(|| t.strip_prefix("## "))
        .unwrap_or(t)
        .trim()
}

/// How a lesson divides into sections, read once from the lesson as it
/// ships. The headings are then found by their text, as labels are, so an
/// edit cannot make a section or split one: typing `## ` at the start of a
/// practice line (lesson 3 has you do exactly that) adds no heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionMap {
    /// The level-2 heading lines, trimmed, in order. Lines in fenced code
    /// are not headings.
    pub headings: Arc<[String]>,
    /// The lesson has lines above its first heading, shown as section 0.
    pub preamble: bool,
}

impl SectionMap {
    /// Read the sections from the lesson's own text.
    pub fn read(lines: &[&str]) -> Self {
        let mut fenced = false;
        let mut headings = Vec::new();
        let mut first = None;
        for (i, line) in lines.iter().enumerate() {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
                continue;
            }
            if !fenced && is_section_heading(line) {
                first.get_or_insert(i);
                headings.push(line.trim().to_owned());
            }
        }
        Self {
            headings: headings.into(),
            preamble: first != Some(0),
        }
    }

    /// The lesson's sections in `lines`, the lesson as it is now. Always the
    /// same number, so a section's index names it for the whole lesson.
    pub fn sections(&self, lines: &[&str]) -> Vec<Section> {
        // Each heading's line, searched for after the one before it.
        let mut found = Vec::with_capacity(self.headings.len());
        let mut from = 0;
        for h in self.headings.iter() {
            let at = (from..lines.len()).find(|&i| lines[i].trim() == h.as_str());
            if let Some(i) = at {
                from = i + 1;
            }
            found.push(at);
        }
        let mut starts: Vec<(Option<usize>, Option<usize>)> = Vec::new();
        if self.preamble {
            starts.push((Some(0), None));
        }
        starts.extend(found.iter().enumerate().map(|(k, at)| (*at, Some(k))));

        let mut out = Vec::with_capacity(starts.len());
        for (k, &(at, heading)) in starts.iter().enumerate() {
            let next = starts[k + 1..]
                .iter()
                .find_map(|(a, _)| *a)
                .unwrap_or(lines.len());
            let Some(start) = at else {
                // A deleted heading: an empty section where it was.
                out.push(Section {
                    start: next,
                    end: next,
                    heading,
                });
                continue;
            };
            let mut end = next.max(start + 1);
            while end > start + 1 {
                let t = lines.get(end - 1).map_or("", |l| l.trim());
                if t.is_empty() || t == "---" || t == "// ---" {
                    end -= 1;
                } else {
                    break;
                }
            }
            // An exercise's practice text can be blank lines (the room a
            // paste lands in): keep each one's lines up to its stop line.
            for label in (start..next).filter(|&i| lines.get(i).is_some_and(|l| is_label(l))) {
                let stop = (label + 1..next)
                    .find(|&i| is_stop(lines[i]))
                    .unwrap_or(next);
                end = end.max(stop.min(next));
            }
            out.push(Section {
                start,
                end: end.min(lines.len().max(start + 1)),
                heading,
            });
        }
        out
    }
}

/// The section holding `line`: the last non-empty one starting at or above
/// it.
pub fn section_of(sections: &[Section], line: usize) -> usize {
    sections
        .iter()
        .rposition(|s| !s.is_empty() && s.start <= line)
        .unwrap_or(0)
}

// ---- Session ----------------------------------------------------------

/// How an exercise ended. Serialisable, so the progress record can keep
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    /// Done while it was the current exercise, in `moves` against `par`.
    /// `par` 0 means the exercise has none, which scores as at par.
    Done { moves: u32, par: u32 },
    /// Already done when it became current: you did it while reading ahead.
    DoneEarly,
    /// A manual exercise you marked done with `<C-s>`. The tutor cannot
    /// check it, so it scores nothing and earns no stars.
    Marked,
    /// Skipped with `<C-s>`.
    Skipped,
}

impl Outcome {
    /// Stars earned, 0 to 3: within par 3, within twice par 2, else 1.
    pub fn stars(self) -> u32 {
        match self {
            Self::Done { par: 0, .. } => 3,
            Self::Done { moves, par } if moves <= par => 3,
            Self::Done { moves, par } if moves <= 2 * par => 2,
            Self::Done { .. } | Self::DoneEarly => 1,
            Self::Marked | Self::Skipped => 0,
        }
    }

    /// Points scored: 350 under par, 300 at par, 200 within twice par, 100
    /// past it or done early, nothing for a skip or a manual exercise.
    pub fn points(self) -> u32 {
        match self {
            Self::Done { moves, par } if par > 0 && moves < par => 350,
            Self::Done { .. } => match self.stars() {
                3 => 300,
                2 => 200,
                _ => 100,
            },
            Self::DoneEarly => 100,
            Self::Marked | Self::Skipped => 0,
        }
    }

    /// `true` when the exercise was done in fewer moves than par.
    pub fn under_par(self) -> bool {
        matches!(self, Self::Done { moves, par } if par > 0 && moves < par)
    }
}

/// The exercise that just ended, shown at the front of the headerline until
/// the next move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flash {
    /// Index of the exercise that ended.
    pub index: usize,
    /// How it ended.
    pub outcome: Outcome,
}

/// Per-tutor-buffer state, kept as a buffer-local on the lesson buffer.
///
/// Cloned on every move that changes the lesson, so the exercises and their
/// original blocks are shared rather than copied.
#[derive(Debug, Clone)]
pub struct TutorSession {
    /// Lesson number, from 1.
    pub lesson: u32,
    /// Lessons in this build.
    pub total_lessons: u32,
    /// The lesson's exercises, in order.
    pub exercises: Arc<[TutorExercise]>,
    /// Each exercise's practice block as the lesson ships it, so going back
    /// to an exercise can restore it.
    pub originals: Arc<[String]>,
    /// Each exercise's `used` names as `CommandId`s, set by
    /// [`Self::resolve`]. Empty until then.
    pub used_ids: Arc<[Vec<CommandId>]>,
    /// Index of the current exercise; `exercises.len()` once the lesson is
    /// complete.
    pub current: usize,
    /// How each exercise ended, `None` while it has not.
    pub results: Vec<Option<Outcome>>,
    /// The result to show until the next move.
    pub flash: Option<Flash>,
    /// `(text version, cursor line, cursor byte)` at the last check, so a move
    /// that changed neither is not checked again.
    pub last_stamp: Option<CheckKey>,
    /// The current exercise's label could not be found in the buffer.
    pub label_missing: bool,
    /// All-time high score for this lesson, read when the lesson opens.
    pub high_score: u32,
    /// `Editor::moves` when the current exercise began.
    pub started_at: u64,
    /// The current exercise's hint is showing: its moves have passed twice
    /// par.
    pub hint_shown: bool,
    /// The lesson's sections.
    pub section_map: SectionMap,
    /// The section on screen, when the lesson is played in its section view.
    pub section: usize,
    /// What the headerline says about the section on screen; `None` when the
    /// lesson is played on the whole document.
    pub section_note: Option<SectionNote>,
    /// [`crate::tutor::fingerprint`] of the lesson text the session opened
    /// on, so the progress record can tell whether its saved text still fits
    /// the lesson. Empty until the engine sets it.
    pub shipped: String,
}

/// The section on screen, as the headerline shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionNote {
    /// The heading's text, empty for the preamble.
    pub title: String,
    /// Exercises in the section that have not ended.
    pub left: usize,
    /// It is the lesson's last section.
    pub last: bool,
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
        let mut originals = Vec::with_capacity(sidecar.exercises.len());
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
            originals.push(
                practice_block(&lines, &ex.label)
                    .map(|b| b.text(&lines))
                    .unwrap_or_default(),
            );
        }

        let n = sidecar.exercises.len();
        Ok(Self {
            lesson,
            total_lessons,
            exercises: sidecar.exercises.into(),
            originals: originals.into(),
            used_ids: Arc::from(Vec::new()),
            current: 0,
            results: vec![None; n],
            flash: None,
            last_stamp: None,
            label_missing: false,
            high_score: 0,
            started_at: 0,
            hint_shown: false,
            section_map: SectionMap::read(&lines),
            section: 0,
            section_note: None,
            shipped: String::new(),
        })
    }

    /// `true` when every exercise in this lesson has ended.
    pub fn is_complete(&self) -> bool {
        self.current >= self.exercises.len()
    }

    /// `true` when this is the last lesson and it is complete.
    pub fn is_all_complete(&self) -> bool {
        self.is_complete() && self.lesson >= self.total_lessons
    }

    /// The current exercise, or `None` if the lesson is complete.
    pub fn current_exercise(&self) -> Option<&TutorExercise> {
        self.exercises.get(self.current)
    }

    /// The lesson's score so far.
    pub fn score(&self) -> u32 {
        self.results.iter().flatten().map(|o| o.points()).sum()
    }

    /// Exercises done so far, early, checked or marked; skipped ones do not
    /// count.
    pub fn done_count(&self) -> usize {
        self.results
            .iter()
            .filter(|r| r.is_some_and(|o| o != Outcome::Skipped))
            .count()
    }

    /// Stars earned so far.
    pub fn stars(&self) -> u32 {
        self.results.iter().flatten().map(|o| o.stars()).sum()
    }

    /// The most stars the lesson can give: three for each checked exercise.
    /// A manual exercise counts toward neither.
    pub fn max_stars(&self) -> u32 {
        3 * self.exercises.iter().filter(|e| !e.is_manual()).count() as u32
    }

    /// `true` when the lesson's score beats the high score it opened with.
    pub fn new_record(&self) -> bool {
        self.is_complete() && self.score() > self.high_score
    }

    /// Whether the current exercise's hint is due with the move counter at
    /// `moves`: it has a hint and a par, and more than twice par moves have
    /// gone into it.
    pub fn hint_due(&self, moves: u64) -> bool {
        self.current_exercise().is_some_and(|ex| {
            !ex.hint.is_empty()
                && ex.par > 0
                && moves.saturating_sub(self.started_at) > 2 * u64::from(ex.par)
        })
    }

    /// The lesson's sections in `lines`, the lesson as it is now.
    pub fn sections(&self, lines: &[&str]) -> Vec<Section> {
        self.section_map.sections(lines)
    }

    /// The section exercise `index`'s label is in, or `None` when the label
    /// is gone.
    pub fn exercise_section(
        &self,
        index: usize,
        lines: &[&str],
        sections: &[Section],
    ) -> Option<usize> {
        let block = self.block(index, lines)?;
        Some(section_of(sections, block.label_line))
    }

    /// Exercises in `section` that have not ended.
    pub fn left_in_section(&self, section: usize, lines: &[&str], sections: &[Section]) -> usize {
        (0..self.exercises.len())
            .filter(|&i| {
                self.results[i].is_none()
                    && self.exercise_section(i, lines, sections) == Some(section)
            })
            .count()
    }

    /// The outcome for the current exercise done at move counter `moves`.
    pub fn done_now(&self, moves: u64) -> Outcome {
        let par = self.current_exercise().map_or(0, |e| e.par);
        let taken = u32::try_from(moves.saturating_sub(self.started_at)).unwrap_or(u32::MAX);
        Outcome::Done { moves: taken, par }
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

    /// The heading of exercise `index`'s section: the nearest line above its
    /// label that starts with `#` (or `// #` in a lesson written as code).
    /// Falls back to the label when there is none.
    pub fn section_line(&self, index: usize, lines: &[&str]) -> Option<usize> {
        let label = self.block(index, lines)?.label_line;
        Some(
            (0..label)
                .rev()
                .find(|&i| {
                    let t = lines[i].trim_start();
                    t.starts_with('#') || t.starts_with("// #")
                })
                .unwrap_or(label),
        )
    }

    /// Whether exercise `index` is done in `lines` with the cursor at
    /// `cursor`. `false` for a manual exercise, an index out of range, or a
    /// label that is gone.
    pub fn exercise_done(
        &self,
        index: usize,
        lines: &[&str],
        cursor: Option<(usize, usize)>,
        world: &dyn World,
    ) -> bool {
        let Some(ex) = self.exercises.get(index) else {
            return false;
        };
        let used = self.used_ids.get(index).map_or(&[][..], Vec::as_slice);
        self.block(index, lines)
            .is_some_and(|b| ex.done.holds(lines, &b, cursor, used, world))
    }

    /// Check the names the sidecar uses against the editor: each `used`
    /// command must be registered and each `options` name known. `command`
    /// maps a registry name to its id; `option_known` says whether an
    /// option exists. An unknown name is an error, as a missing label is,
    /// so a renamed command fails the lesson test rather than leaving an
    /// exercise that can never pass.
    pub fn resolve(
        &mut self,
        command: impl Fn(&str) -> Option<CommandId>,
        option_known: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        let mut ids = Vec::with_capacity(self.exercises.len());
        for ex in self.exercises.iter() {
            let mut resolved = Vec::with_capacity(ex.done.used.len());
            for name in &ex.done.used {
                let id = command(name).ok_or_else(|| {
                    format!(
                        "tutor: lesson {} exercise '{}': no command named {name:?}",
                        self.lesson, ex.id
                    )
                })?;
                resolved.push(id);
            }
            if let Some(name) = ex.done.options.keys().find(|n| !option_known(n)) {
                return Err(format!(
                    "tutor: lesson {} exercise '{}': no option named {name:?}",
                    self.lesson, ex.id
                ));
            }
            ids.push(resolved);
        }
        self.used_ids = ids.into();
        Ok(())
    }

    /// End the current exercise with `outcome`, flash it and make the next
    /// one current. Does nothing once the lesson is complete.
    pub fn finish_current(&mut self, outcome: Outcome) {
        if self.is_complete() {
            return;
        }
        self.results[self.current] = Some(outcome);
        self.flash = Some(Flash {
            index: self.current,
            outcome,
        });
        self.current += 1;
        self.label_missing = false;
        self.hint_shown = false;
    }

    /// Go back one exercise and forget how it ended, so it can be done
    /// again. Does nothing at the first exercise.
    pub fn retreat(&mut self) {
        if self.current == 0 {
            return;
        }
        self.current -= 1;
        self.results[self.current] = None;
        self.flash = None;
        self.label_missing = false;
        self.hint_shown = false;
    }

    /// How each exercise that has ended ended, by id: what the progress
    /// record keeps.
    pub fn results_by_id(&self) -> BTreeMap<String, Outcome> {
        self.exercises
            .iter()
            .zip(&self.results)
            .filter_map(|(ex, r)| r.map(|o| (ex.id.clone(), o)))
            .collect()
    }

    /// Take back a lesson as it was left: each exercise's result, by id, and
    /// `exercise` as the current one. Results are matched by id rather than
    /// by position, so a release that adds or removes an exercise keeps the
    /// rest. When `exercise` is not in the lesson (a release renamed it), the
    /// first exercise with no result is current. The current exercise and
    /// every one after it have no result, whatever the record says: they are
    /// still to be played.
    pub fn restore(&mut self, results: &BTreeMap<String, Outcome>, exercise: Option<&str>) {
        for (ex, r) in self.exercises.iter().zip(self.results.iter_mut()) {
            *r = results.get(&ex.id).copied();
        }
        let current = exercise
            .and_then(|id| self.exercises.iter().position(|e| e.id == id))
            .or_else(|| self.results.iter().position(Option::is_none))
            .unwrap_or(0);
        for r in &mut self.results[current..] {
            *r = None;
        }
        self.current = current;
        self.flash = None;
        self.label_missing = false;
        self.hint_shown = false;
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
pub(crate) mod tests {
    use super::*;

    const TOTAL: u32 = 7;

    // Every shipped sidecar parses and every label is in its lesson, once.
    #[test]
    fn every_shipped_sidecar_loads() {
        for (k, lesson) in crate::tutor::LESSONS.iter().enumerate() {
            let n = k as u32 + 1;
            if let Err(e) = TutorSession::load(n, TOTAL, lesson.text, lesson.exercises) {
                panic!("lesson-{n} sidecar: {e}");
            }
        }
    }

    pub(crate) const LESSON: &str = "\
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

    pub(crate) const EXERCISES: &str = r#"
[[exercises]]
id    = "1"
title = "Fix it"
label = "---> Fix it"
par   = 4
hint  = "type r0"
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
        assert!(s.exercise_done(0, &lines(&edited), None, &TextOnly));
    }

    #[test]
    fn text_must_match_the_whole_block() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        assert!(!s.exercise_done(0, &lines(LESSON), None, &TextOnly));
        let close = LESSON.replacen("HELL0 WORLD", "HELLO WORLD!", 1);
        assert!(!s.exercise_done(0, &lines(&close), None, &TextOnly));
    }

    #[test]
    fn every_condition_must_hold() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        let edited = LESSON.replacen("(some, args)", "", 1);
        let l = lines(&edited);
        let row = find_label(&l, "---> Delete args").unwrap() + 1;
        assert!(
            !s.exercise_done(1, &l, None, &TextOnly),
            "a cursor condition fails when the lesson is not focused"
        );
        assert!(
            !s.exercise_done(1, &l, Some((row, 7)), &TextOnly),
            "cursor past the word"
        );
        assert!(s.exercise_done(1, &l, Some((row, 3)), &TextOnly));
        assert!(
            !s.exercise_done(1, &lines(LESSON), Some((row, 3)), &TextOnly),
            "text still has the args"
        );
    }

    /// `$` leaves the cursor one past the end; the check reads it where it
    /// is drawn, on the last character.
    #[test]
    fn a_cursor_past_the_line_end_is_on_its_last_character() {
        const ENDS: &str = r#"
[[exercises]]
id    = "1"
title = "End"
label = "---> End"
[exercises.done]
cursor_on = "finish"
"#;
        let text = "# L\n\n---> End\n\nstart -- finish\n\n---\n";
        let s = TutorSession::load(1, TOTAL, text, ENDS).unwrap();
        let l = lines(text);
        let row = find_label(&l, "---> End").unwrap() + 2;
        let len = l[row].len();
        assert!(s.exercise_done(0, &l, Some((row, len)), &TextOnly));
        assert!(!s.exercise_done(0, &l, Some((row, 0)), &TextOnly));
    }

    #[test]
    fn a_manual_exercise_is_never_done() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        assert!(s.exercises[2].is_manual());
        assert!(!s.exercise_done(2, &lines(LESSON), Some((0, 0)), &TextOnly));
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
    fn finishing_moves_on_and_going_back_forgets_the_result() {
        let mut s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        s.retreat();
        assert_eq!(s.current, 0, "nothing before the first exercise");
        s.finish_current(Outcome::Done { moves: 1, par: 1 });
        assert_eq!(s.current, 1);
        assert_eq!(
            s.flash,
            Some(Flash {
                index: 0,
                outcome: Outcome::Done { moves: 1, par: 1 }
            })
        );
        s.finish_current(Outcome::Skipped);
        s.retreat();
        assert_eq!(s.current, 1);
        assert_eq!(s.results[1], None, "the exercise can be done again");
        assert_eq!(s.flash, None);
        s.finish_current(Outcome::DoneEarly);
        s.finish_current(Outcome::Skipped);
        assert!(s.is_complete());
        assert!(s.current_exercise().is_none());
        s.finish_current(Outcome::Done { moves: 1, par: 1 });
        assert_eq!(s.results.len(), 3, "finishing past the end does nothing");
    }

    #[test]
    fn a_skip_scores_nothing() {
        let mut s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        s.finish_current(Outcome::Done { moves: 1, par: 1 });
        s.finish_current(Outcome::Skipped);
        s.finish_current(Outcome::DoneEarly);
        assert_eq!(s.score(), 400);
        assert_eq!(s.done_count(), 2);
    }

    #[test]
    fn restore_takes_back_the_results_and_the_current_exercise() {
        let mut played = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        played.finish_current(Outcome::Done { moves: 5, par: 4 });
        played.finish_current(Outcome::Skipped);
        let saved = played.results_by_id();
        assert_eq!(saved.len(), 2);

        let mut s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        s.restore(&saved, Some("3"));
        assert_eq!(s.current, 2);
        assert_eq!(s.results, played.results);
        assert_eq!(s.score(), played.score());
    }

    #[test]
    fn restore_leaves_the_exercises_still_to_play_without_a_result() {
        let saved = BTreeMap::from([
            ("1".to_owned(), Outcome::DoneEarly),
            ("2".to_owned(), Outcome::Skipped),
            ("3".to_owned(), Outcome::Marked),
        ]);
        let mut s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        s.restore(&saved, Some("2"));
        assert_eq!(s.current, 1);
        assert_eq!(s.results, vec![Some(Outcome::DoneEarly), None, None]);
    }

    #[test]
    fn restore_at_an_exercise_the_lesson_lost_starts_at_the_first_unplayed() {
        let saved = BTreeMap::from([
            ("1".to_owned(), Outcome::DoneEarly),
            ("gone".to_owned(), Outcome::Skipped),
        ]);
        let mut s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        s.restore(&saved, Some("renamed"));
        assert_eq!(s.current, 1);
        assert_eq!(s.results, vec![Some(Outcome::DoneEarly), None, None]);
    }

    #[test]
    fn only_the_last_lesson_completes_them_all() {
        let mut s = TutorSession::load(1, 2, LESSON, EXERCISES).unwrap();
        for _ in 0..3 {
            s.finish_current(Outcome::Done { moves: 1, par: 1 });
        }
        assert!(s.is_complete() && !s.is_all_complete());
        s.lesson = 2;
        assert!(s.is_all_complete());
    }

    #[test]
    fn the_section_is_the_heading_above_the_label() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        let l = lines(LESSON);
        assert_eq!(s.section_line(0, &l), Some(0), "# Lesson");
    }

    #[test]
    fn the_original_block_is_kept_for_going_back() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        assert_eq!(&*s.originals[0], "HELL0 WORLD");
        assert_eq!(&*s.originals[2], "");
    }

    #[test]
    fn stars_and_points_follow_par() {
        let done = |moves, par| Outcome::Done { moves, par };
        assert_eq!((done(2, 3).stars(), done(2, 3).points()), (3, 350));
        assert!(done(2, 3).under_par());
        assert_eq!((done(3, 3).stars(), done(3, 3).points()), (3, 300));
        assert!(!done(3, 3).under_par());
        assert_eq!((done(6, 3).stars(), done(6, 3).points()), (2, 200));
        assert_eq!((done(7, 3).stars(), done(7, 3).points()), (1, 100));
        assert_eq!((done(40, 0).stars(), done(40, 0).points()), (3, 300));
        assert_eq!(
            (Outcome::DoneEarly.stars(), Outcome::DoneEarly.points()),
            (1, 100)
        );
        assert_eq!((Outcome::Marked.stars(), Outcome::Marked.points()), (0, 0));
        assert_eq!(
            (Outcome::Skipped.stars(), Outcome::Skipped.points()),
            (0, 0)
        );
    }

    #[test]
    fn a_manual_exercise_counts_toward_no_stars() {
        let s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        assert_eq!(s.max_stars(), 6);
    }

    #[test]
    fn the_hint_is_due_past_twice_par() {
        let mut s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        s.started_at = 10;
        assert!(!s.hint_due(18), "8 moves is twice par 4");
        assert!(s.hint_due(19));
        assert_eq!(s.done_now(13), Outcome::Done { moves: 3, par: 4 });
        s.finish_current(Outcome::Skipped);
        assert!(!s.hint_due(1000), "exercise 2 has no par");
    }

    #[test]
    fn a_new_record_needs_a_complete_lesson_and_a_better_score() {
        let mut s = TutorSession::load(1, TOTAL, LESSON, EXERCISES).unwrap();
        s.high_score = 300;
        s.finish_current(Outcome::Done { moves: 1, par: 1 });
        s.finish_current(Outcome::Done { moves: 1, par: 1 });
        assert!(!s.new_record(), "not complete");
        s.finish_current(Outcome::Marked);
        assert!(s.new_record(), "600 beats 300");
        s.high_score = 600;
        assert!(!s.new_record(), "a tie is no record");
    }

    /// Every shipped lesson: its sections cover it from the first line, in
    /// order, and every exercise is in one that is not empty.
    #[test]
    fn every_lesson_divides_into_sections_holding_its_exercises() {
        for (k, lesson) in crate::tutor::LESSONS.iter().enumerate() {
            let (n, text, toml) = (k + 1, lesson.text, lesson.exercises);
            let s = TutorSession::load(1, 7, text, toml).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            let secs = s.sections(&lines);
            assert!(secs.len() > 1, "lesson {n} has sections");
            assert_eq!(secs[0].start, 0, "lesson {n} starts at its first line");
            for w in secs.windows(2) {
                assert!(w[0].end <= w[1].start, "lesson {n}: {w:?} overlap");
                assert!(!w[1].is_empty(), "lesson {n}: no heading is missing");
            }
            for i in 0..s.exercises.len() {
                let k = s.exercise_section(i, &lines, &secs).unwrap();
                let block = s.block(i, &lines).unwrap();
                assert!(
                    block.label_line >= secs[k].start && block.end <= secs[k].end,
                    "lesson {n}: exercise {} lies in section {k} {:?}",
                    s.exercises[i].id,
                    secs[k]
                );
            }
        }
    }

    #[test]
    fn typing_a_heading_marker_makes_no_section() {
        let text = "# T\n\n## One\n\n```\n## not a heading\n```\n\n## Two\nend\n";
        let map = SectionMap::read(&text.lines().collect::<Vec<_>>());
        assert_eq!(
            &*map.headings,
            ["## One", "## Two"],
            "fenced code has no heading"
        );
        let edited = "# T\n\n## One\n## item\n\n## Two\nend\n";
        let secs = map.sections(&edited.lines().collect::<Vec<_>>());
        assert_eq!(secs.len(), 3, "preamble, One, Two");
        assert_eq!((secs[1].start, secs[2].start), (2, 5));
    }

    #[test]
    fn a_deleted_heading_leaves_its_section_empty() {
        let text = "# T\n## One\na\n## Two\nb\n## Three\nc\n";
        let map = SectionMap::read(&text.lines().collect::<Vec<_>>());
        let edited = "# T\n## One\na\nb\n## Three\nc\n";
        let secs = map.sections(&edited.lines().collect::<Vec<_>>());
        assert_eq!(secs.len(), 4, "the count, so every index, is unchanged");
        assert!(secs[2].is_empty());
        assert_eq!(secs[3].start, 4);
        assert_eq!(section_of(&secs, 3), 1, "`b` now belongs to One");
    }

    /// A world with fixed answers, for the checks that read the editor.
    struct Fixed {
        ran: Vec<CommandId>,
        options: Vec<(&'static str, &'static str)>,
        panes: usize,
    }

    impl World for Fixed {
        fn ran(&self, id: CommandId) -> bool {
            self.ran.contains(&id)
        }
        fn option(&self, name: &str) -> Option<String> {
            self.options
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).to_owned())
        }
        fn panes(&self) -> usize {
            self.panes
        }
    }

    const STATE_LESSON: &str = "# L\n\n---> Turn on numbers\n\n---> Split\n\n";
    const STATE_EXERCISES: &str = r#"
[[exercises]]
id = "1"
title = "numbers"
label = "---> Turn on numbers"
[exercises.done]
used = ["ex:set"]
options = { number = "true" }

[[exercises]]
id = "2"
title = "split"
label = "---> Split"
[exercises.done]
panes = 2
"#;

    fn state_session() -> TutorSession {
        let mut s = TutorSession::load(1, 1, STATE_LESSON, STATE_EXERCISES).unwrap();
        s.resolve(
            |n| (n == "ex:set").then_some(CommandId::new(7)),
            |n| n == "number",
        )
        .unwrap();
        s
    }

    #[test]
    fn used_and_options_must_both_hold() {
        let s = state_session();
        let l = lines(STATE_LESSON);
        let world = |ran: Vec<CommandId>, number: &'static str| Fixed {
            ran,
            options: vec![("number", number)],
            panes: 1,
        };
        assert!(
            !s.exercise_done(0, &l, None, &world(vec![], "true")),
            "not run"
        );
        assert!(
            !s.exercise_done(0, &l, None, &world(vec![CommandId::new(7)], "false")),
            "run, but the option is off"
        );
        assert!(s.exercise_done(0, &l, None, &world(vec![CommandId::new(7)], "true")));
    }

    #[test]
    fn panes_counts_at_least() {
        let s = state_session();
        let l = lines(STATE_LESSON);
        let panes = |n| Fixed {
            ran: vec![],
            options: vec![],
            panes: n,
        };
        assert!(!s.exercise_done(1, &l, None, &panes(1)));
        assert!(s.exercise_done(1, &l, None, &panes(2)));
        assert!(s.exercise_done(1, &l, None, &panes(3)));
    }

    #[test]
    fn unresolved_names_never_hold() {
        let s = TutorSession::load(1, 1, STATE_LESSON, STATE_EXERCISES).unwrap();
        let w = Fixed {
            ran: vec![CommandId::new(7)],
            options: vec![("number", "true")],
            panes: 1,
        };
        assert!(!s.exercise_done(0, &lines(STATE_LESSON), None, &w));
    }

    #[test]
    fn an_unknown_command_or_option_fails_the_lesson() {
        let mut s = TutorSession::load(1, 1, STATE_LESSON, STATE_EXERCISES).unwrap();
        let e = s.resolve(|_| None, |_| true).unwrap_err();
        assert!(e.contains("no command named \"ex:set\""), "{e}");
        let e = s
            .resolve(|_| Some(CommandId::new(7)), |_| false)
            .unwrap_err();
        assert!(e.contains("no option named \"number\""), "{e}");
    }
}
