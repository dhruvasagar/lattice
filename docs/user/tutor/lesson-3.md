# Lesson 3: Visual Mode, Registers, Search, Macros

Lesson 2 taught the grammar: operators, motions, text objects and counts.

This lesson covers the rest of everyday editing: Visual mode to select any
region, registers to hold more than one thing at a time, search and
substitution, and macros to record a change and replay it.

---

## 3.1 Visual Mode — select, then operate

Visual mode turns the grammar around: select first, then press the operator.

```
v       charwise: character by character
V       linewise: whole lines
<C-v>   blockwise: a rectangle of columns
```

Every operator works on a selection: `d` `y` `c` `>` `<` `=` `gU` `gu` `~`.
`o` jumps to the other end of the selection, and `<Esc>` leaves without doing
anything.

**Exercise:** Delete the first two lines: `V` selects the line, `j` extends it
down, `d` deletes.

---> Delete the first two lines:

Delete this line
and this one too.
But leave this line.

---

## 3.2 Charwise Visual — v

**Exercise:** Uppercase `world`. Get to it, press `v`, extend to the end of the
word with `e`, and press `gU`.

---> Uppercase "world":

hello world

---

## 3.3 Block Visual — <C-v>

`<C-v>` selects a rectangle. `I` then inserts at its left edge on every line at
once, and `A` appends at its right edge.

**Exercise:** Put `## ` in front of all three items: `<C-v>`, `jj` down, `I`,
type `## `, then `<Esc>`. The text appears on every line when you press
`<Esc>`.

---> Prefix each item with ##:

item one
item two
item three

---

## 3.4 Registers — more than one clipboard

Every yank and delete goes into a register. With no name it is the unnamed
register, so the next delete replaces what you yanked. A named register `a` to
`z` keeps its text until you put something else in it:

```
"ayy     yank the line into register a
"ap      paste register a
"Ayy     APPEND the line to register a (capital = append)
:registers   show them all
```

A few registers are special: `"0` holds the last yank, `"+` is the system
clipboard (`"+yy` copies a line for other programs), and `"_` is the black
hole.

**Exercise:** Yank the first line into register `a` with `"ayy`. Go down and
yank the second line with plain `yy`, which fills the unnamed register. Then
paste register `a` with `"ap`: you get the first line, where a plain `p` would
paste the second.

---> Keep a line in register a:

keep me in register a
yank me too

---

## 3.5 The Black Hole — "_

`"_` throws away what you delete, so your last yank survives.

**Exercise:** Yank the first line with `yy`. Move to `secret` and delete it with
`"_diw`. Then `p`: the first line is pasted, not `secret`.

---> Delete "secret" into the black hole:

paste me back
There is a secret word here.

---

## 3.6 Search — /, ?, n, N

```
/pattern <Enter>   search forward
?pattern <Enter>   search backward
n   N              next match, previous match
```

Patterns are regular expressions: `/foo\|bar`, `/^begin`, `/end$`.
`:nohlsearch` clears the highlight.

**Exercise:** Land on the third `lazy`: search with `/lazy` and `<Enter>`, then
press `n` until you get there.

---> Search for lazy:

The lazy dog jumped over the lazy fox near the lazy river.

---

## 3.7 The Word Under the Cursor — *, #

`*` searches forward for the word under the cursor, whole word only, and `#`
searches backward. No typing.

**Exercise:** Get onto the first `unique` with `w`, then press `*` until you
reach the last one.

---> Search for the word under the cursor:

This unique word is unique in a unique way.

---

## 3.8 Substitution — :s

```
:s/old/new/       replace the first match on this line
:s/old/new/g      replace every match on this line
:%s/old/new/g     every match in the file
:%s/old/new/gc    every match, asking about each one
```

In the replacement, `&` is the whole match and `\1` the first group.

**Exercise:** Replace the first `cat` on the line with `dog`: `:s/cat/dog/`.

---> Replace the first cat:

The cat sat on the cat mat.

---

## 3.9 Substitution — every match

The `g` flag means every match on the line, not just the first.

**Exercise:** Replace every `cat` on the line with `dog`.

---> Replace every cat:

The cat sat on the cat mat again.

---

## 3.10 Macros — record and replay

```
qa     start recording into register a
q      stop recording
@a     replay register a
@@     replay the last macro again
5@a    replay it five times
```

Lattice records what the keys did, not the keys themselves, so a macro still
works after you remap a key.

**Exercise:** Uppercase the first word of each line. Record it once: `qa`,
`0gUw`, `q`. Then `j@a` for the next line, and `j@@` for the last.

---> Uppercase each first word with a macro:

first line to fix
second line to fix
third line to fix

---

## 3.11 Marks — named places

```
ma     set mark a here
'a     jump to mark a's line
`a     jump to mark a's exact place
:marks list them
```

A jump to a mark is a motion, so operators take it: `d'a` deletes every line
from here to the mark.

**Exercise:** Delete the three `remove` lines. Go to the first one and set a
mark with `ma`, go down to the last one, and press `d'a`.

---> Delete from the mark to here:

keep
remove 1
remove 2
remove 3
keep

---

## Summary

| Feature | Key commands |
|---------|-------------|
| **Visual** | `v` char · `V` line · `<C-v>` block; `o` swaps ends |
| **Operators** | `d` `y` `c` `>` `<` `=` `gU` `gu` `~` apply to the selection |
| **Registers** | `"ay` / `"ap` named `a`–`z`; `"+` clipboard; `"_` black hole |
| **Search** | `/pat` · `?pat` · `n` · `N` · `*` · `#` |
| **Substitute** | `:s/old/new/[g]` · `:%s` whole file · `c` to confirm |
| **Macros** | `qa … q` record · `@a` replay · `@@` repeat |
| **Marks** | `ma` set · `` `a `` or `'a` jump · `d'a` delete to it |

Press `<CR>` on the lesson card for lesson 4: modes, help and customizing.
