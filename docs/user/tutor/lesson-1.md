# Lesson 1: Basic Motions

Welcome to the Lattice Tutor. You learn lattice by using it, on this very
file: each section teaches one thing and ends in one exercise, and the tutor
watches you do it.

This file is your own copy. Break whatever you like: `:tutor 1` brings back a
fresh one.

Press `<C-j>` to start.

---

## How the Tutor Works

Each section ends in an exercise. Its `--->` label says what to do, and the
practice text sits below it. The tutor puts the cursor there for you.

Do the exercise. The tutor checks after every key, and once it is right (and
you are back in Normal mode, so press `<Esc>` if you were typing) it moves you
on by itself. Nothing to confirm. A wrong edit costs nothing: undo it, or just
try again.

**The headerline**

The bar above the text shows where you are:

```
 ✓ ◆◆◆ 19/19 │ TUTOR 1·2/11  Move with l and delete with x  par 16 │ ◆ 3/30  SCORE 300
```

- `✓ ◆◆◆ 4/4`: how the exercise you just finished went, in diamonds and moves
  against its par, until your next key
- `TUTOR 1·2/11`: lesson 1, exercise 2 of 11, its title and its **par**: the
  moves the reference answer takes
- `◆ 3/30`: diamonds so far, out of what the lesson can give
- `SCORE`: this run's score; once you have finished the lesson, `HI` shows your
  best

Each key is a move, and a few count as two because they set off a second step
(`v` starts Visual mode, then extends the selection). At par you earn three diamonds and 300 points; beat par
and you earn 350. Within twice par is two diamonds, more than that one. Take more
than twice par and a hint appears in the headerline. Par is a target, not a
rule: some exercises have a shorter way than the one this lesson teaches.

**Keys**

| Key | Action |
|-----|--------|
| `<C-j>` | next section, once every exercise in this one is done |
| `<C-k>` | previous section, to read it again |
| `<C-s>` | skip this exercise (it scores nothing) |
| `<CR>` | on the lesson card at the end, open the next lesson |

`:widen` shows the whole lesson, and `:tutor-prev` redoes the last exercise.
Press `<C-j>` now to start section 1.1.

---

## 1.1 Modes — Normal vs Insert

You are in **Normal mode**. In Normal mode your keys are commands: they move
the cursor and change text, and none of them is typed into the buffer.

To type, switch to **Insert mode** with `i`. Everything you type now goes in,
until `<Esc>` takes you back to Normal mode. The modeline at the bottom says
which mode you are in: `NORMAL` or `INSERT`.

**Exercise:** The cursor is on the empty line below. Press `i`, type
`Hello, lattice!`, then press `<Esc>`.

---> Type Hello, lattice! on the empty line:



---

## 1.2 Moving the Cursor — h, j, k, l

In Normal mode, `h` `j` `k` `l` move the cursor:

```
     k             ↑
 h       l       ←   →
     j             ↓
```

They sit under your right hand, so you never reach for the arrow keys. `x`
deletes the character under the cursor.

**Exercise:** Someone spilled `X`s over this line. Move onto each one with `l`
and press `x` to delete it, until the line reads `lattice is fast`.

---> Clean up the line with l and x:

laXttiXce iXs fXast

---

## 1.3 Word Motions — w, b, e

One character at a time gets slow. Word motions are faster:

```
w   jump to the start of the next word
b   jump back to the start of a word
e   jump to the end of a word
```

**Exercise:** Put the cursor on the word `over` using `w`.

(Golfers: a number before a motion repeats it. Can you beat par?)

---> Jump to the word over:

the quick brown fox jumps over the lazy dog

---

## 1.4 Line Motions — 0, ^, $

```
0    jump to the first column of the line
^    jump to the first non-blank character
$    jump to the end of the line
gg   jump to the first line,  G  to the last
```

**Exercise:** Jump to `finish` at the end of the line, in one move.

---> Jump to the end of the line:

start ------------------------------------------------ finish

---

## 1.5 Deleting Lines — dd

`dd` deletes the whole line the cursor is on. `D` deletes from the cursor to
the end of the line. Deleted text is not lost: it is kept for pasting, and `u`
undoes the delete.

**Exercise:** Delete the two junk lines, and keep the other two.

---> Delete the JUNK lines:

keep this line
JUNK JUNK JUNK
JUNK JUNK JUNK
keep this one too

---

## 1.6 Copy and Paste — yy, p

```
yy   yank (copy) the current line
p    paste below the cursor
P    paste above the cursor
```

**Exercise:** Copy the line and paste it below, so it reads twice.

---> Duplicate this line:

Ready, set, go!

---

## 1.7 Changing — cw

`c` deletes and puts you straight into Insert mode to type the replacement:

```
cw   change to the end of the word
cc   change the whole line
C    change to the end of the line
```

**Exercise:** Change `placeholder` to `practice`. Move to the word, press
`cw`, type `practice`, and `<Esc>`.

---> Change placeholder to practice:

this is a placeholder line

---

## 1.8 Replacing Characters — r

`r` replaces the character under the cursor with the next key you press, and
leaves you in Normal mode. It is the fastest fix for a one-letter typo. `R`
keeps replacing as you type, until `<Esc>`.

**Exercise:** The `0` (zero) should be a letter `O`. Get onto it (`f0` jumps
straight there: `f` finds a character), then press `r` and `O`.

---> Fix the zero: put the cursor on the 0 and press r O

HELL0 WORLD

---

## 1.9 Repeating — the dot

`.` repeats your last change. Do it once, then let `.` do it again, as many
times as you need:

```
u       undo the last change
<C-r>   redo it  (Control + r)
.       repeat the last change
```

**Exercise:** Delete the first three words. Delete one with `dw`, then press
`.` twice.

---> Delete a b c with dw and the dot:

a b c d e f

---

## 1.10 Saving — :w

`:` opens the command line at the bottom. Type a command and press `<Enter>`:

```
:w     write (save) the file
:q     quit
:wq    write and quit
:q!    quit, throwing your changes away
```

**Exercise:** Save this lesson. Press `:`, type `w`, press `<Enter>`.

---> Save the lesson with :w

---

## 1.11 Help Is Always There

Every command, key and option is documented inside lattice:

```
:help                    the index of every topic
:help modal-editing      the vim grammar in full
:describe-key dd         what does dd do?
:options                 every option you can set
```

**Exercise:** Open the help on the grammar, `:help modal-editing`. Read as much
as you like, then press `<Esc>` to come back here.

---> Open :help modal-editing, then come back

---

## End of Lesson 1

You have learned:

- **Modes:** Normal and Insert; `i` to type, `<Esc>` to stop.
- **Motions:** `h` `j` `k` `l`, `w` `b` `e`, `0` `^` `$`, `gg` `G`.
- **Deleting:** `x`, `dd`, `D`.
- **Copy and paste:** `yy`, `p`, `P`.
- **Changing:** `cw`, `cc`, `C`; replacing with `r`.
- **Undo and repeat:** `u`, `<C-r>`, `.`.
- **Commands:** `:w`, `:q`, `:help`.

Press `<CR>` on the lesson card to go on to lesson 2: the grammar, where
operators and motions combine.
