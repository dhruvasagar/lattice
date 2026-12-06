---
summary: "picker-shell-history: every command run through the shell (`:!`, `g!`), newest first; <CR> puts it back on the `:` line to edit — it does not run it."
related: [shell-command-mode, picker-history]
---

# The `shell-history` picker

Every command you have run through the shell, newest first: what `:!cmd`
ran and what `g!{motion}` ran. Re-running with `gr` adds no second copy. `<CR>` puts the one you
pick on the `:` line as `!<command>` **without running it**: adjust it,
then `<CR>`.

Open it with:

- `q!` in Normal mode, or
- `:history shell`, or `:picker shell-history`.

A filter (`:{range}!cmd`) is not listed here: it rewrites lines rather
than showing output, a different job from running a command. Filters have
their own list, [`filter-history`](help:picker-filter-history) (`q|`).

---

## Keys in this picker

| Key | Here |
|---|---|
| *(type)* | Filter, fuzzily |
| `<CR>` | Put `!<command>` on the `:` line to edit — **not run yet** |
| `<C-n>` / `<C-p>`, `<Down>` / `<Up>`, `<Tab>` / `<S-Tab>` | Move the selection |
| `<BS>` / `<C-w>` | Delete a character / the previous word of the query |
| `<C-r>` | Append something from your yank history to the query |
| `<Esc>` / `<C-c>` | Close |
| `<C-h>` | This page |

`<C-s>` / `<C-v>` / `<C-t>` behave like `<CR>`. `<C-q>` has no location
to send. `<C-l>` and `<C-d>` do nothing.

---

## What is listed

The commands as the shell was given them, newest first, the last **100**.
A command run twice in a row is listed once.

**A script is listed by its first line**, with how many lines follow it:
`g!ip` over a paragraph runs the paragraph as one script, and the row
reads `cd /tmp  +2 lines`. Picking it loads the whole script. The `:`
line shows its first line with `+2 lines` after it, and `<CR>` runs all
of it; `<C-x><C-e>` opens the line to see and edit the rest.

The list lasts for the session.

---

## See also

- [`shell-command-mode`](help:shell-command-mode) — `:!`, `g!` and the
  `*shell-command*` buffer.
- [`filter-history`](help:picker-filter-history) — every command lines
  were filtered through.
- [`history`](help:picker-history) — every `:` line you have run.
- [`picker`](help:picker#the-history-sources) — the history pickers side
  by side.
