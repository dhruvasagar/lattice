---
summary: "jump-list-mode: <C-o> and <C-i> (or <Tab>) walk back and forth through the places you jumped from, in any buffer, as in vim."
related: [buffers, change-list-mode, picker-jumps-history]
---

# jump-list-mode

`<C-o>` takes you back to where you were before your last jump; press it
again for the jump before that. `<C-i>` (or `<Tab>`, which a terminal
cannot tell apart from it) walks forward again. It is vim's jump list:
the way back after `G`, a search, `gd` or `:b` took you somewhere else.

The jump list remembers where you *looked*; the change list
([`change-list-mode`](help:change-list-mode), `g;` / `g,`) remembers where
you *changed something*. Editing never disturbs the jump list, and jumping
never disturbs the change list.

## Keybindings

| Key | Does |
|---|---|
| `<C-o>` | Go to the previous (older) position. `3<C-o>` goes three back. |
| `<C-i>` / `<Tab>` | Go to the next (newer) position. |

The keys work in every buffer, of every kind: `<C-o>` from a help
popup, a file tree or a terminal returns to the document spot you came
from, and a terminal is shown scrolled as it was. In a help popup where
you followed links, `<C-o>` first steps back through those links.

Going back from the newest position first remembers where the cursor is,
so `<C-i>` brings you back to it. A count past either end stops at the
end; pressing again there says `at start of jump list` or
`at end of jump list`. Positions in buffers you have since closed are
skipped. The list keeps the last 100 positions.

## Your own keys win

These keys are defaults. A mode that uses `<Tab>` for itself (org's
heading cycle, a foldable view's toggle) keeps it in its buffers, and a
binding of `<C-o>`, `<C-i>` or `<Tab>` in your `init.rs` replaces the
mode's everywhere.

## The mark walk

Two unbound actions walk the named marks (`mX`) in the order you set
them: `action:walk-mark-history-back` and
`action:walk-mark-history-forward`. Bind them in `init.rs` to use them.

## Seeing it

`:describe-key <C-o>` describes the binding, and `<C-h> m` lists
`jump-list-mode` in the buffer's mode stack.
`:describe-mode jump-list-mode` describes the mode itself.

## Related

- [`buffers`](help:buffers) — moving between buffers and panes.
- [`change-list-mode`](help:change-list-mode) — `g;` / `g,`, where you
  changed things.
- [`jumps-history`](help:picker-jumps-history) — the jump list as a picker.
