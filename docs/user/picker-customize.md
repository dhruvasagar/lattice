---
summary: "picker-customize: every customize view — each option group and each mode that sets options — with its kind and option count; <CR> opens the view."
related: [customize]
---

# The `customize` picker

Every view [`:customize`](help:customize) can open: each group of options
(`window`, `editor`, ...) and each mode that sets options. Each row shows
whether it is a group or a mode, how many options it holds, and what it is
for. `<CR>` opens the view, exactly as `:customize <name>` would.

Open it with:

- `:customize` with no name, or
- `:picker customize`.

---

## Keys in this picker

| Key | Here |
|---|---|
| *(type)* | Filter, fuzzily |
| `<CR>` | Open the view |
| `<C-n>` / `<C-p>`, `<Down>` / `<Up>`, `<Tab>` / `<S-Tab>` | Move the selection |
| `<BS>` / `<C-w>` | Delete a character / the previous word of the query |
| `<C-r>` | Append something from your yank history to the query |
| `<Esc>` / `<C-c>` | Close |
| `<C-h>` | This page |

`<C-s>` / `<C-v>` / `<C-t>` behave like `<CR>`. `<C-q>` has no location
to send. `<C-l>` and `<C-d>` do nothing.

---

## See also

- [`customize`](help:customize) — what a view shows and how to change
  and keep values.
