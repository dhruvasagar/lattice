# Tutor Mode — Architecture

**Design fragment.** For the sequencing see
[`../operations/slice-plans/tutor.md`](../operations/slice-plans/tutor.md).

---

## 1. Goal

`:tutor` teaches lattice from inside lattice, and checks that you did what it
asked. Each lesson is an editable buffer made of short sections. Each section
ends in one exercise. When the exercise is done, the tutor notices, scores it,
and moves the cursor to the next one. The lesson text and the headerline always
describe the same exercise.

The score rewards learning the short way to do a thing. Each exercise has a
**par**: the number of moves its reference solution takes. Finishing at or under
par earns three stars. This is vimgolf's idea, and it fits a vim tutor better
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
`lesson-N.exercises.toml`. Both are compiled in with `include_str!`. `:tutor N`
writes the lesson to a temp file and opens it, so the user edits a copy.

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
| `manual = true` | nothing can be checked (an LSP server is needed, say); skip-only, no stars |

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
(`Editor::tutor_buffer`), and only when that buffer is the focused document,
no popup has focus, the editor is in Normal mode and no chord is pending. The
session keeps a stamp of the text version and the cursor at the last check;
if neither has changed it returns at once, before cloning anything. GPUI
dispatches `EnsureCursorVisible` on every frame, so this early return is what
keeps the check off the frame path. Otherwise it evaluates the current
exercise's `done`.

It does not run from `publish_render_state`. Async publishes cannot complete an
exercise, and running the check before a publish meant moving the cursor in the
middle of building one.

### 4.2 Advancing

When the exercise is done:

1. Score it (§5) and keep the result for the headerline.
2. Make the next exercise current. Its move count and command log start empty.
3. Put the next section's heading at the top of the view (`zt`). Then put the
   cursor on the first line of the practice block, or on the label when the
   block is empty.

If an exercise is already done when it becomes current (you did it while
reading ahead), it passes at once with one star and the result says "done
early". The solver test asserts that no exercise starts out done.

After the last exercise the headerline shows the lesson card: stars, score,
high score and "NEW RECORD" when beaten. `<CR>` then opens the next lesson.

`:tutor N` always starts lesson N afresh. If the lesson is on screen and
edited it reloads (forced, so unsaved practice does not block it). If it is
open in another buffer, that buffer's text is put back to the lesson's.

### 4.3 Keys

| Key | Action |
|---|---|
| `<C-s>` / `:tutor-next` | Skip the exercise: no stars. On the lesson card, open the next lesson. |
| `<C-k>` / `:tutor-prev` | Go back one exercise and restore its practice block to the lesson's text, so it can be done again. The restore is one edit, so `u` brings back what you had. |
| `<CR>` / `<C-j>` | Their usual motion, except on the lesson card, where they open the next lesson. |

Skip and next lesson are one command, `:tutor-next` ("move on"), because they
never apply at the same time: mid-lesson there is an exercise to move past, on
the card there is a lesson. One command keeps the tutor on the existing
`AppEffect::TutorAdvance`, which crosses the plugin boundary; a separate skip
effect would have been a WIT change for a builtin's private key.

`<CR>` and `<C-j>` are bound in `tutor-mode` to a mode-owned action whose
handler declines unless the lesson card is showing. A declined chord
re-resolves one keymap layer down, so off the card the key does exactly what
it does in any other buffer. A mode action handler's `Effect::Declined` takes
the same path as a grammar action's.

Skipping is not on `<CR>` or `<C-j>`. People press those out of habit, and a
habit must not cost an exercise. `<C-s>` is a deliberate chord, so one press
skips (decided 2026-12-15). The TUI runs in raw mode, which turns terminal
flow control off, so `<C-s>` reaches the editor. On the card nothing is left to
lose, so Enter is safe there.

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

### 5.2 Stars and score

| Moves | Stars | Points |
|---|---|---|
| fewer than par | ★★★ "under par" | 350 |
| par | ★★★ | 300 |
| up to 2 × par | ★★ | 200 |
| more | ★ | 100 |
| skipped | — | 0 |
| done early | ★ | 100 |

A `manual` exercise marked done with `<C-s>` shows "done" and scores nothing.
An exercise with no par scores as at par.

The lesson score is the sum. The high score per lesson is kept in
`<config-home>/lattice/tutor-scores.toml` (`TutorScores`), keyed by the
lesson number as a string, because TOML table keys are strings.
`Editor::tutor_scores_path` overrides the file, so tests point it at a temp
dir.

The hint appears in the headerline once the move count passes 2 × par. The
tutor refreshes the headerline on every move, not only on a change to the
text or cursor, so the hint shows when it is due and the last result clears
on the next key, whatever that key did.

### 5.3 The headerline

```
 ✓ ★★☆ 5/3 │ TUTOR 1·4/9  Change a word with  cw  par 2 │ ★ 9/27  SCORE 900  HI 1250
```

From left to right:

- the previous exercise's result, until the next move: stars and moves/par,
  "under par!" when beaten, "done early", "done" for a marked manual one, or
  "↷ skipped";
- lesson·exercise/total, the title and its par, so the target is visible
  before you start; a manual exercise shows `(<C-s> when done)` instead;
- stars so far out of the lesson's maximum;
- score and high score.

`manual` exercises count toward neither. The hint replaces the right-hand side
when it shows.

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
so lesson 6 ships as `lesson-6.rs`: the prose sits in `//` comments, and real
functions are there to operate on. The rest of the machinery is the same.

LSP exercises (`gd`, `K`, `:lsp-rename`) need a running server, so they are
`manual`: skip-only bonus exercises, outside the star count.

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

**A dedicated `TutorBuffer` kind.** It would branch the renderer on buffer kind.
The tutor overlays a plain document.
