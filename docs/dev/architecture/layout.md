# Layouts

**Status:** ✅ built, in plugin API 0.12.0; §11 lists what is deferred. Slice
plan: [`slice-plans/layout.md`](../operations/slice-plans/layout.md). User
guide: [`layouts.md`](../../user/layouts.md).

Arrange a tab's panes from a description instead of by hand: a preset that
re-tiles the panes already open, a layout the user wrote or captured, and
rules that decide where a buffer goes when the host, not the user, picks the
pane. Shipped as the bundled `layout` plugin, which declares `layout-mode`,
on two host primitives it does not own: **read the layout** and **apply a
layout**. Session persistence ([`session-persistence.md`](session-persistence.md))
is the second consumer of those primitives.

This is the mitigation `design.md` §14 names for the everything-is-a-buffer
UX risk ("ship named layouts … so the everything-is-a-buffer model has
zero-cost defaults") and the answer to §15 open question 14, default layouts:
the five presets in §6 are the zero-config defaults.

Companion to `design.md` §5.9 (everything is a buffer, no docks),
[`pane-groups.md`](pane-groups.md), [`pane-zoom.md`](pane-zoom.md) and
[`pane-buffer-history.md`](pane-buffer-history.md) (the structures a layout
arranges), and [`plugin-manifest.md`](plugin-manifest.md) (the grants the
plugin reads its files under).

---

## 1. Goal

Lattice has no docks. File tree, terminal, diagnostics and magit are buffers
the user puts in panes (`design.md` §5.9), and that is the right model. It
has a cost the dock model does not: every arrangement is rebuilt by hand,
split by split, and nothing remembers that the file tree belongs on the left
at 30 columns. Docks give that for free and take away the freedom. Layouts
give it back without the docks.

Five things work across other editors, and this design takes all five:

| What | Precedent | Here |
|---|---|---|
| A layout is data: a tree with sizes and a command per pane | Zellij layout files, tmuxinator | §4, TOML layout files |
| Capture the current arrangement and name it | JetBrains "Save current layout as", Emacs window configs in registers, `burly` | `:layout-save` writes the TOML (§7) |
| Re-tile the panes already open | tmux `select-layout`, Zellij swap layouts, VS Code editor-group presets | presets (§6) |
| Rules for where a buffer opens | Emacs `display-buffer-alist` and side windows, `edgy.nvim` | placement rules (§8) |
| Undo a layout change | Emacs `winner-mode` | layout history (§9) |

The rules are the one people use every day, and they are what answers "no
docks" honestly: the file tree can *behave* like a docked panel (opens on
the left, 30 columns, stays 30 columns) while still being a buffer in a pane.

## 2. What existed, and what was missing

This section describes the editor before this feature, the gap the rest of
the document fills.

The pane tree is binary splits with a ratio each
(`lattice-core/src/ui/pane.rs`, `PaneNode`), held per tab in `TabSlot`
(`lattice-core/src/ui/tab.rs`), with zoom as a non-destructive overlay.

A plugin can drive it only imperatively: `split-pane-*`, `navigate-pane`,
`new-tab`, grow and shrink, `invoke-command` in `app-effect`. Each step acts
on whichever pane has focus. A plugin cannot read the tree, cannot set a
ratio, and cannot build a tree in one step. There is no pane or tab event in
`event-kind`. That is enough for a keybinding and not enough for this
feature: capture and re-tile both need to read, and a layout applied as a
sequence of focus-relative steps gets its sizes wrong and depends on where
focus happened to be.

Placement was decided in three places, in three vocabularies, before §8
replaced them with one:

- **`DisplayTarget`** (`split` / `vsplit` / `tab`), carried by
  `Effect::DisplayBuffer`: the host's `display-buffer`. It showed a buffer in
  a pane other than the active one, in a fixed order: a pane already showing
  it, then a non-active pane of the same major, then a new pane at the
  `DisplayTarget`, through `Editor::display_elsewhere`.
- **`BufferDisplayCategory`**, a closed list of ten categories (help topics,
  describe, apropos, lists, LSP status and log, messages, hover, signature,
  picker results), each with its own option (`help.topic.display`,
  `messages.display`, `hover.display`, …) choosing popup, floating popup,
  active pane or split, resolved by `Editor::display_buffer`.
- **Everything else** opened in the active pane.

`<C-w>=` (`PaneTree::equalize_ratios`) gives every pane an equal area. That
is right for panes split one way (three columns get thirds), but not vim's
rule when splits are mixed: beside a column of two panes, a lone pane gets a
third of the width where vim gives it half. Layouts mix splits all the time,
so this is fixed as part of the feature (§5.2).

## 3. Ownership

| Piece | Home | Why there |
|---|---|---|
| `LayoutSpec`: the description of a tab's panes, lowering to `PaneNode`, capture from `PaneTree` | `lattice-core` (`ui/layout.rs`) | It is a pane-tree type. Session persistence serialises the same value. |
| `Placement`, the one placement vocabulary, replacing `DisplayTarget`, `BufferDisplayPreference` and `BufferDisplay` | `lattice-core` (`ui/display.rs`) | Where those three live now. |
| Apply a layout, read a snapshot, the one `display` entry point, the rule table and its matching, the host's default rules, the `layout-changed` event | `lattice-host` | The host owns the pane tree and every open path. Each is a generic primitive with more than one consumer. |
| The WIT surface: `layout` interface, `apply-layout` effect, `placement` replacing `display-target`, `layout-changed` event kind | `lattice-wit` | The canonical plugin API. Replacing `display-target` is a breaking change, so the plugin-API version this ships in is a minor bump. |
| Presets, layout files, capture to TOML, the rules file, history, every command, key, option and the `:help layout` page | the bundled `layout` plugin, `layout-mode` | A feature set is a mode. |

No new crate (heuristic #6). Nothing here is a new mechanism with its own
dependency surface: the data type extends the pane tree's domain, the
primitives extend the host's, and the feature is a mode.

**Mode ownership.** Apply and snapshot are host primitives in the same sense
as `split_active`: they are pane-tree operations with two consumers (this
plugin and session restore), not layout-feature logic. Every layout chord,
ex-command and handler body lives in `layout-mode`. The acid test holds:
`Editor` gains generic pane-tree methods, no `do_layout_*`, and the host
`Action` enum gains nothing.

## 4. The data model

### 4.1 `LayoutSpec`

A layout describes one or more tabs. A tab is a tree. Splits are **n-ary**
in the spec because that is how people think about three columns, and are
lowered to the binary `PaneNode` when applied.

```rust
pub struct LayoutSpec {
	pub tabs: Vec<TabSpec>,
}

pub struct TabSpec {
	pub label: Option<String>,
	pub root: NodeSpec,
}

pub enum NodeSpec {
	Split { orientation: SplitOrientation, children: Vec<SizedNode> },
	Pane(PaneSpec),
}

pub struct SizedNode {
	pub size: Option<Size>,	// None: share what is left equally
	pub node: NodeSpec,
}

pub enum Size {
	Fraction(f32),	// of the parent, 0 < f < 1; files write it as "35%"
	Cells(u16),	// fixed columns (vertical split) or rows (horizontal)
}

pub struct PaneSpec {
	pub content: PaneContent,
	pub focus: bool,
}

pub enum PaneContent {
	/// An existing pane, kept with its cursor, scroll and history.
	/// Presets and undo use this; layout files cannot name one.
	Existing(PaneId),
	/// An open buffer, by id (snapshots) or by name (files).
	Buffer(BufferRef),
	/// A file, opened as `:e` opens it.
	File(PathBuf),
	/// An ex-command run with this pane focused: `terminal cargo watch`,
	/// `Tree`, `magit-status`. Whatever buffer it opens is the pane's.
	Command(String),
	/// A named buffer a mode owns, made and seeded if it is not there:
	/// `display-buffer`'s synthetic content, in a pane the layout chose.
	Synthetic(SyntheticBuffer),
	/// The scratch buffer.
	Empty,
}
```

`Command` is what keeps the feature free of buffer kinds. The plugin never
learns that a file tree or a terminal is special: any command that opens a
buffer can fill a pane, including plugin commands that do not exist yet.

`Synthetic` is the one way a mode puts its own view in a chosen pane. It
is `display-buffer`'s synthetic content, one struct (`SyntheticBuffer`)
shared by both, rather than a buffer the plugin makes first and names by
`Buffer`: making it first would show it somewhere, through placement,
before the layout put it where it belongs. It is the plugin's own buffer,
so a posted layout's synthetic pane needs no grant, as a posted
`display-buffer`'s does not.

**Across WIT** the tree is a flat node list with child indices, root first,
because WIT has no recursive types. The host validates it (indices in range,
no cycles, every node reached once) and refuses a malformed tree whole with a
reason, since there is no sensible partial reading of a broken shape.

### 4.2 Lowering n-ary to binary

`Split { children: [a, b, c] }` lowers to `split(a, split(b, c))` with the
ratios that give each child its size: sized children take theirs, the rest
share the remainder equally. A `Cells` size lowers to a pinned split (§5.3),
not to a ratio. Capture is the inverse: a chain of same-axis binary splits is
read back as one n-ary split, so capturing three columns writes three
children, not two levels of nesting.

### 4.3 The TOML file

```toml
# ~/.config/lattice/layouts/dev.toml
description = "Code in the middle, tests and a shell on the right"

[[tab]]
label = "code"

[tab.root]
split = "vertical"
children = [
	{ size = 30, command = "file-tree" },
	{ focus = true, file = "src/main.rs" },
	{ size = "35%", split = "horizontal", children = [
		{ command = "terminal cargo watch -x test" },
		{ buffer = "*compilation*" },
	] },
]
```

A one-tab layout may write `[root]` and drop `[[tab]]`. The file stem is the
name. Relative `file` paths resolve against the project root of the active
buffer, or the working directory when there is none; a project layout's paths
resolve against its own project.

TOML, not Zellij's KDL and not bincode: a layout is something the user wrote
or will edit, and TOML is the project's one declarative format (CLAUDE.md,
"one extension substrate"). Session files stay bincode because nobody edits
those (`session-persistence.md` §3); they hold the same `LayoutSpec` value.
The plugin parses its own files, as `lighthouse` parses its registry (the
`toml` crate with `parse` only).

### 4.4 Where layouts live

```text
~/.config/lattice/layouts/<name>.toml	# the user's
<project>/.lattice/layouts/<name>.toml	# the project's, wins on a name clash
~/.config/lattice/layouts/rules.toml	# placement rules (§8)
<project>/.lattice/layouts/rules.toml
```

`rules` is reserved and is not a layout name. The plugin reads both
directories when a command needs them, rather than watching them: a
handful of small files, read on an explicit command as `:e` reads one, so an
edited layout is current at the next `:layout` with no watcher, no cache and
nothing to go stale.

A name resolves to the project's file, then the user's, then a preset: the
most specific wins, so a file may take a preset's name (a `grid.toml` the
user prefers to the preset).

## 5. Host primitives

### 5.1 Apply

```rust
impl Editor {
	pub fn apply_layout(&mut self, spec: LayoutSpec, target: ApplyTarget) -> ApplyReport;
}

pub enum ApplyTarget { CurrentTab, NewTab }
```

**One publish.** The whole tree is built, every leaf's buffer assigned and
focus set before the next render state is published. No frame shows a
half-built layout. This is the UX reason the primitive exists rather than a
sequence of split effects.

**Nothing is closed.** A buffer that loses its pane stays open, hidden and
listed, dirty or not, as vim's `:only` leaves it. Applying a layout never
costs the user work.

**Leaves degrade one at a time.** A missing file, an unknown buffer name or a
failing command leaves that pane on the scratch buffer and adds a line to
the `ApplyReport`. The rest of the layout applies. The plugin echoes the
report once (`info!`: the user asked for this layout and is owed the reason
part of it did not come up).

**File leaves open as `:e` opens them**, on the editor actor, before the
layout is published. The actor is not the UI thread, so the renderer keeps
painting the old frame while the files are read, and the layout then appears
whole in one frame with every pane filled. An empty pane that fills in a
moment later would be the half-built layout this primitive exists to avoid.
The cost is the one `:e` already pays: while a large file is read the actor
does not take keystrokes. Opening files off the actor is a host primitive of
its own, wanted equally by `:e`, layouts and session restore, and is planned
as one mechanism for all three rather than as a layout feature (slice plan
LY.4b).

**`Command` leaves run in their own pane, in the same apply.** The apply
gives a `Command` pane an empty buffer and lists the command in
`ApplyReport::commands` with the pane's id. `Effect::ApplyLayout`, the way a
plugin or a command asks for a layout, then runs each one host-side with its
pane focused, inside `Editor::in_explicit_pane` so a placement rule for the
buffer it opens cannot move it, and puts focus back on the layout's pane. All
of it happens before the dispatch publishes, so a command pane shows its
buffer in the same frame as the rest.

This needs the command to finish on the host. Several buffer-opening
commands used to finish in the renderer peers after the host returned (`:e`'s
`OpenBuffer`, `:messages`, `:Tree`, `:help`), in whichever pane had focus by
then; that would have put every command pane's buffer in the layout's
focused pane. Those effects are host-applied instead (slice plan LY.4c),
which is also what lets a posted open land at all. The plugin cannot run the
commands itself: it never learns the ids of the panes the apply makes.

A command pane holds a command NAME and its arguments (`terminal cargo
watch`, `Tree`), not a whole `:` line: no range, and `!cmd` is
`shell-command cmd`. The name runs the command it names, as
`invoke-command`'s does, and a plugin's layout is checked against the
command gate by that name, pane by pane; one refused pane refuses the
layout. A line's own syntax choosing the command (a `g` read as `:global`)
would make that check decorative. Nesting is bounded: a command pane may
apply a layout of its own a few levels deep, no further.

A layout **posted** from the background (`post-effects`) is held tighter
than one answering a command: it must open a new tab, since it may not
rearrange the panes the user is working in; its file panes are held to the
plugin's `fs:read` grant; and a command pane refuses it.

Focus ends on the `focus` leaf (the first leaf when none is marked). An
`Empty` leaf, and any leaf whose content failed, gets a new unnamed empty
buffer, as vim's `:new` does.

**Zoom** is cleared on the target tab first; a layout is a statement about
what is on screen.

### 5.2 Equalize by span

`<C-w>=` gives each child of a split a share proportional to its **span**:
the panes it puts side by side along that split's cut. Splits of the same
orientation add their spans; a split of the other orientation spans as much
as its widest child. So `A | (B over C)` is two columns and A gets half, and
three columns still get thirds. Pinned splits (§5.3) keep their size. This
changes an existing chord's behaviour for mixed splits, toward vim's.

### 5.3 Pinned sizes

`Cells` needs the tree to hold more than a ratio. A split's size becomes
either a ratio or a fixed cell count for one named child:

```rust
pub enum SplitSize {
	Ratio(f32),
	Pinned { child: SplitChild, cells: u16 },	// SplitChild = First | Second
}
```

On a window resize a pinned child keeps its cells and the other child takes
the difference: vim's `winfixwidth` / `winfixheight`, Emacs's side windows.
`<C-w>>` and `<C-w><` on a pinned split change its cells. `<C-w>=` leaves it
alone, as vim does for `winfixwidth`. When the window is too small for the
pinned cells plus the other child's minimum, the pinned child shrinks; the pin
is a preference, never a reason to hide a pane.

Every renderer sizes a split through one function, `SplitSize::first_share
(total, cell)`, in whatever unit it lays out in. The TUI reads rectangles
from `compute_rects` in `lattice-core`, which calls it in cells. The GPUI
peer walks `PaneNode` itself (through `render_root`) to build its element
tree, and calls it in pixels, with the column width as the cell. A pinned
sidebar is therefore the same number of columns in the window as in the
terminal, and a test holds the two to it.

A pinned child in the middle of a layout split sits between flexible
siblings, and the binary tree has to put it inside one of them. Lowering
chooses the nesting that keeps the flexible children in proportion when the
window resizes: a pinned first child is split off against the rest, as any
first child is, and a pinned last child is split off first,
`split(split(a, b), c)`, so `a` and `b` share one ratio. A pin anywhere else
holds its cells, but the siblings on either side of it then give way
unevenly; a layout that wants that is rare enough not to shape the tree.

Capture reads a pinned split back as its pinned child in `Cells` and the
other child unsized. The other child is not merged into the split around
it, because its own children's shares are of what the pin leaves, not of
the whole.

### 5.4 Snapshot

```rust
impl Editor {
	pub fn layout_snapshot(&self) -> LayoutSnapshot;
}
```

Every tab's tree as a `LayoutSpec` whose leaves are `Existing(PaneId)`, plus
per pane: buffer id, name, path, major, whether it is active, and the tab's
size in cells. Capture, presets and history all start here.

**A plugin reads the published snapshot.** `layout.snapshot` is a sync import
answered from the render state the editor last published, not a round trip to
the editor: the pane tree sits behind `&mut Editor`, and a plugin call that
waited on the editor thread would make every preset a queue hop and a frame of
latency. The publish rebuilds the snapshot only when something it reads has
changed (a tab, any tree's shape or sizes, a buffer, a major mode, the screen
size), so a call is one atomic load. The answer is as of the last publish,
which is as of the last keystroke: what the user was looking at when they
typed the command that asked. It crosses as the flat node list
`apply-layout` takes, so a snapshot applies back unchanged.

**A layout from a snapshot applies only over the tab it read.** Within one
dispatch the snapshot can be behind: a mapping that splits and then runs
`:layout-next` reads the tab from before the split. A preset names the panes
it saw, and applying it over the current tab would drop the pane it never
saw. So each tab in a snapshot carries a version, its id and its tree's shape
stamp, and `apply-layout` takes an optional `if-unchanged` version. A layout
that carries one is refused whole, with a message, when the current tab no
longer matches, and nothing moves. It is optimistic concurrency rather than a
fresher snapshot: making the snapshot current mid-dispatch would mean
publishing from inside it, and the refusal costs the user one more try in a
case that is already rare. The same guard covers a layout posted from the
background after the user has moved on.

### 5.5 `layout-changed`

Fired when a tab's tree changes shape or a size changes, or when its panes
show other buffers, coalesced to one per dispatch. The buffers count because
a pane closed since an arrangement comes back holding the buffer it showed
(§9), and only an event that follows what it showed can know that. Not fired
for scroll, for focus moving between panes or for zoom, which leaves the
tree as it is. Its consumer is layout history (§9). The
payload is the tab's stable `TabId`, which outlives the tabs before it
closing, as an index would not. A tab that opens is announced once, so a
history can start from its first arrangement: its tree carries no stamp, so
it is found by its absence from the last snapshot. It is published after the render state it describes is stored, so a handler that
reads `layout.snapshot` on hearing it, on its own task and possibly before
the publish returns, finds the new arrangement there and not the one
before.

How it stays off the keystroke's cost: every `PaneTree` mutation that changes
shape or a size stamps the tree from one process-wide counter
(`pane::shape_clock`), and installing an applied layout stamps the new tree.
The host's real render-state publish, which runs once per outermost dispatch,
compares the counter with the reading it took last time. Equal (nearly
every keystroke) costs one atomic load; moved, it publishes for each tab
whose tree carries a later stamp, once. What the panes show is read from
the snapshot: it is rebuilt only when what it reads moved (a pane's buffer
among it), so a pointer compare says nothing did, and only a rebuilt one has
its panes compared with the last, O(panes). The event is conservative: a change undone in
the same dispatch (a split made for a file that then failed to open, and
closed again) still reports, so a consumer that keeps snapshots skips one
equal to the last.

## 6. Presets

A preset is a function from the current tab's panes to a `LayoutSpec` of
`Existing` leaves, so re-tiling keeps every pane's cursor, scroll and
history. The plugin computes it from a snapshot and applies it.

| Preset | Shape | tmux name |
|---|---|---|
| `even-horizontal` | all side by side | `even-horizontal` |
| `even-vertical` | all stacked | `even-vertical` |
| `main-left` | active pane left at `layout.main-size`, the rest stacked right | `main-vertical` |
| `main-top` | active pane on top, the rest side by side below | `main-horizontal` |
| `grid` | rows and columns, as square as the count allows | `tiled` |

The `main-*` names say where the main pane is rather than copying tmux's,
because tmux's `main-vertical` puts the main pane on the left and reads as the
opposite to everyone who has not learnt it. `grid` fills columns before rows,
where tmux's `tiled` fills rows first: a screen is wider than it is tall, so
two panes side by side are each a better shape than two stacked.

## 7. Commands, keys and options

All owned by `layout-mode`, a minor the plugin declares, active in every
buffer (`universal`): the panes are arranged from whichever pane has focus, a
file tree's or a help page's as much as a document's. Ex-commands
are dashed and namespaced (CLAUDE.md, ex-command naming).

| Command | Does |
|---|---|
| `:layout` | picker over presets, user layouts and project layouts, with their descriptions |
| `:layout <name>` | apply to the current tab |
| `:layout-tab <name>` | apply in new tabs |
| `:layout-next` / `:layout-prev` | cycle `layout.cycle` on the current tab |
| `:layout-save <name>` | capture the current tab and write `~/.config/lattice/layouts/<name>.toml` |
| `:layout-save-project <name>` | the same, into the project's `.lattice/layouts/` |
| `:layout-delete <name>` | delete a saved layout, after a confirm |
| `:layout-undo` / `:layout-redo` | walk layout history (§9) |
| `:layout-rules` | the rules in force, in order, with the file each came from |

`<C-w><Space>` runs `:layout-next`, after tmux's `prefix Space`. It sits at
`MinorMode(layout-mode)`, never at `Builtin`. Undo and redo stay
command-only until a key is chosen against the `<C-w>` table.

| Option | Default | Meaning |
|---|---|---|
| `layout.main-size` | `60%` | the main pane's share in `main-*` presets |
| `layout.cycle` | the five presets | what `:layout-next` walks, presets and saved layouts by name |
| `layout.history-size` | `50` | layout history depth, per tab |

Capture writes `file` for a file buffer (relative to the project when it is
in it, so the file travels with the repository), `command` for a pane still
holding a project's command, and `buffer` for any other named buffer; a
pane with none of these, or a name with a control character in it, is saved
empty and the echo says which. Sizes are written only where they differ:
equal shares are left out, cells stay cells, and the last share of a split
is left for the rest. A synthetic buffer that is gone when the layout is
applied again leaves an empty pane; recreating it is deferred (§11).

`:layout-save` and `:layout-delete` do the deciding on the keystroke and the
disk work off it. The command checks the name, captures the tab and composes
what it will say; it hands the write (or the delete) to the plugin's own
event handler with `host-services.defer`, and returns. The handler makes the
directory, writes the file and posts the echo. A file write on a slow disk
can outrun the grammar seam's wall-clock budget, and a trap there would
quarantine the plugin; it would also hold the key while it ran. `defer` is
addressed to the plugin, so no other plugin can ask this handler to write or
delete (plugin-host.md §6).

`:layout-delete` deletes the file `:layout <name>` would use, after a
confirm naming it, and says what wins the name next: the user's file of the
same name, once a project's is gone. The confirm's `y` runs
`layout-delete-file <path>`, which deletes only a path that is one of the
layout files the tab can see, so naming it directly reaches nothing else.

## 8. Placement

**One mechanism decides where every buffer goes when the host picks the
pane.** Three things used to answer that question (§2): `DisplayTarget` on
`Effect::DisplayBuffer`, the ten `BufferDisplayCategory` options, and the
active-pane default, in three vocabularies and through two functions. A
rule for help placement written against the first would have done nothing,
because help never reached it. This feature replaced all three with one placement
type, one entry point and one rule table. Nothing else in the host decides
placement.

### 8.1 One vocabulary

`DisplayTarget`, `BufferDisplayPreference` and `BufferDisplay` merged into one
`lattice-core` type:

```rust
pub enum Placement {
	ActivePane,
	Split { orientation: SplitOrientation },	// beside the active pane, as <C-w>s / <C-w>v
	Side { edge: Edge, size: Option<Size> },	// at an edge of the whole tab
	Tab,
	Popup(PopupPlacement),	// focused overlay, centred or at the cursor
	Floating(PopupPlacement),	// overlay that leaves focus in the document
}
```

The rule TOML and the WIT spell it the same way, less the two overlays: only
the host's own default rules use `Popup` and `Floating`. So a user's rule can
move help or hover into a pane, and cannot choose between a centred and a
floating popup, which the removed `*.display` options could (§8.4).
`Side` is new: it is what keeps a side pane at the tab's edge however the
middle is split, which `Split` cannot.

### 8.2 One entry point

Every host-chosen open goes through one function, which replaced
`Editor::display_elsewhere` and the category-driven `Editor::display_buffer`
(today's `display_buffer` is a shorthand that calls it):

```rust
impl Editor {
	pub fn display(&mut self, request: DisplayRequest) -> Vec<RendererSignal>;
}

pub struct DisplayRequest {
	pub content: Displayed,	// file, synthetic or existing buffer, or help content
	pub source: DisplaySource,	// what kind of output this is, for matching
	pub fallback: Placement,	// what the producer would choose itself
	pub focus: bool,
}
```

Resolution, in order: the first matching rule picks the placement, else
`fallback` does. A buffer going to the active pane is shown there, as `:b`
shows it, even if another pane has it too: that is where every `ActivePane`
open in §8.5 landed before rules existed, so with no rule nothing moves.
Going anywhere else, a pane already showing the buffer (any tab) is left as
it is, and focused if the request or its rule asks for focus; else a `reuse`
rule's last pane takes it, while that pane is still in the tab; else, for a
buffer with no file, a non-active pane of this tab whose buffer has the same
major, so repeated output replaces itself (not a terminal, a running process
the user would lose sight of); else a new pane or tab is made. The order is
one function, so it cannot drift between callers.

An open the user aimed at a pane runs pinned to it
(`Editor::in_explicit_pane`): every display it makes lands in the active
pane, unruled. A picker's `<C-v>` readies a split and then runs the result's
open there (`Effect::InTarget`); `:tabterminal` makes a tab and then spawns;
a layout's command pane focuses its pane and then runs its command. A rule
moving that buffer would leave the pane the user asked for empty.

A buffer is always shown in a pane. A rule that would put one in an overlay
(written for help content, say, and matching wider than meant) is passed
over and the next step applies, rather than the buffer being dropped or the
rule partly obeyed.

**`source`** is the request's identity, a string id. The host's are
`help.topic`, `help.describe`, `help.apropos`, `help.list`, `lsp.status`,
`hover`, `signature`, `diagnostics.line` (`gl`) and `picker.result`, kept as
ids because nothing else tells them apart. Help, describe and apropos content
shows as an overlay, not a named buffer with its own major, so matching on
`major` or `name` cannot see them. Signature help and `gl` used to share
hover's category, so one setting moved all three; each has its own id now. A
plugin's display requests carry their own ids (`org.export`); one that names
none is `plugin`. `source` is data, not a closed enum, so adding one is not
a host change. Nothing stops a plugin from naming a host id such as
`terminal`, and that is accepted: a source chooses only where a buffer the
plugin may already show goes, so borrowing one gains a plugin a placement,
never content or authority. Namespacing plugin ids would cost every rule a
prefix to guard against that.

A request's content is a buffer (a file or a named synthetic buffer) or help
content, which has no buffer until it is shown. Help placed in a pane takes
focus there, as `:help` in vim does; in a popup it takes focus, floating it
leaves it. A help rule's `focus` and `reuse` are not read. A buffer's focus is
the request's, or its rule's.

### 8.3 Rules

```toml
# ~/.config/lattice/layouts/rules.toml
[[rule]]
major = "file-tree-mode"
place = "side"
edge = "left"
size = 30
reuse = true

[[rule]]
source = "help.describe"
place = "split"
orientation = "vertical"

[[rule]]
name = "*compilation*"
place = "side"
edge = "bottom"
size = "30%"
focus = false

[[rule]]
path = "**/*_test.go"
place = "split"
orientation = "vertical"
```

**Match** on any of `source`, `major` (mode id), `name` (buffer-name glob),
`path` (path glob); all given must match. A path glob reads as a
`.gitignore` line: with no `/` it matches a file name anywhere (`*_test.go`),
a leading `/` anchors it at the root, and otherwise it matches the path's
trailing components (`src/*.rs`); `*` stays in one directory and `**` crosses
them. A set published again keeps its place in its tier, and the host's own
set cannot be withdrawn. **Action:** a `Placement`; `size`
as in §4.1, a `Cells` size pinned; `reuse` (show it in the pane this rule last
placed, so repeated opens do not stack panes); `focus`, overriding the
request's.

**Matched natively, never by calling a plugin.** The layout plugin parses the
files and hands the host the list (`set-placement-rules`); the host holds it
and matches on the open path. No WASM call happens when a buffer opens. A rule
set is keyed by its publisher and goes when that publisher unloads. `init.rs`
publishes through the same call.

`set-placement-rules` is an `effect`, not an import: the editor owns the rule
table, so publishing is an effect it applies in order with the plugin's other
effects, and no lock is shared with a plugin task. The host stamps the
publisher with the plugin's own id, so a plugin can neither replace another's
set nor leave one behind; `init.rs`'s set goes in the `init.rs` tier whatever
tier it names. A set with a rule that does not compile is refused whole, with
the rule's position, and the set before it stays in force. On unload the
loader withdraws the set through the same ordered path a posted effect takes,
so a plugin reloaded at once publishes after its old set is gone. The withdraw
also closes the unloaded instance's posting, under the lock every post sends
under, so a call still running when the plugin unloads cannot publish the set
again after it. A plugin that fails part-way through loading has its set
withdrawn the same way, since no unload will ever find it.

**Order.** Project rules, then the user's, then `init.rs`'s, then the host's
defaults; the first match wins. A project's rules only place buffers, so there
is nothing to refuse (§10).

**A project's rules are its own.** A project set is published for the
project's root (`rule-tier::project(root)`) and consulted only for an open
in that project: a file under the root, or, for an open with no file (a
synthetic buffer, help, a picker's result), while the active buffer is in
it. Each root's set is separate, so with two repositories open, each tab's
opens follow its own repository's `rules.toml`, and publishing one
project's set leaves the others in force. One project set for the whole
editor would have needed republishing whenever focus crossed into another
repository, which no event announces, and until then the last repository's
rules would place buffers in the next.

The host finds an open's project with the project resolver, by marker; a
working directory with no marker is not a project and has no rules. It asks
only while some project's rules are in force, so an editor without them
pays nothing on an open. The resolver caches a project it found, so a
later open in that project costs a directory check and a lookup; a file in
no project is not cached, so each open of one walks its parents for
markers again. That walk runs where the open does, on the editor actor,
and only on an open, never on a keystroke. A set whose project is not the
open's is skipped by its root before any of its rules is tried.

### 8.4 Defaults are rules

The host seeds the rule table, as its lowest-priority publisher, with
the defaults the categories had: help, describe, apropos, listings and
`:lsp-status` a focused centred popup; hover, signature help and `gl` a
floating popup at the cursor; a picker's result the active pane. Out of the
box nothing moves. The rules are the defaults, not a copy of them: a help
request's own fallback (a centred popup) is only reached by a source the host
has no rule for.

**The ten `*.display` options are gone** (`lsp.status.display`,
`lsp.log.display`, `messages.display`, `help.topic.display`,
`help.describe.display`, `help.apropos.display`, `help.list.display`,
`hover.display`, `signature.display`, `picker.result.display`). Keeping them
as a layer beneath rules would leave two ways to say one thing, and the
second is where a user's setting would silently lose to a rule they forgot.
The names are plain unknown options now, with no list of old names to
maintain. Three of them were already dead: `:lsp-log` and `:messages` opened
in the current pane whatever their option said, and signature help read
hover's.

The cost, named: configuring help placement now takes a rule in
`rules.toml` (read by the bundled `layout` plugin, which is on by default) or
in `init.rs`, where today it takes one `:set`. With the plugin off the host's
defaults still apply; only customising them needs a publisher.
Also given up: choosing the kind of popup. The options could make hover a
focused popup, or help a floating one; a rule names panes and tabs only (§8.1).
Offering it means adding the overlays to the rule file and to the WIT
`placement`, which plugins' display requests share.
`picker.display` stays: it places the picker's own overlay, which is not a
buffer and not part of this question.

### 8.5 Which opens are host-chosen

An open is host-chosen when the producer does not name a pane, and only those
reach `display`. Explicit opens never consult rules: the user said where.
Emacs draws the same line (`switch-to-buffer` ignores `display-buffer-alist`
unless `switch-to-buffer-obey-display-actions` is set).

Every path that puts a buffer in a pane is on one side of the line, and each
row is pinned by a test in `crates/lattice-host/tests/open_path_audit.rs`
(host-chosen: unchanged with no rule, moved by a matching one; explicit: not
moved by a rule that matches it), so a new open path has to choose.

| Open | Side | Source | With no rule |
|---|---|---|---|
| `Effect::DisplayBuffer` (llm chat, a plugin's output) | host-chosen | the producer's (`llm.chat`, `llm.inspect`, `plugin`) | its fallback, often a split |
| Help, describe, apropos, listings, `:lsp-status` | host-chosen | `help.*`, `lsp.status` | focused centred popup |
| Hover, signature help, `gl` | host-chosen | `hover`, `signature`, `diagnostics.line` | floating at the cursor |
| `Effect::OpenSyntheticBuffer` / `OpenSyntheticBufferAt` (magit, `*plugins*`, a plugin's buffers) | host-chosen | `command` | active pane |
| `:messages` | host-chosen | `messages` | active pane |
| `:lsp-log`, `:lsp-trace-log` | host-chosen | `lsp.log`, `lsp.trace-log` | active pane |
| `:ai-log` | host-chosen | `ai.log` | active pane |
| `:compile`, `:recompile`, `:!cmd` | host-chosen | `compilation`, `shell-command` | active pane |
| `:Tree` | host-chosen | `file-tree` | active pane |
| `:terminal` | host-chosen | `terminal` | active pane |
| Picker `<CR>` | host-chosen | `picker.result` | active pane |
| `:e`, `:new`, `:tabnew <file>` | explicit | | |
| `:b`, `:bn`, `:bp` | explicit | | |
| `gf`, `gF`, `<C-w>f` | explicit | | |
| Jumps: `<C-o>`, `gd`, a location `<CR>`, `:cc` | explicit | | |
| Picker `<C-s>` / `<C-v>` / `<C-t>` (`Effect::InTarget`) | explicit, pinned | | |
| `:tabterminal` | explicit, pinned | | |
| `:Oil`, `-` | explicit | | |
| `:dashboard` | explicit | | |

Picker `<CR>` is host-chosen through its own rule, matched on the source
alone. The rule readies the pane, a split, an edge or a tab, and the result's
own effect then opens the file, buffer or location in it, so the rule does
not see the result's path or major. `:Oil` and `-` edit a directory in place,
as `:e` on a directory does, and `-` walks up in the same pane. `:dashboard`
is the start screen, and its centring and caret are set up for the pane it
opens in.

## 9. Layout history

The plugin keeps a ring of snapshots per tab, pushing one on each
`layout-changed`; the one before an apply is always the last one heard, so
nothing is pushed before an apply. `:layout-undo` applies the previous one,
whose leaves are `Existing` panes, so undo restores shapes and sizes without
touching any pane's content. A pane closed since then comes back holding the
buffer it showed last, if that buffer is still open; otherwise it is left
out, its split closing up around it. One ring per tab, as `winner-mode`
keeps one per frame.

The ring lives in the plugin's events instance, the only one that hears
`layout-changed`; the command defers the walk to it. That instance can only
post, and a posted layout may not rearrange the current tab (§10), so a
deferral made from a command carries the command's authority, for one post:
the walk may lay out the current tab, under `if-unchanged`, so a tab the
user changed between the command and the post is refused rather than
rearranged. The host marks the deferral (its `asked` flag is host-internal;
the guest sees only its payload), and only the plugin can defer to itself, so
the authority cannot be borrowed. Only the tab in front is walked, since a
layout lands there. A refused walk never lands, so the ring checks that the
next change is its walk's (the tree it applied: the same splits, each kept
pane where it put it) before taking it as one, and otherwise puts its stacks
back; a walk made from the tab as it still is, found at the next command,
never landed either and is forgotten. A pane a walk brings back has a new
id, and every arrangement the ring holds learns it, so the next walk keeps
that pane rather than closing it and making another. A step that would
change nothing (its only differences were panes since closed with their
buffers) is skipped.

Rejected: the plugin store as the channel between the two instances (a disk
write per split or resize, and a ring whose tab ids are stale after a
restart), and a ring kept by the host (half the feature in the host).

## 10. Trust

A project's `.lattice/` can arrive in a cloned repository, so its files are
untrusted (the loader's `PROJECT_REFUSED_TABLES` and the LLM trust table are
the precedents). A project layout's `command` panes could run programs. So:

**A project layout's command panes start suspended.** The pane shows the
command and `<CR>` runs it in place, which is Zellij's `start_suspended`. The
pane holds a synthetic buffer the `layout` plugin owns (major
`layout-pending-mode`, which implies `read-only-mode`), made through the
layout's `synthetic` pane content so it lands in the pane the layout chose.
The user's own layouts run their commands at once.

`<CR>` hands the tab back as `layout.snapshot` has it, every pane an
`existing` one, with the held pane's content now its `command`, under
`if-unchanged`: the host runs it in that pane as it runs any layout's
command, through the same command gate, and nothing else moves. What runs
is the command the plugin recorded when it applied the layout, never the
buffer's text, and only from a buffer in `layout-pending-mode` whose text
is still exactly what the plugin seeded. A buffer's name is not enough: a
buffer of that name made by something else first would be reused, with its
own text, so the text check is what keeps "what the user read" and "what
runs" the same. To make the text say all of it, a command may not hold a
control character (a newline would push the rest below the pane), it is
held as its words one space apart (a command splits on whitespace when it
runs, so this changes nothing that runs, and a run of spaces cannot push
part of it off the side), and it is shown wrapped at 60 columns.
`file`, `buffer` and `empty` panes, and every rule, apply from a project
without asking, because none of them runs anything.

**What a command pane may run** is what the plugin's command gate allows
(`plugin-host.md`, command gate), checked under the name as the host resolves
it, aliases included, so a layout file's `terminal` or `Tree` is checked as
the command that runs. The viewers (`Tree`, `oil`, `messages`, `help`, the
logs) are open to every plugin: each opens a buffer a plugin can already ask
for. `terminal` is open bare, the user's own shell; `terminal <cmd>` runs a
program and takes `proc:spawn`, which the `layout` plugin declares, because
running the user's watcher beside the code is what a layout is for.

**Reading the project's directory** needs a grant the manifest cannot express
today. Templated grants name a plugin option (`fs:read:{org.directory|~/org}`);
a project root is not an option. This design adds one reserved template,
`{project}`, resolved per call against the root of the project the path is
in. The plugin declares `fs:read:{project}/.lattice/layouts` and
`fs:write:{project}/.lattice/layouts`, the second for
`:layout-save-project`. It reaches no other part of a project. `:plugins`
shows it expanded like every other grant. Nothing auto-applies a project
layout (§11), so reading one is never a side effect of opening a project.

**The user's layouts directory** is `<config>/layouts`, beside
`lattice.toml` wherever `$XDG_CONFIG_HOME` puts it, so a literal
`~/.config/lattice/layouts` grant would be wrong for some users. A second
reserved template, `{config}`, names it: `fs:read:{config}/layouts` and
`fs:write:{config}/layouts`. The guest finds the path with
`host-services.config-dir`.

**A saved command is a held command only where it was.** `:layout-save-project`
keeps a held pane's command, since the project's layouts hold it again.
`:layout-save` does not: a user layout runs its commands straight away, so
saving one there would make a command from a cloned repository, never run,
one of the user's own. It is saved empty, with a warning.

## 11. Deferred, and why

- **Applying a project's layout when the project opens.** tmuxinator's
  model. Session restore brings back the last arrangement, which covers
  "put me back where I was"; revisit if people ask for "always start this
  project like this".
- **Recreating a synthetic buffer from a capture.** Needs each synthetic
  buffer to carry the invocation that produced it, a host-wide change that
  session restore would also use. Revisit with session persistence.
- **Mode-declared default placement.** A mode saying "my buffers open on the
  left". Rules matching `major` already express it, from the user's side.

## 12. Rejected alternatives

- **Layouts as a sequence of existing split effects.** No ratios, sizes
  wrong, result depends on focus, and capture and re-tile are impossible
  without reading the tree. The UX court rules it out before the goals do.
- **The whole feature native, no plugin.** Least code, but the most plainly
  user-extensible part of the editor would be host code, and the plugin API
  would never learn to read or build a pane tree. Paramount goal #2.
- **Rules applied by the plugin after a buffer opens.** The buffer is drawn
  in the wrong pane for a frame, then moves. UX veto.
- **A plugin call on every open to choose the pane.** Most expressive, but a
  WASM round trip and fuel on every open, and an unclear order between
  plugins. Data matched natively covers every rule there is a use for.
- **Docks.** `design.md` §2 lists a fixed dock layout as a non-goal. Pinned
  sizes plus side rules give dock behaviour on ordinary panes.
- **Category options kept as a layer beneath rules.** Would let help
  placement stay a one-line `:set`, but leaves two ways to say one thing, and
  a user's option silently losing to a forgotten rule. Dhruva's call
  (2026-12-23): one mechanism (§8.4).
- **Rules only for `DisplayTarget` opens, category options untouched.** A
  rule for help would do nothing. Two systems answering one question.
- **Matching help by major or name instead of keeping `source`.** Help,
  describe and apropos are overlays, not named buffers with their own majors;
  nothing but the request's identity tells them apart.
- **A separate `lattice-layout` crate.** Groups the feature's files and
  carves out no dependency surface; heuristic #6.

## 13. Paramount-goal alignment

**UX (higher court).** One frame per apply, no flicker, nothing closed, a
pinned side pane that keeps its width on resize, and failures that cost one
pane rather than the layout.

**#1 Performance.** Nothing on the keystroke path. Apply is a user action;
rule matching is a native scan of a short list on open; `layout-changed` is
coalesced per dispatch. Benches: apply of a 12-pane, 3-tab layout, and rule
matching against 50 rules.

**#2 Extensibility.** The whole user-facing feature is a plugin on the
canonical WIT, so a third-party layout plugin has the same reach. Layouts and
rules are data anyone can write.

**#3 Vim modal editing.** `<C-w>=` gains vim's equalise and `winfixwidth`
semantics; every command is in the unified registry.

**Cost, named.** Ten options are retired, so a user config setting one gets a
refusal naming the replacement rule, and help placement moves from `:set` to
a rule. Plugins posting `display-buffer` move to `placement` in the same
plugin-API version.

**#4 Asynchronicity.** File panes fill in off-thread through the inbound bus;
the editor is usable while they land.

## 14. Testing

- **Lowering and capture round-trip:** n-ary spec → tree → capture gives the
  same spec; nested same-axis chains capture as one split.
- **WIT tree validation:** out-of-range index, a cycle and an unreached node
  are each refused with a reason.
- **Equalize:** three and four columns equalise to equal shares; a pinned
  split keeps its cells.
- **Pinned on resize:** a 30-cell side pane stays 30 cells across window
  resizes, in both renderers, and shrinks rather than hiding the other pane
  when the window is too small.
- **One publish:** no published render state between the start and end of an
  apply shows a partial tree.
- **Nothing closed:** a dirty buffer pushed out of view stays listed and
  dirty.
- **Degradation:** an unknown buffer and an unknown pane each leave their own
  pane empty, the rest applies, the report names both.
- **Command panes, tested the way they fail:** the apply hands each command
  back with its pane and runs none of them; once they are run, the pane holds
  what its command opened and no other pane changed.
- **Existing panes keep state:** a preset re-tile keeps every pane's cursor,
  scroll and pane-buffer history.
- **One mechanism:** with no user rules, every one of the ten sources lands
  exactly where it does today (one test per source, written before the
  migration and kept green through it); `display_elsewhere` and
  `display_buffer` are gone; a grep for `BufferDisplayPreference` and
  `DisplayTarget` finds nothing.
- **Retired options:** setting each of the ten is refused with a message
  naming its rule; nothing is silently ignored.
- **Rules:** each match field (`source` included) and each `Placement`;
  explicit opens are never redirected (one test per open path in the audit
  table); first match wins across project, user, `init.rs` and host
  defaults; rules go when their publisher unloads.
- **Trust:** a project layout's command pane is suspended and runs on `<CR>`;
  a user layout's runs at once; `{project}` grants reach only
  `.lattice/layouts`.
- **History:** undo after a preset restores shape and sizes exactly.

## 15. Cross-references

- `design.md` §5.9 — everything is a buffer; §5.9.3 tabs; §14 risks and §15
  open question 14, which this answers.
- [`session-persistence.md`](session-persistence.md) — the second consumer of
  `LayoutSpec`, apply and snapshot.
- [`pane-groups.md`](pane-groups.md), [`pane-zoom.md`](pane-zoom.md),
  [`pane-buffer-history.md`](pane-buffer-history.md) — what a layout
  arranges.
- [`plugin-manifest.md`](plugin-manifest.md) §2 — templated grants, which
  `{project}` extends.
- [`boot-composition.md`](boot-composition.md) §3 — `SubsystemBoot::inbound`.
- [`slice-plans/layout.md`](../operations/slice-plans/layout.md) — sequencing.
