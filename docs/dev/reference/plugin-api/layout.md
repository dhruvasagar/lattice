<!-- @generated from wit/ by crates/lattice-plugin-api (render.rs).
     Do not edit: run `UPDATE_SITE_REFERENCE=1 cargo test -p lattice-plugin-api`. -->

# `layout`

**Direction:** guest calls into the host through it · **Capability:** none (pure data / dispatch) · **Worlds:** `completion-source-plugin` (imports), `config-plugin` (imports), `context-plugin` (imports), `dashboard-plugin` (imports), `decorations-plugin` (imports), `events-plugin` (imports), `help-plugin` (imports), `keymap-plugin` (imports), `language-plugin` (imports), `layout-plugin` (imports), `llm-tools-plugin` (imports), `media-plugin` (imports), `modes-plugin` (imports), `multibuffer-view-plugin` (imports), `picker-source-plugin` (imports), `plugin` (imports), `plugin-manager-plugin` (imports), `project-plugin` (imports), `scanned-excerpt-source-plugin` (imports), `sign-plugin` (imports), `theme-plugin` (imports), `transient-source-plugin` (imports)

Guest→host: the editor's tabs and panes as they stand.

What capture (`:layout-save`), presets (re-tiling the panes a tab has)
and layout history start from. A plugin reads a snapshot here and acts
through `apply-layout`; it never edits the pane tree directly.

### As of the last frame

The answer is read from the state the host last published, the same one
every renderer draws from, so a call never waits on the editor and never
blocks it. It is current to the last keystroke: a command the user just
typed sees the panes as they were when they typed it.

Sync, and available in every world.

## Uses

- [`layout-node`](types.md#record-layout-node) from [`types`](types.md)

## Functions (1)

### `snapshot`

```wit
snapshot: func() -> option<layout-snapshot>
```

The tabs and panes. `none` before the editor has drawn its first
frame, or in a host with no editor.

**Example — Find the file in the focused pane, and count the active tab's splits** · [`crates/lattice-plugin-host/tests/fixtures/layout-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/layout-guest/src/lib.rs)

```rust
/// `tabs|active|WxH|splits|focused-path`, or `none` before the first publish.
fn describe() -> String {
    let Some(snapshot) = layout::snapshot() else {
        return "none".to_string();
    };
    let Some(tab) = snapshot.tabs.get(snapshot.active_tab as usize) else {
        return "no-active-tab".to_string();
    };
    // Each tab's tree crosses as a flat node list, root first.
    let splits = tab
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, LayoutNodeKind::Split(_)))
        .count();
    let focused = tab
        .panes
        .iter()
        .find(|pane| pane.active)
        .and_then(|pane| pane.path.clone())
        .unwrap_or_default();
    format!(
        "{}|{}|{}x{}|{}|{}",
        snapshot.tabs.len(),
        snapshot.active_tab,
        snapshot.width,
        snapshot.height,
        splits,
        focused
    )
}
```

## Types (3)

### record `pane-info`

```wit
record pane-info {
    id: u32,
    buffer: u32,
    name: option<string>,
    path: option<string>,
    major: option<string>,
    active: bool,
}
```

What one pane shows.

**Fields**

- `id`: `u32` — The pane, as an `existing` leaf of an applied layout names it.
  Process-unique, so it identifies the pane in any tab.
- `buffer`: `u32` — The buffer in it.
- `name`: `option<string>` — The buffer's synthetic name (`*messages*`), for one that has one.
- `path`: `option<string>` — The buffer's file, for one that has one.
- `major`: `option<string>` — The buffer's major mode, once one is active.
- `active`: `bool` — Whether this is the tab's active pane.

### record `tab-snapshot`

```wit
record tab-snapshot {
    id: u32,
    shape: u64,
    label: option<string>,
    nodes: list<layout-node>,
    panes: list<pane-info>,
}
```

One tab.

**Fields**

- `id`: `u32` — The tab's id: stable while the tab lives, never reused, and the
  one `event.layout-changed` names. Key per-tab state on it, not on
  the tab's position, which moves when a tab before it closes.
- `shape`: `u64` — The tab's shape stamp: it moves whenever the tab's panes change
  shape or size. With `id`, the `tab-version` to hand
  `apply-layout` as `if-unchanged` when re-arranging this tab.
- `label`: `option<string>` — The tab's own label; `none` when the tabline derives one.
- `nodes`: `list<layout-node>` — The tab's tree as `apply-layout` takes it, root first, every leaf
  an `existing` pane and the active one focused; so applying it
  back restores the shape and the sizes and touches no pane.
- `panes`: `list<pane-info>` — Each pane, in tree order.

### record `layout-snapshot`

```wit
record layout-snapshot {
    tabs: list<tab-snapshot>,
    active-tab: u32,
    width: u16,
    height: u16,
}
```

**Fields**

- `tabs`: `list<tab-snapshot>` — The tabs in order.
- `active-tab`: `u32` — The active tab's index into `tabs`.
- `width`: `u16` — The size, in cells, the tabs are laid out in.
- `height`: `u16`

