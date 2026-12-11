---
summary: "picker-edits-history: every change made to an open file, newest first, across buffers; <CR> jumps there."
related: [change-list-mode, picker-jumps, picker-history]
---

# The `edits-history` picker

Every change you made to an open file, newest first, whichever buffer it
was in. `g;` / `g,` ([`change-list-mode`](help:change-list-mode)) walk one
buffer's changes a step at a time; this lists all of them, so you can go
straight back to the edit you were making in another file.

Open it with `:history edits` or `:picker edits-history`.

---

## Keys in this picker

| Key | Here |
|---|---|
| *(type)* | Filter by file name, fuzzily |
| `<CR>` | Jump to the change |
| `<C-n>` / `<C-p>`, `<Down>` / `<Up>`, `<Tab>` / `<S-Tab>` | Move the selection |
| `<BS>` / `<C-w>` | Delete a character / the previous word of the query |
| `<C-r>` | Append something from your yank history to the query |
| `<Esc>` / `<C-c>` | Close |
| `<C-h>` | This page |

---

## What is listed

One row per change: the file, the line and column, and the line's text as
it is now. A change is what `g;` stops at: an Insert session, an operator,
a command's edit; a change on the same line as the one before replaces it.
Each buffer keeps its last 100.

Only buffers visiting a file are listed. `*messages*`, logs and generated
views change because a subsystem wrote to them, not because you did.

The list lasts as long as the buffers do: closing a buffer drops its
changes.

---

## See also

- [`change-list-mode`](help:change-list-mode) — `g;` / `g,`, and what
  counts as one change.
- [`jumps`](help:picker-jumps) — where you *looked*, rather than where you
  changed something.
- [`picker`](help:picker#the-history-sources) — the history pickers side
  by side.
