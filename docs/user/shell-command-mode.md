---
summary: ":!cmd and g!{motion} run a one-off shell command and stream its output into *shell-command*; <C-g> stops it, gr or :!! runs it again, q! lists what ran. Separate from :compile — it never touches the build's output, command or error list."
related: [ex-commands, compilation-mode, picker-shell-history, picker-filter-history, ex:shell-command, ex:shell-command-kill, ex:shell-command-rerun]
---

# shell-command-mode

`:!command` runs a shell command and shows what it prints, in a read-only
`*shell-command*` buffer. It is for the one-off — `:!git status`, `:!ls
-la`, `:!make clean` — where you want to see the output and get on.

```
:!git log --oneline -5
:!cargo tree | head -20
:shell-command du -sh *      " the same thing, spelled out
```

The command line goes to `sh -c`, so pipes, quoting and globs work as they
do in a terminal. It runs in the project of the buffer you ran it from.

The output streams in as the command produces it, and the editor stays
responsive while it runs — you can switch away and come back.

| Command                  | Does                                         |
|--------------------------|----------------------------------------------|
| `:!command`              | Run `command` and show its output            |
| `:shell-command command` | The same, by name                            |
| `:!!`                    | Run the last command again                   |
| `:shell-command-rerun`   | The same, by name                            |
| `:shell-command-kill`    | Stop the running command (as `<C-g>` does) |
| `:history shell`         | List the commands run, to edit and run again |

`:!!` with nothing run yet says `E34: No previous command`. It takes nothing
after it: `:!! more` is refused rather than handed to the shell.

Inside the buffer:

| Key     | Does             |
|---------|------------------|
| `<C-g>` | Stop the command (the editor's cancel, from any buffer) |
| `gr`    | Run it again     |

The headerline shows the command and how it ended: running, `ok`,
`failed` (a non-zero exit) or `killed`.

## Running text from a buffer: `g!`

`g!{motion}` runs the text the motion covers as a shell script, the way
`:!` runs a typed one. It works in any buffer, read-only ones included,
since it only reads the text:

```
g!!      " the cursor's line
g!ip     " the paragraph, as one script
3g!!     " three lines
```

In Visual mode, `g!` runs the selection. A linewise range runs as whole
lines, a script of several lines runs as one script, and a block selection
runs from its first line to its last, as `>` takes a block. Nothing to run
but whitespace echoes `g!: nothing to run`.

`g!` and not `!`: vim's `!{motion}` is the filter operator, which rewrites
the lines. `g!` runs them and leaves them alone.

## Running it again

Every command run, typed or from `g!`, is kept for the session, the last
100:

| Key / command    | Does                                                        |
|------------------|-------------------------------------------------------------|
| `q!`             | Pick one, newest first; it lands on the `:` line to edit    |
| `:history shell` | The same                                                    |
| `:!!`            | Run the newest again                                        |
| `gr`             | In `*shell-command*`, run its command again                 |

Picking loads `!command` onto the `:` line **without running it**: edit it,
then `<CR>`. A script `g!` ran loads whole; the `:` line shows its first
line with `+N lines` after it, and `<C-x><C-e>` opens it to see the rest.
See [`shell-history`](help:picker-shell-history).

Filters (below) have a list of their own: `q|`, or `:history filter`.

## It is not `:compile`

[`:compile`](help:compilation-mode) is for builds and has a specific job:
it reads the output for errors, fills the error list that `:cnext` walks,
and remembers its command for `:recompile`. `:!cmd` does none of that, on
purpose:

- **Nothing is parsed.** The output is shown as the command printed it —
  no error list entries, no gutter marks, no jump-to-location. Colours the
  command itself emits are kept.
- **It is highlighted as shell.** The `$ command` line and the output are
  coloured with the shell grammar: strings, variables, keywords. That is
  colouring only. Output that is not shell is coloured as though it were,
  which is usually fine and occasionally odd.
- **It has its own buffer.** A `:!git status` between a build and its
  `:recompile` leaves `*compilation*`, the error list and the command
  `:recompile` re-runs exactly as they were.

If you want a command's errors to be jumpable, that is what `:compile` is
for.

## Filtering text

With a range in front, `!` does something different: it pipes those lines
through the command and replaces them with the output. See
[shell commands](help:ex-commands#shell-commands) — `:%!sort`, `:.!date`.

Filters are remembered apart from the commands run above, because they do
a different job:

| Key / command     | Does                                                      |
|-------------------|-----------------------------------------------------------|
| `q\|`             | Pick a filter, newest first; it lands as `.!command`      |
| `:history filter` | The same                                                  |
| `:{range}!!`      | Filter the range through the newest filter                |

A picked filter loads as `.!command`, so `<CR>` filters the cursor's line;
change the `.` for another range. See
[`filter-history`](help:picker-filter-history).

## Not supported

`%` and `#` in the command standing for file names, `!!` followed by more
(vim appends it to the last command), and `:r !cmd` to read a command's
output into the buffer.
