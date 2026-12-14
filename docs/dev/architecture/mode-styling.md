# Mode styling

How a mode styles text it does not own the grammar for: the turn labels in a
chat transcript, the borders and header of a pipe table. Sequencing lives in
the slice plan,
[`../operations/slice-plans/archive/mode-styling.md`](../operations/slice-plans/archive/mode-styling.md).

## 1. The problem

Three things colour a buffer's text today, and none of them fits a mode that
recognises structure the grammar does not:

- **The grammar** knows markdown, not that `you:` opens a turn. It also does
  not know a table is a `table-mode` table, the one `<Tab>` edits.
- **`ExtraHighlights`** carries static spans a subsystem computed for the whole
  buffer and pushed in. The spans arrive later than the text and can be one
  edit behind, which is fine for generated buffers (help, magit) and wrong for
  a file the user is typing in.
- **Range highlights** (`RangeHighlightSource`) are always in step with the
  text, but paint a background only and only in the active pane. They are
  cursor-adjacent overlays (snippet placeholders), not content styling. A chat
  in the split you are not typing in would lose its labels.

## 2. The seam: a style source

A mode registers a **style source** for a buffer while it is active. The cells
worker asks each source for the styles of the lines it is building, from the
same snapshot it builds the text from:

```rust
pub trait StyleSource: Send + Sync + Debug {
	/// Moves when the styles change for a reason other than the text.
	fn version(&self) -> u64 { 0 }
	/// The styles of `lines`, read from `snapshot`.
	fn styles(&self, snapshot: &DocumentSnapshot, lines: Range<u32>) -> Vec<LineStyle>;
}

pub struct LineStyle {
	pub line: u32,
	/// Byte ranges and the theme element each one takes.
	pub spans: Vec<(Range<u32>, ElementId)>,
	/// A full-width background for the row, from the element's `bg`.
	pub row: Option<ElementId>,
}
```

The registry is a service (`StyleSourcesHandle`) keyed by buffer and owner
mode. A source registers from `on_activate`, and its registration lives in the
mode's Guard, so the source goes when the mode does. This is the
`FieldSource` shape, which already reaches the worker the same way.

### What it guarantees

- **In step with the text.** The source reads the snapshot the row is built
  from, so a style is never applied to an offset from an older text. A source
  whose styles depend on other state (the transcript's turn list) exposes it
  through `version()`, which joins the matrix's syntax axis. It must also
  validate against the text it is given: a turn label is styled only if the
  line at a recorded turn start reads as that label.
- **Every pane, both renderers.** The spans become runs with
  `Style::Element(id)`, and the row tint becomes a field of `DisplayLine`. TUI
  and GPUI already paint from that matrix, so parity is structural: neither
  renderer has a merge point to forget.
- **O(viewport), off the UI thread.** The worker asks only for the lines it
  builds: the window, chunked as it already is. A source that needs context
  outside the window (a table whose header row is above it) looks for it
  itself, with a cap.
- **Theme-driven.** Styles are `ElementId`s, resolved like any other element,
  and every theme gets them from palette-derived defaults.

### Precedence

Style sources sit over the grammar, the language-server tokens and
`ExtraHighlights`: a mode that claims a range has the more specific view of it.
A form's field spans sit over the style sources, since a field's state (a
toggle on or off) is what the user acts on. Sources should style only what they
own (a table's `|` and rule rows, a turn's label), so the overlap is the
exception. The row tint sits under a diff tint and over the code-block tint, for
the same reason: the more specific owner wins.

### Edits

The incremental rebuild reuses unchanged rows verbatim. A style source can
restyle a line the edit did not touch: typing a table's rule row makes the row
above it a header. So a buffer with a style source takes the full windowed
rebuild, as a buffer with `ExtraHighlights` already does.

That rebuild is O(window) on the worker, and it does not change the keystroke
contract. The actor's synchronous edit path still rebuilds only the edited
line, and every other row is identical data, so it paints identical pixels.
The bench measures the cost. A per-line comparison that reuses rows whose
styles did not change is the refinement if it shows up.

### Rejected

- **Extending range highlights to foreground.** They are built for the active
  pane's cursor-adjacent state and are read on every publish with the whole
  document. Content styling there would be stale in other panes, and O(file)
  for a source that has to scan.
- **Recomputing `ExtraHighlights` on every edit.** That spends the whole
  buffer on each keystroke, and the result still arrives later than the text.
- **Virtual-row turn headers.** They come from a separate asynchronous
  provider. A new turn's header would arrive a frame after its text and push
  the prompt down, and copying the transcript would drop who said what.

## 3. Plugins

`Mode::decorations()` is the stub reserved for plugin decorations. A WIT
`style-source` would answer `styles` across the boundary. It is not part of
this work: the guest call would sit on the worker's build path, and it needs
its own budget.

## 4. Chat turn labels

The transcript projection (`conversation/projection.rs`) records each turn's
label line. The shared transcript binding registers a source for the buffer,
so both `llm-chat-mode` and `ai-conversation-mode` get it. Four elements:

| Element | Default |
|---|---|
| `chat.turn.user` | label text: the palette's accent, bold |
| `chat.turn.assistant` | label text: a second accent, bold |
| `chat.turn.user.band` | label row background: a subtle tint |
| `chat.turn.assistant.band` | label row background: a subtle tint |

The label stays real text, so yanking a transcript keeps who said what and
search finds `you:`. The band makes the turns scannable without moving
anything. Per-turn metadata (model, time, tokens) is not recorded yet, and
would be an end-of-line note when it is.

## 5. Turn navigation

`]]` / `[[` jump between turns. Both chat majors want them, so they go on one
shared minor that both imply. Copying the chords into each major is what the
minor-mode rule forbids.

## 6. Tables

`table-mode` registers a source while it is active and `table.highlight` is on
(the default). A table is the run of lines starting with `|`, the same
definition the editing chords use. The source styles:

| Element | What |
|---|---|
| `table.border` | the pipes, muted |
| `table.rule` | the rule row (`|---|:--:|`), muted |
| `table.align` | the alignment colons in the rule row |
| `table.header` | the first row's cells when a rule row follows it, bold |

Lines inside a fenced code block are not tables, in a buffer whose syntax
reports fences. Where `table-mode` runs is decided by its policy (markdown and
org) and by the modes that imply it (the chats). `:table-mode` turns it on
anywhere else.
