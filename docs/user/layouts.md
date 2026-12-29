---
summary: "Arranging panes: the five presets and the key that cycles them, saving a workspace as a layout file, undoing a change, and rules for where the editor opens the file tree, compilation output and help."
related: [layout, buffers, pane, split, tab, workspace, placement, ex:layout, ex:layout-save, ex:layout-undo, ex:layout-rules]
---

# Layouts and where buffers open

Two questions, one plugin. How are this tab's panes arranged? And when the
editor opens something itself, such as the file tree or a build's output,
which pane does it go in? The bundled `layout` plugin answers both, and is on
by default.

This page is the way in. The full reference (every key a layout file takes,
every `source` a rule can match) is `:help layout` in the editor, and the
[layout plugin page](https://dhruvasagar.github.io/lattice/plugins/layout/)
on the website.

## Quick reference

| Command | Does |
|---|---|
| `<C-w><Space>`, `:layout-next` | Step the tab to the next layout |
| `:layout-prev` | Step back |
| `:layout` | Pick from every layout: presets and your files |
| `:layout {name}` | Arrange this tab as that layout |
| `:layout-tab {name}` | Open a layout file in new tabs |
| `:layout-save {name}` | Save this tab as a layout of yours (`!` replaces one) |
| `:layout-save-project {name}` | Save it into the project |
| `:layout-delete {name}` | Delete a layout file, after asking |
| `:layout-undo`, `:layout-redo` | Take back the tab's last change, or make it again |
| `:layout-rules` | List the placement rules in your files, and read them again |

## Tidy the panes you have

After a few splits, press `<C-w><Space>`. Each press re-tiles the panes you
already have as the next of five presets:

| Preset | Shape |
|---|---|
| `even-horizontal` | side by side, equal widths |
| `even-vertical` | stacked, equal heights |
| `main-left` | the active pane on the left, the rest stacked on the right |
| `main-top` | the active pane on top, the rest side by side below |
| `grid` | rows and columns, as square as the count allows |

A preset opens and closes nothing. Every pane keeps its buffer, cursor and
scroll. To go straight to one, name it: `:layout main-left`.

To make the main pane bigger, or cycle through fewer:

```toml
# ~/.config/lattice/lattice.toml
[layout]
main-size = "70%"
cycle = ["main-left", "grid"]
```

Pressed it once too often? `:layout-undo` puts the panes back. It takes back a
split, a close or a resize too.

## Keep a workspace

Arrange a tab the way you like to work, then `:layout-save work`. From then on
`:layout work` brings it back in this tab and `:layout-tab work` opens it in a
new one.

The file is `~/.config/lattice/layouts/work.toml`, and you can write one by
hand:

```toml
description = "Tree, code, and a test watcher"

[root]
split = "vertical"
children = [
    { size = 30, command = "Tree" },
    { focus = true, file = "src/main.rs" },
    { size = "35%", command = "terminal cargo watch -x test" },
]
```

`split = "vertical"` puts panes side by side, as `<C-w>v` does;
`"horizontal"` stacks them.

To share a layout with everyone who works on a project, save it with
`:layout-save-project` and commit `.lattice/layouts/`. A project's layout does
not run its commands by itself, since it may have come with a repository you
cloned: each command pane shows what it would run, and `<CR>` there runs it.

## Say where the editor opens things

Out of the box the file tree, `*compilation*`, `:messages` and most other
output open in the pane you are in, and help opens in a popup. Rules in
`~/.config/lattice/layouts/rules.toml` change that:

```toml
# The file tree, always at the left.
[[rule]]
source = "file-tree"
place = "side"
edge = "left"
size = 30
reuse = true

# Builds along the bottom, without leaving the code.
[[rule]]
source = "compilation"
place = "side"
edge = "bottom"
size = "30%"
focus = false

# Help pages in a tab instead of a popup.
[[rule]]
source = "help.topic"
place = "tab"
```

The first rule that matches wins. A project can have rules of its own, in
`.lattice/layouts/rules.toml`; they are tried before yours and place only what
opens in that project. The files are read again when you save them.

What you open yourself with `:e`, `:b` or a jump is never moved: you said
where. And a rule names panes and tabs only, so it cannot ask for a popup.

To compute rules rather than write them down, publish them from
[`init.rs`](help:init#placement-rules).

## Diffs and layouts

A preset is safe in the middle of a [diff](help:diff-mode), two-way or
three-way: the panes stay diffed and go on scrolling together.

A layout *file* replaces the tab's panes, so opening one mid-diff stops the
synced scrolling, and `dq` then ends the diff but leaves the panes open. The
same goes for a diff pane that `:layout-undo` brings back after you closed it.
Arrange the tab first, then start the diff.

## Turning it off

`:set layout.enabled=false`, or `enabled = false` under `[layout]` in
`lattice.toml`. The key goes away and the `:layout` commands say the mode is
off.

## See also

- [Buffers and panes](help:buffers) — splitting, moving between and zooming
  panes.
- [Diff & merge](help:diff-mode)
- [Core plugins](help:core-plugins) — the other plugins that ship with
  lattice.
