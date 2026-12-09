---
summary: "diff-gutter-mode: the hunk signs and ]c / [c, on every buffer with hunks — a tracked file compared against HEAD, or a buffer in a diff."
related: [diff, gutter, hunk, git]
---

# diff-gutter-mode

The minor mode for **a buffer's hunks**: the change signs in the sign
column and `]c` / `[c` between them. It is on wherever there are hunks
to show, which is in two places:

- **A tracked file.** A file git tracks, committed or staged with
  `git add`, is compared against `HEAD` as soon as you open it, so its
  edits show in the gutter. A file git ignores, or a new one you have
  not added yet, has no `HEAD` side and no gutter. The gutter follows
  `HEAD`: after a commit, pull, checkout or reset, made in magit, a
  terminal or anywhere else, it redraws against the new `HEAD` without
  you touching the file. Set `git.auto-head-diff = false` to turn the
  comparison off.
- **A diff.** Every buffer in a [diff](help:diff-mode) has this mode as
  well as `diff-mode`.

The signs:

| Sign | Meaning                                              |
|------|------------------------------------------------------|
| `+`  | The line was added                                   |
| `~`  | The line was changed                                 |
| `_`  | Lines were deleted after this one                    |
| `‾`  | Lines were deleted before the first line             |

| Key  | Meaning                                              |
|------|------------------------------------------------------|
| `]c` | Jump to the next hunk (wraps at the end)             |
| `[c` | Jump to the previous hunk (wraps at the start)       |

The `+N ~M` count in the modeline, lines added and changed, shows
wherever this mode does.

The text itself stays plain. To colour the changed lines as well, use
[`:diff-highlight-mode`](help:diff-highlight-mode). Neither mode turns
the other on or off.

## Why it's separate from diff-mode

A tracked file is not being diffed. It should look and behave like any
other file, with its gutter added. [`diff-mode`](help:diff-mode) is for a
diff you opened: it brings `do` / `dp`, folds the unchanged code away and
sets `foldmethod=diff`. If a tracked file had it, that file would lose
its own folds (its headings, its syntax) whenever it was open. So the
gutter's part is this mode, and `diff-mode` only comes on with a diff.

When a tracked file joins a diff (`:diffsplit`, `:diffthis`, magit's
`dd`), it gets `diff-mode` until it leaves. `:diffoff` or `dq` gives the
file back to its gutter, with its own folds.

Commands for diffs leave the gutter alone. Outside a diff `:diffoff` has
nothing to end, and `:diffget` and `:diffput` say the buffer is not in a
diff: the other side here is `HEAD`, and getting from it would undo your
change.

## See also

- [`diff-mode`](help:diff-mode) — diffing two or three buffers.
- [`diff-highlight-mode`](help:diff-highlight-mode) — colouring the
  changed lines.
- [`diff-conflict-mode`](help:diff-conflict-mode) — resolving conflicts.
- [Folding](help:folding) — the fold methods a file can use.
