---
summary: "picker-jumps-history: the jump list — where you jumped from, and the marks you set — newest first; <CR> jumps back to any point."
related: [history, jump-list-mode, ex:history]
---

# The `jumps-history` picker

Everywhere the cursor has jumped from, newest first — the ring
`<C-o>` and `<C-i>` walk one step at a time, laid out so you can go
straight to any entry. It belongs to
[`jump-list-mode`](help:jump-list-mode).

Open it with `:history jumps`. There is no key for the picker itself;
`<C-o>` / `<C-i>` walk the list without it.

---

## Keys in this picker

| Key | Here |
|---|---|
| *(type)* | Filter by file name or buffer title, fuzzily |
| `<CR>` | Jump there — switching buffer if needed |
| **`<C-s>`** / **`<C-v>`** / **`<C-t>`** | Jump there in a new horizontal split / vertical split / tab |
| **`<C-q>`** | Send every entry still listed to the error list, then close. Entries in buffers with no file on disk are left out |
| `<C-n>` / `<C-p>`, `<Down>` / `<Up>`, `<Tab>` / `<S-Tab>` | Move the selection — each entry is previewed in place |
| `<BS>` / `<C-w>` | Delete a character / the previous word of the query |
| `<C-r>` | Append something from your yank history to the query |
| `<Esc>` / `<C-c>` | Close; the cursor stays where it was |
| `<C-h>` | This page |

`<C-l>` and `<C-d>` do nothing here.

---

## What is listed

One row per recorded position: the file (or the buffer's title, or
`#<id>` for a buffer since closed), then two columns — **how it got
there** and `line:col`:

| Source column | Recorded by |
|---|---|
| `auto` | a big motion — `gg`, `G`, a search, `*`, `#`, `%`, a mark jump |
| `mark` | an explicit "remember here" push |
| `plugin` | a plugin, or a jump made from this picker |
| `'a` … | setting a named mark with `m` |

The ring keeps the last **100** positions. Jumping from here records
where you were, so `<C-o>` still brings you back.

---

## Preview

Moving the selection shows the entry's buffer in the active pane,
centred on the line, without switching to it.

---

## See also

- [`jump-list-mode`](help:jump-list-mode) — `<C-o>` / `<C-i>`, and what
  counts as a jump.
- [`history`](help:history) — every history, and `:history`.
- [`marks`](help:picker-marks) — just the named marks.
- [`picker`](help:picker) — keys and options shared by every picker.
