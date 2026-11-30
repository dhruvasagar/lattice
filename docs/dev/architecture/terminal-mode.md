# Terminal Mode (developer reference)

How a PTY-backed shell becomes a lattice buffer: what runs where, who
owns what, and the contracts a change must keep.

- Using it: [`../../user/terminal-mode.md`](../../user/terminal-mode.md).
- How Normal and Visual work over the output:
  [`terminal-as-document.md`](terminal-as-document.md).
- Sequencing and status:
  [`../operations/slice-plans/terminal-mode.md`](../operations/slice-plans/terminal-mode.md).

---

## 1. Goals

A terminal is a first-class buffer, as in vim's `:terminal` and emacs
vterm. Three paramount goals shape it:

- **Performance (#1).** Reading the PTY, parsing VT sequences and
  building frames happen on one OS thread per terminal. A renderer only
  loads the latest published frame, without locking.
- **Modal editing (#3).** Vim's grammar works on the output, not on a
  second grammar written for terminals. `<C-\><C-n>` always gets you out
  of typing.
- **Asynchronicity (#4).** Each terminal has its own reader thread, so
  one producing a lot of output does not hold up another, or the editor.

## 2. Substrate choice

| Choice | Decision |
|---|---|
| **VT parser and grid** | [`alacritty_terminal`](https://docs.rs/alacritty_terminal): pure Rust, used by alacritty and Zed, with no FFI and no extra toolchain. |
| **PTY** | [`portable-pty`](https://docs.rs/portable-pty): Unix PTYs and Windows ConPTY behind one API. |
| **Replacing either** | Renderers see only `TerminalSnapshot` and `Cell`, never an alacritty type, so another parser, such as libghostty for inline images, would not change them. |

`alacritty_terminal` is the parser and grid, not the alacritty
application. It does not read alacritty's configuration and draws
nothing. Fonts and colours are lattice's: the 16 ANSI colours are the
theme elements `terminal.ansi.0` to `terminal.ansi.15`. The shell reads
its own startup files.

## 3. Where the code is

`crates/lattice-terminal/src/` owns the substrate and the modes:

| File | What it holds |
|---|---|
| `spawner.rs` | `SpawnConfig`, `spawn`: opens the PTY and starts the child |
| `reader.rs` | The reader thread; `SharedTerm`, the shared handle to the grid (scroll, resize, search, text extraction); replies to VT queries |
| `handle.rs` | `PtyHandle`: write and resize |
| `snapshot.rs`, `cell.rs` | What a renderer reads (section 7) |
| `buffer.rs` | `TerminalBuffer`, the registry entry. Its `Drop` ends the child |
| `synthetic.rs` | `SyntheticDoc`, the frozen copy Normal works on; `TerminalStore`, the service modes reach it through |
| `modes.rs`, `install.rs` | The three modes and their registration |

In `lattice-host`:

- `keymap_terminal.rs` encodes keys as bytes (section 9). It is here
  because `KeyChord` is a host type and the terminal crate cannot depend
  on the host.
- `dispatch.rs` starts terminals, switches between typing and reading,
  and runs vim's grammar over the frozen copy
  (`run_terminal_invocation`).
- `editor_actor.rs` passes a pane's new size on (section 8.2).

## 4. Buffer integration

A terminal is `BufferKind::Terminal`, stored as
`BufferData::Terminal(Box<TerminalBuffer>)` and reached with
`BufferRegistry::with_terminal` / `with_terminal_mut`. `TerminalBuffer`
holds the PTY handle, the published frame, the shared grid, the search
and selection highlights, the frozen copy while in Normal, and what it
needs to end the child.

It is listed, so `:ls`, `:b`, `:bnext` / `:bprev` and `:bd` work on it
as on any buffer, and it can be shown in any pane or tab. The jump list
records how far it was scrolled.

It has no file and no live rope. Highlighting, language servers, folds,
undo and `:w` do not apply to it. `terminal-mode` sets `ReadOnly` and
`NoFile`.

## 5. Modal sub-states

The major mode is `terminal-mode`. It is always in one of two minor
modes, and the host only switches between them in
`do_enter_terminal_insert` and `do_exit_terminal_insert`. Each turns the
old mode off before the new one on, so the frozen copy is never left
over a terminal you are typing in. The editor's modal state stays
`Normal` underneath. What you are doing belongs to the buffer, so moving
to another pane needs no handover.

### 5.1 Normal-in-terminal (`terminal-normal-mode`)

The modeline shows `TERMINAL`, or `TERMINAL-VISUAL` while selecting.

Vim grammar applies to the scrollback view (NOT the PTY).

When the mode comes on, it copies the scrollback and the screen into a
read-only document, and its guard drops that copy when the mode goes
off. Motions, search and yank work on that copy. The grid keeps taking
output and the renderer keeps painting it.

**A new terminal starts in Terminal-Insert**, as in vim, tmux and kitty.
This is more than convention. Starting in Normal would copy the output
before the program had printed anything, so `k` and `gg` could not reach
what came after.

Operators that would change the text are refused. `p` and `P` send the
register to the program instead. [`terminal-as-document.md`](terminal-as-document.md)
covers the copy's lifetime, its coordinates and its read-only rules.

### 5.2 Terminal-Insert (`terminal-insert-mode`)

The modeline shows `TERMINAL-INSERT`. Each key becomes bytes for the
program (section 9) before the modal keymaps see it. That includes
`<C-c>` and `<C-w>`, which the shell uses.

- `<C-\><C-n>` always exits. After `<C-\>`, the editor waits for one
  more key. If it is not `<C-n>`, the program gets both.
- `<Esc>` exits while `terminal.esc-exits` is on (the default).
  Otherwise the program gets it.

Entering Insert scrolls to the latest output and clears the search
highlights.

### 5.3 Transitions

| From | Trigger | To |
|---|---|---|
| (new terminal) | `:terminal`, `:claude`, a plugin | Terminal-Insert |
| Normal-in-terminal | `i` / `a` / `I` / `A` | Terminal-Insert |
| Terminal-Insert | `<C-\><C-n>` | Normal-in-terminal |
| Terminal-Insert | `<Esc>`, with `terminal.esc-exits` on | Normal-in-terminal |

## 6. Threads and data flow

```
keys ── translate ── key_to_ansi_with_mode ── PtyHandle::write ──► child
                                                  ▲
                                 VT query replies │
                                                  │
child ──► reader thread ── alacritty Term ── TerminalSnapshot
                                                  │ ArcSwap::store
                                                  ▼
                              paint_request ──► renderer loads it
```

**The reader is a detached OS thread**, not a tokio task. Its read
blocks until the child closes its end of the PTY, and dropping a tokio
runtime waits for blocking tasks. On the runtime, quitting would hang
until every child had exited.

**The grid is shared.** The reader locks it while it parses a chunk. The
host locks it to scroll, resize, search and build the frozen copy. Both
sides can publish a frame, so scrolling does not wait for more output.

**Writing is synchronous.** `PtyHandle::write` writes and flushes on the
caller's thread. It shares one lock with the reader's replies, so their
bytes never mix.

**VT queries get replies.** Some full-screen programs ask the terminal
for its cursor position, features or background colour, and draw nothing
until it answers. `PtyResponder` sends those replies back through the
PTY. The colour reply is a fixed dark grey, not the theme's colour.

### 6.1 Batching output

The reader publishes a frame, then sleeps for 16 ms. Output that arrives
meanwhile waits in the PTY, and the next read takes up to 32 KB of it.
That means at most about 60 frames a second, however much a program
prints. Building a frame depends on the size of the screen, not on how
much was printed. The interval is a constant, `REFRESH_WINDOW`, not an
option.

## 7. `TerminalSnapshot`: the renderer contract

A renderer loads one immutable frame, without locking, and never touches
the grid. `snapshot.rs` and `cell.rs` define it; these are the contracts:

- `cells` is row-major and always exactly `rows * cols` long.
- **Before the first output**, the frame is blank but already the size
  of the pane. A fixed 24x80 cut off taller panes, and nothing corrected
  it until the program printed something.
- The frame shows the part of the history the user has scrolled to.
  `scroll_offset` says how far back it is (0 is the latest output), and
  `scrollback_rows` how much history there is. `cursor_visible` is false
  once the cursor is scrolled out of view.
- `title` is always `None` for now: titles programs set are not read.
- `seq` goes up with each frame.

**Width contract (load-bearing).** A width-2 glyph occupies two grid
cells: the `WIDE_CHAR` cell holds the glyph, and the next one is a
`wide_spacer` placeholder. Renderers MUST **skip** `wide_spacer` cells,
because the glyph already covers the second column. Drawing the spacer
makes the pair three columns wide. In the TUI that broke ratatui's
width-based cell diff and left ghost characters behind; see
[`../audit/terminal-wide-char-ghosting.md`](../audit/terminal-wide-char-ghosting.md).

`TerminalColor` is `Default` (the theme's own foreground or background),
`Named` (the 16 ANSI colours), `Indexed` or `Rgb`.

## 8. PTY lifecycle

### 8.1 Spawn

`Editor::do_terminal_spawn` works out what to run, where and at what
size, then calls `lattice_terminal::spawn`.

- **Program.** `:terminal {cmd}` is split on spaces and run directly,
  not through a shell. With no `{cmd}`, `default_shell` picks one:

  | Platform | Order |
  |---|---|
  | Unix | `$SHELL`, then `/bin/sh` |
  | Windows | `%SHELL%`, then `%ComSpec%`, then `cmd.exe` |

  An empty variable counts as unset. On Windows, so does a `SHELL` that
  starts with `/`: it is a path for Unix-like tools, such as
  `/usr/bin/bash`, which Windows cannot start. Falling back to
  `%ComSpec%` and then `cmd.exe` is what `portable-pty` does when it
  picks the shell itself.
- **Directory.** The caller's, or else the project root of the active
  buffer ([`project-resolution.md`](project-resolution.md)).
- **Environment.** Lattice's own, plus what the caller adds. `:claude`
  adds the variables that connect it to the editor.
- **Size.** The pane's, or the editor's until the pane has been
  measured, or else 24x80.

A failed spawn shows an error and creates no buffer.

### 8.2 Resize

When a pane's size changes, the `SetPaneViewport` command resizes both
the grid (`SharedTerm::resize`) and the PTY (`PtyHandle::resize`). The
child is told, so a full-screen program can redraw. Both ignore a size
that has not changed.

### 8.3 When the program exits

The reader publishes the last output and its thread ends. The buffer
stays open so that output can be read. Nothing is added to it, and the
exit status is not recorded.

### 8.4 Closing the buffer

Dropping `TerminalBuffer` ends the child. It calls the `portable-pty`
killer first, and on Unix then sends `SIGKILL`, because a shell can
ignore the killer's `SIGHUP`. Closing the PTY would not be enough: the
reader has its own handle to it, which keeps it open. Deleting the
buffer does not ask first, because there is nothing to save.

## 9. Input encoding

`key_to_ansi_with_mode` turns a key into the bytes xterm would send:

| Key | Bytes |
|---|---|
| A character | Its UTF-8 |
| `<C-a>` to `<C-z>` | `\x01` to `\x1a` |
| `<CR>`, `<Tab>`, `<S-Tab>`, `<BS>`, `<Esc>` | `\r`, `\t`, `\x1b[Z`, `\x7f`, `\x1b` |
| Arrows, `<Home>`, `<End>` | `\x1b[A` and so on, or `\x1bOA` in application-cursor mode |
| `<PageUp>`, `<PageDown>`, `<Insert>`, `<Delete>`, `<F5>` to `<F12>` | `\x1b[`*n*`~` |
| `<F1>` to `<F4>` | `\x1bOP` to `\x1bOS` |
| Any key in the last three rows, with Shift or Ctrl | xterm's `;`*n* modifier form, such as `\x1b[1;5A` or `\x1b[5;5~` |
| Alt and a key | `\x1b`, then the key's own bytes |

Application-cursor mode (DECCKM) is read from the grid, which tracks
what the program asked for. A key with no encoding sends nothing.

**Paste** goes to the program in either sub-state. If the program asked
for bracketed paste (DEC mode 2004), the text is marked as pasted.

**The mouse** does not reach the program. Forwarding it is slice T4.2,
still open in the slice plan.

## 10. Scrollback

alacritty's grid keeps the history, and `terminal.scrollback-lines` sets
its size when the terminal starts. There is no second copy except the
frozen one that Normal works on. Scrolling moves the grid's view of the
history, and the next frame shows what it moved to. The alternate
screen, which full-screen programs use, has no history.

## 11. Options

| Option | Default | Applies |
|---|---|---|
| `terminal.esc-exits` | `true` | To the next key |
| `terminal.scrollback-lines` | `10000` (0 to 1,000,000) | To terminals opened afterwards |

They are defined in `crates/lattice-config/src/core_options.rs`. There
are no options for the shell, the starting directory, where a terminal
opens, or what happens when its program exits.

## 12. Commands and keys

| Command or key | What it does |
|---|---|
| `:terminal [cmd]`, `:term`, `:tnew` | Open a terminal in the active pane |
| `:tabterminal [cmd]`, `:tabterm` | Open one in a new tab |
| `<C-w>T` (Normal) | Move the pane to a new tab |

Section 5.3 lists the keys that switch between typing and reading. `:bd`
and the other buffer commands need nothing special for terminals.

## 13. Plugin surface

A plugin uses terminals through two effects in
`crates/lattice-wit/wit/types.wit`:

| Effect | What it does | Permission |
|---|---|---|
| `spawn-terminal` | Opens a terminal, optionally with a command, a directory, environment variables and a minor mode to turn on | A command or an environment variable needs unbound `proc:spawn`. Without either, it only opens the user's shell |
| `terminal-input` | Sends bytes to the focused terminal | Unbound `proc:spawn`, because a shell runs what is typed into it |

Environment variables need that permission too: one such as `BASH_ENV`
can make a shell run code. A plugin cannot read a terminal's output,
write to one that is not focused, or hold on to a terminal it opened.
That is slice T5.

## 14. Performance

`crates/lattice-terminal/benches/term_snapshot.rs` measures building
the copy that Normal works on, the one step whose cost grows with the
scrollback. It happens each time you stop typing.

| Scrollback | Measured, M1 Pro ([`benchmarks.md`](../operations/benchmarks.md)) |
|---|---|
| 10,000 lines x 200 columns (the default scrollback) | 5.24 ms |
| 50,000 lines x 400 columns | 67.8 ms |

**The target is 10 ms** for the default scrollback, as in
[`terminal-as-document.md`](terminal-as-document.md) §6. The M1 Pro meets
it, and so did the Linux development machine, at about 8.7 ms. No CI job
enforces it. 10 ms fits in a frame at 60 Hz (16.6 ms) but not at 120 Hz
(8.3 ms). The copy is built while the key is handled, not in the
background, so leaving Insert can miss one frame at 120 Hz, and a large
scrollback misses several. Section 6 of that doc describes how to move it
to the background if needed.

This is not a typing delay, so it can't be compared with the input
latency or throughput other terminals publish. It is the price of giving
Normal mode an ordinary text buffer to work on. Alacritty's vi mode makes
no copy: it moves a cursor over the grid itself.

Parsing, building frames and encoding keys have no benchmarks.

## 15. Testing

| Area | Where |
|---|---|
| Key encoding | Unit tests in `keymap_terminal.rs` |
| VT sequences, colours, wide characters, scrolling, search, text extraction, query replies | Unit tests in `reader.rs`, which feed bytes to a grid with no PTY |
| The frozen copy and its coordinates | Unit tests in `synthetic.rs` |
| Choosing a shell | Unit tests in `spawner.rs`: the rules for both platforms run on either one |
| A real child under a real PTY | `tests/env_injection.rs`, and the fallback-shell test in `spawner.rs`. CI also runs the suite on Windows, through ConPTY |
| Spawning, switching modes, paste | Unit tests in `lattice-host` |

## 16. Not supported

| What | Status |
|---|---|
| Mouse input for programs | Open: T4.2 |
| Reading a terminal's output from a plugin | Deferred: T5 |
| Sixel and kitty graphics | Would need a different parser (section 2) |
| Titles set by programs | Not read; buffers are named after their program |
| Environment variables for one `:terminal` | Only callers such as `:claude` and plugins can add them |
| Restoring terminals after a restart | Not planned for v1 |
