---
summary: "terminal-mode: a real shell in a buffer. Type in it, then search, select and yank its output with vim keys."
related: [terminal, tnew, tabterminal]
---

# terminal-mode

Lattice runs a real shell inside the editor, as a buffer. Open one
with `:terminal` and type as you would in any terminal. Press `<Esc>`
to move through its output, search it, and copy from it with vim keys.

It works in both the window and the terminal UI.

---

## What you get

A terminal is listed and arranged like any other buffer:

- It shows up in `:ls`, and `:b`, `:bnext` and `:bprev` switch to it.
- You can have as many as you like, in splits and tabs.

The program runs in a pseudo-terminal, so full-screen programs such as
vim, htop, ssh and tmux work too. Your shell reads its own startup
files as usual.

---

## Opening a terminal

| Command | What it does |
|---|---|
| `:terminal` | Open your shell in the active pane |
| `:terminal {cmd}` | Run `{cmd}` instead, such as `:terminal cargo test` |
| `:term`, `:tnew` | The same as `:terminal` |
| `:tabterminal [cmd]`, `:tabterm [cmd]` | Open it in a new tab |

Once a terminal is open, `<C-w>T` (from Normal) moves its pane to a
new tab. It needs at least two panes in the current tab.

**The shell** is the one in your `$SHELL` environment variable, or
`/bin/sh` if that isn't set. On Windows, if `SHELL` isn't set or is a
Unix-style path such as `/usr/bin/bash`, it's the one in `ComSpec`
(normally `cmd.exe`). To use a different program once, name it, as in
`:terminal powershell`.

**`{cmd}` is split on spaces and run directly**, not through a shell.
Quotes, pipes, `&&` and `$VARIABLES` don't work there. For those, open
a shell and type the command into it.

**It starts in the project root** of the buffer you opened it from.
Two terminals opened from different projects each start in their own.

---

## Typing and reading

A new terminal is ready to type in. The modeline shows which state
you're in:

| Modeline | Where your keys go |
|---|---|
| `TERMINAL-INSERT` | To the program |
| `TERMINAL` | To lattice, to move around the output |
| `TERMINAL-VISUAL` | To lattice, to select output |

### Typing: `TERMINAL-INSERT`

From `TERMINAL`, press `i`, `a`, `I` or `A` to type. All four do the
same thing, because the program decides where its cursor is. The view
returns to the latest output.

To stop typing:

- **`<Esc>`** works by default. A program that needs `<Esc>` itself gets
  it from a second `<Esc>`: the first stops typing, and `<Esc>` when not
  typing goes to the program. If you would rather the first one went
  there, as in vim, turn this off with `:set terminal.esc-exits=false`.
- **`<C-\><C-n>`** always works. If you press another key after
  `<C-\>`, the program gets both.

While you're typing, some keys mean what they do in any terminal:

- **`<CR>` submits, and `<C-j>` sends a line feed.** Programs that
  accept multi-line input, such as `:claude`, can use `<C-j>` to start
  a new line without submitting.
- `<C-c>` interrupts the running program, `<C-d>` sends end-of-file,
  and `<C-z>` suspends the program.
- **`<C-w>` deletes the previous word** in most shells. To use
  lattice's window keys, stop typing first.

Text you paste from your system goes to the program, whether you're
typing or not. If the program supports bracketed paste, it knows the
text was pasted.

### Reading: `TERMINAL`

Here your keys move through the output and the program receives none
of them. It keeps running in the background.

- **Motions** work as they do in a file, including `w`, `f`, `%`,
  `gg`, `G`, `H` / `M` / `L`, counts and marks.
- **Scrolling** works too, with `<C-d>`, `<C-u>`, `<C-f>`, `<C-b>`
  and the `zz` family.
- **Operators that only read** also work. `yy` yanks a line, and
  `yiw` yanks a word. Anything that would change the text is refused,
  because the output is read-only.
- **The jump list** (`<C-o>` / `<C-i>`) includes terminals. Going back
  to one restores how far you had scrolled.
- **`<C-w>` and `:`** work as usual.

**Motions, search and yank use a copy of the output, made when you
stop typing.** That keeps your place steady while the program prints
more. To include newer output, press `i`, then `<Esc>` (or
`<C-\><C-n>`).

### Selecting: `TERMINAL-VISUAL`

`v`, `V` and `<C-v>` select by character, line and block. Press the
same key again, or `<Esc>`, to cancel.

Any motion extends the selection, and `y` yanks it. `"ay` yanks into
register `a`. It pastes into a file in the same shape: as characters,
lines or a block. `gv` brings back your last selection in that
terminal.

---

## Search

`/pattern` searches forward and `?pattern` searches backward, through
the scrollback as well as the screen. `n` and `N` repeat the search,
and `*` and `#` search for the word under the cursor. Patterns work
the same way as in a file.

The current match is shown in reverse video, and the others are
underlined. Going back to typing clears the highlights.

## Scrollback

Each terminal keeps up to `terminal.scrollback-lines` lines that have
scrolled off the screen. The default is 10,000. Setting it to `0`
turns scrollback off, and the maximum is 1,000,000.

## Resizing

When its pane changes size, lattice tells the program, so full-screen
programs can redraw to fit.

## Mouse

The mouse scrolls, positions the cursor and selects text, as it does
in other buffers. See [mouse](help:mouse). Clicks and scrolling don't
reach the program, so you can't use the mouse inside htop or vim.

---

## Closing a terminal

When the program exits, the buffer stays open so you can read its last
output.

`:bd` closes a terminal and stops its program, **even if it's still
running**. It doesn't ask first, because there's nothing to save. As
with any buffer, it won't close the only one you have listed.

---

## Configuration

| Option | Default | What it does |
|---|---|---|
| `terminal.esc-exits` | `true` | Whether `<Esc>` stops typing. If `false`, `<Esc>` goes to the program. Applies straight away. |
| `terminal.scrollback-lines` | `10000` | How many lines of scrollback to keep, from `0` to `1000000`. Applies to terminals you open afterwards. |

Try them with `:set`, or save them in `~/.config/lattice/lattice.toml`:

```toml
[terminal]
esc-exits = false
scrollback-lines = 50000
```

The colours programs use come from your [theme](help:themes), through
`terminal.ansi.0` to `terminal.ansi.15`.

---

## Common workflows

### Run something while you edit

```
:split
:terminal cargo watch -x test
```

`:split` first, so the terminal doesn't replace your file. Press
`<Esc>` to stop typing, then use `<C-w>` and a direction to move
between the panes.

For a build whose errors you want to jump to, use
[`:compile`](help:compilation-mode) instead.

### Copy output into a file

1. Press `<Esc>` to stop typing.
2. Find the lines with `/FAIL`, select them with `V`, and press `y`.
3. Go to your file and press `p`.

### Use several terminals

Each `:terminal` starts a new one. `:ls` names them after their
program, such as `[zsh]` or `[cargo test]`, and `:b {number}` switches
to one.

---

## Not supported yet

- **Mouse input for programs**, as described under [Mouse](#mouse).
- **Images in the terminal** (sixel or the kitty graphics protocol).
- **Options for the shell, the starting directory, where terminals
  open, or closing one when its program exits.** They work as
  described above.
- **Setting environment variables for one terminal.** Each one gets
  lattice's environment.
- **Restoring terminals** after you restart lattice.

---

## Related

- [terminal-insert-mode](help:terminal-insert-mode) and
  [terminal-normal-mode](help:terminal-normal-mode): the modes behind
  typing and reading.
- [modal-editing](help:modal-editing): the vim keys you use to read
  the output.
- [claude-code-mode](help:claude-code-mode) and
  [pi-mode](help:pi-mode): AI agents in a terminal buffer.
- [options](help:options): how to set options.
