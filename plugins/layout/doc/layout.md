# layout — arrange a tab's panes

`:layout <name>` re-tiles the panes the current tab already has. Nothing is
opened or closed: every pane keeps its buffer, its cursor, its scroll and its
history, and the pane you were in keeps focus.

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

## Cycling

`<C-w><Space>` (or `:layout-next`) steps the tab to the next layout in
`layout.cycle`, and `:layout-prev` steps back; both wrap, and say where they
landed. Each tab remembers the layout it was last given, so cycling one tab
does not move another's place.

## Options

| Option | Default | |
|---|---|---|
| `layout.main-size` | `60%` | the main pane's share in `main-left` and `main-top`: a percentage, or a number of cells (`80`) |
| `layout.cycle` | the five layouts | what `<C-w><Space>` steps through, in order |

```toml
[layout]
main-size = "70%"
cycle = ["main-left", "grid"]
```

## Turning it off

`:set layout.enabled=false` turns off `layout-mode`. The key goes with it,
and the `:layout` commands say the mode is off rather than re-tiling.
