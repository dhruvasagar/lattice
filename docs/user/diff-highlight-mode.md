---
summary: "diff-highlight-mode: colours the changed rows and words of a file's text. On in a diff, off elsewhere until you ask for it."
related: [diff, highlight, hunk, git]
---

# diff-highlight-mode

The minor mode that colours a file's **text** by its hunks: a background
behind each changed row and, where a line was edited, a stronger one
behind the words that changed.

`:diff-highlight-mode` turns it on or off for the buffer you are in.

| Buffer | Highlighted? |
|---|---|
| A tracked file you are editing | No, until you turn it on |
| A file in a [diff](help:diff-mode) you opened | Yes, until you turn it off |

A background behind code makes its syntax colours harder to read. That
is worth it while you compare two versions, and not all day, so a
tracked file only gets its [gutter signs](help:diff-gutter-mode).

## In a diff

Every file in a diff is highlighted when the diff opens. Turning it off
in one pane leaves the other panes as they are, and the diff itself: the
signs, `]c` / `[c`, `do` / `dp` and the folds all stay.

When the diff ends, its files go back to plain text. That includes a
tracked file you had highlighted before the diff.

## The gutter is separate

This mode and [`diff-gutter-mode`](help:diff-gutter-mode) do not affect
each other: you can have the signs, the colours, both or neither. They
show the same hunks, so on a file with none, such as one outside a git
repository, this mode has nothing to colour.

## Words without rows

`:set ui.diff.line-backgrounds=false` removes the background behind
whole rows and keeps the one behind changed words.

## Buffers that are a diff

[Magit's diffs](help:magit-diff-mode), and other buffers whose text is a
diff, are always coloured, and this mode does not change them.
`ui.diff.line-backgrounds` turns off their row backgrounds too.

## Keybindings

None. Bind `:diff-highlight-mode` in `init.rs` if you want a key for it.

## See also

- [`diff-gutter-mode`](help:diff-gutter-mode) — the signs, and `]c` / `[c`.
- [`diff-mode`](help:diff-mode) — diffing two or three buffers.
- [Themes](help:themes) — the `diff.*` colours.
