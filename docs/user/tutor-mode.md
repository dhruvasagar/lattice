---
summary: "The interactive tutor: lessons that check your work, move you on when it is right, and keep a score and a high score."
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

## The headerline

```
 ✓ 2.1 done │ TUTOR 2·2/9  Duplicate this line │ SCORE 100  HI 400
```

- **`✓ 2.1 done`**: how the exercise you just finished ended (`done`, `done
  early`, or `↷ skipped`). It shows until your next key.
- **`TUTOR 2·2/9`**: lesson 2, exercise 2 of 9, then its title.
- **`SCORE`**: this run's score, 100 for each exercise done. A skip scores 0.
- **`HI`**: your best score for this lesson, kept between sessions.

When the last exercise ends, the headerline shows the **lesson card**:
`*** LESSON 2 CLEAR ***`, how many you did, your score and high score. Press
`<CR>` to open the next lesson. After lesson 7 it shows `*** ALL LESSONS CLEAR
***`.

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
