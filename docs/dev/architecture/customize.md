---
title: Customize
related: [config, options, customize, set, describe-option, lattice.toml, oil]
---

# Customize — a group of options as a buffer you edit and write

Slice plan: [`customize.md`](../operations/slice-plans/archive/customize.md).
Implements design §5.12.7 and [`mode-architecture.md`](mode-architecture.md)
§6.7, and replaces their sketch where the two differ (§9 below). Builds on
[`typed-configuration.md`](typed-configuration.md), which gives every option the
schema this page edits against.

## 1. What it is for

`:set` changes one option whose name you already know. `:customize <name>`
shows a **related set** — a group (`window`, `lsp`, a plugin's namespace) or the
options one mode contributes — with each option's value, default, doc and where
the value came from, and lets you change any of them in place.

Three things a user gets that `:set` does not give them:

- **Discovery.** The options of a group, with their docs, in one place.
- **Context per value.** The default, the source (default, `lattice.toml`, a
  `:set` this session, a mode), the allowed values, and for an option read only
  at startup, the value in effect beside the one the next start reads.
- **Keeping a change.** `:set` lasts the session. Customize can write what you
  changed to `lattice.toml`, which is the only way a startup-only option
  (`ui.window.decorations`) can be changed from inside the editor at all.

## 2. The model: the buffer is the form, `:w` applies it

`:customize <name>` opens `*customize:<name>*`, whose text is **valid
`lattice.toml`**: one `key = value` line per option, followed by comments that
carry what is not editable. Its major is `toml-mode`, because TOML is what it
holds (major = content type); `customize-mode` is the minor that makes it a
view, and owns everything below.

```toml
# customize :: window — GPUI window options: OS chrome and start state.
# Edit values, then :w to apply them to this session.
# :customize-save writes the ones you changed to lattice.toml.

ui.window.decorations = "none"
# OS window chrome: full | none | transparent.
# default full · from lattice.toml · read once, at startup (in effect: full)

ui.window.start-maximized = false
# Open the window maximized.
# default false · default
```

**The value comes first, its comments after**, as in Emacs's customize
buffers. Each option is one fold, from its value line over its comments, so
`<Tab>` on the line the cursor is on hides the doc and leaves the value, and
`<S-Tab>` turns the view into the group's values alone. With the comments
above, a fold could not start on the value without hiding it, and `<Tab>`
would need a handler of its own to find the fold above the cursor. A fold's
identity is its option's name, so it keeps its state across a re-render.

You edit it the way you edit anything: `ci"`, `cw`, `.`, macros, `:s`. Nothing
applies until **`:w`**, which:

1. parses the buffer as TOML (a syntax error is a diagnostic at its line; no
   option changes);
2. takes every key whose value differs from what the option holds now;
3. checks each against its option — the same parse and schema check `:set` runs
   — **before applying any**;
4. if one fails, applies **none**: each failure is a diagnostic on its line and
   the buffer stays modified, so a group never ends half-applied;
5. otherwise applies each through the `:set` path (one `Effect::SetOption` per
   option, so every option's change cascade runs as it does for `:set`), and
   re-renders the buffer from the registry.

Applying through `:set` means writing each value as `:set` text. The text is
chosen by asking the option what each spelling would parse to
(`ErasedOption::check`, `parse_and_set` without the store) and keeping the one
that parses to exactly the line's value — the plain spelling users type, else
TOML for a composite. A value no spelling reproduces (a string with spaces at
its ends, which `:set` trims) is refused rather than applied approximately.
The type is checked against the schema first, as the `lattice.toml` loader
checks it, so `start-maximized = "yes"` is named a wrong type, not a bad
spelling.

After the `:set`s, the re-render checks that each option holds what was
applied and says so; a `:set` that failed after the check passed is reported,
not covered by a success message.

This is oil's model — the text is the edit, `:w` commits it — chosen so that the
vim grammar edits configuration like anything else (paramount #3), and so that
lists and records need no special editor: they are TOML values, the format the
user already writes in `lattice.toml`.

**What the buffer text means.**

- **Comments** are the buffer's own annotations, regenerated on every render.
  Editing them changes nothing.
- **A removed line** changes nothing. Resetting is explicit: write the default
  value (the comment names it), or `:customize-reset` on the line.
- **A key that is not an option of this view** is a diagnostic, not applied —
  a view writes only what it shows.
- **A name another option's name extends** (`display.indent-guides`, beside
  `display.indent-guides.char`) is written as one quoted key,
  `"display.indent-guides" = true`: TOML cannot hold a value and a table at the
  same path, and the loader reads the quoted spelling as the same name.
- **Mode views** (`:customize rust-mode`) write the global value, as `:set`
  does. While the mode is active on a buffer, its contribution outranks that
  write there, and the line's comment says so.

## 3. Saving: `:customize-save`

`:w` applies for the session. `:customize-save` writes to the **user's**
`lattice.toml` (never the project's `.lattice/config.toml`) every option in the
view whose value differs from what that file sets; an option at its default
that the file does not mention is left out, since the file already means it.
`:customize-save <file>` names another file, which the user chose.

It edits the file in place through `toml_edit`, keeping comments, order and
the user's choice of dotted keys or tables. The file is read as the loader
reads it — a quoted whole name, then the dotted path in any spelling — and a
key it sets is changed in that form, where it is. A key it lacks is added as a
dotted key in the top section: appended at the end of the file it would land
inside whatever `[table]` the file ends with and name a different option. The
echo names what it wrote.

The file is read off the editor thread and merged when the read lands, through
the inbound primitive; the write is `Effect::WriteToFile` with `save`, so a
`lattice.toml` open in a buffer sees it and `u` covers it, and the report
follows the write in one batch, so a write that fails is never reported as
saved. The mode reads and the host writes, so both must name the same file:
a relative `<file>` is refused, because the host resolves it against the
directory `:cd` set and the mode cannot see it. A file open with unsaved
changes is refused too; the whole-file write would bury them in its undo.

Two things it must say rather than hide:

- **`init.rs` sets it too.** `init.rs` runs after `lattice.toml` at every start,
  so a value it sets wins over the saved one. The registry records which options
  `init.rs` set (`ConfigRegistry::held_by`, from the values it holds for
  `init.rs`); saving one warns that `init.rs` will override it, and the
  line's comment says so before you try.
- **Startup-only options.** The line already reads "stays in effect until a
  restart" from `ConfigRegistry::pending_restart`, the same answer `:set`
  reports from, so a save leaves it as it is.

`:customize-save` on a buffer with unapplied edits refuses and says `:w` first:
saving writes what the options hold, so text not yet applied would be silently
left out.

Nothing reaches an option before `:w`. Typing, completion, a click on a field
and `:customize-reset` all edit the text; `:w` is the one path to `:set`.
Reading the values again respects the same line from the other side: a re-open
or an option changed elsewhere leaves unapplied edits alone, and `gr`, the one
explicit request to re-read, asks before discarding them. Refusing silently
would read as a dead key; discarding without asking would lose typing to one
stray chord.

## 4. Help while editing

Editing text means knowing the values. The mode supplies what a form would:

- **Completion** at a value position: an enum's values with their docs, and
  `true` / `false` — the mode's completion source, so `<C-Space>` and the popup
  work as in any buffer. With `completion.auto_trigger` on, typing a value's
  opening quote offers them all. A
  value typed bare is completed with its quotes, so accepting always leaves
  valid TOML. The mode implies `completion-mode`, which a view's buffer would
  not otherwise get, and its source ranks above buffer words, which would
  offer every other option's value beside the right ones. Options with no
  fixed set of values (numbers, strings, paths, lists) are not completed.
- **Live checking.** The text is checked as you type, off the keystroke path,
  by the same check `:w` runs: a line `:w` would refuse gets an error sign in
  the gutter, and the headerline names the first problem. Eventual by a frame
  or two, as syntax colour is. The check runs in the view's rows provider, on
  the rows worker, once per text version; the mode's `gutter_decorations`
  maps the lines it kept to the built-in `diagnostic.error` sign, so the
  per-frame read is a short list. The view keeps `signcolumn=yes`, so a sign
  appearing never moves the text.
- **The headerline** carries the state: "2 changed · :w applies ·
  :customize-save saves", "`ui.window.decorations`: … (marked in the
  gutter)", or "1 not applied, marked under its line". It is
  always shown, and only its words change, so typing never adds or removes a
  row above the text.
- **Refusals do not move the text while you type.** A row under a line that
  appeared and vanished with each keystroke would move every line below it,
  and only the edited line may change on a keystroke. So a refusal from `:w`
  stays under its key until the next `:w`, and live checking marks a line
  without adding rows (a sign, or text at the line's end).

## 5. Richer in the window peer, the same buffer

The window peer (GPUI) draws a widget under each value: a rounded box over
exactly the value's characters, outlined in the colour of its kind (a switch on
or off, a choice, free text). The text stays visible in it: those characters
are what `cw` and `x` act on, and a widget that showed something else (a
checkbox glyph, a ▾ on a cell the value does not have) would make the keys and
the picture disagree. It does so from **field
decorations** the mode publishes beside the text — one per value span, with its
kind (`toggle`, `choice`, `text`, `composite`) — so there is still one buffer,
one keymap and one apply path (§6.7.2's rule, which this keeps).

- A widget covers exactly the cells of its value text, so toggling the renderer
  or the font never moves a column (the icon-palette rule, applied to widgets).
- **A click is a text edit.** Ticking the checkbox replaces `false` with `true`;
  picking from the chip's list replaces the value. The buffer turns modified and
  `:w` applies, exactly as if the user had typed it — so mouse and keyboard
  never mean different things, and the terminal peer honours the same click on
  the same span.
- Both peers colour a value by its kind from the same row: the cells worker
  lays a theme element (`field.*`) over each field's bytes. The terminal peer
  needs nothing more; the widget is the window peer's addition.

Field decorations are a general primitive — a typed, clickable span — not a
customize feature. Magit's transient toggles and the dashboard are the next
likely users.

**Where they live: on the display row.** A mode sets a `FieldSource` for its
buffer (`lattice_core::fields`), and the cells worker asks it for each line it
builds and stores the answer on the line's `DisplayLine`, beside its conceals,
in source bytes. A source answers from the line's text alone, so the worker's
incremental reuse and row shift keep a field right through an edit with no
extra work: an unchanged line's row, fields included, is reused or moved, and
only the edited line's field is recomputed. The source's stamp joins the
matrix's syntax axis — fields change no character, so a renderer keeps
painting while rows rebuild with them.

The rejected alternative was a `Mode` method the renderers call per frame,
like `gutter_decorations`. Smaller, but the spans it returns are computed for
some text version, and after an edit that adds or removes a line they sit on
the wrong rows, or are withheld, for a frame or two — a widget moving on a
line the user did not edit, which the keystroke contract forbids.

**A choice opens the value completion at the span.** Clicking a choice puts
the cursor on the value and opens the same popup `<C-Space>` does there (§4),
anchored at the value, each value with its doc; accepting replaces the value
and returns to Normal mode. Both peers already draw that popup in place. A
centred picker was rejected for opening away from the value, and a dropdown
widget of its own for being the window peer's alone.

## 6. `:w` belongs to the mode

A mode claims a bare `:w` by naming one of its actions:

```rust
trait Mode {
	/// The action a bare `:w` dispatches in this mode's buffers instead of
	/// writing a file. `None` (the default): `:w` writes the buffer's file.
	fn write_action(&self) -> Option<&'static str> { None }
}
```

The same shape as `fold_toggle_action()` and `refresh_action()`: the mode names
its action, and the host's generic `:w` (`Editor::run_write_action`, walking the
active modes) dispatches it with the buffer's locals, so the handler can read the
state its text is a form over. `:w <path>` still writes a copy, as it does from
any buffer. The seam came with the LLM system-prompt buffer; oil's `:w`, which was
a `BufferKind::Oil` branch inside the host's file write, moved onto it before
customize became its third user.

## 7. Ownership

`customize-mode` lives in `lattice-mode` (`modes/customize/`): the config and
mode registries it reads are services every mode reaches, and every option,
group and mode it lists is reachable from there. No new crate (heuristic #6).
The picker over views is the mode's too, so `lattice-mode` depends on
`lattice-picker`; that crate depends on nothing of `lattice-mode`'s, so there
is no cycle, and the cost is `ignore` / `walkdir` / `bincode` in its build.

`:customize`'s own body cannot reach the registries (an ex-command is handed
its arguments, not services), so it is one line: `Effect::InvokeCommand` of the
mode's open action, whose handler can. The picker's accept invokes the same
action, and so does a plugin's `Effect::Customize`, so the three cannot open
different things. Opening a view again re-renders it through
`refresh_on_open`; the refresh writes the text as the view's owner (past the
read-only gate, marked clean), because a refresh run on open must apply itself.

The mode owns: rendering the view, its keymap and folds (one fold per option),
`write_action` (`:w`), `:customize-save` and `:customize-reset`, the completion
source, the live diagnostics, the headerline, and the field source that marks its
values. The host keeps only generic seams, none of which names customize:
`:w` dispatching a declared action, `Effect::SetOption`, the cells worker
laying a field's theme element over its bytes, the click that turns a field
into a text edit, and the window peer's box under each field.

`:customize` with no name opens a **picker** over groups and modes, with each
one's doc and option count as marginalia; accepting opens that view. It replaced a read-only help
page, whose `customize:` / `customize-edit:` links and the builders in
`dispatch.rs` were retired with it.

## 8. Paramount goals

- **#1 Performance.** Rendering a view is O(options in it) and happens on open,
  on `:w` and on an option change from elsewhere — never per keystroke. Live
  checking parses the edited line only. The field-decoration paint is per frame
  and O(visible fields), with its own bench.
- **#2 Extensibility.** Plugin options appear in their namespace's view the same
  way native ones do; the registry is the only source.
- **#3 Vim grammar.** The values are text edited with the full grammar, and the
  commit is `:w`.
- **#4 Asynchronicity.** The save's file write is off the UI thread, as every
  write is; nothing in the mode blocks the actor on I/O beyond that.

## 9. Departures from the earlier sketch

- **§5.12.7 had widgets as the model** ("bools are checkboxes, enums are
  dropdowns"). Here the text is the model and widgets are the window peer's
  rendering of it. The terminal needs no widget set, and lists and records need
  no list editor.
- **§6.7.3 had each edit apply as it is made**, with write-through deferred past
  v1. Here edits apply together on `:w`, all or none, and saving is in scope:
  without it a startup-only option cannot be changed from the editor.
- **§6.7.2 had richer widgets in the window** (colour picker, slider,
  multi-select). The window draws a box under each value instead, with the
  text still in it: a widget that showed anything but the text would make the
  keys and the picture disagree (§5).
- **§6.7.2's "source layer" per row** is kept. The global layer does not tell a
  `:set` from a file write, so the source is read from what the config files
  applied: a value equal to it is "from `lattice.toml`", another non-default
  value is "`:set` this session".

## 10. Rejected

- **Row actions instead of text** (`<CR>` toggles, a picker per enum, a prompt
  per string). The convention of settings UIs, and it cannot produce an invalid
  value — but every list and record would need an editor of its own, and the
  values could not be edited with the grammar. Completion and live checking
  (§4) recover most of what it offered.
- **A form drawn only by the window peer.** Breaks parity with the terminal peer
  and puts a second apply path beside the buffer (§6.7.2).
- **A `BufferKind` branch in `do_write`.** Works, and is how oil did it; it is
  the host owning a mode's behaviour (§6).
- **Saving on `:w`.** Merges trying a value with keeping it; `:set` and `:w`
  both mean "this session" here, and keeping is a separate decision.
