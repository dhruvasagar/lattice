---
summary: "change-list-mode: g; and g, walk back and forth through the places this buffer was changed, as in vim."
related: [buffers, jump-list-mode, picker-jumps-history]
---

# change-list-mode

`g;` takes you back to where you last changed this buffer; press it again
for the change before that. `g,` walks forward again. It is vim's change
list: the way back to the edit you left half-done after reading code
somewhere else.

The jump list (`<C-o>` / `<C-i>`) remembers where you *looked*; the change
list remembers where you *changed something*. Editing never disturbs the
jump list, and jumping never disturbs the change list.

## Keybindings

| Key | Does |
|---|---|
| `g;` | Go to the previous (older) change. `3g;` goes three back. |
| `g,` | Go to the next (newer) change. |

The first `g;` after an edit goes to that edit, or to the one before it if
the cursor is already there. A count past either end stops at the end;
pressing again at the end says `at start of change list` or
`at end of change list`. Making a new change starts the walk over from it.

## What counts as one change

- **An Insert session** (`i` … `<Esc>`) is one change, wherever the typing
  ended.
- **An operator** (`dw`, `x`, `>>`, a paste) is one change.
- **A change on the same line as the last one replaces it**, so ten `x`
  along a line are one stop, not ten.
- **Undo and redo add nothing.** They do move the recorded positions, as
  any edit does.

Positions follow the text: add lines above a change and its position moves
down with it. Each buffer keeps its last 100 changes. Changes made by
commands and plugins (`:s`, formatting, a rename) count too.

## Every buffer's changes at once

`:history edits` lists the changes of every open file, newest first; see
[`edits-history`](help:picker-edits-history).

## Seeing it

`:describe-key g;` describes the binding, and `<C-h> m` lists
`change-list-mode` in the buffer's mode stack.
`:describe-mode change-list-mode` describes the mode itself.

## Related

- [`jump-list-mode`](help:jump-list-mode) — the jump list, `<C-o>` /
  `<C-i>`.
- [`jumps-history`](help:picker-jumps-history) — the jump list as a picker.
- [`edits-history`](help:picker-edits-history) — every file's changes as
  a picker.
