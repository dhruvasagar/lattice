---
summary: "picker-filter-history: every command lines were filtered through (`:{range}!cmd`), newest first; <CR> puts `.!cmd` back on the `:` line to edit — it does not run it."
related: [picker-shell-history, picker-history]
---

# The `filter-history` picker

Every command you have filtered lines through with `:{range}!cmd`, newest
first. `<CR>` puts the one you pick on the `:` line as `.!<command>`
**without running it**: `<CR>` as loaded filters the cursor's line, and
changing the `.` gives it another range — `%` for the whole buffer, `'<,'>`
for the selection, `5,20` for those lines.

Open it with:

- `q|` in Normal mode, or
- `:history filter`, or `:picker filter-history`.

A command run with `:!cmd` (no range) or `g!` is not listed here: it shows
output rather than rewriting lines. Those are in
[`shell-history`](help:picker-shell-history) (`q!`). Kept apart, a pick from
one list never becomes the other job by accident.

---

## Keys in this picker

| Key | Here |
|---|---|
| *(type)* | Filter, fuzzily |
| `<CR>` | Put `.!<command>` on the `:` line to edit — **not run yet** |
| `<C-n>` / `<C-p>`, `<Down>` / `<Up>`, `<Tab>` / `<S-Tab>` | Move the selection |
| `<BS>` / `<C-w>` | Delete a character / the previous word of the query |
| `<C-r>` | Append something from your yank history to the query |
| `<Esc>` / `<C-c>` | Close |
| `<C-h>` | This page |

`<C-s>` / `<C-v>` / `<C-t>` behave like `<CR>`. `<C-q>` has no location
to send. `<C-l>` and `<C-d>` do nothing.

---

## What is listed

The commands as the shell was given them, newest first, the last **100**,
without their ranges: the same command over different lines is the same
filter. A command filtered twice in a row is listed once. A filter refused
because another was still running is not listed.

The list lasts for the session.

---

## See also

- [`:!` with a range](help:ex-commands#shell-commands) — how a filter runs.
- [`shell-history`](help:picker-shell-history) — every command run with
  `:!` or `g!`.
- [`history`](help:picker-history) — every `:` line you have run.
- [`picker`](help:picker#the-history-sources) — the history pickers side
  by side.
