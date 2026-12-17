# Tutor — slice plan

> **Status: ✅ complete, archived (2026-12-15).** Sequencing companion to the design
> fragment [`../../../architecture/tutor-mode.md`](../../../architecture/tutor-mode.md).
> The earlier refactor that moved the engine into `tutor/` is archived at
> [`tutor-mode-ownership.md`](tutor-mode-ownership.md).

Came out of a review on 2026-12-14. Pressing `<CR>` moved the headerline to the
next exercise while the cursor and the lesson text stayed put. Scoring did not
work. Findings:

- 51 of 66 exercises had no check (`manual_advance`), and lessons 4–7 had no
  checked exercise at all. `<CR>` advanced them and they never scored.
- Checks read the `--->` line itself, which in lessons 1 and 4–7 is the
  instruction. Exercise 1.7 could not pass.
- Exercises were found by line number when the lesson opened, so `dd` or `p`
  moved every later one onto the wrong line.
- Points were added on every edit while the condition held. Every intermediate
  edit counted as a failed attempt, and the speed timer counted reading time.
- Lesson 1's exercise numbers did not match its sections.
- No test drove a lesson.

Decided with Dhruva on 2026-12-14: auto-advance on success, keystroke par with
stars instead of lives and a timer, and checks for nearly everything.

Prefix: **TU**.

| Slice | What | Status |
|---|---|---|
| TU.0 | Design fragment rewritten; this plan | ✅ |
| TU.1 | Exercise model: labels, practice blocks, `done` text and cursor checks; every sidecar converted; the solver test | ✅ |
| TU.2 | Progression: check per move, auto-advance in Normal, cursor and view follow, `<C-s>` skips, `<C-k>` goes back and restores the block, `<CR>`/`<C-j>` stay motions, result flash, lesson card, injectable scores path; lives and timer removed | ✅ |
| TU.3 | Scoring: the move counter, par, stars, hint past 2 × par | ✅ |
| TU.3b | One section at a time: a section view (one-excerpt multibuffer with `narrow-mode`) re-pointed per section; `<C-j>` next section once clear, `<C-k>` previous; `:tutor-prev` keeps the per-exercise redo | ✅ |
| TU.4 | More checks: `used` (command log), `options`, `panes` | ✅ |
| TU.5 | Lesson 1 rewritten: one exercise per section, every exercise checked | ✅ |
| TU.6 | Lessons 2 and 3 rewritten | ✅ |
| TU.7 | Lessons 4 and 5 rewritten | ✅ |
| TU.8 | Lessons 6 (as `lesson-6.rs`) and 7 rewritten | ✅ |
| TU.9 | Celebration: a finished lesson's banner twinkles, finishing the tutor sets off fireworks over the view; `tutor.animations` | ✅ |
| TU.10 | Resuming: bare `:tutor` carries on where the tutor was left, text and all; the tutor keeps its files only when the binary opts in | ✅ |
| TU.11 | The headerline follows the theme, the score is drawn in diamonds, and a cleared lesson flashes the whole row | ✅ |

## TU.1 — exercise model

- Sidecar schema as in the design §3.2. All seven sidecars are converted. An
  exercise that is `manual_advance` today becomes `manual = true` for now; the
  lesson slices replace those with real checks.
- `TutorSession::load` resolves labels and checks they are unique. A `done`
  with no conditions is rejected.
- Practice-block extraction is a pure function, so unit tests cover stop lines,
  blank trimming and a missing label.
- `tests/tutor_lessons_solve.rs`: for each lesson, replay each checked
  exercise's `solution` from its start position. The exercise must not be done
  before the solution and must be done after it. In this slice it cannot yet
  check `par` (TU.3) or `used` (TU.4).
- Exercise 1.7 is fixed by the conversion: its block is the `HELL0 WORLD` line.

## TU.2 — progression

- Remove the check from `publish_render_state`. `tutor_after_move` runs at the
  exit of depth-0 `handle_action`, gated by the move counter and the tutor
  buffer's version.
- `Editor::tutor_buffer: Option<BufferId>` names the live session. Opening a
  lesson replaces it. A closed lesson leaves it naming a buffer that is never
  focused again, so the check skips it; the next `:tutor` replaces it.
- Advance only in Normal mode. On advance: heading to the top of the view, then
  the cursor to the practice block.
- `<C-s>` skips with one press. Built as `:tutor-next` rather than a new
  `:tutor-skip`: the two never apply at once, and one command keeps the
  existing `AppEffect::TutorAdvance`, where a new effect would have been a WIT
  change (design §4.4). Decided 2026-12-15: not `<CR>`
  or `<C-j>`, which people press by habit. Those keep their motion, except on
  the lesson card, where they open the next lesson. `<C-k>`: back, with the block
  restored by one undoable edit.
- Lives, `GameOver` and the speed timer go. The headerline shows the current
  exercise, the result of the one that just ended until the next move, and the
  lesson card. Each done exercise scores 100 until TU.3.
- Absorbed from TU.3: `Editor::tutor_scores_path`, so the play-through tests
  never write the user's file. Writing that test found the scores file had
  never saved: TOML rejects the integer-keyed map (`KeyNotString`), and the
  error was logged at `debug!`. The map is keyed by string now.
- Found on the way: `:tutor N` on an edited lesson refused with "no write since
  last change", and a lesson left open in another buffer came back with its old
  text under a fresh session. `:tutor N` now always restarts (design §4.2).
- Found on the way: Normal mode has no `<CR>` / `+` motion at all (nor `-`,
  `<C-j>`, `<C-n>`, `<C-p>`), so off the card `<CR>` declines onto nothing,
  exactly as in any other buffer. A vim-grammar gap, not the tutor's.
- User docs (`tutor-mode.md`, lesson 1's "How the Tutor Works") updated in the
  same commit.

## TU.3 — scoring

- `Editor::moves`, incremented at depth-0 `handle_action`, nested calls and
  renderer housekeeping excluded. The parity test is a peer conformance
  scenario (`a_tutor_exercise_costs_its_par`), so the TUI and GPUI both run it
  against the pars measured through `dispatch_chord`.
- Found on the way: a macro replay is not nested, it is queued, so the first
  cut counted 3.4.1's replay (24 moves for 13 keys). `Editor::unmoved_actions`
  is the budget that excludes it (design §5.1).
- Stars and points as in design §5.2. The result flash lasts until the next
  move. The hint shows past 2 × par.
- The solver test asserts `par` for every checked exercise, and reports every
  mismatch in one run. Pars for lessons 1–3 are filled in from it.

## TU.3b — one section at a time

Asked for 2026-12-15, after TU.3: each section shown by itself, through narrow,
without cutting up the lesson document. Decided: one view per lesson,
re-pointed (not a view per section, not folds); `<C-j>` refuses until the
section is clear and points at `<C-s>`; `<C-k>` is the previous section. Design
§4.3–4.4.

- Sections: split at level-2 headings (`## `, `// ## `); the preamble is
  section 0. A unit test per shipped lesson that every exercise's label falls
  in a section and sections cover the document. **As built:** the headings are
  read once from the shipped lesson (`SectionMap`, fenced code skipped) and
  found by text, because lesson 3.1.3 has you type `## ` at the start of
  practice lines and a pattern split the section mid-exercise. A deleted
  heading leaves an empty section, so indices stay stable. The trailing trim
  keeps each practice block's room (1.5's practice text is blank lines).
- The section view: `create_narrow_view`, its `[narrow]` header set `Idle`,
  `tutor-mode` and the tutor headerline on the view. `tutor_view` alongside
  `tutor_buffer`. Re-pointed with `replace_excerpts` on a section change, and
  after a check when edits moved the section's bounds.
- The engine reads lesson text from the lesson buffer and translates the cursor
  view ↔ lesson; the focus gate becomes "the focused pane shows the lesson or
  its view", replacing the `BufferKind::Document` check.
- `<C-j>` / `:tutor-next-section`, `<C-k>` / `:tutor-prev-section` as
  host-internal `AppEffect`s (refused at the WIT boundary, no API change).
  `<C-s>` that clears a section also moves on. `<CR>`'s card check reads a
  services flag, since the session is not on the view. **As built:** a
  `TutorCard` buffer-local on the view, not a services flag: the handler reads
  its own buffer's locals. Section keys cost no moves.
- **As built:** the view forwards edits to the lesson asynchronously, so the
  engine waits on `MultibufferDocumentHandle::sources_settled` before reading
  the lesson, only when it has something to check. Playing the lessons in the
  view found three multibuffer bugs, each its own commit before this slice:
  views dropped blank lines (`278c6939f`), Visual operators ignored the
  selection (`cdcfa5f2a`), and an insert was undone a character at a time
  (`84ef8e022`).
- `:widen` leaves the view; play continues on the whole document.
- Tests: the play-through drives every lesson inside the view, pressing
  `<C-j>` at each clear section; `<C-j>` refused with exercises left; `<C-k>`
  then `<C-j>` returns; a skip that clears a section moves on; edits that add
  lines keep the whole section in view; `:widen` keeps playing; the peer
  scenario runs in the view.

## TU.4 — more checks

- Command log: at `dispatch_invocation` entry, when a session is live.
  `used` names resolve at load, and an unknown name is a load error, so a
  renamed command fails the sidecar test.
- `options` via the resolved option values for the tutor buffer; `panes` via
  the pane tree.
- **As built:** the session reads the editor through a `World` trait
  (`TextOnly` and a fixed world in unit tests). The check key became a
  `CheckKey` struct: text version, cursor, command count, pane count and
  resolved-options version, since `:set` and `<C-w>v` change no text and
  `<C-w>v` is a window action that never reaches the command log. The log
  restarts at each seat. Converted 4.3 (`used`), 5.1.1 (`panes`), 7.2.1 and
  7.2.2 (`options` + `used`) to prove each condition in the play-through;
  7.2.1/7.2.2 now ask for `:set nonumber` and `:set tabstop=8`, because
  `number` and `tabstop=4` are the defaults.

## TU.5–TU.8 — lessons

Each lesson is rewritten to the "one section, one exercise, block last" shape,
with every exercise checked except the LSP ones. The solver test covers each one
as it lands. Lesson 6 moves to `lesson-6.rs` (design §7). `do_tutor` picks the
extension per lesson.

**As built** (one commit: the lesson table, the play-through test and the
shared docs span all seven lessons, and each split point would have needed its
own hour-long build on the dev box to prove it green):

- `tutor::LESSONS` lists each lesson's text, sidecar and extension;
  `Editor::do_tutor_lesson` opens any of them, or a test's own (the
  two-exercises-in-a-section test, which no shipped lesson now has).
- 55 checked exercises, one manual (lesson 5's LSP bonus). Pars are measured
  moves, which count follow-up actions, so several are above the key count.
- `cursor_on` reads a cursor one past the line's end (where `$` leaves it) on
  the last character.
- Taught without an exercise: narrowing (the section view is itself a narrow
  view and `:widen` already means "the whole lesson"), folds (in a view they
  fold excerpt headers), diff (needs two different files), the system
  clipboard. The `:search` exercise runs in a split, since a search view has
  no close key.
- Content corrected: lesson 4 taught a nonexistent `:autocmd` and vim event
  names; lesson 5 claimed `q` closes a search view and that the tutor ended
  there; `cif` in Rust takes the braces (the query's `.inner` is the body node),
  so lesson 6 teaches `cia`.
- Found while playing them, fixed in their own commits: `cw` now stops at the
  word's end (vim's rule), and `aC` / `iC` work in a single-language
  multibuffer view.
- ✅ Lesson 3's register exercise uses `yy`, not `dd`, before `"ap`. The `dd`
  form lost its paste, and it looked like the multibuffer composed_doc
  desync, but it was not: `dd` on the block's last line leaves the cursor on
  the blank line below, as in vim, so `"ap` pastes outside the block. The
  desync was real and is fixed separately; this exercise was never its test.

## TU.9 — celebration

Design §5.4. Asked for after the lessons landed: something to mark the end of a
lesson, and a bigger one for the end of the tutor.

**As built:**

- `tutor/celebrate.rs`: the frames (`sparkle_stars`, `sky_frame`), the
  `Fireworks` provider, the `Celebration` the editor holds while the card
  shows, and the `tutor.animations` option.
- The idle gate re-arms itself per frame through `IdleGateHandle::rearmer`.
  The gate fix that made this possible (handlers ran under the registry lock,
  so a self re-arm deadlocked) landed first, in its own commit.
- `TutorScores::record` now records a lesson finished at 0, so "finished"
  means reaching the card. `finished` and `total` serve the fireworks.
- Tests: frame size, determinism and settling (unit), and in the play-through
  a twinkle that settles with no key pressed, fireworks on finishing the set,
  none for an earlier lesson replayed or for lesson 7 alone, the still frames
  with animations off, and the sky coming down when another lesson opens.
- `:tutor-fireworks` previews the sky in any buffer, asked for once the
  fireworks existed. It goes through `AppEffect::TutorFireworks`, as the
  tutor's other commands do, and is refused at the plugin boundary like
  `tutor-next-section`.

## TU.10 — resuming

Design §4.5. Asked for once the lessons were long enough that starting over
at lesson 1 each time cost something: bare `:tutor` should carry on where
you left off. Of three depths offered (the lesson only; the exercise on fresh
text; the exercise with your text), Dhruva chose the last.

**As built:**

- `tutor/progress.rs`: `TutorProgress` (lesson, exercise id, section, results
  by id, text, the shipped lesson's fingerprint), saved through a temporary
  file renamed into place.
- `tutor_store` writes it when the session moves on; bare `:tutor` saves a
  live session first, then reopens from the record. `TutorSession::restore`
  takes results back by id.
- The lesson's working copy moved from the shared temp dir to
  `tutor/lesson-N.<ext>` beside the scores.
- `tutor::enable_persistence`, called by `lattice-cli` beside
  `enable_autoload`: with no `tutor_scores_path`, an editor keeps nothing
  until the binary opts in, so test suites never write the user's files.
- `lattice --tutor` with no `N` resumes too; both peers pass the optional
  lesson through.
- Tests: the record's round trip and fingerprint (unit), `restore` (unit),
  and in the play-through a restart that brings back the exercise, section,
  results, text and cursor, a live session keeping an unfinished edit, a
  finished lesson resuming at the next, the last lesson clearing the record,
  a changed lesson resuming on fresh text, `:tutor N` replacing the record,
  and the lesson file sitting beside the scores.

## TU.11 — a headerline that fits the theme

Design §5.2–§5.4. From playing the reworked tutor: its headerline did not
match the theme, the lesson-clear twinkle went unnoticed, and the stars could
be hearts or diamonds. Lives stay retired: Dhruva kept the scoring as it is.

Checked in a running TUI first: the twinkle did play, frame by frame, with no
key pressed. It changed six characters and a colour on a row already in neon,
so it was easy to miss.

**As built:**

- `Tone` names what each piece of the row is; each tone is a
  `tutor.headerline.<tone>` element the mode registers with a palette default,
  and `tutor.headerline` is the row's background (`mantle`).
- `TutorHeaderline` replaces the `SimpleHeaderlineHandle`: it resolves the
  colours in `render` and folds the theme's version into its own, so
  `:colorscheme` repaints the row. No theme registry falls back to fixed
  colours.
- Diamonds, `◆` / `◇`, for the score. Not hearts, which read as lives.
- The flash: for 32 frames (about three seconds) the row's background steps
  through the good, gem, win and hint tones, four frames (360 ms) each, with
  its text in the row's background colour. The fireworks sky keeps its own
  night background.
- Tests: themed colours, a colorscheme change repainting the row, the no-theme
  fallback, the flash's steps and settling, and the flash staying under three
  changes a second.
