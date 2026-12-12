---
summary: "history: :history <kind> lists something the editor recorded — commands, searches, shell commands, filters, jumps, edits, a pane's buffers — newest first."
related: [ex:history, picker, jump-list-mode, change-list-mode]
---

# Histories

A history is a list the editor kept of something you did: the commands you
ran, the patterns you searched, where you jumped from, what you changed.
`:history <kind>` lists one in a picker, **newest first**, so the thing you
just did is at the top and the oldest at the bottom.

Every history keeps that order, and every one has a key that walks it or
opens it without the command.

---

## Opening one

```
:history            " the commands you ran (the same as :history commands)
:history <kind>     " that kind's history
```

`:history <Tab>` lists the kinds. A history opens only through `:history` or
its own keys; `:picker` is for finding things, and asked for a history it
says which `:history` kind to use.

---

## The kinds

| Kind | Keys | What it records | `<CR>` |
|---|---|---|---|
| `commands` | `q:` | Every `:` line you ran | Puts it on the `:` line to edit, **unexecuted** |
| `searches` | `q/`, `q?` | Every pattern you searched | Puts it on the `/` line to edit, **unexecuted** |
| `shell` | `q!` | Every shell command: `:!cmd`, `g!` | Puts `!<command>` on the `:` line, **unexecuted** |
| `filter` | `q\|` | Every filter lines went through: `:{range}!cmd` | Puts `.!<command>` on the `:` line, **unexecuted** |
| `jumps` | `<C-o>` / `<C-i>` walk it | Where you jumped from, and the marks you set | Jumps there |
| `edits` | `g;` / `g,` walk one buffer's | Every change to an open file | Jumps there |
| `pane-buffers` | `<C-6>` / `<C-7>` walk it | The buffers this pane has shown | Walks back to it, keeping the way forward |

A plugin can add a kind: its history is listed by `:history <Tab>` as soon as
the plugin loads.

The ones that load a line rather than run it do so on purpose: recalling a
near miss and fixing it is the common case, and a shell command run by
mistake is the costliest kind. `:!!` re-runs the last shell command as it
was.

Each history's own page, opened with `<C-h>` inside it, has its keys and
columns:
[`picker-history`](help:picker-history),
[`picker-search-history`](help:picker-search-history),
[`picker-shell-history`](help:picker-shell-history),
[`picker-filter-history`](help:picker-filter-history),
[`picker-jumps-history`](help:picker-jumps-history),
[`picker-edits-history`](help:picker-edits-history),
[`picker-pane-buffer-history`](help:picker-pane-buffer-history).

---

## See also

- [`picker`](help:picker) — the keys every picker shares.
- [`jump-list-mode`](help:jump-list-mode) — what counts as a jump.
- [`change-list-mode`](help:change-list-mode) — `g;` / `g,`.
- [`buffers`](help:buffers) — a pane's buffer trail.
