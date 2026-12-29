# layout — arrange a tab's panes

`:layout <name>` arranges the current tab as a **preset** or a **layout
file**. A bare `:layout` opens a picker over all of them, each with what it
is; a file that does not read is listed with why. A bare `:layout-tab` opens
the same picker over the layout files.

This is the full reference. [Layouts](help:layouts) is the guide: worked
examples, and what to do first.

## Presets

A preset re-tiles the panes the tab already has. Nothing is opened or
closed: every pane keeps its buffer, its cursor, its scroll and its history,
and the pane you were in keeps focus.

| Layout | Shape |
|---|---|
| `even-horizontal` | every pane side by side, equal widths |
| `even-vertical` | every pane stacked, equal heights |
| `main-left` | the active pane on the left, the rest stacked on the right |
| `main-top` | the active pane on top, the rest side by side below |
| `grid` | rows and columns, as square as the count allows |

The `even-*` names are tmux's. The `main-*` ones say where the main pane goes
(tmux calls `main-left` `main-vertical`), and `grid` is tmux's `tiled`, except
that it fills columns first: two panes sit side by side, not stacked.

## Layout files

A layout file says what each pane shows. Write one as
`~/.config/lattice/layouts/<name>.toml` (beside your `lattice.toml`), or as
`.lattice/layouts/<name>.toml` in a project; the name is the file's.

```toml
description = "Code in the middle, tests and a shell on the right"

[root]
split = "vertical"
children = [
    { size = 30, command = "Tree" },
    { focus = true, file = "src/main.rs" },
    { size = "35%", split = "horizontal", children = [
        { command = "terminal cargo watch -x test" },
        { buffer = "*compilation*" },
    ] },
]
```

- `split = "vertical"` puts its children side by side (as `<C-w>v` does),
  `"horizontal"` stacks them. A split has at least two children.
- A pane shows one of `file` (relative to the project you are in, or to its
  own project for a project's layout), `buffer` (an open buffer, by name) or
  `command` (run in the pane once the layout is up: `Tree`, `oil`,
  `messages`, `terminal`, `terminal cargo watch`). A pane with none is empty.
  A value is one line: no newlines or tabs.
- `size` is a share of the split: cells (`30`) or a percentage (`"35%"`).
  Children without one share what is left.
- `focus = true` on one pane says where you land.
- Several tabs: `[[tab]]` entries, each with a `label` and a `[tab.root]`.

`:layout <name>` replaces the current tab's panes with the file's (its other
tabs open after it); `:layout-tab <name>` opens it in new tabs instead. The
buffers the old panes showed stay open.

A project's file wins a name it shares with yours, and either wins a preset's.
Files are read when you run the command, so an edit is current straight away.
A file that does not read is named with the line at fault, and nothing
changes.

**A project's command panes wait for you.** A project's `.lattice/` can come
in a repository you cloned, so each of its `command` panes shows the command
it would run, and `<CR>` in that pane runs it there (`:layout-run-pending`
does the same). The other panes stay as they are. Your own layouts run their
commands straight away.

## Saving and deleting

`:layout-save <name>` writes the current tab as `<name>.toml` among your
layouts; `:layout-save-project <name>` writes it into the project's
`.lattice/layouts`. A layout already saved under that name is kept unless
you add `!` (`:layout-save! dev`). Files in the project are saved relative to it;
open buffers by name; a pane with nothing to name is saved empty, and the
message says which. A pane still waiting with a project's command keeps it
in a project save, and waits again there; in a save of your own it is saved
empty, since your own layouts run their commands straight away.

`:layout-delete <name>` asks before deleting the file `:layout <name>` would
use, naming it, and says what `<name>` is afterwards. A bare
`:layout-delete` opens a picker over your layout files. Presets have no
file to delete.

## Where buffers open

A `rules.toml` beside your layouts says where the editor puts a buffer when
it chooses the pane itself: the file tree, `*compilation*`, help, a
plugin's output. A file you open with `:e`, `:b` or a jump is not moved;
you said where. Each `[[rule]]` matches on any of `source` (what kind of
output, such as `compilation`, `help.describe` or `picker.result`),
`major` (the buffer's major mode), `name` (a glob over the buffer's name)
and `path` (a glob over its file, read as a `.gitignore` line), and every
one given must match. `place` is `active-pane`, `split` (with
`orientation`, `horizontal` or `vertical`), `side` (with `edge`:
`left`, `right`, `top` or `bottom`, and a `size` in cells or as a
percentage) or `tab`. `reuse = true` opens the
next match in the pane this rule last placed one in, and `focus` says
whether focus goes with it.

```toml
# ~/.config/lattice/layouts/rules.toml
[[rule]]
major = "file-tree-mode"
place = "side"
edge = "left"
size = 30
reuse = true

[[rule]]
name = "*compilation*"
place = "side"
edge = "bottom"
size = "30%"
focus = false
```

The first rule that matches wins: a project's own, in its
`.lattice/layouts/rules.toml`, then yours, then those your `init.rs`
publishes, then the editor's defaults. A project's rules place only what
opens in that project, so two repositories open at once keep their own.
They only say where buffers go and never run anything, so a project's
apply without asking.

A file is read when the plugin starts and again whenever it changes, from
the editor or outside it. One that does not read is refused whole, with a
message naming its line, and the rules it had before stay in force. A glob
the editor cannot read refuses the file the same way, the message naming
whose rules they were and the rule's number. `:layout-rules` lists the
rules as the files read now, numbered and in order, with the line each came
from, and publishes them again: use it after making a layouts directory
outside the editor, which no watch could see.

### What a rule can match by source

With no rule of yours, each kind of output opens where the last column says.

| `source` | What it is | Opens in |
|---|---|---|
| `help.topic` | `:help` pages | a centred popup |
| `help.describe` | `:describe-*` | a centred popup |
| `help.apropos` | `:apropos` | a centred popup |
| `help.list` | listings: `:keymap`, `:options`, `:marks`, `:registers` | a centred popup |
| `lsp.status` | `:lsp-status` | a centred popup |
| `hover` | hover (`K`) | a floating popup at the cursor |
| `signature` | signature help | a floating popup at the cursor |
| `diagnostics.line` | the line's diagnostics (`gl`) | a floating popup at the cursor |
| `picker.result` | what a picker's `<CR>` opens | the active pane |
| `file-tree` | `:Tree` | the active pane |
| `terminal` | `:terminal` | the active pane |
| `compilation` | `:compile`, `:recompile` | the active pane |
| `shell-command` | `:!cmd` output | the active pane |
| `messages` | `:messages` | the active pane |
| `lsp.log`, `lsp.trace-log` | `:lsp-log`, `:lsp-trace-log` | the active pane |
| `ai.log` | `:ai-log` | the active pane |
| `command` | a view a command opens by name: magit's, `*plugins*`, a plugin's | the active pane |
| `llm.chat` | an LLM answer | a split beside |
| `llm.inspect` | the LLM request inspector | a split beside |
| `plugin` | output of a plugin that names no source of its own | where the plugin asks |

A plugin may name sources of its own; its documentation says which. The
`command` views share one source, so tell them apart by `major` or `name`:
`major = "magit-status-mode"`.

### Which pane it lands in

`active-pane` shows the buffer in the pane you are in. For any other `place`,
the first of these that applies is used, so output does not pile up panes:

1. A pane already showing the buffer, in this tab or another.
2. With `reuse = true`, the pane this rule last placed one in, while it is
   still in the tab.
3. For a buffer with no file, another pane of this tab whose buffer has the
   same major mode. A terminal is left alone, since it is a running process.
4. A new pane or tab, as the rule says.

### What a rule cannot do

- **Ask for a popup.** `place` names panes and tabs only. Help and hover are
  popups because the editor's defaults make them so; a rule can move one into
  a pane or a tab, but cannot turn a floating popup into a centred one, or
  give a buffer a popup.
- **Set `focus` or `reuse` on help.** For the `help.*` sources, `lsp.status`,
  `hover`, `signature` and `diagnostics.line`, only `place` counts. Moved to a
  pane, each takes focus and opens a pane of its own, so a rule for `hover`
  takes you out of your code at every `K`.
- **See what a picker chose.** `picker.result` is matched on `source` alone, so
  a rule that also gives `major`, `name` or `path` never matches. The result
  always takes focus, and `reuse` works only with `place = "side"`.

### From `init.rs`

`init.rs` can publish rules too, for ones you would rather compute than write
down. See [placement rules in `init.rs`](help:init#placement-rules).

## Cycling

`<C-w><Space>` (or `:layout-next`) steps the tab to the next layout in
`layout.cycle`, and `:layout-prev` steps back; both wrap, and say where they
landed. Each tab remembers the layout it was last given, so cycling one tab
does not move another's place.

Layout files can join the cycle by name. Cycling arranges the current tab, so
a file with several tabs gives it its first; and a file that does not read is
stepped over, with a warning naming it.

## Undoing a layout

`:layout-undo` puts the tab's panes back as they were before its last change
(a preset, a layout, a split, a close, a resize), and `:layout-redo` takes
the change again, until the tab changes some other way. Each tab has its own
history, `layout.history-size` arrangements deep.

An undo moves panes, never what is in them: each pane keeps its buffer, its
cursor and its scroll. A pane closed since comes back showing the buffer it
showed last, if that buffer is still open; if it is not, the pane is left out
and its neighbours share the room. If the tab changes between the command and
the undo landing, the undo is refused and says so, rather than undoing
something else.

## Options

| Option | Default | |
|---|---|---|
| `layout.main-size` | `60%` | the main pane's share in `main-left` and `main-top`: a percentage, or a number of cells (`80`) |
| `layout.cycle` | the five presets | what `<C-w><Space>` steps through, in order: presets and layout files, by name |
| `layout.history-size` | `50` | how many arrangements each tab remembers for `:layout-undo` |

```toml
[layout]
main-size = "70%"
cycle = ["main-left", "grid"]
```

## Turning it off

`:set layout.enabled=false` turns off `layout-mode`. The key goes with it,
and the `:layout` commands say the mode is off rather than re-tiling.
