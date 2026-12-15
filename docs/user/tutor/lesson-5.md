# Lesson 5: Windows, Buffers, Search, Diff and LSP

Lessons 1–4 covered vim editing and lattice's modes and help.

This lesson covers working with more than one thing at once: split windows,
the buffer list, searching the whole project, diffs, and language servers.

---

## 5.1 Splits — <C-w>

Split the window into panes to see two things at once:

```
<C-w> v     split side by side          (:vsplit)
<C-w> s     split one above the other   (:split)
<C-w> h j k l   move to the pane left, below, above, right
<C-w> w     move to the next pane
<C-w> =     make every pane the same size
```

**Exercise:** Split this window side by side with `<C-w>v`. Both panes show
this lesson.

---> Press <C-w> v to open a vertical split.

---

## 5.2 Closing Panes — :only

`:q` closes one pane, and the buffer in it stays open, ready for another pane.
`:only` closes every pane but this one.

**Exercise:** Hop to the other pane and back (`<C-w>w` twice), then close the
other pane with `:only`.

---> Run :only to close the other pane.

---

## 5.3 The Buffer List — :ls

Every open file is a buffer, and so is everything else lattice shows you: help
pages, search results, the terminal, `*messages*`, this lesson. They all share
one list, and the same commands move between them:

```
:ls          list the buffers
:b NAME      switch to a buffer by name (part of it is enough)
:b 3         switch to buffer 3
:bn  :bp     next and previous buffer
:b#          the buffer you were in before
:bd          close this buffer
```

**Exercise:** List the buffers with `:ls`. Find this lesson in the list, then
press `<Esc>`.

---> Run :ls to see the buffer list.

---

## 5.4 Project Search — :search

`:search TEXT` searches every file in the project and shows each match with a
few lines around it, all in one buffer called a **multibuffer**. Results arrive
while the search runs.

The multibuffer is a real buffer. Move in it with the usual keys, and edit
right there: the change goes to the file the line came from. `<CR>` opens the
file at that line.

**Exercise:** Keep this lesson in view: split with `<C-w>v`, then search the
project for `fn main` in the new pane. Look at the results, and come back to
the lesson with `<C-w>w`.

---> Split, run :search fn main, then <C-w>w back here.

---

## 5.5 Diff

`:diffsplit FILE` opens FILE beside the current file and compares them. Or run
`:diffthis` in two panes showing different files.

```
]c  [c    next and previous change
do        take the other side's version of this change
dp        put this side's version into the other
:diffoff  stop comparing
```

The gutter marks each added, removed and changed line. Diff needs two files
that differ, so try it on your own work.

---

## 5.6 Language Servers

When a language server is running for the file, these keys work:

```
gd    go to the definition          gr   every reference
K     documentation for the symbol  ]d   next problem
:lsp-rename   rename everywhere     :lsp-format   format the file
```

This lesson is not code, so there is no server here. In a project of yours,
open a source file and try `gd`, `K` and `:lsp-rename`. This exercise is a
bonus: press `<C-s>` when you have tried them, or now.

---> Bonus: try gd, K and :lsp-rename in your own code.

---

## Summary

| Feature | Keys |
|---------|------|
| **Splits** | `<C-w>v` / `<C-w>s` · `<C-w>hjkl` · `<C-w>w` · `:only` |
| **Buffers** | `:ls` · `:b NAME` · `:bn` · `:bp` · `:b#` · `:bd` |
| **Search** | `:search TEXT` · edit in place · `<CR>` open |
| **Diff** | `:diffsplit FILE` · `]c`/`[c` · `do` · `dp` |
| **LSP** | `gd` · `gr` · `K` · `]d` · `:lsp-rename` · `:lsp-format` |

Press `<CR>` on the lesson card for lesson 6: code-aware editing.
