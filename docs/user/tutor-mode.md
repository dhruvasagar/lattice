---
summary: "The interactive tutor: lessons that check your work, move you on when it is right, and score each exercise in stars against a par."
related: [modal-editing, modes, help]
---

# tutor-mode

The **tutor** is an interactive lesson sequence, vim's `vimtutor` with a
scoreboard. You learn lattice *inside* lattice: each lesson opens as a real
editable buffer, you do each exercise on the practice text under its `--->`
label, and the tutor checks your work. When it is right, the tutor moves you
to the next exercise. A headerline above the text shows where you are and your
score.

## Quick reference

| You want…                        | Do this                                            |
|----------------------------------|----------------------------------------------------|
| Start the tutor (lesson 1)       | `:tutor`                                            |
| Start (or restart) a lesson      | `:tutor 5`                                          |
| Skip an exercise                 | `<C-s>` (or `:tutor-next`)                          |
| Go back one exercise             | `<C-k>` (or `:tutor-prev`)                          |
| Open the next lesson             | `<CR>` on the lesson card (or `<C-j>`, `:tutor-next`) |

## Starting

```
:tutor          " lesson 1
:tutor 6        " jump straight to lesson 6
```

`:Tutor` is an alias. The lesson opens in a normal buffer (you can edit, move,
undo like any file) with the tutor headerline above the first line.

The seven lessons:

| # | Title |
|---|-------|
| 1 | Basic motions |
| 2 | The grammar (operators · motions · text objects) |
| 3 | Visual mode, registers, search, macros |
| 4 | The mode system and emacs-style help |
| 5 | Splits, buffers, project search, diff, LSP |
| 6 | Advanced editing (tree-sitter text objects, narrow, folding, soft-wrap) |
| 7 | Customization (`:colorscheme`, `:set`, `:customize`, the modeline) |

## Playing an exercise

Each exercise has a `--->` label in the lesson, and its **practice text** sits
below it. When an exercise begins, the tutor puts its section heading at the
top of the window and the cursor on the practice text.

Do what the lesson asks. The tutor checks after every key, and once the text
is right, and you are back in Normal mode, it moves you on by itself. Nothing
to confirm. A wrong edit costs nothing: undo it or fix it. You can also do an
exercise further down while you are still reading. It counts as **done early**
when you get to it.

A few exercises cannot be checked from the text: copying to the system
clipboard, or re-indenting where the result depends on your settings. The
headerline marks those `(<C-s> when done)`. Do them, then press `<C-s>`.

- `<C-s>` skips the current exercise. It scores nothing.
- `<C-k>` goes back one exercise and puts its practice text back the way the
  lesson has it, so you can do it again. `u` brings back what you had.
- `<CR>` and `<C-j>` are not tutor keys while an exercise is open: they do what
  they do in any buffer, so pressing them out of habit never skips anything.

If you delete an exercise's `--->` label, the tutor cannot find the exercise.
The headerline says so: `:tutor N` restarts the lesson.

## Par and stars

Every checked exercise has a **par**: the number of moves the reference answer
takes. A move is a key you press, plus the odd step a key takes on its own
(`V` and `c` each count one more). Keys a macro replays are free: `@a` costs
what it takes to type it. Beat par and you score more:

| Moves | Stars | Points |
|---|---|---|
| fewer than par | ★★★ under par | 350 |
| par | ★★★ | 300 |
| up to twice par | ★★ | 200 |
| more | ★ | 100 |
| done early | ★ | 100 |
| skipped | | 0 |

An exercise you mark done with `<C-s>` (the unchecked kind) scores nothing and
earns no stars, so it does not count against you either. Take more than twice
par and the exercise's **hint** appears.

## The headerline

```
 ✓ ★★☆ 6/4 │ TUTOR 2·3/9  Uppercase "wrong"  par 5 │ ★ 5/21  SCORE 500  HI 1800
```

- **`✓ ★★☆ 6/4`**: how the exercise you just finished went, in stars and
  moves against par (or `done early`, `done`, `↷ skipped`). It shows until
  your next key.
- **`TUTOR 2·3/9`**: lesson 2, exercise 3 of 9, then its title and par.
- **`★ 5/21`**: stars so far, out of what the lesson can give.
- **`SCORE`**: this run's score. **`HI`**: your best score for this lesson,
  kept between sessions.
- When the hint is due it takes the place of the stars and score.

When the last exercise ends, the headerline shows the **lesson card**:
`*** LESSON 2 CLEAR ***`, your stars, how many you did, your score and high
score, and `NEW RECORD!` when you beat it. Press `<CR>` to open the next
lesson. After lesson 7 it shows `*** ALL LESSONS CLEAR ***`.

## Notes

- The lesson buffer is a real buffer: `:w` it elsewhere, split it, `:bn` away
  and back. The session and headerline stay with it.
- `:tutor N` always starts lesson N afresh, even if you have edited it.
- High scores live in your config dir and are per-lesson, so chasing a better
  `HI` is a reason to replay.

## See also

- [Modal editing](help:modal-editing) — the grammar lessons 1–2 drill.
- [Modes](help:modes) and [Help](help:help) — what lesson 4 covers.
- [Themes](help:themes) / [Options](help:options) — what lesson 7 covers.
