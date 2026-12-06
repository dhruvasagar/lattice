---
summary: "shell-exec-mode: on in every buffer; g!{motion} runs the text a motion covers as a shell command, g!! runs the cursor's line, and q! lists the shell commands run before."
related: [shell-command-mode, picker-shell-history, picker-filter-history, ex:shell-command]
---

# shell-exec-mode

A minor mode on in every buffer, which owns the chords that run text as a
shell command. The command's output goes where `:!cmd`'s does, into
`*shell-command*` ([shell-command-mode](help:shell-command-mode)).

| Key | Does |
|---|---|
| `g!{motion}` | runs the text the motion, text object or Visual selection covers, as one script |
| `g!!` | runs the cursor's line |
| `q!` | lists the shell commands run before, to edit and run again ([picker](help:picker-shell-history)) |

`g!` and not `!`: vim's `!{motion}` is the filter operator, which rewrites
the lines. `g!` runs them and leaves them alone.

The text goes to the shell whole, newlines included, so a range of
several lines runs as it would pasted into a terminal: one shell, shared
`cd` and variables, heredocs intact.
