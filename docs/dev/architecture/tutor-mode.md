# Tutor Mode — Architecture

**Design fragment.** For the sequencing see
[`../operations/slice-plans/archive/tutor.md`](../operations/slice-plans/archive/tutor.md).

---

## 1. Goal

`:tutor` teaches lattice from inside lattice, and checks that you did what it
asked. Each lesson is an editable buffer made of short sections. Each section
ends in one exercise. When the exercise is done, the tutor notices, scores it,
and moves the cursor to the next one. The lesson text and the headerline always
describe the same exercise.

The score rewards learning the short way to do a thing. Each exercise has a
**par**: the number of moves its reference solution takes. Finishing at or under
par earns three diamonds. This is vimgolf's idea, and it fits a vim tutor better
than a timer. A timer charges you for reading the lesson. Par charges only for
the keys you spend on the exercise.

---

## 2. Design evaluation

> **UX (higher court):** The check runs once per move, on the tutor buffer
> only. It reads one practice block of a few lines. The headerline is built off
> the UI thread like every other headerline. Auto-advance moves the cursor only
> in Normal mode, never while you type, and only to the section you are about to
> read. No pixel outside the tutor buffer changes.
>
> **Paramount goals:** Protects #1: the per-move cost outside a tutor session
> is one counter increment and one `Option` test. Protects #3: the tutor watches
> the same `CommandInvocation`s every other caller dispatches. Vim grammar is
> unchanged, and the tutor's chords live at `MinorMode(tutor-mode)`. Sacrifices
> nothing.
>
> **Heuristic #1 (long-term fit):** The old design checked one line, found by its
> line number when the lesson opened. Most exercises opted out of checking
> altogether. The new design finds an exercise by its label and reads the block
> under it, so the check survives edits above it. It can also check what you
> did, not only what the text says. That rewrite has a concrete merit: before
> it, 51 of 66 exercises could not fail, and one could not pass.
>
> **Heuristic #2:** Driven by paramount goal #3: the grammar is the thing being
> taught, so the tutor observes the grammar's own invocations. "vimtutor has no
> checks" is not a reason either way.
>
> **Heuristic #6 (crate boundary):** No new crate. The engine stays in
> `lattice-host/src/tutor/`. It keeps the `&mut Editor` seam the tutor-mode
> ownership refactor chose: the tutor opens buffers, moves the cursor and reads
> other buffers' text, and all of those are host state.
>
> **Standing rule (mode ownership):** `tutor-mode` owns its keymap. The engine
> bodies are `impl Editor` methods in the tutor module, a host-native builtin
> (boot-composition §BC.final). Nothing tutor-specific lives in a renderer.

---

## 3. Lessons and exercises

A lesson is `docs/user/tutor/lesson-N.md` plus a sidecar,
`lesson-N.exercises.toml`, or `lesson-N.rs` for a lesson written as code (§7).
Both are compiled in with `include_str!`, listed once in `tutor::LESSONS` with
the extension each is opened with. `:tutor N` writes the lesson to a file of
that extension and opens it, so the user edits a copy in the lesson's major
mode. The file is `tutor/lesson-N.<ext>` beside the scores file (§5.2), so it
belongs to one editor, or in the temp dir when the tutor keeps nothing. A file
in the shared temp dir is shared by every editor on the machine, and a
resumed lesson (§4.5) would open on whichever text was written there last. `Editor::do_tutor_lesson` opens any lesson the same way, which is how a
test plays a lesson of its own.

Each section teaches one thing and ends in one exercise, whose practice block
is the last thing in it. Then a `text` check can name the whole block, and the
section view shows the exercise without scrolling. The engine still handles a
section with several exercises; no shipped lesson has one.

### 3.1 The practice block

An exercise is found by its **label**: a line starting with `--->` that is
unique in the lesson. The user is never asked to edit a label. The **practice
block** is every line after the label up to the next *stop line*, with blank
lines trimmed from both ends. A stop line is a `---` rule or another label. In
a lesson written as code, these are `// ---` and `// --->`. Headings are not
stop lines, because practice text may start with `#` (block-inserting `## `
does exactly that).

Exercises are found by text, not by line number, so deleting or adding lines
anywhere does not move them. A lesson should therefore end each section with
its practice block. Prose after the block is read as part of it, so a check on
such a block uses `contains` and `lacks` rather than `text`.

If the label has been deleted, the exercise cannot be found. The headerline
says so and suggests `:tutor N` to start the lesson again.

### 3.2 The sidecar

```toml
[[exercises]]
id       = "1.8"
title    = "Fix the zero with  r"
label    = "---> Fix the zero"
solution = "jf0rO"          # keys, from the cursor's start position
par      = 3                # moves the solution takes; a test pins it
hint     = "Put the cursor on the 0, then press r and O"

[exercises.done]            # every condition must hold
text = "HELLO WORLD"
```

`done` conditions:

| Key | Holds when |
|---|---|
| `text = "…"` | the practice block reads exactly this (lines joined by `\n`) |
| `contains = ["…"]` | the block contains every string |
| `lacks = ["…"]` | the block contains none of them |
| `cursor_on = "…"` | the cursor is inside the first occurrence of the string in the block |
| `used = ["…"]` | each named command ran since the exercise started (registry names) |
| `options = { name = "value" }` | each option resolves to that value |
| `panes = N` | at least N panes are open |
| `manual = true` | nothing can be checked (an LSP server is needed, say); skip-only, no diamonds |

An exercise is done only when **every** condition holds **and** the editor is in
Normal mode. Typing in Insert never triggers an advance mid-word: the `<Esc>`
that ends the edit is the move that completes it.

Load-time validation (`TutorSession::load`): every label exists and is unique,
and every exercise has at least one condition. `manual` excludes the others.

### 3.3 Solutions and par

`solution` is the reference key sequence. It starts with the cursor where the
tutor places it when the exercise begins (§4.2). `par` is the number of moves it
takes (§5.1).

A test (`crates/lattice-host/tests/tutor_lessons_solve.rs`) replays every
lesson. For each exercise it asserts that the condition does not hold before the
solution, that it holds after, and that the solution took exactly `par` moves.
So every exercise is proven passable, and a counting change shows up as a
failing par instead of quietly breaking scores.

---

## 4. Progression

### 4.1 Checking

`tutor_after_move` runs at the end of each top-level action
(`handle_action`, depth 0). It reads the one live tutor session
(`Editor::tutor_buffer`), and only when that buffer or its section view is the
focused pane, no popup has focus, the editor is in Normal mode and no chord is
pending. The session keeps a `CheckKey` from the last check: the text version,
the cursor, how many commands have run, how many panes are open, and the
resolved-options version. If none has moved it returns at once, before cloning
anything. GPUI dispatches `EnsureCursorVisible` on every frame, so this early
return is what keeps the check off the frame path. Otherwise it evaluates the
current exercise's `done`.

Text alone is not enough of a key. `:set nonumber` changes no text and leaves
the cursor where it was; the command count moves. `<C-w>v` is a window action,
not a registry command, so it does not reach the command log; the pane count
moves. An option changed from a picker runs no `:set`; the options version
moves.

`used`, `options` and `panes` read the editor through a `World` the engine
supplies, so the session stays a pure model its unit tests drive with a fixed
one. `used` names resolve to `CommandId`s when the lesson opens, and an
unknown command or option name refuses to open the lesson, as a missing label
does. The command log restarts when an exercise is seated, so an exercise with
a `used` condition cannot be done early; the others can, if the editor already
reads that way. `options` compares the value as `:set name?` shows it: the
focused buffer's own value if it has one, else the global one.

It does not run from `publish_render_state`. Async publishes cannot complete an
exercise, and running the check before a publish meant moving the cursor in the
middle of building one.

### 4.2 Advancing

When the exercise is done:

1. Score it (§5) and keep the result for the headerline.
2. Make the next exercise current. Its move count and command log start empty.
3. If the next exercise is in the section on screen, put the cursor on the
   first line of its practice block, or on the label when the block is empty.
   If it is in a later section, the section is clear and the view stays
   (§4.3). On the whole document (after `:widen`) the next exercise's heading
   goes to the top of the view (`zt`) and the cursor to its block.

If an exercise is already done when it becomes current (you did it while
reading ahead), it passes at once with one diamond and the result says "done
early". The solver test asserts that no exercise starts out done.

After the last exercise the headerline shows the lesson card: diamonds, score,
high score and "NEW RECORD" when beaten. `<CR>` then opens the next lesson.

`:tutor N` always starts lesson N afresh. If the lesson is on screen and
edited it reloads (forced, so unsaved practice does not block it). If it is
open in another buffer, that buffer's text is put back to the lesson's.

### 4.3 One section at a time

A lesson shows one section at a time. A **section** runs from a level-2
heading (`## ` in markdown, `// ## ` in a lesson written as code) to the line
before the next one; the lines above the first heading, the lesson's title and
introduction, are a section of their own. An exercise belongs to the section
holding its label.

The headings are read once, from the lesson as it ships (lines in fenced code
are not headings), and then found by their text, the way labels are (§4.1).
They are not re-detected from the `## ` pattern on the text being edited:
lesson 3 has you put `## ` in front of practice lines, and a pattern would turn
each into a section mid-exercise. A user who deletes a heading leaves its
section empty rather than shifting every section after it, so a section's
index names it for the whole lesson. Blank lines and a `---` rule before the
next heading are left off the view, except an exercise's own room: practice
text can be blank lines (where a paste lands), so a section always runs to the
stop line of each practice block in it.

The tutor shows the section in a **section view**: a one-excerpt multibuffer
over the lesson buffer, the substrate `narrow` uses, with `narrow-mode` on it,
so `:w` saves the lesson and `:widen` drops back to the whole document. The
lesson buffer itself is never cut up or copied: the view's excerpt is moved to
each section in turn (`MultibufferDocumentHandle::replace_excerpts`), so one
lesson is one view, one `:ls` entry, and the jump list does not fill with a
buffer per section. The gutter shows the lesson's own line numbers, as in any
narrow view, and the view's own `[narrow]` header is left empty: the tutor's
headerline is the one row above the text.

The session stays on the lesson buffer; the view is where it is played. The
engine reads the lesson's text from the lesson buffer, and translates the
cursor between the view and the lesson by the excerpt's first line: a
one-excerpt view with no header row is the lesson's lines from there, row for
row. A user who `:widen`s keeps playing on the whole document, which the
engine also handles: the view is a presentation, not where the state lives.

The view forwards its edits to the lesson buffer asynchronously, through the
multibuffer's FIFO to the source. A check reads the lesson right after the
edit, so the engine first waits on `MultibufferDocumentHandle::sources_settled`,
the barrier `:w` already uses. The wait happens only when there is something to
check: after a Normal-mode move that changed the text or the cursor, never in
Insert mode and never on a move that changes nothing. A check is keyed on the
view's own text version, which moves with each edit at once.

The **frontier** is the furthest section reached. The current exercise is the
first one that has not ended, so it is always in the frontier section or, once
that section is clear, the first exercise after it. Exercises are checked only
while their section is the one on screen.

Within a section the tutor still moves you on by itself (§4.2). When the
section's last exercise ends, the view stays: the headerline says the section
is clear and that `<C-j>` goes on. Reaching the end of a section is a natural
pause to read the result.

`<C-j>` leaves a section only once every exercise in it has ended. Pressed
early, it says how many are left and that `<C-s>` skips; it does not skip for
you, because a habitual key must not cost an exercise (decided 2026-12-15).
A section with no exercises is always clear. `<C-k>` goes back one section,
to read again; going back does not reset anything, and returning with `<C-j>`
is always allowed, because every section behind the frontier is clear.
Moving between sections is reading, not playing, so neither key is a move:
looking back mid-exercise costs it nothing.

The section's heading is the view's first line, so a section always opens at
the top; the cursor goes to the current exercise's practice text when it is in
that section, otherwise to the heading.

### 4.4 Keys

| Key | Action |
|---|---|
| `<C-j>` / `:tutor-next-section` | Next section, once every exercise in this one has ended. Otherwise say how many are left and that `<C-s>` skips. On the last section, the next lesson. |
| `<C-k>` / `:tutor-prev-section` | Previous section. Nothing is reset. |
| `<C-s>` / `:tutor-next` | Skip the current exercise: no diamonds. When that clears the section, go to the next one; with nothing left on screen, go to the next section. On the lesson card, open the next lesson. |
| `:tutor-prev` | Go back one exercise and restore its practice block to the lesson's text, so it can be done again. The restore is one edit, so `u` brings back what you had. |
| `<CR>` | Its usual motion, except on the lesson card, where it opens the next lesson. |

Skip and next lesson are one command, `:tutor-next` ("move on"), because they
never apply at the same time: mid-lesson there is an exercise to move past, on
the card there is a lesson. One command keeps the tutor on the existing
`AppEffect::TutorAdvance`, which crosses the plugin boundary. The section keys
are new `AppEffect` variants marked host-internal at the WIT boundary (the
`InsertRegister` precedent): a builtin's private keys, not plugin API.

`<CR>` is bound in `tutor-mode` to a mode-owned action whose handler declines
unless the lesson card is showing. A declined chord re-resolves one keymap
layer down, so off the card the key does exactly what it does in any other
buffer. A mode action handler's `Effect::Declined` takes the same path as a
grammar action's. The handler reads whether the card is showing from the
buffer the key is pressed in: the session itself on the lesson buffer, and on
the section view a `TutorCard` buffer-local the engine keeps beside it, because
the session lives on the lesson buffer and a handler sees only its own
buffer's locals.

Skipping is not on `<CR>` or `<C-j>`. People press those out of habit, and a
habit must not cost an exercise. `<C-s>` is a deliberate chord, so one press
skips (decided 2026-12-15). The TUI runs in raw mode, which turns terminal
flow control off, so `<C-s>` reaches the editor. On the card nothing is left to
lose, so Enter is safe there.

### 4.5 Resuming

Bare `:tutor` (and `lattice --tutor`) carries on where the tutor was left;
`:tutor N` starts lesson N afresh. Where it was left is a `TutorProgress`
record in `tutor-progress.toml`, beside the scores: the lesson, the current
exercise's id, the section on screen, each ended exercise's `Outcome` by id,
the lesson's text, and a fingerprint (FNV-1a) of the lesson as shipped.

**Written when the session moves on.** `tutor_store` is the one place every
change to the session passes through, and it writes the record when the
lesson, the current exercise, the section or a result differs from the
stored session. A key that only flashed a result, showed a hint or changed
nothing writes nothing, so the record costs one small file per exercise, not
one per key. The write goes through a temporary file renamed into place, so
a crash leaves the old record whole. A finished lesson records only its
number, which resumes at the next lesson; finishing the last lesson removes
the record, and `:tutor` starts at lesson 1.

**What comes back.** The record's text is written to the lesson's file before
it opens, so the buffer loads it clean, with no edit to undo back past. The
session takes back its results by id (`TutorSession::restore`): ids rather
than positions, so a release that adds an exercise keeps the rest, and the
current exercise and those after it have none, because they are still to
play. The view opens on the recorded section, and the cursor is seated as on
any section change. A message says where the tutor put you.

**A changed lesson.** The text is kept only while the shipped lesson's
fingerprint matches. A release that edits a lesson moves its labels and
blocks, and the old text would no longer fit its exercises, so the lesson
resumes at the same exercise on its fresh text and says so.

**A lesson open now.** Bare `:tutor` with a lesson open saves the record
first, so resuming brings back the text as it is, unfinished edits included,
not as it was when the last exercise ended. Unfinished edits are lost only
when the editor closes in the middle of an exercise, which is the trade the
write-on-move-on rule makes (§8).

---

## 5. Scoring

### 5.1 Moves

A **move** is one top-level action: `handle_action` entered at depth 0. That is
one per key pressed, plus one per follow-up action the key queues (`v` queues
its Visual entry). Both renderers and `Editor::dispatch_chord` go through the
same path, so the TUI, GPUI and tests count alike; the peer conformance
scenario `a_tutor_exercise_costs_its_par` holds each renderer to the pars the
lesson test measured through `dispatch_chord`. Nested actions are not counted.

A macro replay is not nested: `@a` queues the recorded actions as follow-ups,
and every renderer drains them at depth 0. So `@a` leaves a budget,
`Editor::unmoved_actions`, of as many actions as it queued; each top-level
action draws it down instead of counting, and adds to it whatever it queues
in turn. A budget rather than a marker on each queued action, because the
TUI drains depth-first and `dispatch_chord` in batches: a marker would be
lost on the follow-ups a replayed action queues in one order and not the
other, and the count is the same either way. `@a` costs the keys that type
it plus the one action it queues.

A binding that declines is not a move: it did nothing, and the key is
dispatched again to the layer below, which is. Renderer housekeeping is not
counted either: `EnsureCursorVisible`,
`SetViewportHeight` and the like, the same set that leaves the partial chord
alone. GPUI dispatches `EnsureCursorVisible` on every painted frame, so counting
it would charge you for idle frames.

The counter is `Editor::moves`: one `u64`, incremented always. The tutor reads
how much it changed since the exercise began (`TutorSession::started_at`, set
when the exercise is seated). It is called moves, not keys, because follow-ups count. Par
is measured with the same counter, so the comparison is fair whichever it counts.

### 5.2 Diamonds and score

| Moves | Diamonds | Points |
|---|---|---|
| fewer than par | ◆◆◆ "under par" | 350 |
| par | ◆◆◆ | 300 |
| up to 2 × par | ◆◆◇ | 200 |
| more | ◆◇◇ | 100 |
| skipped | — | 0 |
| done early | ◆◇◇ | 100 |

A `manual` exercise marked done with `<C-s>` shows "done" and scores nothing.
An exercise with no par scores as at par. The code counts them as stars
(`Outcome::stars`, `TutorSession::stars`); diamonds are only how the
headerline draws them. A diamond, not a heart, because hearts read as lives,
and the tutor has none (§8).

The glyphs are `◆` and `◇`, from the BMP block the icon palette already falls
back to, so they show in any terminal font.

The lesson score is the sum. The high score per lesson is kept in
`<config-home>/lattice/tutor-scores.toml` (`TutorScores`), keyed by the
lesson number as a string, because TOML table keys are strings.
`Editor::tutor_scores_path` overrides the file, so tests point it at a temp
dir. With no override the tutor uses the config home only once the binary
has called `tutor::enable_persistence`, as `lattice-cli` does beside
`enable_autoload`. Test suites boot the same `Editor`, and an opt-in they
cannot forget keeps them from writing the user's scores and progress; an
opt-out each must remember is the bug the plugin loader's autoload already
had once.

The hint appears in the headerline once the move count passes 2 × par. The
tutor refreshes the headerline on every move, not only on a change to the
text or cursor, so the hint shows when it is due and the last result clears
on the next key, whatever that key did.

### 5.3 The headerline

```
 ✓ ◆◆◇ 5/3 │ TUTOR 1·4/9  Change a word with  cw  par 2 │ ◆ 9/27  SCORE 900  HI 1250
```

From left to right:

- the previous exercise's result, until the next move: diamonds and moves/par,
  "under par!" when beaten, "done early", "done" for a marked manual one, or
  "↷ skipped";
- lesson·exercise/total, the title and its par, so the target is visible
  before you start; a manual exercise shows `(<C-s> when done)` instead;
- diamonds so far out of the lesson's maximum;
- score and high score.

`manual` exercises count toward neither. The hint replaces the right-hand side
when it shows.

The row's colours come from the theme. Each piece has a tone (`Tone`), and
each tone is an element the mode registers, `tutor.headerline.<tone>`, with a
default from the palette: the label teal, the title blue, the diamonds cyan,
a cleared lesson green, a record pink. `tutor.headerline` is the row's
background, `mantle` by default, the canvas surface conversation bands use.
`TutorHeaderline` resolves the colours in `render`, which the virtual-rows
worker calls, never the UI thread, and folds the theme's resolved version into
its own, so `:colorscheme` repaints the row as magit's headerline does. A
harness with no theme registry paints fixed colours. The row once carried its
own retro palette, navy and neon; on any theme but a dark one it looked pasted
in.

### 5.4 Celebration

Finishing a lesson is a small moment; finishing the tutor is a big one.

- **A lesson:** the headerline flashes for about three seconds. The whole
  row takes a bright tone as its background (good, gem, win, hint in turn),
  with its text in the row's own background colour, and the banner's `***`
  change to frames of `✦ ✧ ★`, three characters like the stars they replace,
  so nothing on the row moves. Then it settles on the card. The first version
  changed only the banner's six stars and its colour, and was easy to miss.

  The background holds each colour for four frames, 360 ms, so it changes
  under three times a second: faster than that, a flashing area is a
  photosensitivity risk. The stars still twinkle every frame; a glyph that
  small is not a flash. A whole-row background is what both renderers already
  paint for a headerline. A reverse-video banner alone would have needed
  per-cell backgrounds in virtual rows, which neither renderer paints.
- **The tutor:** when a finish leaves every shipped lesson finished, eight
  rows of fireworks appear above the section view's first line. Rockets
  climb and burst for about two and a half seconds, then the sky settles on
  a banner with the lessons and the total of their high scores, which stays
  while the card shows. The view moves its cursor to the top so the sky is
  in sight: the lesson is over, so nothing is lost by moving it.

A lesson is **finished** once you reach its card, at any score, even with every
exercise skipped: the scores file records it at 0. The fireworks go off when
the set becomes whole, and again whenever you finish the last lesson with the
set whole. Replaying an earlier lesson does not set them off: that would make
every replay after the first a finale.

Both run on one idle gate that re-arms itself each frame (90 ms). The gate's
handler moves the headerline state's `sparkle` frame and the `Fireworks`
provider's frame on. Each bumps a version; the virtual-rows worker sees that,
rebuilds, and requests a paint. So the frames reach the screen with no key
pressed, which is the gate's purpose, and the actor thread does no per-frame
work beyond bumping two counters. A frame is a pure function of its number,
which is what lets the tests check one.

The sky is a fixed block of 72 columns, about the width the lessons wrap at.
The editor keeps no pane width to centre it on, and a block as wide as the
prose lines up with it. Its height is the same from first frame to last, so
the lesson text moves down once, when it starts, and not again. It comes down
when the card does: the next lesson, `:tutor N`, or the view closing.

`:tutor-fireworks` plays the sky as a preview, in whatever buffer is focused
and with no lesson open. It sits above line 0 when the window shows it, and
otherwise under the window's top line, so it is in sight without moving the
cursor. It holds its last frame for about two seconds, then comes down: the
provider stays registered but empty until the next celebration replaces it.
A preview ignores `tutor.animations`, since running it is asking to see the
motion.

`tutor.animations` (on by default) turns the motion off, for anyone who finds
it distracting or reads through a slow link: each celebration then shows its
last frame at once.

Both renderers paint the sky from cells like any other virtual row, so there
is no renderer code to keep in step.

---

## 6. Observation seams

| Seam | Where | Cost outside a session |
|---|---|---|
| move counter | `handle_action`, depth 0 | one increment |
| `tutor_after_move` | `handle_action` exit, depth 0 | one `Option` test |
| command log | `dispatch_invocation` entry | one `Option` test |

The command log records the `CommandId` of every invocation while a session is
live: keymap, `:` line and macro replay alike, since all of them pass through
`dispatch_invocation`. `used` names are resolved to `CommandId`s once, at load.

---

## 7. Lessons that need more than markdown

Lesson 6 teaches tree-sitter text objects, narrowing and folds. Those need code,
so lesson 6 ships as `lesson-6.rs`: the prose sits in `//` comments, headings
are `// ## `, and real functions are there to operate on. The copy opens in
rust-mode, so its section view resolves `af`, `ia` and `aa` against the
source's syntax tree. (`if` is skipped: in Rust it takes the body's braces, so
`cif` would teach writing invalid code.) `aC` needs the comment leader, which a view takes from its
excerpts' language when they share one.

Narrowing and folds are taught without an exercise. The section view is itself
a narrow view, and `:widen` already means "the whole lesson" there, so an
exercise in narrowing would fight the tutor. Folds in a multibuffer view fold
its excerpt headers, not the code, so a fold exercise there would teach the
wrong thing. Both sections send the reader to their own code instead.

Lesson 5's diff needs two files that differ, so it too is taught without an
exercise.

LSP exercises (`gd`, `K`, `:lsp-rename`) need a running server, so they are
`manual`: skip-only bonus exercises, outside the diamond count.

---

## 8. Rejected alternatives

**Line-number anchors** (the original design). Any line added or deleted above
an exercise moved every later exercise onto the wrong line.

**A timer for speed bonuses.** The timer started when the exercise opened, so
reading time counted against you.

**Lives drained by `<CR>`.** This punished a key people press by habit, not a
wrong answer.

**Counting keys at the renderer.** It needs a second actor round-trip per key,
or a key-origin flag threaded through both peers' dispatch APIs. Counting moves
at `handle_action` depth 0 is one place, needs no renderer change, and par is
measured in the same unit.

**A "command executed" event on the bus.** It would fan out per keystroke to
every subscriber, for one consumer. The tutor reads a log written at the
dispatch seam instead.

**A notification for a finished lesson.** Notifications are for work that
finishes away from where you are (`docs/dev/architecture/notifications.md`).
The card is already where you are looking, so it is the place to celebrate.

**Fireworks in the lesson text.** Drawing them as buffer edits would put them
in undo, in `:w` and in the tutor's own checks. Virtual rows are paint, not
text.

**A narrow view per section.** Each section change would create one view and
close another, filling `:ls` and the jump list with `*narrow:…*` entries. One
view re-pointed per section shows the same thing without the churn.

**Folding away the other sections.** It needs no engine change, but the fold
lines stay on screen, `j` and `k` walk into them and `zR` shows everything:
not one section by itself.

**A dedicated `TutorBuffer` kind.** It would branch the renderer on buffer kind.
The tutor overlays a plain document.

**Resuming by saving the lesson buffer.** Saving the buffer itself at each
exercise end would keep the text without a copy in the record, but a buffer
save runs the full save chain (`BeforeSave`, language-server notifications,
the autoread stamp) on the key that finished the exercise, and marks the
lesson saved when the user did not save it. The record's own small write
keeps the save chain the user's.

**Writing the record on every key.** It would keep an unfinished edit across
a crash, at the cost of a file write per key, on the keystroke path
(paramount goal #1). Writing when the session moves on loses at most the
exercise in hand, and `:tutor` in a live session keeps even that.

**Resuming the lesson only.** It reopens the lesson at its first section; in
a long lesson the player replays every section before the one they left.
