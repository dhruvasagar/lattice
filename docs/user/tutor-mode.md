---
summary: "The interactive tutor: lessons that check your work, move you on when it is right, and score each exercise in diamonds against a par."
related: [modal-editing, modes, help]
---

# tutor-mode

The **tutor** is an interactive lesson sequence, vim's `vimtutor` with a
scoreboard. You learn lattice *inside* lattice: each lesson opens as a real
editable buffer, you do each exercise on the practice text under its `--->`
label, and the tutor checks your work. When it is right, the tutor moves you
to the next exercise. A lesson shows one section at a time, and a headerline
above the text shows where you are and your score.

## Quick reference

| You want…                        | Do this                                            |
|----------------------------------|----------------------------------------------------|
| Carry on where you left off      | `:tutor` (lesson 1 the first time)                  |
| Start (or restart) a lesson      | `:tutor 5`                                          |
| Next section, once this one is done | `<C-j>` (or `:tutor-next-section`)            |
| Previous section                 | `<C-k>` (or `:tutor-prev-section`)                  |
| Skip an exercise                 | `<C-s>` (or `:tutor-next`)                          |
| Redo the last exercise           | `:tutor-prev`                                       |
| See the whole lesson             | `:widen`                                            |
| Open the next lesson             | `<CR>` on the lesson card (or `<C-s>`, `:tutor-next`) |

## Starting

```
:tutor          " carry on where you left off; lesson 1 the first time
:tutor 6        " jump straight to lesson 6, afresh
```

`lattice --tutor` and `lattice --tutor 6` do the same from the shell.

`:Tutor` is an alias. The lesson opens on its introduction, with the tutor
headerline above the first line. You can edit, move and undo as in any file.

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

## One section at a time

A lesson is split at its `##` headings, and the tutor shows one **section** at
a time, heading at the top. The lesson itself stays whole: the window is a
narrow view onto it (as `zn` makes), so `:w` saves the lesson and `:widen`
shows all of it. You can keep playing on the whole lesson after `:widen`.

- `<C-j>` goes to the next section, once every exercise in this one is done
  or skipped. Pressed early, it says how many are left: `<C-s>` skips one.
- `<C-k>` goes back a section to read it again. Nothing is reset, and `<C-j>`
  brings you back.
- Neither key costs a move, so looking back in the middle of an exercise is
  free.

When a section's last exercise is done, the view stays put, so you can see how
you did. The headerline says the section is clear and that `<C-j>` goes on.

## Playing an exercise

Each exercise has a `--->` label in the lesson, and its **practice text** sits
below it. When an exercise begins, the tutor puts the cursor on its practice
text.

Do what the lesson asks. The tutor checks after every key, and once the work
is right, and you are back in Normal mode, it moves you on by itself. It
checks more than text: that you ran the command the lesson is about, that an
option is set (`:set nonumber`), or that you have split the window. An
exercise that sends you to a help page or a list is checked when you come
back to the lesson. Nothing
to confirm. A wrong edit costs nothing: undo it or fix it. You can also do an
exercise further down while you are still reading (`:widen` shows the whole
lesson). It counts as **done early** when you get to it.

One exercise cannot be checked here: lesson 5's language-server bonus, which
needs a server for your own code. The headerline marks it `(<C-s> when done)`.
Try it, then press `<C-s>`. It is outside the diamond count.

- `<C-s>` skips the current exercise. It scores nothing. When that was the
  section's last exercise, the next section opens.
- `:tutor-prev` goes back one exercise and puts its practice text back the way
  the lesson has it, so you can do it again. `u` brings back what you had.
- `<CR>` is not a tutor key while an exercise is open: it does what it does in
  any buffer, and `<C-j>` never skips, so pressing either out of habit costs
  nothing.

If you delete an exercise's `--->` label, the tutor cannot find the exercise.
The headerline says so: `:tutor N` restarts the lesson.

## Par and diamonds

Every checked exercise has a **par**: the number of moves the reference answer
takes. A move is a key you press, plus the odd step a key takes on its own
(`V` and `c` each count one more). Keys a macro replays are free: `@a` costs
what it takes to type it. Beat par and you score more:

| Moves | Diamonds | Points |
|---|---|---|
| fewer than par | ◆◆◆ under par | 350 |
| par | ◆◆◆ | 300 |
| up to twice par | ◆◆◇ | 200 |
| more | ◆◇◇ | 100 |
| done early | ◆◇◇ | 100 |
| skipped | | 0 |

An exercise you mark done with `<C-s>` (the unchecked kind) scores nothing and
earns no diamonds, so it does not count against you either. Take more than twice
par and the exercise's **hint** appears.

## The headerline

```
 ✓ ◆◆◇ 6/4 │ TUTOR 2·3/9  Uppercase "wrong"  par 5 │ ◆ 5/21  SCORE 500  HI 1800
```

- **`✓ ◆◆◇ 6/4`**: how the exercise you just finished went, in diamonds and
  moves against par (or `done early`, `done`, `↷ skipped`). It shows until
  your next key.
- **`TUTOR 2·3/9`**: lesson 2, exercise 3 of 9, then its title and par. On a
  section with nothing left to do it reads `TUTOR 2  <section>  │ <C-j> next
  section` instead.
- **`◆ 5/21`**: diamonds so far, out of what the lesson can give.
- **`SCORE`**: this run's score. **`HI`**: your best score for this lesson,
  kept between sessions.
- When the hint is due it takes the place of the diamonds and score.

The headerline takes its colours from your colorscheme, and `:colorscheme`
repaints it live. Its theme elements are `tutor.headerline` (the row's
background) and, for its parts, `tutor.headerline.label`, `.value`, `.title`,
`.key`, `.gem`, `.score`, `.good`, `.muted`, `.hint`, `.warn`, `.win` and
`.frame` (the separators). Override them as you would any other element.

When the last exercise ends, the headerline shows the **lesson card**:
`*** LESSON 2 CLEAR ***`, your diamonds, how many you did, your score and high
score, and `NEW RECORD!` when you beat it. Press `<CR>` (or `<C-s>`) to open
the next lesson. After lesson 7 it shows `*** ALL LESSONS CLEAR ***`.

Finishing a lesson flashes the headerline: for about three seconds the whole
row steps through the theme's bright colours while its banner twinkles, then
it settles on the card. Finish every lesson
and the tutor sets off fireworks above the lesson, then leaves a banner with
your total. A lesson counts as finished once you reach its card, even if you
skipped your way there. You get the fireworks again each time you finish
lesson 7 with all seven done. `:set notutor.animations` keeps the
celebrations still: each one shows at its last frame.

To see the fireworks without earning them, run `:tutor-fireworks`. They play at
the top of the window you are in, in any buffer, and go away after a couple of
seconds.

## Carrying on

`:tutor` picks up where you left off, in this session or a later one: the
same lesson, the section you were reading, the exercise you were on, the
diamonds and score so far, and the lesson's text with your edits. It says where
it put you: `tutor: back at lesson 3, exercise 3.4`. If you had finished a
lesson, it opens the next one. Once you finish lesson 7 it starts over at
lesson 1.

The tutor notes where you are each time an exercise ends or you turn a
section, so an edit you had not finished when you closed the editor may not
come back. Run `:tutor` while a lesson is open and it keeps everything,
unfinished edits included.

If an update to lattice changed the lesson, its old text no longer fits the
new exercises: the lesson opens at the same exercise on its new text, and the
message says so.

`:tutor N` always starts afresh, and from then on `:tutor` carries on from
there.

## Notes

- The lesson buffer is a real buffer: `:w` it elsewhere, split it, `:bn` away
  and back. The session and headerline stay with it, and with its section
  view.
- `:tutor N` always starts lesson N afresh, even if you have edited it.
- High scores live in your config dir and are per-lesson, so chasing a better
  `HI` is a reason to replay.
- The tutor keeps its files in your config dir (`~/.config/lattice/` on
  Linux and macOS): `tutor-scores.toml`, `tutor-progress.toml` for where you
  left off, and `tutor/lesson-N.*`, the lessons you play in. Deleting
  `tutor-progress.toml` makes the next `:tutor` start at lesson 1.

## See also

- [Modal editing](help:modal-editing) — the grammar lessons 1–2 drill.
- [Modes](help:modes) and [Help](help:help) — what lesson 4 covers.
- [Themes](help:themes) / [Options](help:options) — what lesson 7 covers.
