<!-- @generated from wit/ by crates/lattice-plugin-api (render.rs).
     Do not edit: run `UPDATE_SITE_REFERENCE=1 cargo test -p lattice-plugin-api`. -->

# `types`

**Direction:** shared types only (not called directly) · **Capability:** none (pure data / dispatch) · **Worlds:** `auto-pair-plugin` (imports), `comment-plugin` (imports), `completion-source-plugin` (imports), `config-plugin` (imports), `context-plugin` (imports), `dashboard-plugin` (imports), `decorations-plugin` (imports), `events-plugin` (imports), `grammar-plugin` (imports), `help-plugin` (imports), `keymap-plugin` (imports), `language-plugin` (imports), `layout-plugin` (imports), `lighthouse-plugin` (imports), `llm-tools-plugin` (imports), `media-plugin` (imports), `modes-plugin` (imports), `multibuffer-view-plugin` (imports), `picker-source-plugin` (imports), `plugin` (imports), `plugin-manager-plugin` (imports), `project-plugin` (imports), `refactor-plugin` (imports), `scanned-excerpt-source-plugin` (imports), `sign-plugin` (imports), `theme-plugin` (imports), `transient-source-plugin` (imports), `treesitter-context-plugin` (imports)

Shared boundary records/variants — the owned, WIT-serializable mirrors of
the native grammar + picker/completion types (plugin-host.md §4). Every
interface that crosses one of these `use`s it from here; the host
round-trips native ↔ these generated types via the `WitBoundary` adapter
trait (`boundary.rs`, PH7.3a). Bulk rope text never rides these records —
it crosses via the `buffer` `document` resource handle (PH7.3c).

Populated incrementally across PH7.3: `args`/`arg-value` (PH7.3a),
`raw-candidate` + `picker-accept-outcome` (PH7.3a), the `effect` variant
mirror (PH7.3b). Types whose native form carries a nested
`CommandInvocation` (e.g. `arg-value::invocation`) are deferred to the
command mirror (§4.1) and cross as a typed error until then.

## Functions (0)

_(none — a shared type interface)_

## Types (190)

### variant `arg-value`

```wit
variant arg-value {
    string(string),
    char(char),
    bool(bool),
    int(s64),
    pattern(string),
    chord(string),
    raw(string),
}
```

Mirrors `lattice_grammar::args::ArgValue`. The native
`Invocation(Box<CommandInvocation>)` variant is intentionally absent
until the command mirror lands (§4.1); crossing it before then is a
typed `WitBoundary` error, never a lossy encoding.

### variant `args`

```wit
variant args {
    none,
    char(char),
    string(string),
    bytes(list<u8>),
    list(list<arg-value>),
}
```

Mirrors `lattice_grammar::args::Args`. `bytes` is the msgpack escape
hatch (`Args::Bytes`) retained for now; typed calls prefer `list`.

### variant `candidate-kind`

```wit
variant candidate-kind {
    command,
    option,
    file,
    directory,
    pattern,
    buffer,
    register,
    mark,
    chord,
    plain,
    extension(u32),
}
```

Mirrors `lattice_completion::candidate::CandidateKind`.

**Cases**

- `command`
- `option`
- `file`
- `directory`
- `pattern`
- `buffer`
- `register`
- `mark`
- `chord`
- `plain`
- `extension`: `u32` — Plugin-defined kind; the u32 is the registered kind tag.

### record `candidate-file`

```wit
record candidate-file {
    path: string,
    is-dir: bool,
    size: option<u64>,
}
```

### record `candidate-option`

```wit
record candidate-option {
    name: string,
    current-value: string,
    doc: string,
}
```

### record `candidate-option-value`

```wit
record candidate-option-value {
    option-name: string,
    value: string,
    doc: string,
}
```

### record `candidate-chord`

```wit
record candidate-chord {
    chord: string,
    mode-label: string,
    doc: string,
}
```

### record `candidate-register`

```wit
record candidate-register {
    name: char,
    preview: string,
}
```

### record `candidate-mark`

```wit
record candidate-mark {
    name: char,
    position: string,
}
```

### record `candidate-extension`

```wit
record candidate-extension {
    kind-id: u32,
    payload: list<u8>,
}
```

### variant `candidate-data`

```wit
variant candidate-data {
    file(candidate-file),
    option(candidate-option),
    option-value(candidate-option-value),
    chord(candidate-chord),
    register(candidate-register),
    mark(candidate-mark),
    plain,
    extension(candidate-extension),
}
```

Mirrors `lattice_completion::candidate::CandidateData`. The native
`Command { .., source: SourceLocation }` variant is intentionally
absent: `SourceLocation` is recursive (`DotRepeat(Box<Self>)`), which a
WIT variant cannot express directly, and command candidates are a
native-generator concern, not a plugin one. Crossing it is a typed
`WitBoundary` error until the provenance mirror lands — never lossy.

**Cases**

- `file`: [`candidate-file`](#record-candidate-file)
- `option`: [`candidate-option`](#record-candidate-option)
- `option-value`: [`candidate-option-value`](#record-candidate-option-value)
- `chord`: [`candidate-chord`](#record-candidate-chord)
- `register`: [`candidate-register`](#record-candidate-register)
- `mark`: [`candidate-mark`](#record-candidate-mark)
- `plain`
- `extension`: [`candidate-extension`](#record-candidate-extension) — Plugin-defined arbitrary payload (the `Extension` hatch): the
  `kind-id` routes to the registering plugin's annotator, which
  decodes `payload`.

### variant `special-key`

```wit
variant special-key {
    esc,
    enter,
    tab,
    backspace,
    space,
    up,
    down,
    left,
    right,
    home,
    end,
    page-up,
    page-down,
    insert,
    delete,
    f(u8),
}
```

Mirrors `lattice_protocol::chord::SpecialKey`. `f` carries the function-key
number (`1..=24`; `0` is invalid and rejected at the boundary).

### variant `key-kind`

```wit
variant key-kind {
    char(char),
    special(special-key),
}
```

Mirrors `lattice_protocol::chord::KeyKind`.

**Cases**

- `char`: `char`
- `special`: [`special-key`](#variant-special-key)

### record `key-chord`

```wit
record key-chord {
    key: key-kind,
    mods: u8,
}
```

Mirrors `lattice_protocol::chord::KeyChord`. `mods` is the raw `KeyMods`
bitfield (Ctrl=1, Shift=2, Alt=4, Super=8) — structural, not lossy.

**Fields**

- `key`: [`key-kind`](#variant-key-kind)
- `mods`: `u8`

### record `annotation-segment`

```wit
record annotation-segment {
    text: string,
    slot: string,
}
```

Mirrors `lattice_completion::candidate::AnnotationSegment` — one run of
marginalia text sharing a theme `slot` key.

### record `annotation-custom`

```wit
record annotation-custom {
    text: string,
    slot: string,
}
```

Payload of `annotation::custom` (the plugin escape hatch): pre-formatted
`text` + a theme `slot` key.

### record `annotation-styled`

```wit
record annotation-styled {
    category: string,
    segments: list<annotation-segment>,
}
```

Payload of `annotation::styled` (§8: a multi-slot column cell) — a `category`
key plus per-segment slot-keyed runs (file-permission strings, size+unit, …).

### variant `annotation`

```wit
variant annotation {
    kind(string),
    doc-snippet(string),
    keybinding(list<key-chord>),
    source(string),
    custom(annotation-custom),
    styled(annotation-styled),
}
```

Mirrors `lattice_completion::candidate::Annotation` (whole closed enum).

**Cases**

- `kind`: `string`
- `doc-snippet`: `string`
- `keybinding`: `list<key-chord>`
- `source`: `string`
- `custom`: [`annotation-custom`](#record-annotation-custom)
- `styled`: [`annotation-styled`](#record-annotation-styled)

### record `display-span`

```wit
record display-span {
    start: u32,
    end: u32,
    slot: string,
}
```

PS.1: a styled run of a candidate's `display` text.

`start` / `end` are BYTE offsets into `display`, half-open. A range that
is out of bounds, inverted, or not on a UTF-8 boundary is dropped with a
warning naming the source — one bad span must not cost a row its other
runs, and must never panic the picker.

`slot` is a **capture or theme-element name**, resolved host-side
through exactly the path a `highlights.scm` capture takes
(`name_to_style_with_theme`): a builtin category (`keyword`,
`text.title.1`, `comment`) wins first, and any other name resolves
against the theme registry as a `Style::Element` — which is how a
plugin's own registered element (`org.todo.WAITING`) reaches a picker
row. An unresolvable name renders unstyled rather than failing the row.

Naming a style rather than carrying one is deliberate, and follows
`annotation-custom.slot`: a `Style` is a closed Rust enum plus an
interned element id, and neither crosses an ABI meaningfully. A name
does, and it means a guest's picker row is coloured by the SAME
vocabulary — and the same active colourscheme — as the buffer it came
from.

### record `raw-candidate`

```wit
record raw-candidate {
    text: string,
    insert-text: option<string>,
    display: string,
    source: option<string>,
    kind: candidate-kind,
    data: candidate-data,
    annotations: list<annotation>,
    display-spans: list<display-span>,
}
```

Mirrors the crossable core of `lattice_completion::candidate::RawCandidate`
**plus marginalia** (PH7.4a). `accept_action` remains host-only
(`#[serde(skip)]`, reconstructed host-side, §4.4); `annotations` crosses
so plugin sources contribute themed columns. `source` is the optional
source id.

PS.1: `display-spans` now crosses too. It was host-only on the reasoning
that render-time fields are "re-derived host-side when needed" — which
holds for a grep hit (the host has the path and the line, and re-derives
through the preview highlighter) and does not hold for a row that is not
a line of a file. An org-roam node title is a *headline's text* with no
stars and no file line to parse, so there was nothing to re-derive from
and every plugin picker row rendered plain, with no way for the plugin
that owns the domain to say otherwise.

**Fields**

- `text`: `string`
- `insert-text`: `option<string>` — OR.7: what to insert on accept when that differs from the text
  the query matched. `none` ⇒ insert `text`. A completion source
  that offers a human-readable label but inserts machine syntax
  (org-roam offering a node title and inserting an `[[id:…][…]]`
  link) needs both, and matching against the machine syntax
  instead would score every candidate on its id.
- `display`: `string`
- `source`: `option<string>`
- `kind`: [`candidate-kind`](#variant-candidate-kind)
- `data`: [`candidate-data`](#variant-candidate-data)
- `annotations`: `list<annotation>`
- `display-spans`: `list<display-span>` — PS.1: styled runs over `display`. Empty for every source that does
  not style itself, which is the pre-PS.1 behaviour exactly.

### record `jump-target`

```wit
record jump-target {
    buffer-id: u32,
    line: u32,
    col: u32,
}
```

### record `location`

```wit
record location {
    path: string,
    line: u32,
    col: u32,
}
```

### enum `code-action-kind`

```wit
enum code-action-kind {
    refactor,
    extract,
    inline,
}
```

RF.3b: the kind family a code-action request asks for — an LSP
`CodeActionKind` prefix, so `extract` admits `refactor.extract.function`.

**Cases**

- `refactor` — `refactor`: every refactoring.
- `extract` — `refactor.extract`: extract variable / function / constant.
- `inline` — `refactor.inline`: inline variable / function.

### record `command-ref`

```wit
record command-ref {
    id: string,
    args: args,
}
```

A command for the host to run, by name, with its arguments.

`id` must be a command's registered name or an ex alias of one
(`terminal` for `ex:terminal`; never ex-line syntax), and one a plugin
may run: a command a plugin registered, or an editor command opened to
plugins. `terminal` is open bare; with arguments it runs them, which
takes `proc:spawn`. Anything else is refused with a warning to the
user. The same holds wherever a plugin
names a command: `confirm`'s `yes-action`, `open-prompt`'s
`on-submit-action`, `open-picker`'s `fill-action`, a picker row's
routing or `delete-command`, a transient row. The user's `init.rs` is
exempt.

**Fields**

- `id`: `string`
- `args`: [`args`](#variant-args)

### record `lsp-code-action-ref`

```wit
record lsp-code-action-ref {
    handle: u64,
    index: u32,
}
```

### variant `picker-accept-outcome`

```wit
variant picker-accept-outcome {
    open-file(string),
    switch-buffer(u32),
    jump-in-buffer(jump-target),
    jump-to-mark(char),
    jump-to-location(location),
    invoke-command(command-ref),
    paste-register(char),
    expand-snippet(string),
    open-lsp-log(string),
    open-lsp-trace-log(string),
    apply-lsp-code-action(lsp-code-action-ref),
    apply-lsp-completion(u32),
    apply-colorscheme(string),
    no-op,
}
```

Mirrors `lattice_picker::outcome::PickerAcceptOutcome`. All flat pure
data; paths cross as strings; `invoke-command` reuses `args`.

**Cases**

- `open-file`: `string`
- `switch-buffer`: `u32`
- `jump-in-buffer`: [`jump-target`](#record-jump-target)
- `jump-to-mark`: `char`
- `jump-to-location`: [`location`](#record-location)
- `invoke-command`: [`command-ref`](#record-command-ref)
- `paste-register`: `char`
- `expand-snippet`: `string`
- `open-lsp-log`: `string`
- `open-lsp-trace-log`: `string`
- `apply-lsp-code-action`: [`lsp-code-action-ref`](#record-lsp-code-action-ref)
- `apply-lsp-completion`: `u32`
- `apply-colorscheme`: `string`
- `no-op`

### record `position`

```wit
record position {
    line: u32,
    byte: u32,
}
```

Mirrors `lattice_protocol::position::Position`.

### record `range`

```wit
record range {
    start: position,
    end: position,
}
```

Mirrors `lattice_protocol::position::Range`.

**Fields**

- `start`: [`position`](#record-position)
- `end`: [`position`](#record-position)

### record `code-action-request`

```wit
record code-action-request {
    only: option<code-action-kind>,
    range: option<range>,
    otherwise: option<command-ref>,
}
```

RF.3b: what `lsp-code-action` asks the server.

**Fields**

- `only`: `option<code-action-kind>` — The kind family to ask for; `none` is every action.
- `range`: `option<range>` — The text to ask about; `none` is the cursor, or the live Visual
  selection. An operator passes its range.
- `otherwise`: `option<command-ref>` — Run when the server has nothing to offer: no server, a server
  whose advertised kinds exclude `only`, or an empty answer. Never
  on an error or a hang. Not run if the text changed while the
  server was asked. This is how a plugin falls back to its own
  implementation without seeing the server's answer.

### variant `edit-kind`

```wit
variant edit-kind {
    replace(string),
}
```

Mirrors `lattice_protocol::edit::EditKind`.

### record `edit`

```wit
record edit {
    range: range,
    kind: edit-kind,
}
```

Mirrors `lattice_protocol::edit::Edit`.

**Fields**

- `range`: [`range`](#record-range)
- `kind`: [`edit-kind`](#variant-edit-kind)

### record `edit-delta`

```wit
record edit-delta {
    start-byte: u32,
    old-end-byte: u32,
    new-end-byte: u32,
    start-position: position,
    old-end-position: position,
    new-end-position: position,
}
```

Mirrors `lattice_protocol::edit::EditDelta`.

**Fields**

- `start-byte`: `u32`
- `old-end-byte`: `u32`
- `new-end-byte`: `u32`
- `start-position`: [`position`](#record-position)
- `old-end-position`: [`position`](#record-position)
- `new-end-position`: [`position`](#record-position)

### record `applied-edit`

```wit
record applied-edit {
    original-range: range,
    inserted-range: range,
    replaced-text: string,
    inserted-text: string,
    delta: edit-delta,
}
```

Mirrors `lattice_core::buffer::AppliedEdit`.

**Fields**

- `original-range`: [`range`](#record-range)
- `inserted-range`: [`range`](#record-range)
- `replaced-text`: `string`
- `inserted-text`: `string`
- `delta`: [`edit-delta`](#record-edit-delta)

### variant `visual-mode`

```wit
variant visual-mode {
    charwise,
    linewise,
    blockwise,
}
```

Mirrors `lattice_protocol::selection::VisualMode`.

### record `selection`

```wit
record selection {
    anchor: position,
    head: position,
    visual: option<visual-mode>,
}
```

Mirrors `lattice_protocol::selection::Selection`.

**Fields**

- `anchor`: [`position`](#record-position)
- `head`: [`position`](#record-position)
- `visual`: `option<visual-mode>`

### record `selection-set`

```wit
record selection-set {
    selections: list<selection>,
    primary: u32,
}
```

Mirrors `lattice_protocol::selection::SelectionSet` (reconstructed via
`SelectionSet::from_parts`). Always non-empty; `primary` indexes
`selections`.

### variant `visual-kind`

```wit
variant visual-kind {
    charwise,
    linewise,
    blockwise,
}
```

Mirrors `lattice_grammar::modal::VisualKind`.

### variant `search-direction`

```wit
variant search-direction {
    forward,
    backward,
}
```

Mirrors `lattice_grammar::modal::SearchDirection`.

### variant `modal-state`

```wit
variant modal-state {
    normal,
    insert,
    visual(visual-kind),
    select(visual-kind),
    operator-pending,
    command,
    search(search-direction),
    replace,
    prompt,
}
```

Mirrors `lattice_grammar::modal::ModalState`.

**Cases**

- `normal`
- `insert`
- `visual`: [`visual-kind`](#variant-visual-kind)
- `select`: [`visual-kind`](#variant-visual-kind)
- `operator-pending`
- `command`
- `search`: [`search-direction`](#variant-search-direction)
- `replace`
- `prompt`

### variant `register`

```wit
variant register {
    unnamed,
    named(char),
    system,
    black-hole,
    expression,
    read-only(char),
    numbered(u8),
}
```

Mirrors `lattice_grammar::register::Register`.

### variant `yank-kind`

```wit
variant yank-kind {
    charwise,
    linewise,
    blockwise,
}
```

Mirrors `lattice_grammar::effect::YankKind`.

### variant `quit-scope`

```wit
variant quit-scope {
    pane,
    all,
}
```

Mirrors `lattice_grammar::effect::QuitScope`.

### variant `echo-level`

```wit
variant echo-level {
    trace,
    debug,
    info,
    warn,
    error,
}
```

Mirrors `lattice_grammar::effect::EchoLevel`.

### variant `substitute-scope`

```wit
variant substitute-scope {
    current-line,
    whole,
}
```

Mirrors `lattice_grammar::effect::SubstituteScope`.

### record `utf16-pos`

```wit
record utf16-pos {
    line: u32,
    col: u32,
}
```

Mirrors `lattice_grammar::effect::Utf16Pos`.

### variant `lsp-request`

```wit
variant lsp-request {
    hover,
    definition,
    declaration,
    type-definition,
    implementation,
    references,
    follow-link,
}
```

Mirrors `lattice_grammar::effect::LspRequest`.

### enum `popup-placement`

```wit
enum popup-placement {
    centered,
    cursor-anchored,
    minibuffer-band,
}
```

Mirrors `lattice_core::ui::popup::PopupPlacement`.

WK.5 added `minibuffer-band` (full pane width, flush to its bottom
edge — which-key's placement). Mirrored here rather than collapsed
to `centered` at the boundary because this enum's contract is that
it IS the mirror: a placement reachable natively but not from a
plugin is an arbitrary gap in the canonical API (paramount #2).

### enum `popup-focus`

```wit
enum popup-focus {
    steal,
    passive,
}
```

Mirrors `lattice_core::ui::popup::PopupFocus`.

### record `open-popup-payload`

```wit
record open-popup-payload {
    name: string,
    mode-id: string,
    placement: popup-placement,
    focus: popup-focus,
}
```

Payload for the `open-popup` effect (popup-api.md §4.3). Name-based:
the host ensures a popup buffer named `name` under major mode `mode-id`.

**Fields**

- `name`: `string`
- `mode-id`: `string`
- `placement`: [`popup-placement`](#enum-popup-placement)
- `focus`: [`popup-focus`](#enum-popup-focus)

### record `confirm-payload`

```wit
record confirm-payload {
    prompt: string,
    yes-action: string,
    no-action: option<string>,
    args: args,
}
```

IX.3: the payload of `effect.confirm`.

`yes-action` names an action the guest (or host) registered; the
host resolves it through the command registry when the user
answers `y`. A **name**, not a command id — a guest cannot hold a
host-internal id, and names are what a plugin registers under.

`args` is what the yes-action receives when it fires, so the
confirmed target and the executed target are the same thing.
Without it the yes-half must re-derive its target at answer time
from context that may have changed while the dialog was open.

**Fields**

- `prompt`: `string` — Shown as the dialog's title. Name the target in it — a
  question has to be answerable without dismissing it to go
  look.
- `yes-action`: `string` — Action name dispatched on `y`.
- `no-action`: `option<string>` — Action name dispatched on `n`, for a question whose no is
  itself an answer: an export that asks before running a file's
  code still exports on `n`, with the results already there.
  `none`: `n` dismisses. `q` / Esc always dismiss and dispatch
  nothing.
- `args`: [`args`](#variant-args) — Arguments handed to `yes-action`, and to `no-action`: each
  positional against its own declared `args-schema`.

### record `open-transient-payload`

```wit
record open-transient-payload {
    source: string,
    args: args,
}
```

IX.5: the payload of `effect.open-prompt`.

A one-line minibuffer prompt. On submit the host dispatches
`on-submit-action`, handing it the typed text — the action reads
it from its context's `prompt-value`, not from `args`, because
the value is what the *user* typed rather than what the caller
chose.
TR.3a: what `effect::open-transient` carries.

**Fields**

- `source`: `string` — The registered source name.
- `args`: [`args`](#variant-args) — Arguments for this open, handed to the builder as
  `transient-context.args`. `args::none` for a plain open.

### record `prompt-completion`

```wit
record prompt-completion {
    values: list<string>,
    separators: string,
}
```

What a prompt's `<Tab>` completes from. Sent once, with the prompt:
the host matches the word at the cursor against `values` itself, so
neither `<Tab>` nor typing calls back into the plugin.

**Fields**

- `values`: `list<string>` — The candidates. The host ranks them against what is typed, so
  their order here is not the order they are listed in.
- `separators`: `string` — Characters that end one word and start the next, so a prompt
  taking several (`:work:health:` with `":"`) completes only the
  word at the cursor. Empty: the whole text before the cursor is the
  word.

### record `open-prompt-payload`

```wit
record open-prompt-payload {
    prompt: string,
    initial: string,
    on-submit-action: string,
    buffer-name: option<string>,
    completion: option<prompt-completion>,
}
```

**Fields**

- `prompt`: `string` — Shown before the input area.
- `initial`: `string` — Pre-filled text; empty for a blank prompt.
- `on-submit-action`: `string` — Action dispatched on submit. Escape dismisses and dispatches
  nothing.
- `buffer-name`: `option<string>` — Optional synthetic name for the prompt buffer. Callers that
  need to smuggle state through a multi-step flow encode it
  here; `none` gets the default name.
- `completion`: `option<prompt-completion>` — The words `<Tab>` completes from; `none` for a free-text prompt,
  where `<Tab>` does nothing.

### variant `file-anchor`

```wit
variant file-anchor {
    end,
    start,
    line(u32),
    whole,
}
```

XF.4: where in a target file a `write-to-file` lands.

A *position*, not a range, and the asymmetry with `apply-edit` is
deliberate: for its own buffer a guest holds `borrow<document>` and can
compute a range that means something; for a file it has never read, a
range would be a guess. `end`, `start` and `line` are the positions
namable without reading, and they only insert, so a guest cannot
silently destroy content in a file the user was not looking at.
`whole` is the one exception, and it is just as namable: it needs no
position because it replaces everything.

**Cases**

- `end` — After the last line. The common case — archive, refile and capture
  all append.
- `start` — Before the first line.
- `line`: `u32` — Before this 0-based line. Past the end clamps to `end` rather than
  failing: a guest computing a line from a file it has not read can
  legitimately be off, and refusing to file the text at all is worse
  than filing it at the end.
- `whole` — OB.9: replace the target's entire text, as ONE edit, so one `u` in
  that buffer brings back what was there. For a file the producer
  generates whole, whose previous contents it has no claim to keep:
  babel's `:tangle` target. A missing file is created. A target the
  editor did not have open is opened unlisted (`nobuflisted`), so
  writing ten files does not put ten buffers in `:ls`. The `fs:write`
  check is the same as for the other anchors: a path, not a position.

### record `write-to-file-payload`

```wit
record write-to-file-payload {
    path: string,
    anchor: file-anchor,
    text: string,
    cut: option<range>,
    create-parents: bool,
    save: bool,
}
```

XF.4: move text into a file the editor may not have open.

The primitive `org-archive-subtree`, `org-refile` and `org-capture`
were blocked on. `apply-edit` addresses a `buffer-id`, which a guest
cannot learn for a file that has never been opened.

**The write goes through the document pipeline, not to disk.** The host
resolves `path` to a buffer, reusing one already open — so the user's
unsaved changes are what the write lands on, `u` covers it, and the LSP
hears about it. The target is left MODIFIED, not saved: a plugin that
silently writes files is a larger authority than one that edits
buffers.

**Fields**

- `path`: `string` — Absolute, or relative to the editor's working directory.

  **Checked against this plugin's `fs:write` grant**, host-side, at
  the boundary — a path outside it is refused and echoed, and the
  effect never reaches the editor. The check runs here rather than at
  the applier because the applier cannot tell a plugin's effect from
  a native mode's; only the boundary still knows whose this is.
- `anchor`: [`file-anchor`](#variant-file-anchor)
- `text`: `string` — Inserted verbatim. A trailing newline is the guest's business —
  except that the host supplies a line break when appending to a
  target whose last line has none, which the guest cannot know.
- `cut`: `option<range>` — When present, this range is removed from the buffer the action ran
  in — and ONLY after the insert has landed.

  One effect rather than two, because as two the failure modes are
  "the text exists twice" and "the text is gone". The second is data
  loss from a keystroke, and an effect cannot report failure, so two
  ordered effects could not be made to depend on each other.
- `create-parents`: `bool` — OR.10: create missing parent directories rather than refusing.

  **False is the rule, not caution.** The host refuses a missing
  parent because creating directories is a larger authority than
  creating a file, and a typo'd path must not silently build a tree.
  That stays true for every guest that does not ask.

  A guest asks when the directory is part of the LAYOUT IT OWNS rather
  than something the user typed. org-roam's `daily/YYYY-MM-DD.org` is
  the case that forced this: the folder is named by an option with a
  default, no user ever types it, and without this the very first
  `:org-roam-dailies-today` on a fresh corpus fails — the one use
  where the feature has to work.

  Still bounded by `path`'s `fs:write` check above, which runs BEFORE
  this is read. Asking widens what is created inside the grant, never
  what is reachable outside it.
- `save`: `bool` — OC.9: persist the target to disk once the write has landed, rather
  than leaving the buffer modified.

  **False is the rule.** `cross-file-writes.md` §7 leaves a target
  open, listed and MODIFIED, and that is what emacs's `org-refile` and
  `org-archive-subtree` do: the user reviews the change and writes it
  themselves. Every guest that does not ask keeps that behaviour.

  A guest asks when its whole operation is "commit this somewhere",
  and org-capture is that case — `org-capture.el`'s finalize runs
  `(unless (org-capture-get :no-save) (save-buffer))`, so saving is
  emacs's DEFAULT there and `:no-save` exists to opt out of it. The
  asymmetry with refile is not an inconsistency in either editor: a
  refile moves text you are looking at, a capture files text you are
  done with.

  It also decides whether anything that reads the FILE can see the
  write. The agenda scan reads from disk, so an unsaved capture is
  invisible to a refresh no matter how correct the buffer is.

  **Only after a landed insert**, and after `cut` — the ordering
  `cut` already documents extends to this. A write that failed saves
  nothing, so the flag can never persist a half-applied effect.
  Bounded by the same `fs:write` grant as `path`: this reaches disk
  only where the guest could already have created the file.

### record `apply-edit-payload`

```wit
record apply-edit-payload {
    target: u32,
    edit: edit,
    cursor: option<position>,
}
```

**Fields**

- `target`: `u32` — The target `BufferId` (its inner `u32`).
- `edit`: [`edit`](#record-edit)
- `cursor`: `option<position>` — Where to park the caret after the edit — a column-precise `position`
  (line + byte), so a plugin action can place it *between* an inserted
  pair, not only at a row start (AP.2). `none` leaves the caret put.

### record `insert-snippet-payload`

```wit
record insert-snippet-payload {
    range: range,
    body: string,
}
```

RF.4e: `insert-snippet`'s payload — a snippet body the guest wrote,
and the text of the active buffer it replaces.

**Fields**

- `range`: [`range`](#record-range) — Replaced by the expansion, in the buffer's current coordinates.
- `body`: `string` — A TextMate / LSP snippet body: `$1`, `${1:default}`, `$0`, with
  a repeated number linking its sites (type once, every site
  changes). Literal `$`, `}` and `\` are escaped with `\`.
  Laid out VERBATIM — no line is re-indented, so the guest writes
  the whitespace it means.

### record `track-range-payload`

```wit
record track-range-payload {
    target: u32,
    id: u32,
    range: range,
    element: option<string>,
}
```

RF.4d: what `track-range` asks the host to remember.

**Fields**

- `target`: `u32` — The target `BufferId` (its inner `u32`).
- `id`: `u32` — The guest's own name for the range, in its own namespace: two
  plugins using the same number name different ranges, and neither
  can reach a range the editor tracks for itself (a snippet's).
  Tracking an id again replaces the range it names.
- `range`: [`range`](#record-range) — The text to keep in place, in the buffer's current coordinates.
- `element`: `option<string>` — A theme element whose background tints the range while it is
  tracked (`search.current`, or an element the plugin registered),
  or `none` for no tint. A name no theme defines tints nothing.

### record `untrack-range-payload`

```wit
record untrack-range-payload {
    target: u32,
    id: u32,
}
```

RF.4d: what `untrack-range` asks the host to forget.

**Fields**

- `target`: `u32` — The target `BufferId` (its inner `u32`).
- `id`: `u32` — The id `track-range` used. An id not tracked is a no-op.

### record `tracked-range`

```wit
record tracked-range {
    range: range,
    collapsed: bool,
}
```

RF.4d: a tracked range as the document holds it now.

**Fields**

- `range`: [`range`](#record-range) — Where the text is now, after every edit since it was tracked.
- `collapsed`: `bool` — An edit replaced more than the range, so the text it named is
  gone. The range still moves with later edits, but names nothing.

### record `yank-payload`

```wit
record yank-payload {
    register: register,
    content: string,
    kind: yank-kind,
    explicit-yank: bool,
}
```

**Fields**

- `register`: [`register`](#variant-register)
- `content`: `string`
- `kind`: [`yank-kind`](#variant-yank-kind)
- `explicit-yank`: `bool` — `true` for an explicit yank (`y`/`yy`/Visual `y`); `false` for the
  register writes delete/change/`x` also perform. Drives the yank-only
  system-clipboard mirror (clipboard.md §5).

### record `quit-payload`

```wit
record quit-payload {
    force: bool,
    scope: quit-scope,
}
```

**Fields**

- `force`: `bool`
- `scope`: [`quit-scope`](#variant-quit-scope)

### record `open-buffer-payload`

```wit
record open-buffer-payload {
    path: option<string>,
    force: bool,
}
```

### record `open-buffer-at-payload`

```wit
record open-buffer-at-payload {
    path: option<string>,
    position: position,
    force: bool,
    content: option<string>,
    activate-minor: option<string>,
}
```

**Fields**

- `path`: `option<string>`
- `position`: [`position`](#record-position)
- `force`: `bool`
- `content`: `option<string>` — CD.2: seed text, applied only when the file is NOT on disk —
  reopening an existing file never replaces what is in it.
- `activate-minor`: `option<string>` — CD.2: a minor to activate alongside the major the path resolves,
  before the buffer is shown. The file-backed peer of
  `open-synthetic-buffer-payload`'s field, for OC.7a's reason.

### record `open-buffer-at-column-payload`

```wit
record open-buffer-at-column-payload {
    path: option<string>,
    column: option<utf16-pos>,
    force: bool,
}
```

### record `open-synthetic-buffer-payload`

```wit
record open-synthetic-buffer-payload {
    name: string,
    mode-id: string,
    content: option<string>,
    cursor: option<position>,
    activate-minor: option<string>,
}
```

OC.7a: `content` / `cursor` / `activate-minor` close a hole a guest
could not work around.

A native mode fills its own synthetic buffer from `on_activate`. The
`modes` seam is DECLARATION-ONLY — a guest exports `register-modes` and
nothing else — so a plugin mode has no such hook, and a guest that
emitted this effect got a buffer it could never put text in. The other
route, `effect.apply-edit`, needs the target's `buffer-id`, which this
effect does not hand back and which the guest cannot look up.

So the payload carries what the guest would otherwise have to write:
the text, where to leave the caret in it, and a minor to ride the
major. Every field is optional and omitting all three is the pre-OC.7a
behaviour exactly.

**Fields**

- `name`: `string`
- `mode-id`: `string` — The buffer's MAJOR mode.
- `content`: `option<string>` — Seed text, applied before the buffer is shown so the first frame is
  the finished one — a buffer that appears empty and fills a tick
  later is the content-jump the UX contract vetoes.

  `none` leaves the buffer empty (the mode fills it, or nothing does).
  Ignored when the buffer already existed: a re-open must not
  overwrite what the user has typed into it, which is the difference
  between reopening a capture and losing one.
- `cursor`: `option<position>` — Where to park the caret in `content` — org capture's `%?` point.
  Out of range is clamped rather than refused; a template whose `%?`
  sits past its own text is a template bug that must not cost the
  user the capture.
- `activate-minor`: `option<string>` — A minor to activate on the buffer alongside its major. Mirrors
  `spawn-terminal-payload.activate-minor`, and exists for the same
  reason: the interesting behaviour belongs to a minor that rides a
  general-purpose major. An org capture buffer IS an org buffer — it
  wants org's grammar, motions and folding — so its major is
  `org-mode` and only the `C-c C-c` / `C-c C-k` finalize/abort pair
  is capture-specific. Naming the minor here is what keeps those
  chords off every other org buffer.

### enum `split-orientation`

```wit
enum split-orientation {
    horizontal,
    vertical,
}
```

Which way a split divides its space. Mirrors
`lattice_core::ui::pane::SplitOrientation`.

**Cases**

- `horizontal` — Children stacked top to bottom, as `<C-w>s` makes them.
- `vertical` — Children side by side, as `<C-w>v` makes them.

### enum `edge`

```wit
enum edge {
    left,
    right,
    top,
    bottom,
}
```

An edge of a whole tab. Mirrors `lattice_core::ui::display::Edge`.

### variant `size`

```wit
variant size {
    fraction(f32),
    cells(u16),
}
```

A pane's size within its parent split. Mirrors
`lattice_core::ui::layout::Size`.

**Cases**

- `fraction`: `f32` — A share of the parent, `0 < f < 1`. Kept as a share when the window
  resizes.
- `cells`: `u16` — Columns (in a vertical split) or rows (in a horizontal one), at
  least one. Kept in cells when the window resizes.

### record `side-placement`

```wit
record side-placement {
    edge: edge,
    size: option<size>,
}
```

`placement::side`'s fields.

**Fields**

- `edge`: [`edge`](#enum-edge) — The edge of the tab the pane sits along.
- `size`: `option<size>` — Its size across the edge; `none` takes the host's default share.

### variant `placement`

```wit
variant placement {
    active-pane,
    split(split-orientation),
    side(side-placement),
    tab,
}
```

Where a buffer is shown. Mirrors `lattice_core::ui::display::Placement`
without the overlays, which only the host's help views use.

**Cases**

- `active-pane` — In the active pane, as `:b` shows it.
- `split`: [`split-orientation`](#enum-split-orientation) — In a new pane beside the active one.
- `side`: [`side-placement`](#record-side-placement) — In a new pane along an edge of the whole tab, however the rest of
  it is split: a side panel.
- `tab` — In a new tab after the active one, not switched to.

### variant `display-content`

```wit
variant display-content {
    file(string),
    synthetic(open-synthetic-buffer-payload),
}
```

What `display-buffer` shows.

**Cases**

- `file`: `string` — A file, by absolute path, opened as `:e` opens it.
- `synthetic`: [`open-synthetic-buffer-payload`](#record-open-synthetic-buffer-payload) — A named synthetic buffer, with `open-synthetic-buffer`'s fields
  and meaning.

### record `display-buffer-payload`

```wit
record display-buffer-payload {
    content: display-content,
    placement: placement,
    source: option<string>,
}
```

**Fields**

- `content`: [`display-content`](#variant-display-content) — The buffer.
- `placement`: [`placement`](#variant-placement) — Where it goes when no pane shows it and no placement rule matches.
- `source`: `option<string>` — What kind of output it is, for placement rules to match on
  (`org.export`, say). By convention the plugin's id, a dot, and a
  name; `none` is `plugin`, one source for every plugin's output.

### record `spawn-terminal-payload`

```wit
record spawn-terminal-payload {
    cwd: option<string>,
    cmd-line: option<string>,
    env: list<tuple<string, string>>,
    activate-minor: option<string>,
}
```

**Fields**

- `cwd`: `option<string>` — PC.2: working directory to spawn in, overriding the active buffer's
  project root for this spawn only.

  `lattice_terminal::SpawnConfig` has carried a `cwd` since the
  terminal shipped ("`none` = inherit parent's cwd"); this is the
  boundary catching up, so a producer that knows WHICH project it
  means can say so. `none` keeps PR.3's behaviour exactly.
- `cmd-line`: `option<string>`
- `env`: `list<tuple<string, string>>`
- `activate-minor`: `option<string>`

### record `echo-payload`

```wit
record echo-payload {
    level: echo-level,
    text: string,
}
```

**Fields**

- `level`: [`echo-level`](#variant-echo-level)
- `text`: `string`

### record `substitute-payload`

```wit
record substitute-payload {
    scope: substitute-scope,
    pattern: string,
    replacement: string,
    global: bool,
}
```

**Fields**

- `scope`: [`substitute-scope`](#variant-substitute-scope)
- `pattern`: `string`
- `replacement`: `string`
- `global`: `bool`

### record `describe-command-payload`

```wit
record describe-command-payload {
    name: string,
    anchor: option<string>,
}
```

### record `open-picker-payload`

```wit
record open-picker-payload {
    source: string,
    args: list<string>,
    root: option<string>,
    fill-action: option<string>,
    query: option<string>,
}
```

**Fields**

- `source`: `string`
- `args`: `list<string>`
- `root`: `option<string>` — PC.1: the root this picker resolves against, overriding the active
  buffer's project for this open only.

  **Why the context and not an argument.** A `live` source (`grep`)
  re-queries through `on-query-changed`, which sees the query and the
  context and NOT the open's args — and a source is a shared generator
  with no per-open state. A root passed as an argument would apply to
  the first query and silently revert to the workspace root on the
  next keystroke, which is worse than not having it.

  `none` resolves from the active buffer, exactly as before.
- `fill-action`: `option<string>` — PC.11: this picker is being opened **to answer a question**, and
  the answer goes to the named ex-command as its first argument.

  `picker-accept-outcome`'s `fill-caller` already means "hand this
  value to whoever opened me". What it lacked was a destination a
  GUEST can own: the host's fill targets are the document, the `:`
  line, a prompt, a transient argument and another picker's query,
  and a plugin owns none of them. It does own an ex-command.

  `open-prompt-payload.on-submit-action` is this shape already, for
  this reason — the asymmetry between the two, where a guest could
  be handed a prompt's answer but not a picker's, is what this
  closes.

  **Not an override of the source's own accept.** A source decides
  what accepting one of its candidates means; `file-pick` and
  `dir-pick` exist as separate sources precisely so "supply a value"
  is the source's decision rather than the caller's. This names
  where such a value lands.

  `none` leaves the target as whatever surface was captured at open.
- `query`: `option<string>` — CD.6a: text the query starts with. For a static source it narrows the
  rows from the first frame (emacs's `completing-read` initial input);
  org-roam's node insert seeds it from the active region. Appended
  last, so earlier fields keep their positions.

### record `set-lsp-log-level-payload`

```wit
record set-lsp-log-level-payload {
    server-id: option<string>,
    level: string,
}
```

### record `diffsplit-payload`

```wit
record diffsplit-payload {
    path: string,
    remote: option<string>,
}
```

### record `close-session-diffs-payload`

```wit
record close-session-diffs-payload {
    origin-session: u64,
    tab-name: string,
}
```

### record `expand-snippet-over-payload`

```wit
record expand-snippet-over-payload {
    snippet: string,
    range: range,
}
```

`expand-snippet-over`'s payload: the snippet's identity (as the
snippet picker's rows carry it) and the text to expand it around.

**Fields**

- `snippet`: `string`
- `range`: [`range`](#record-range)

### enum `apply-target`

```wit
enum apply-target {
    current-tab,
    new-tab,
}
```

Where `apply-layout` puts its tabs. Mirrors
`lattice_core::ui::layout::ApplyTarget`.

**Cases**

- `current-tab` — The first tab replaces the current tab's panes; any further tabs
  open after it.
- `new-tab` — Every tab opens as a new tab after the current one.

### variant `buffer-ref`

```wit
variant buffer-ref {
    id(u32),
    name(string),
}
```

A buffer a layout pane shows, by id or by name.

### variant `pane-content`

```wit
variant pane-content {
    existing(u32),
    buffer(buffer-ref),
    file(string),
    command(string),
    synthetic(open-synthetic-buffer-payload),
    empty,
}
```

What a layout pane shows. Mirrors `lattice_core::ui::layout::PaneContent`.

**Cases**

- `existing`: `u32` — A pane that exists now, by its id from `layout.snapshot`, kept with
  its cursor, scroll and history.
- `buffer`: [`buffer-ref`](#variant-buffer-ref) — An open buffer.
- `file`: `string` — A file, opened as `:e` opens it. In a posted layout it must be an
  absolute path inside the plugin's `fs` grants, as a posted open
  must; a layout returned from a command the user ran opens what it
  names, as that command would.
- `command`: `string` — An ex-command run with the pane focused once the layout is on
  screen: whatever buffer it opens is the pane's.
- `synthetic`: [`open-synthetic-buffer-payload`](#record-open-synthetic-buffer-payload) — A named synthetic buffer, with `open-synthetic-buffer`'s fields
  and meaning: made and seeded if it is not there, shown if it is.
  A mode's own view in a pane the layout chose for it.
- `empty` — An empty buffer, as `:new` makes.

### record `layout-pane`

```wit
record layout-pane {
    content: pane-content,
    focus: bool,
}
```

A pane of a layout.

**Fields**

- `content`: [`pane-content`](#variant-pane-content)
- `focus`: `bool` — Whether focus ends here. At most one pane of a tab; with none the
  first pane takes it.

### record `layout-split`

```wit
record layout-split {
    orientation: split-orientation,
    children: list<u32>,
}
```

A split of a layout, n-ary: three columns are one split.

**Fields**

- `orientation`: [`split-orientation`](#enum-split-orientation)
- `children`: `list<u32>` — Indices into the tab's `nodes`, first (top or left) first.

### variant `layout-node-kind`

```wit
variant layout-node-kind {
    split(layout-split),
    pane(layout-pane),
}
```

A node of a layout tab.

**Cases**

- `split`: [`layout-split`](#record-layout-split)
- `pane`: [`layout-pane`](#record-layout-pane)

### record `layout-node`

```wit
record layout-node {
    kind: layout-node-kind,
    size: option<size>,
}
```

One node of a tab's tree. WIT has no recursive types, so a tree crosses
as a flat list, root first, each split naming its children by index.

**Fields**

- `kind`: [`layout-node-kind`](#variant-layout-node-kind)
- `size`: `option<size>` — Its size in its parent split; `none` shares what the sized siblings
  leave equally. Ignored on the root.

### record `layout-tab`

```wit
record layout-tab {
    label: option<string>,
    nodes: list<layout-node>,
}
```

One tab of a layout. Mirrors `lattice_core::ui::layout::TabSpec`.

**Fields**

- `label`: `option<string>` — The tab's label; `none` derives it from the focused buffer.
- `nodes`: `list<layout-node>` — The tree, root first. Every node but the root is some split's child
  exactly once; anything else is refused.

### record `tab-version`

```wit
record tab-version {
    tab: u32,
    shape: u64,
}
```

A tab as a `layout.snapshot` saw it: its id and shape stamp.
Mirrors `lattice_core::ui::layout::TabVersion`.

### record `apply-layout-payload`

```wit
record apply-layout-payload {
    tabs: list<layout-tab>,
    target: apply-target,
    if-unchanged: option<tab-version>,
}
```

`effect::apply-layout`'s fields.

**Fields**

- `tabs`: `list<layout-tab>`
- `target`: [`apply-target`](#enum-apply-target)
- `if-unchanged`: `option<tab-version>` — Apply only if the current tab is still this one, unchanged. A
  layout that re-arranges the panes a snapshot listed sets it from
  that snapshot: if a pane was split off since, applying would drop
  it, so the host refuses the layout whole and says so instead.

### variant `rule-tier`

```wit
variant rule-tier {
    project(string),
    user,
}
```

Which tier a plugin's placement rules are consulted in. A project's
rules come first, then the user's, then `init.rs`'s, then the host's
defaults; the first match wins. `init.rs` publishes into its own tier
whichever it names here. Mirrors `lattice_core::ui::display::RuleTier`.

**Cases**

- `project`: `string` — A project's rules, by the project's root, an absolute path as
  `project.root-for-buffer` gives it. They place only what opens in
  that project: a file under it, or anything else while the active
  buffer is in it. Each root's set is its own, so publishing one
  project's rules leaves another's in force.
- `user`

### record `rule-match`

```wit
record rule-match {
    source: option<string>,
    major: option<string>,
    name: option<string>,
    path: option<string>,
}
```

What a placement rule matches. Every field given must match; a rule
that gives none is refused, since it would match every open. Mirrors
`lattice_core::ui::display::RuleMatch`.

**Fields**

- `source`: `option<string>` — The request's source id, exactly (`terminal`, `org.export`).
- `major`: `option<string>` — The buffer's major mode id, exactly.
- `name`: `option<string>` — A glob over the buffer's name (`*compilation*`).
- `path`: `option<string>` — A glob over the buffer's file path, read as a `.gitignore` line:
  no `/` matches a file name anywhere, a leading `/` anchors it at
  the root, otherwise it matches trailing components (`src/*.rs`).

### record `placement-rule`

```wit
record placement-rule {
    matches: rule-match,
    place: placement,
    focus: option<bool>,
    reuse: bool,
}
```

One placement rule: where the buffers it matches go. Mirrors
`lattice_core::ui::display::PlacementRule`.

**Fields**

- `matches`: [`rule-match`](#record-rule-match)
- `place`: [`placement`](#variant-placement)
- `focus`: `option<bool>` — Whether focus moves to what it places, overriding the request;
  `none` keeps the request's choice.
- `reuse`: `bool` — Show it in the pane this rule last placed one in, while that pane
  is still in the tab, so repeated opens replace each other.

### record `set-placement-rules-payload`

```wit
record set-placement-rules-payload {
    tier: rule-tier,
    rules: list<placement-rule>,
}
```

**Fields**

- `tier`: [`rule-tier`](#variant-rule-tier)
- `rules`: `list<placement-rule>` — In the order they are tried.

### enum `form-outcome`

```wit
enum form-outcome {
    done,
    kept,
    pending,
}
```

How a form's submit went — mirrors `lattice_grammar::FormOutcome`.

### record `form-settled-payload`

```wit
record form-settled-payload {
    buffer: u32,
    outcome: form-outcome,
}
```

`effect::form-settled`'s fields.

**Fields**

- `buffer`: `u32` — The form, as `focus-buffer` names a buffer.
- `outcome`: [`form-outcome`](#enum-form-outcome) — `done` or `kept`; `pending` is ignored with a warning.

### variant `viewport-pos`

```wit
variant viewport-pos {
    top,
    middle,
    bottom,
}
```

Mirrors `lattice_grammar::app_effect::ViewportPos` (`H`/`M`/`L`).

### variant `scroll-pos`

```wit
variant scroll-pos {
    top,
    center,
    bottom,
}
```

Mirrors `lattice_grammar::app_effect::ScrollPos` (`zt`/`zz`/`zb`).

### variant `pane-direction`

```wit
variant pane-direction {
    left,
    down,
    up,
    right,
}
```

Mirrors `lattice_grammar::app_effect::PaneDirection`.

### variant `insert-line-edit`

```wit
variant insert-line-edit {
    cursor-line-start,
    cursor-line-end,
    cursor-char-left,
    cursor-char-right,
    delete-word-backward,
    delete-to-line-start,
    kill-to-line-end,
    indent-line,
    dedent-line,
}
```

Mirrors `lattice_grammar::app_effect::InsertLineEdit` — the `<C-a>`,
`<C-e>`, `<C-b>`, `<C-f>`, `<C-w>`, `<C-u>`, `<C-k>`, `<C-t>`, `<C-d>`
readline/vim line-editing family within Insert mode.

### variant `hscroll`

```wit
variant hscroll {
    columns(bool),
    half-screen(bool),
    cursor-to-edge(bool),
}
```

Mirrors `lattice_grammar::app_effect::HScroll` (vim `z{l,h,L,H,s,e}`).
Each arm's bool is the native struct field: `columns`/`half-screen`
carry `right`, `cursor-to-edge` carries `end`.

### record `narrow-lines-payload`

```wit
record narrow-lines-payload {
    start-line: u32,
    end-line: u32,
}
```

Mirrors `AppEffect::NarrowLines` and `AppEffect::CreateFold`: a
pre-resolved inclusive 0-based line span.

### enum `format-intent`

```wit
enum format-intent {
    indent,
    reflow,
    reformat,
}
```

RF.5b: which of the three formatting jobs a range wants done.

Mirrors `lattice_core::FormatIntent`. Separate values rather than
one "format" because they are not substitutable: an indent that
reflows is destructive, and a reformatter asked to reflow prose
mostly does nothing. See `docs/dev/architecture/text-reflow.md` §2.

**Cases**

- `indent` — Leading whitespace only (`=`).
- `reflow` — Line breaks within a paragraph (`gq` / `gw`).
- `reformat` — Anything the formatter likes (`:format`, `g=`).

### record `format-range-payload`

```wit
record format-range-payload {
    intent: format-intent,
    start-line: u32,
    end-line: u32,
}
```

Mirrors `AppEffect::FormatRange` — an operator has resolved its
range and the buffer's chain says a non-native provider owns it.

**Fields**

- `intent`: [`format-intent`](#enum-format-intent)
- `start-line`: `u32`
- `end-line`: `u32`

### record `open-provider-view-payload`

```wit
record open-provider-view-payload {
    provider: string,
    argument: option<string>,
    scan-args: list<string>,
}
```

AG.1: what `app-effect::open-provider-view` carries.

`provider` is the name a provider registered on the generic
provider-view seam (`"agenda"`, `"search"`).

`argument` is the **host-interpreted** parameter: a root for the agenda,
a query for search. One free-text string rather than the full recursive
`Args` shape a command handler receives, because mirroring that enum
here would cost a second args encoding on the boundary to express cases
no provider has. A native caller passing anything richer is refused with
a typed error rather than silently flattened, which is the
`NarrowTrigger` precedent.

`scan-args` (OA.11a) is the **guest-interpreted** one, passed through to
a scan source's `begin` verbatim and never read by the host.

Two slots because they have two owners, and conflating them breaks. The
host must understand `argument` — it does the walk, and it *replaces*
the source's roots with it. So a guest sending a command key down that
slot would set the scan root to a path that does not exist and quietly
cover nothing. `scan-args` is the channel for anything only the guest
can read.

Empty `scan-args` reproduces the pre-OA.11a boundary exactly: the
payload maps to `Args::None` / `Args::String`, so every existing trigger
is unchanged.

### record `put-spec`

```wit
record put-spec {
    before: bool,
    cursor-after: bool,
    indent: bool,
}
```

Mirrors `lattice_grammar::app_effect::PutSpec`: how a put (`p` and
its relatives) places text and leaves the cursor. All false is plain
`p`. `before` is `P`; `cursor-after` is `gp` / `gP` (the cursor lands
just after the new text); `indent` is `]p` / `[p` (linewise text is
re-indented to the current line).

### record `put-line-payload`

```wit
record put-line-payload {
    register: option<char>,
    before: bool,
    line: option<u32>,
}
```

Mirrors `AppEffect::PutLine` (`:[line]pu[t][!] [x]`): put `register`
(the unnamed one when absent) as whole lines below `line` (0-based;
the cursor's line when absent), or above it when `before`.

### variant `app-effect`

```wit
variant app-effect {
    quit,
    match-bracket,
    toggle-case-at-cursor,
    open-line-below,
    open-line-above,
    search-next,
    search-previous,
    jump-history-back,
    jump-history-forward,
    pane-history-back,
    pane-history-forward,
    walk-mark-history-back,
    walk-mark-history-forward,
    tag-stack-pop,
    open-fold-at-cursor,
    close-fold-at-cursor,
    toggle-fold-at-cursor,
    open-all-folds,
    close-all-folds,
    cycle-fold-at-cursor,
    cycle-folds-global,
    goto-parent-fold,
    delete-fold-at-cursor,
    goto-next-fold,
    goto-prev-fold,
    toggle-fold-enable,
    open-folds-recursively,
    close-folds-recursively,
    delete-folds-recursively,
    undo,
    redo,
    repeat-last-change,
    page-down,
    page-up,
    half-page-down,
    half-page-up,
    scroll-line-up,
    scroll-line-down,
    redraw-screen,
    open-command-picker,
    enter-command-line,
    oil-navigate-up,
    reselect-last-visual,
    swap-visual-ends,
    paste-after,
    paste-before,
    put(put-spec),
    put-over-selection(bool),
    put-line(put-line-payload),
    enter-append,
    enter-insert-first-non-blank,
    enter-append-end-of-line,
    display-line-down,
    display-line-up,
    display-line-start,
    display-line-end,
    create-fold-from-visual,
    delete-char-backward,
    completion-trigger,
    exit-visual,
    replace-undo-last,
    enter-mode(modal-state),
    enter-visual(visual-kind),
    enter-select(visual-kind),
    enter-search(search-direction),
    search-word-under-cursor(search-direction),
    jump-viewport(viewport-pos),
    scroll-cursor-to(scroll-pos),
    horizontal-scroll(hscroll),
    insert-line-edit(insert-line-edit),
    join-lines(bool),
    find-repeat(bool),
    insert-newline,
    insert-tab,
    overwrite-char(char),
    set-mark(char),
    jump-to-mark-line(char),
    jump-to-mark-exact(char),
    select-register(register),
    start-macro-record(char),
    play-macro(char),
    play-last-macro,
    absorb-operator-prefix(u64),
    split-pane-horizontal,
    split-pane-vertical,
    close-pane,
    only-pane,
    toggle-zoom-pane,
    navigate-pane(pane-direction),
    next-pane,
    prev-pane,
    next-tab,
    prev-tab,
    go-to-tab(u32),
    new-tab,
    new-tab-at(string),
    terminal-spawn(option<string>),
    terminal-spawn-in-new-tab(option<string>),
    move-pane-to-new-tab,
    close-tab,
    only-tab,
    move-tab(u32),
    picker-accept-in-split,
    picker-accept-in-vsplit,
    picker-accept-in-tab,
    equalize-panes,
    grow-pane-height,
    shrink-pane-height,
    grow-pane-width,
    shrink-pane-width,
    completion-next,
    completion-prev,
    completion-accept,
    completion-cancel,
    completion-cancel-and-exit-insert,
    completion-toggle-docs,
    completion-docs-scroll-down,
    completion-docs-scroll-up,
    completion-accept-then-insert(char),
    snippet-next-placeholder,
    snippet-prev-placeholder,
    completion-filter-to-source(string),
    completion-filter-clear,
    diff-get,
    diff-put,
    tutor-advance,
    tutor-retreat,
    multibuffer-expand(s32),
    narrow-widen,
    narrow-lines(narrow-lines-payload),
    create-fold(narrow-lines-payload),
    format-range(format-range-payload),
    search-trigger(string),
    search-refresh,
    open-provider-view(open-provider-view-payload),
}
```

Mirrors `lattice_grammar::app_effect::AppEffect` (PH7.3b2). `NarrowTrigger`
is absent by design (recursive `Range`; see the note above).

**Cases**

- `quit`
- `match-bracket`
- `toggle-case-at-cursor`
- `open-line-below`
- `open-line-above`
- `search-next`
- `search-previous`
- `jump-history-back`
- `jump-history-forward`
- `pane-history-back`
- `pane-history-forward`
- `walk-mark-history-back`
- `walk-mark-history-forward`
- `tag-stack-pop`
- `open-fold-at-cursor`
- `close-fold-at-cursor`
- `toggle-fold-at-cursor`
- `open-all-folds`
- `close-all-folds`
- `cycle-fold-at-cursor`
- `cycle-folds-global`
- `goto-parent-fold`
- `delete-fold-at-cursor`
- `goto-next-fold`
- `goto-prev-fold`
- `toggle-fold-enable`
- `open-folds-recursively`
- `close-folds-recursively`
- `delete-folds-recursively`
- `undo`
- `redo`
- `repeat-last-change`
- `page-down`
- `page-up`
- `half-page-down`
- `half-page-up`
- `scroll-line-up`
- `scroll-line-down`
- `redraw-screen`
- `open-command-picker`
- `enter-command-line`
- `oil-navigate-up`
- `reselect-last-visual`
- `swap-visual-ends`
- `paste-after`
- `paste-before`
- `put`: [`put-spec`](#record-put-spec) — `gp` / `gP` / `]p` / `[p` (and plain `p` / `P`, spelled as a spec).
- `put-over-selection`: `bool` — Visual `p` / `P`: replace the selection with the register. The
  bool is `keep-register` — true for `P`, which discards the
  replaced text instead of making it the unnamed register.
- `put-line`: [`put-line-payload`](#record-put-line-payload) — `:put`.
- `enter-append`
- `enter-insert-first-non-blank`
- `enter-append-end-of-line`
- `display-line-down`
- `display-line-up`
- `display-line-start`
- `display-line-end`
- `create-fold-from-visual`
- `delete-char-backward`
- `completion-trigger`
- `exit-visual`
- `replace-undo-last`
- `enter-mode`: [`modal-state`](#variant-modal-state)
- `enter-visual`: [`visual-kind`](#variant-visual-kind)
- `enter-select`: [`visual-kind`](#variant-visual-kind)
- `enter-search`: [`search-direction`](#variant-search-direction)
- `search-word-under-cursor`: [`search-direction`](#variant-search-direction)
- `jump-viewport`: [`viewport-pos`](#variant-viewport-pos)
- `scroll-cursor-to`: [`scroll-pos`](#variant-scroll-pos)
- `horizontal-scroll`: [`hscroll`](#variant-hscroll)
- `insert-line-edit`: [`insert-line-edit`](#variant-insert-line-edit)
- `join-lines`: `bool`
- `find-repeat`: `bool`
- `insert-newline`
- `insert-tab`
- `overwrite-char`: `char`
- `set-mark`: `char`
- `jump-to-mark-line`: `char`
- `jump-to-mark-exact`: `char`
- `select-register`: [`register`](#variant-register)
- `start-macro-record`: `char`
- `play-macro`: `char`
- `play-last-macro`
- `absorb-operator-prefix`: `u64`
- `split-pane-horizontal`
- `split-pane-vertical`
- `close-pane`
- `only-pane`
- `toggle-zoom-pane`
- `navigate-pane`: [`pane-direction`](#variant-pane-direction)
- `next-pane`
- `prev-pane`
- `next-tab`
- `prev-tab`
- `go-to-tab`: `u32`
- `new-tab`
- `new-tab-at`: `string`
- `terminal-spawn`: `option<string>`
- `terminal-spawn-in-new-tab`: `option<string>`
- `move-pane-to-new-tab`
- `close-tab`
- `only-tab`
- `move-tab`: `u32`
- `picker-accept-in-split`
- `picker-accept-in-vsplit`
- `picker-accept-in-tab`
- `equalize-panes`
- `grow-pane-height`
- `shrink-pane-height`
- `grow-pane-width`
- `shrink-pane-width`
- `completion-next`
- `completion-prev`
- `completion-accept`
- `completion-cancel`
- `completion-cancel-and-exit-insert`
- `completion-toggle-docs`
- `completion-docs-scroll-down`
- `completion-docs-scroll-up`
- `completion-accept-then-insert`: `char`
- `snippet-next-placeholder`
- `snippet-prev-placeholder`
- `completion-filter-to-source`: `string`
- `completion-filter-clear`
- `diff-get`
- `diff-put`
- `tutor-advance`
- `tutor-retreat`
- `multibuffer-expand`: `s32`
- `narrow-widen`
- `narrow-lines`: [`narrow-lines-payload`](#record-narrow-lines-payload)
- `create-fold`: [`narrow-lines-payload`](#record-narrow-lines-payload) — VM.3h: vim's `zf` operator. A closed fold over the span.
- `format-range`: [`format-range-payload`](#record-format-range-payload) — RF.5b: hand a resolved line range to the buffer's
  `format.{indent,reflow,reformat}` chain. Emitted by `=`, `gq`
  and `g=` when the winning rung is not `native`; the host runs
  the provider asynchronously and applies a minimal edit set.
- `search-trigger`: `string`
- `search-refresh`
- `open-provider-view`: [`open-provider-view-payload`](#record-open-provider-view-payload) — AG.1: open a registered provider's multibuffer view by name.

  Withheld from this mirror until now, on the reasoning that letting a
  plugin open any registered provider by name is a capability question
  belonging with the host's capability model. The precedent had
  already answered it: `effect::open-picker` and
  `effect::open-transient` both let a guest open any registered source
  by name, ungated, and this is the same authority in the same shape.
  Withholding it did not withhold the capability — it only made the
  one seam that needed it borrow a host ex-command instead.

  What that borrowing cost is the reason this landed: a plugin whose
  trigger is a host command cannot name it. The agenda's `:agenda`
  therefore had a generic name for a feature every user calls
  `org-agenda`, and the plugin could not fix that from its own side.

### variant `effect`

```wit
variant effect {
    none,
    declined,
    edits(list<applied-edit>),
    apply-edit(apply-edit-payload),
    write-to-file(write-to-file-payload),
    selection-change(selection-set),
    cursor-move(position),
    confirm(confirm-payload),
    open-prompt(open-prompt-payload),
    open-transient(open-transient-payload),
    yank(yank-payload),
    enter-mode(modal-state),
    save-buffer(option<string>),
    quit-editor(quit-payload),
    open-buffer(open-buffer-payload),
    open-buffer-at(open-buffer-at-payload),
    open-external-uri(string),
    open-buffer-at-column(open-buffer-at-column-payload),
    spawn-terminal(spawn-terminal-payload),
    terminal-input(list<u8>),
    set-option(string),
    set-local-option(string),
    set-global-option(string),
    clear-search-highlight,
    set-colorscheme(string),
    echo(echo-payload),
    show-diagnostics-popup(list<tuple<string, u8>>),
    lsp(lsp-request),
    echo-registers,
    echo-marks,
    substitute(substitute-payload),
    delete-current-line,
    describe-command(describe-command-payload),
    describe-buffer,
    apropos(string),
    describe-key(string),
    list-keymap,
    buffer-next,
    buffer-prev,
    list-buffers,
    open-buffer-picker,
    open-picker(open-picker-payload),
    buffer-delete(bool),
    open-file-tree(option<string>),
    close-file-tree,
    open-oil(option<string>),
    describe-option(string),
    describe-element(string),
    list-options,
    describe-plugin-api(option<string>),
    list-plugin-apis,
    export-plugin-api(option<string>),
    list-commands,
    describe-plugin(string),
    list-plugins,
    open-hover(string),
    dismiss-popup,
    dismiss-popup-named(string),
    open-popup(open-popup-payload),
    open-help-topic(option<string>),
    list-diagnostics,
    next-diagnostic,
    prev-diagnostic,
    open-lsp-log(option<string>),
    open-messages,
    open-dashboard,
    toggle-lsp-trace(string),
    open-lsp-trace-log(option<string>),
    lsp-status,
    lsp-server-log-listing,
    lsp-restart(string),
    lsp-progress-cancel(option<string>),
    lsp-expand-region,
    lsp-shrink-region,
    set-lsp-log-level(set-lsp-log-level-payload),
    lsp-log-clear(option<string>),
    lsp-document-symbol,
    lsp-workspace-symbol(string),
    lsp-incoming-calls,
    lsp-outgoing-calls,
    lsp-supertypes,
    lsp-subtypes,
    lsp-moniker,
    lsp-code-lens,
    lsp-color-presentation,
    lsp-format,
    lsp-format-range,
    lsp-signature-help,
    lsp-complete,
    lsp-rename(string),
    lsp-code-action(code-action-request),
    expand-snippet(range),
    expand-snippet-over(expand-snippet-over-payload),
    reload-snippets,
    describe-events,
    describe-diff,
    diff-open,
    diff-off(bool),
    diffthis,
    diffsplit(diffsplit-payload),
    diff-get-cmd(option<u32>),
    diff-put-cmd(option<u32>),
    diff-accept,
    diff-reject,
    diff-accept-all,
    diff-reject-all,
    close-session-diffs(close-session-diffs-payload),
    close-all-session-diffs(u64),
    next-hunk,
    prev-hunk,
    describe-event(string),
    list-modes,
    describe-mode(string),
    describe-active-modes,
    describe-active-bindings,
    describe-option-resolution(string),
    customize(option<string>),
    tutor(option<u32>),
    toggle-mode(string),
    app-action(app-effect),
    record-jump,
    open-ai-log(option<string>),
    open-synthetic-buffer(open-synthetic-buffer-payload),
    focus-buffer(u32),
    invoke-command(command-ref),
    track-range(track-range-payload),
    untrack-range(untrack-range-payload),
    insert-snippet(insert-snippet-payload),
    display-buffer(display-buffer-payload),
    form(form-outcome),
    form-settled(form-settled-payload),
    apply-layout(apply-layout-payload),
    set-placement-rules(set-placement-rules-payload),
}
```

Mirrors `lattice_grammar::effect::Effect` (§4.4). Every arm is pure data;
`Many`/`Global`/`AppAction` are absent by design (see the note above).

**Cases**

- `none`
- `declined` — AP.0.2: the action DECLINES the chord (it did nothing) — the
  dispatcher re-resolves as if this action's keymap layer weren't there,
  falling through to the next binding. Distinct from `none` (a no-op
  that consumes the chord). A guest returns `[declined]` to fall through.
- `edits`: `list<applied-edit>`
- `apply-edit`: [`apply-edit-payload`](#record-apply-edit-payload)
- `write-to-file`: [`write-to-file-payload`](#record-write-to-file-payload) — XF.4: move text into another file. See `write-to-file-payload`.
- `selection-change`: [`selection-set`](#record-selection-set)
- `cursor-move`: [`position`](#record-position)
- `confirm`: [`confirm-payload`](#record-confirm-payload) — IX.3: ask the user a yes/no question, then dispatch an action.
  Available to plugins because asking the user something is
  table stakes, not an advanced capability.
- `open-prompt`: [`open-prompt-payload`](#record-open-prompt-payload) — IX.5: ask the user for a line of text, then dispatch an
  action with it. The other half of "a plugin can collect
  input" — without it a guest can only ask yes/no questions.
- `open-transient`: [`open-transient-payload`](#record-open-transient-payload) — IX.6: open a named transient menu. The payload names the
  *source* the owning crate registered with the
  `TransientSourceRegistry`, not a menu structure — the menu is
  built host-side from that registration, so a guest opens its
  own menu by naming it rather than by shipping a spec across
  on every press.

  TR.3a: it also carries the ARGUMENTS the open was requested
  with, which reach the builder as `transient-context.args`.
  Without them a menu cannot drill down — a row that opens a
  second menu has no way to say what it opened it FOR, and the
  builder would have to keep the answer in guest memory where
  nothing clears it.
- `yank`: [`yank-payload`](#record-yank-payload)
- `enter-mode`: [`modal-state`](#variant-modal-state)
- `save-buffer`: `option<string>`
- `quit-editor`: [`quit-payload`](#record-quit-payload)
- `open-buffer`: [`open-buffer-payload`](#record-open-buffer-payload)
- `open-buffer-at`: [`open-buffer-at-payload`](#record-open-buffer-at-payload)
- `open-external-uri`: `string`
- `open-buffer-at-column`: [`open-buffer-at-column-payload`](#record-open-buffer-at-column-payload)
- `spawn-terminal`: [`spawn-terminal-payload`](#record-spawn-terminal-payload) — OB.3a: a `cmd-line` is a process, so it needs the unbound
  `proc:spawn`; without one, the user's own shell opens. A non-empty
  `env` needs `proc:spawn` too: a variable is code in the shell it
  reaches (`BASH_ENV`, `PROMPT_COMMAND`).
- `terminal-input`: `list<u8>` — Bytes written to the focused terminal. Typed into a shell, they are
  a command it runs, so this needs the unbound `proc:spawn`.
- `set-option`: `string` — OB.3a: refused (with a warning) for an option a plugin's grant
  follows (`fs:write:{opt}`, `proc:spawn:{opt}`) — those are the
  user's to set. So are `set-local-option` / `set-global-option`.
- `set-local-option`: `string`
- `set-global-option`: `string`
- `clear-search-highlight`
- `set-colorscheme`: `string`
- `echo`: [`echo-payload`](#record-echo-payload)
- `show-diagnostics-popup`: `list<tuple<string, u8>>`
- `lsp`: [`lsp-request`](#variant-lsp-request)
- `echo-registers`
- `echo-marks`
- `substitute`: [`substitute-payload`](#record-substitute-payload)
- `delete-current-line`
- `describe-command`: [`describe-command-payload`](#record-describe-command-payload)
- `describe-buffer`
- `apropos`: `string`
- `describe-key`: `string`
- `list-keymap`
- `buffer-next`
- `buffer-prev`
- `list-buffers`
- `open-buffer-picker`
- `open-picker`: [`open-picker-payload`](#record-open-picker-payload)
- `buffer-delete`: `bool`
- `open-file-tree`: `option<string>`
- `close-file-tree`
- `open-oil`: `option<string>`
- `describe-option`: `string`
- `describe-element`: `string`
- `list-options`
- `describe-plugin-api`: `option<string>` — PI.2: plugin-API introspection help effects.
- `list-plugin-apis`
- `export-plugin-api`: `option<string>`
- `list-commands`
- `describe-plugin`: `string`
- `list-plugins`
- `open-hover`: `string`
- `dismiss-popup`
- `dismiss-popup-named`: `string` — Dismiss the popup only if it is the named one; a no-op otherwise.
  `dismiss-popup` is the user's verb ("close what I am looking at");
  this is the one a mode uses when it dismisses on its own schedule,
  where the slot may hold someone else's popup by the time the effect
  lands. See `Effect::DismissPopupNamed` for the bug that motivated it.
- `open-popup`: [`open-popup-payload`](#record-open-popup-payload)
- `open-help-topic`: `option<string>`
- `list-diagnostics`
- `next-diagnostic`
- `prev-diagnostic`
- `open-lsp-log`: `option<string>`
- `open-messages`
- `open-dashboard`
- `toggle-lsp-trace`: `string`
- `open-lsp-trace-log`: `option<string>`
- `lsp-status`
- `lsp-server-log-listing`
- `lsp-restart`: `string`
- `lsp-progress-cancel`: `option<string>`
- `lsp-expand-region`
- `lsp-shrink-region`
- `set-lsp-log-level`: [`set-lsp-log-level-payload`](#record-set-lsp-log-level-payload)
- `lsp-log-clear`: `option<string>`
- `lsp-document-symbol`
- `lsp-workspace-symbol`: `string`
- `lsp-incoming-calls`
- `lsp-outgoing-calls`
- `lsp-supertypes`
- `lsp-subtypes`
- `lsp-moniker`
- `lsp-code-lens`
- `lsp-color-presentation`
- `lsp-format`
- `lsp-format-range`
- `lsp-signature-help`
- `lsp-complete`
- `lsp-rename`: `string`
- `lsp-code-action`: [`code-action-request`](#record-code-action-request) — Ask the attached server for code actions; they open as a picker.
  RF.3b widened it: every field `none` is the old unfiltered
  request at the cursor (or the live Visual selection).
- `expand-snippet`: [`range`](#record-range)
- `expand-snippet-over`: [`expand-snippet-over-payload`](#record-expand-snippet-over-payload) — SI.10: expand a named snippet around `range`, the range's text
  becoming its `$TM_SELECTED_TEXT` — what `gS` ends in.
- `reload-snippets`
- `describe-events`
- `describe-diff`
- `diff-open`
- `diff-off`: `bool`
- `diffthis`
- `diffsplit`: [`diffsplit-payload`](#record-diffsplit-payload)
- `diff-get-cmd`: `option<u32>`
- `diff-put-cmd`: `option<u32>`
- `diff-accept`
- `diff-reject`
- `diff-accept-all`
- `diff-reject-all`
- `close-session-diffs`: [`close-session-diffs-payload`](#record-close-session-diffs-payload)
- `close-all-session-diffs`: `u64`
- `next-hunk`
- `prev-hunk`
- `describe-event`: `string`
- `list-modes`
- `describe-mode`: `string`
- `describe-active-modes`
- `describe-active-bindings`
- `describe-option-resolution`: `string`
- `customize`: `option<string>`
- `tutor`: `option<u32>`
- `toggle-mode`: `string`
- `app-action`: [`app-effect`](#variant-app-effect)
- `record-jump`
- `open-ai-log`: `option<string>`
- `open-synthetic-buffer`: [`open-synthetic-buffer-payload`](#record-open-synthetic-buffer-payload)
- `focus-buffer`: `u32` — CD.1: show the buffer with this id in the active pane. The peer of
  `apply-edit`'s `target`: a guest can edit a buffer it knows only by
  id, and this shows one. An id that no longer names a buffer is a
  no-op. Appended last so existing variant indices do not move.
- `invoke-command`: [`command-ref`](#record-command-ref) — CD.3d: run a registered command — an action with typed args, else
  an ex line — AFTER the effects before it in the same batch. A
  write-to-file that does not land stops the batch, so work that must
  follow a successful write (deleting what was filed) goes here rather
  than in a host call, which runs before any effect is applied.
- `track-range`: [`track-range-payload`](#record-track-range-payload) — RF.4d: keep a range of a buffer's text in place across every edit
  — typed, an operator's, an undo, a language server's — and tint it
  while it is tracked. Read it back with `document.tracked-range`.
  The tint is the host's: no guest code runs to paint it. Appended
  last so existing variant indices do not move.
- `untrack-range`: [`untrack-range-payload`](#record-untrack-range-payload) — RF.4d: stop tracking a range, and its tint goes with it.
- `insert-snippet`: [`insert-snippet-payload`](#record-insert-snippet-payload) — RF.4e: expand a snippet body over a range of the active buffer,
  in one edit (one undo step), and start its session: the first
  stop is selected, and typing there types at every linked site.
  The peer of `expand-snippet-over`, which names a registered
  snippet; this one carries the body.
- `display-buffer`: [`display-buffer-payload`](#record-display-buffer-payload) — Show a buffer in a pane other than the active one and leave focus
  where it is: emacs's `display-buffer`, where the opens are
  `switch-to-buffer`. For output that lands while the user works
  elsewhere, as an export finishing after its chord does; a window
  that moved under the keys would lose them. A pane already showing
  the buffer, in any tab, is left as it is; otherwise the first
  placement rule matching the request places it, else `placement`
  does, and a synthetic buffer reuses a non-active pane whose major
  is its `mode-id` before a new one is made. A posted `file` must be an absolute path
  inside the plugin's `fs` grants, as a posted open must. Appended
  last so existing variant indices do not move.
- `form`: [`form-outcome`](#enum-form-outcome) — What a form's submit or discard cleanup did, reported among the
  effects it returns: `done` closes a compose form (or marks a view
  clean), `kept` leaves it open with its text, `pending` holds it
  until a `form-settled` for it arrives. Appended last so existing
  variant indices do not move.
- `form-settled`: [`form-settled-payload`](#record-form-settled-payload) — A pending submit finished, or a question a body asked was answered
  and acted on. Names its buffer, because by then the user may be
  anywhere.
- `apply-layout`: [`apply-layout-payload`](#record-apply-layout-payload) — Replace the current tab's panes, or open new tabs, with a layout in
  one step: no frame shows it half built. Nothing is closed; a buffer
  that loses its pane stays open. A pane whose content cannot be shown
  gets an empty buffer and the rest still applies; a malformed tree is
  refused whole, with the reason echoed. Appended last so existing
  variant indices do not move.
- `set-placement-rules`: [`set-placement-rules-payload`](#record-set-placement-rules-payload) — Publish this plugin's placement rules for one tier, replacing the
  set it last published there; an empty list leaves it none. The
  host matches them on every open, natively, never calling the
  plugin. A set with a rule that does not compile (a bad glob, a
  rule matching nothing) is refused whole and echoed, the previous
  set staying in force. The publisher is the plugin itself, and its
  sets go when it unloads. Appended last so existing variant
  indices do not move.

### variant `arg-kind`

```wit
variant arg-kind {
    string,
    char,
    bool,
    int,
    pattern,
    chord,
    body,
    raw,
}
```

Mirrors `lattice_grammar::args::ArgKind`.

### variant `arg-default`

```wit
variant arg-default {
    required,
    none,
    literal(arg-value),
    use-selection,
    use-cursor-word,
    use-last-response,
}
```

Mirrors `lattice_grammar::args::ArgDefault`. `literal` reuses `arg-value`.

**Cases**

- `required`
- `none`
- `literal`: [`arg-value`](#variant-arg-value)
- `use-selection`
- `use-cursor-word`
- `use-last-response`

### record `arg-spec`

```wit
record arg-spec {
    name: string,
    kind: arg-kind,
    doc: string,
    prompt: string,
    default: arg-default,
    completion: option<string>,
    picker: option<string>,
}
```

Mirrors `lattice_grammar::args::ArgSpec`. Native `name`/`doc`/`prompt`/
`completion` are `&'static str`; the host adapter interns the plugin's
owned strings at registration (`Box::leak`, bounded by loaded-source count
— see the slice plan note on hot-reload).

**Fields**

- `name`: `string`
- `kind`: [`arg-kind`](#variant-arg-kind)
- `doc`: `string`
- `prompt`: `string`
- `default`: [`arg-default`](#variant-arg-default)
- `completion`: `option<string>` — A registered COMPLETION source (`gen:files`, ...) — inline
  candidates as the user types this argument. A builtin's name, or a
  list published with `grammar.register-completion-values`.
- `picker`: `option<string>` — YR.6: a registered PICKER source offered for this argument.

  Two fields because they name two registries, which is a
  decision rather than an oversight: a completion source is
  engine-shaped, a picker source is surface-shaped and needs
  `PickerContext`. An argument may set both — `<Tab>` completes
  inline, `<C-x><C-o>` opens the picker on the same question.

### record `multibuffer-view-excerpt`

```wit
record multibuffer-view-excerpt {
    path: string,
    start-line: u32,
    end-line: u32,
    header: string,
    match-count: option<u32>,
}
```

Mirrors `lattice_picker::source::PickerSourceSpec`. `live` opts the source
out of the picker's fuzzy refilter (the source owns filtering).
One row of a plugin-owned multibuffer view.

`path` names a FILE, not a buffer id. `Excerpt` carries a `BufferId`
and only the host can mint one — so the host opens (or reuses) the
document and adds it as this excerpt's source. A path is the stable
name both sides already share; `effect::write-to-file` resolves paths
to buffers for the same reason.

**Fields**

- `path`: `string`
- `start-line`: `u32` — 0-based, inclusive of `end-line`, matching `scanned-excerpt`.
- `end-line`: `u32`
- `header`: `string` — Rendered above this excerpt. **Empty renders no header row**, which
  is the entire grouping mechanism: a group is "title on the first
  excerpt of a run, empty on the rest". A pull guest computes the runs
  itself, because unlike a scan guest it can see the whole ordered set.
- `match-count`: `option<u32>` — The `· N matches` badge beside the header. `none` ⇒ no badge.

### variant `multibuffer-view-input`

```wit
variant multibuffer-view-input {
    pull,
    scan,
}
```

Where a view's rows come from. Declared on the spec rather than per
`build` call: the host must know BEFORE it calls anything, because a
scan view needs the walk driven and a pull view needs `build` invoked.
Per-call, the host would have to call `build` to learn it should not
have. It also matches the seam next door, where `extensions` and
`view-mode` are load-time facts and only `roots` is per-scan.

**Cases**

- `pull` — The guest already knows the answer — an index lookup, a computed
  set. The host calls `build` and renders what comes back.
- `scan` — The host walks, reads and parses; the guest classifies each file
  through `scanned-excerpt-source`.

  **No payload, deliberately.** An earlier draft carried the file
  extensions here and that was a second source of truth: a scan source
  already declares its own `extensions()`, and the walk reads them
  from the live sources. Two places to say it is one place to get it
  wrong.

  Kept as a separate input rather than folded into `pull` because the
  two are different COST MODELS, not two spellings of one. The host
  must read each file anyway to build the source document, so it reads
  once, parses once, and hands over text *and* tree: a 1-2 ms parse for
  a 217 ns copy (`benches/agenda_scan_input.rs`), and the guest needs
  no filesystem capability at all. A pull-only world makes the guest
  discover and read files itself, and reading node text back through
  the tree seam costs ~50 us per file — 200x the copy it avoided.

### record `multibuffer-view-spec`

```wit
record multibuffer-view-spec {
    id: string,
    doc: string,
    buffer-name: string,
    view-mode: option<string>,
    reuse: bool,
    input: multibuffer-view-input,
}
```

A view a plugin owns.

**Fields**

- `id`: `string` — The provider name. `app-effect::open-provider-view` and the view's
  own `gr` both reach it by this.
- `doc`: `string` — Shown in `:describe-command` and the provider listing.
- `buffer-name`: `string` — The view's buffer name — the GUEST's to choose (`*agenda*`,
  `*org-roam-backlinks*`). Host constants are what made the agenda's
  identity un-ownable.
- `view-mode`: `option<string>` — A minor mode to activate on the view, by name. This is where the
  view's chords and their handler bodies live, and it is a property of
  the VIEW rather than of how its rows were found. A name that is not
  registered warns through the ordinary activation path rather than
  failing the open — the rows are still worth showing.
- `reuse`: `bool` — Reuse one buffer across triggers (a second `:agenda` re-scans into
  the same buffer) or open a fresh view each time.
- `input`: [`multibuffer-view-input`](#variant-multibuffer-view-input)

### record `multibuffer-view-result`

```wit
record multibuffer-view-result {
    excerpts: list<multibuffer-view-excerpt>,
    summary: string,
}
```

What `build` returns.

**Fields**

- `excerpts`: `list<multibuffer-view-excerpt>` — In FINAL order — see `multibuffer-view-source.build`.
- `summary`: `string` — The headerline's terminal summary ("42 backlinks"). Returned with
  the rows rather than fetched by a second call: one crossing, and the
  count is a fact the guest already has.

### record `picker-source-spec`

```wit
record picker-source-spec {
    id: string,
    doc: string,
    args-schema: list<arg-spec>,
    args-hint: string,
    live: bool,
    create-label: option<string>,
    rooted: bool,
    delete-command: option<string>,
    history: option<string>,
}
```

**Fields**

- `id`: `string`
- `doc`: `string`
- `args-schema`: `list<arg-spec>`
- `args-hint`: `string`
- `live`: `bool`
- `create-label`: `option<string>` — OR.5: when set, the picker offers one synthetic **create** row
  whenever the query is non-empty — the offer to make the thing the
  user was looking for and did not find. `%s` in the label is replaced
  by the query.

  Two things about the row are load-bearing and neither is obvious.
  It appears whenever the query is non-empty, NOT only when nothing
  matches: offering it only on zero matches makes it impossible to
  create *Rust* while *Rust Async* exists, which is precisely when you
  most want to. And it is pinned last and never ranked, because a
  create row that could sort above a real match would let `<CR>`
  produce a duplicate through ranking noise — destructive rather than
  merely wrong.

  Accepting it hands `routing-payload::create(query)` to this source's
  `accept`, which decides what creation means. `none` — every source
  but roam's — behaves exactly as before.
- `rooted`: `bool` — PP.2: these results are scoped to a project / workspace root, so the
  picker prompt names the root it is operating on
  (`files ~/src/lattice> `).

  A DECLARATION, not an inference. The host resolves a root for every
  picker open — `picker-context.workspace-root` is always filled — so
  it could show one everywhere, and a path on a list that spans every
  open project is noise on the one line the user reads to know what
  they are looking at. Only the source knows whether the root is part
  of what its list MEANS.

  Set it when the answer to *"would these results be different in
  another project?"* is yes. `false` is the answer for a list that is
  global, buffer-local, or registry-wide — and for a source whose
  QUERY already names a path, where a root beside it would be a
  second and staler answer to the same question.
- `delete-command`: `option<string>` — PD.1: `<C-d>` — the ex-command that REMOVES the selected row from
  whatever backs this list, invoked with that row's routing argument.
  `none` leaves `<C-d>` doing nothing.

  The SOURCE owns the verb and the host owns only the key. `<C-s>` /
  `<C-v>` / `<C-t>` are host concerns — it knows how to open a thing
  in a split without asking. Deletion is not: only the source knows
  that removing a row from a project list means forgetting a root.
  Naming a command is how a source says so, and it is the same
  routing its rows already take, so declaring this needs no new seam
  and no new capability.

  **Not destructive to the filesystem, and must not be.** A project
  list forgets a path; deleting a directory is oil's job and the file
  tree's. A source whose delete verb touched disk would make `<C-d>`
  mean two very different things depending on which picker had focus.
- `history`: `option<string>` — The kind this source is the history of (`commands`, `shell`, a
  plugin's own `captures`), or `none` for every other picker.

  A history opens with `:history <kind>`, newest first, and NOT with
  `:picker`, which neither lists nor opens one: the two doors share
  the picker machinery and answer different questions ("find a
  thing" against "go back to something I did"). Declaring the kind
  is the whole of taking the second door. One word, lower case, and
  not a kind another source already declares.

### record `generate-context`

```wit
record generate-context {
    prefix: string,
    case-sensitive: bool,
    line-before-cursor: string,
    language: string,
}
```

Mirrors the crossable core of `lattice_completion::traits::GenerateContext`
(PH7.6). `buffer` (`&Buffer`) + `registry` (`&CommandRegistry`) do NOT
cross — a plugin generator that needs buffer text waits for the `document`
handle (the picker-source precedent); v1 carries the query prefix + the
case-sensitivity flag, which is all a produce-then-`match_and_rank`
generator needs (matching stays native — the sync-pipeline + paramount-#1
reason a plugin completion source is a GENERATOR, not four trait objects).
OR.7 widened this. `prefix` alone cannot answer *whether a source
applies* — org-roam's node source offers link targets only inside
`[[…]]`, and the anchor scan stops at `[`, so the prefix it receives
is indistinguishable from an ordinary word. The alternative was a
host-side `link-context` flag beside `path-context`, i.e. teaching
the host one plugin's syntax; `line-before-cursor` lets every source
answer for itself and the host stay ignorant.

**Fields**

- `prefix`: `string`
- `case-sensitive`: `bool`
- `line-before-cursor`: `string` — The cursor's line from its start up to the cursor, verbatim.
  The replacement region is still `[anchor, cursor]` — a source
  whose insert would cover more than the prefix must check that
  this string ends with its own opener plus `prefix`, and decline
  otherwise, or it will splice over the wrong span.
- `language`: `string` — The buffer's language id (`"org"`, `"rust"`, …); empty when no
  language is detected. A source registered by a plugin is offered
  to every buffer, so this is how it scopes itself to its own.

### record `completion-source-spec`

```wit
record completion-source-spec {
    id: string,
    doc: string,
    accepts-non-word-query: bool,
}
```

A completion source's identity — the `(name, doc)` pair `insert_generator`
stamps (`registry.rs`). Mirrors nothing structural; the host interns the
owned strings at registration like `picker-source-spec`.

**Fields**

- `id`: `string`
- `doc`: `string`
- `accepts-non-word-query`: `bool` — OR.7: keep the popup open when the query picks up a non-word
  character. Default behaviour dismisses there — right for
  identifier completion, wrong for a source completing phrases
  (org-roam node titles contain spaces, and the popup used to
  close at the first one).

### variant `open-target`

```wit
variant open-target {
    default,
    split,
    vsplit,
    tab,
}
```

Mirrors `lattice_picker::outcome::OpenTarget` (`<CR>`/`<C-s>`/`<C-v>`/`<C-t>`).

### record `resolve-diff-payload`

```wit
record resolve-diff-payload {
    primary: u32,
    accept: bool,
}
```

### record `lsp-instance-payload`

```wit
record lsp-instance-payload {
    server-id: string,
    workspace: string,
}
```

### record `show-message-action-payload`

```wit
record show-message-action-payload {
    request-id: u32,
    action-index: u32,
}
```

### record `snippet-row`

```wit
record snippet-row {
    id: string,
    over: option<range>,
}
```

A snippet row: the snippet's identity, and — for a `gS` wrap row
(snippet-integrity SI.10) — the text it expands around, which becomes
its `$TM_SELECTED_TEXT`. `none` expands at the cursor.

### record `ai-session-payload`

```wit
record ai-session-payload {
    provider: string,
    index: u32,
}
```

Mirrors `lattice_picker::RoutingPayload::AiSession` — the
`(provider, index)` key for opening the per-session AI log buffer.

### variant `routing-payload`

```wit
variant routing-payload {
    buffer(u32),
    resolve-diff(resolve-diff-payload),
    lsp-instance(lsp-instance-payload),
    lsp-location(location),
    lsp-completion(u32),
    lsp-code-action(u32),
    open-file(string),
    jump-in-buffer(jump-target),
    invoke-command(command-ref),
    paste-register(char),
    jump-to-mark(char),
    expand-snippet(snippet-row),
    accept-show-message-action(show-message-action-payload),
    lsp-code-lens(u32),
    color-presentation(u32),
    colorscheme(string),
    ai-session(ai-session-payload),
    pane-history-entry(u32),
    file-location(location),
    create(string),
}
```

Mirrors `lattice_picker::RoutingPayload` — the opaque token a source emits
per candidate and consumes in `accept`. All flat pure data; paths cross as
strings (a non-UTF-8 path is a typed error, §4.4).

**Cases**

- `buffer`: `u32`
- `resolve-diff`: [`resolve-diff-payload`](#record-resolve-diff-payload)
- `lsp-instance`: [`lsp-instance-payload`](#record-lsp-instance-payload)
- `lsp-location`: [`location`](#record-location)
- `lsp-completion`: `u32`
- `lsp-code-action`: `u32`
- `open-file`: `string`
- `jump-in-buffer`: [`jump-target`](#record-jump-target)
- `invoke-command`: [`command-ref`](#record-command-ref)
- `paste-register`: `char`
- `jump-to-mark`: `char`
- `expand-snippet`: [`snippet-row`](#record-snippet-row)
- `accept-show-message-action`: [`show-message-action-payload`](#record-show-message-action-payload)
- `lsp-code-lens`: `u32`
- `color-presentation`: `u32`
- `colorscheme`: `string`
- `ai-session`: [`ai-session-payload`](#record-ai-session-payload)
- `pane-history-entry`: `u32`
- `file-location`: [`location`](#record-location) — OR.6: a place in a file on disk. The peer `picker-accept-outcome`'s
  `jump-to-location` already had and this side lacked — without it a
  row standing for a position in a file can only carry `open-file`,
  which drops the line and lands at the top. Distinct from
  `lsp-location`, which is the same shape under a name that says where
  it came from.
- `create`: `string` — OR.5: the query the user typed, carried by the picker's synthetic
  create row. Verbatim — spaces and non-ASCII included — because the
  source is creating something the USER named, and trimming here would
  be the picker having an opinion about a namespace it does not own.

### record `buffer-entry`

```wit
record buffer-entry {
    id: u32,
    kind-label: string,
    path: option<string>,
    title: string,
    dirty: bool,
}
```

Mirrors `lattice_picker::context::BufferEntry`. `kind-label` is a display
string — the picker seam stays oblivious to `BufferKind` (CLAUDE.md rule).

### variant `position-source`

```wit
variant position-source {
    auto-jump,
    explicit-mark,
    plugin-push,
    named-mark(char),
}
```

Mirrors `lattice_picker::context::PositionSource`.

### record `position-entry`

```wit
record position-entry {
    buffer-id: u32,
    line: u32,
    col: u32,
    source: position-source,
}
```

Mirrors `lattice_picker::context::PositionEntry`.

**Fields**

- `buffer-id`: `u32`
- `line`: `u32`
- `col`: `u32`
- `source`: [`position-source`](#variant-position-source)

### record `symbol-location`

```wit
record symbol-location {
    name: string,
    line: u32,
    col: u32,
}
```

One tree-sitter symbol location `(name, line, byte-col)` — the owned form
of `ActiveBufferSnapshot::syntax_symbols`.

### record `active-buffer-snapshot`

```wit
record active-buffer-snapshot {
    buffer-id: u32,
    path: option<string>,
    language: option<string>,
    cursor: position,
    selection: option<tuple<position, position>>,
    syntax-symbols: list<symbol-location>,
}
```

Mirrors `lattice_picker::context::ActiveBufferSnapshot` (metadata only).
`buffer` (the rope) + `syntax_highlights` are deferred to the `document`
resource wiring (PH7.4c); a fuzzy-finder needs neither.

**Fields**

- `buffer-id`: `u32`
- `path`: `option<string>`
- `language`: `option<string>`
- `cursor`: [`position`](#record-position)
- `selection`: `option<tuple<position, position>>`
- `syntax-symbols`: `list<symbol-location>`

### record `picker-context`

```wit
record picker-context {
    active-buffer: active-buffer-snapshot,
    workspace-root: string,
    recent-files: list<string>,
    position-history: list<position-entry>,
    buffers: list<buffer-entry>,
    marks: list<tuple<char, position>>,
    registers: list<tuple<string, string>>,
}
```

Mirrors `lattice_picker::context::PickerContext` (the owned projection).

**Fields**

- `active-buffer`: [`active-buffer-snapshot`](#record-active-buffer-snapshot)
- `workspace-root`: `string`
- `recent-files`: `list<string>`
- `position-history`: `list<position-entry>`
- `buffers`: `list<buffer-entry>`
- `marks`: `list<tuple<char, position>>`
- `registers`: `list<tuple<string, string>>`

### record `transient-context`

```wit
record transient-context {
    major-mode: option<string>,
    minor-modes: list<string>,
    buffer: option<u32>,
    args: args,
}
```

Mirrors `lattice_picker::TransientContext` — where the menu was opened
from, so a builder can vary its rows. Host→guest only (a `project_*`
fn, the `picker-context` precedent); the guest never sends one back.

Deliberately NOT the cursor or the selection: a builder produces rows,
it does not act. Each row's action receives its own `ActionContext` at
FIRE time, when those are current.

**Fields**

- `major-mode`: `option<string>` — The active major's id, if the buffer has one. Emacs magit's
  `:if-mode` question.
- `minor-modes`: `list<string>` — The active minor ids — the looser `:if-derived` family test. A
  separate field from `major-mode` on purpose: a flat list of active
  mode ids can only answer one of the two questions.
- `buffer`: `option<u32>` — The buffer the menu was opened over. `none` mid-boot, where a
  builder degrades exactly as it does for the mode fields.
- `args`: [`args`](#variant-args) — TR.3a: the arguments the open carried
  (`effect::open-transient`'s payload).

  This is what lets a menu DRILL DOWN: org's capture menu has a
  row per template, and the fields menu that row opens needs to
  know which template it is collecting for. The alternative is
  guest memory, which `<Esc>` never clears — the next open would
  inherit the last one's subject.

### record `transient-action`

```wit
record transient-action {
    command: string,
    args: args,
}
```

An action row's target: a command **name** plus the arguments this
particular row fires it with.

A name, not an id, because a `CommandId` is host-issued and a plugin
must not be able to forge one — the host resolves the name against the
`CommandRegistry` at build time, and an unresolvable name drops that
row rather than failing the menu.

The args are per-ROW, which is the whole reason the slot exists: the
menu-wide `TransientState` projection cannot distinguish rows that
differ only in a parameter, and that is the shape a plugin menu has
(one row per capture template). `args::none` for a row that wants the
state projection instead, which is what every native row does.

**Fields**

- `command`: `string`
- `args`: [`args`](#variant-args)

### record `transient-argument`

```wit
record transient-argument {
    name: string,
    default: option<string>,
    prompt: string,
}
```

TR.3b: a field the menu collects before anything fires.

Pressing its key PARKS the whole menu, opens a one-line prompt, writes
the answer into the menu's state under `name`, and puts the menu back —
`<Esc>` cancels the value with the menu untouched. That mechanism is
the host's (`PendingTransientArgument` → `resume_parked_transient`) and
magit's argument rows already use it; this record is only what lets a
guest declare one.

It is what makes a template's `%^{Question}` expressible: several named
answers collected before one write, with the menu as the surface
throughout rather than a run of prompts the user cannot go back into.

**Fields**

- `name`: `string` — Key in the menu's state this answer lands under. Also what names
  it when the fired row's command has no `args-schema` — the rows'
  order is then the schema.
- `default`: `option<string>` — Pre-filled on first ask; `none` for an empty field. A re-edit
  always seeds with the value already held.
- `prompt`: `string` — The prompt's label.

### record `transient-flag`

```wit
record transient-flag {
    name: string,
    default: bool,
}
```

A boolean the menu toggles in place.

Pressing its key flips the value under `name` in the menu's state and
the menu stays open, as magit's `-a` / `-f` switches do. A fired action
whose command declares an `args-schema` slot named `name` receives it
as a `bool`, positioned by the schema. Org export's `C-s` (subtree) and
`C-b` (body only) are two.

**Fields**

- `name`: `string` — Key in the menu's state, and the schema slot it fills.
- `default`: `bool` — Its value when the menu opens. A guest that wants a toggle to stay
  set across opens keeps it in its store and sets this from it.

### variant `transient-item-kind`

```wit
variant transient-item-kind {
    action(transient-action),
    argument(transient-argument),
    flag(transient-flag),
    dismiss,
}
```

Mirrors `lattice_picker::TransientItemKind`. Crosses four of its six
variants; `submenu` / `variable` are deferred with reasons in
`plugin-transients.md` §5.

**Cases**

- `action`: [`transient-action`](#record-transient-action) — Fires a command and closes the menu.
- `argument`: [`transient-argument`](#record-transient-argument) — Collects a named value into the menu's state (TR.3b).
- `flag`: [`transient-flag`](#record-transient-flag) — Toggles a named boolean in the menu's state.
- `dismiss` — Closes the menu without firing anything. Free, and a menu with no
  `q` is a trap.

### record `transient-item`

```wit
record transient-item {
    key: list<string>,
    label: string,
    description: string,
    kind: transient-item-kind,
}
```

One row. `key` is a list of STRINGS, not chars: magit binds multi-key
rows (`, k`, `= f`) and the resolver walks them one keystroke at a
time, so a plugin gets the same expressiveness.

**Fields**

- `key`: `list<string>`
- `label`: `string`
- `description`: `string`
- `kind`: [`transient-item-kind`](#variant-transient-item-kind)

### record `transient-group`

```wit
record transient-group {
    label: string,
    items: list<transient-item>,
}
```

A named group of rows — one header, its items, one separator.

### record `transient-spec`

```wit
record transient-spec {
    title: string,
    groups: list<transient-group>,
    footer: option<string>,
}
```

Mirrors `lattice_picker::TransientSpec`, minus `preview`: that is a
`Box<dyn Fn(&TransientState) -> String>` and a closure has no WIT
form, so a guest-built menu has no live preview pane. Stated here
rather than discovered at bindgen.

### type `count`

```wit
type count = u32;
```

Mirrors `lattice_grammar::command::Count` — a repeat count. `Count(1)` is
the bare invocation; `has-explicit-count` on the motion context
disambiguates `G` from `1G`.

### enum `latency-class`

```wit
enum latency-class {
    reflex,
    display,
    background,
}
```

Mirrors `lattice_grammar::command::LatencyClass` (§5.2.5 budget class).

### variant `surface-form`

```wit
variant surface-form {
    keyword,
    delimiter(string),
}
```

Mirrors `lattice_grammar::registry::SurfaceForm`. `delimiter` carries the
canonical-syntax `hint` shown when the keyword form is (deliberately) a
hard error (`:s/pat/repl/`, `:g/pat/body`).

### record `motion-context`

```wit
record motion-context {
    buffer-id: u32,
    from: position,
    count: count,
    has-explicit-count: bool,
    args: args,
}
```

Mirrors `lattice_grammar::registry::MotionContext` (owned projection).
`from` is the cursor the motion evaluates from; `buffer-id` is the active
buffer's registry identity (mode-state lookups). Buffer text + the
tree-sitter resolver ride the `document` handle, not this record.

**Fields**

- `buffer-id`: `u32`
- `from`: [`position`](#record-position)
- `count`: [`count`](#type-count)
- `has-explicit-count`: `bool`
- `args`: [`args`](#variant-args)

### record `motion-result`

```wit
record motion-result {
    target: position,
    linewise: bool,
}
```

Mirrors `lattice_grammar::registry::MotionResult`. `linewise` expands the
resolved range to whole lines.

**Fields**

- `target`: [`position`](#record-position)
- `linewise`: `bool`

### record `operator-context`

```wit
record operator-context {
    buffer-id: u32,
    range: range,
    linewise: bool,
    register: register,
    count: count,
    args: args,
}
```

Mirrors `lattice_grammar::registry::OperatorContext` (owned projection).
The `&mut Document` is NOT a field — document mutation is expressed by the
returned `effect` (§4.5), and the operator reads text through the
`document` handle. `range` is the operator's target span (the
`lattice_protocol` position `range`, which crosses; the recursive grammar
`Range` is a dispatcher concern the guest never sees).

**Fields**

- `buffer-id`: `u32` — CM.3: the buffer being operated on — the `target` an `apply-edit`
  effect names. `action-context` and `motion-context` have always
  carried it; an operator did not, because a NATIVE operator mutates
  the document in place and never needs to name it. A plugin operator
  holds a read-only handle and must ask the host to apply, so without
  this it can read its range and never change it.
- `range`: [`range`](#record-range)
- `linewise`: `bool`
- `register`: [`register`](#variant-register)
- `count`: [`count`](#type-count)
- `args`: [`args`](#variant-args)

### record `text-object-context`

```wit
record text-object-context {
    at: position,
    count: count,
    args: args,
}
```

Mirrors `lattice_grammar::registry::TextObjectContext` (owned
projection). `at` is the cursor; buffer text + the scope/comment env ride
the `document` handle.

**Fields**

- `at`: [`position`](#record-position)
- `count`: [`count`](#type-count)
- `args`: [`args`](#variant-args)

### record `ex-command-context`

```wit
record ex-command-context {
    bang: bool,
    args: args,
    register: register,
    count: count,
    cursor: position,
    buffer-id: u32,
    range: option<range>,
}
```

Mirrors `lattice_grammar::registry::ExCommandContext` (owned projection).
The native symbolic `range` (recursive, `RangeBound::Offset { base:
Box<..> }`, a plugin `RangeId`) does not cross; `range` below is what
it RESOLVES to, which is all a command can act on.

**Fields**

- `bang`: `bool`
- `args`: [`args`](#variant-args)
- `register`: [`register`](#variant-register)
- `count`: [`count`](#type-count)
- `cursor`: [`position`](#record-position) — OC.10: where the caret sits when the `:` line is submitted, and the
  buffer it was submitted from — the two `action-context` below already
  carries.

  They are here because `apply-ex-command` returns `list<effect>` and
  `effect.apply-edit` names a `target` buffer id. Without these a guest
  could be handed that vocabulary and had no way to build a value for
  it, which is a seam that looks usable and is not. The native
  `ExCommandContext` gained `buffer-id` at MR.2 on the same reasoning —
  "a command reached that way was seeing strictly less than the same
  command reached by a chord" — and the mirror simply never followed.
- `buffer-id`: `u32`
- `range`: `option<range>` — RF.3c: the buffer range the command's `:` range names, half-open,
  resolved by the host; `none` without one. `:'<,'>` gives exactly
  what was selected: a charwise selection including the character
  its head is on, a linewise one to the end of its last line.
  Any other range (`:3,5`, `:.`, `:%`, `:/pat/,$`) gives its whole
  lines, start of the first to end of the last, as vim's ex
  addresses are lines.

  It was absent, so a plugin's `:'<,'>cmd` could not see the
  selection a native command sees; the same asymmetry OC.10 closed
  for `cursor` and `buffer-id`. A command that wants lines reads
  `range.start.line` and `range.end.line`.

### record `action-context`

```wit
record action-context {
    args: args,
    register: register,
    count: count,
    cursor: position,
    buffer-id: u32,
    selection: option<range>,
}
```

Mirrors `lattice_grammar::registry::ActionContext` (owned projection) —
the count/register prefixes typed before a chord-bound action.

**Fields**

- `args`: [`args`](#variant-args)
- `register`: [`register`](#variant-register)
- `count`: [`count`](#type-count)
- `cursor`: [`position`](#record-position) — Where the caret sits when the action fires (AP.0.1) — the action's
  equivalent of `motion-context.from`. A plugin action pairs it with
  the `borrow<document>` handle `apply-action` receives to read the
  buffer around the cursor.
- `buffer-id`: `u32` — The active buffer's id (AP.2) — the `target` a plugin action names in
  an `apply-edit` effect. Mirrors `motion-context.buffer-id`.
- `selection`: `option<range>` — OS.2: the active region when the action fired from a Visual/Select
  chord; `none` in Normal and on every non-chord firing path. Carries
  no visual kind — the row span is what every consumer reads.

  The `ex-command-context` precedent (OC.10): a command reached one
  way must not see less than the same command reached another. The
  native peer is `lattice_mode::ActionContext::selection` (MG.18e),
  and both are filled from ONE host resolver.

### record `motion-spec`

```wit
record motion-spec {
    jump: bool,
    exclusive: bool,
    args-schema: list<arg-spec>,
}
```

Mirrors `lattice_grammar::registry::MotionSpec` (metadata; `apply` is a
guest export, not a field).

### record `operator-spec`

```wit
record operator-spec {
    repeatable: bool,
    args-schema: list<arg-spec>,
    blockwise-per-row: bool,
    post-motion-char: bool,
    chord: option<string>,
    doubled: option<string>,
}
```

Mirrors `lattice_grammar::registry::OperatorSpec` (metadata; `apply` is a
guest export). `blockwise-per-row` is the block-visual dispatch hint.

**Fields**

- `repeatable`: `bool`
- `args-schema`: `list<arg-spec>`
- `blockwise-per-row`: `bool`
- `post-motion-char`: `bool` — When true, the operator's keymap bindings need a trailing
  character wildcard after each motion path (e.g. surround's
  `ys{motion}{char}` captures the wrapping char).
- `chord`: `option<string>` — CM.2: the chord that invokes this operator, in vim notation
  (`gc`, `zn`). `none` registers the operator without keys — it is
  then reachable only by name, through the palette or an ex-command.

  Declared HERE rather than through the `keymap` seam because the
  operator-pending states are not plugin-bindable and cannot be: the
  host composes motion targets, text-object pendings and find-char
  pendings around an operator, and that composition needs
  host-resolved builtins. A plugin says which keys it wants; the host
  builds the same surface a native operator gets. Binding the chord
  through `register-binding` instead would fire the operator with no
  motion AND kill its doubled form, because a bound prefix kills its
  longer chords.
- `doubled`: `option<string>` — The TRAILING key of the doubled, linewise form — `c` for `gcc`,
  `U` for `gUU`, `d` for `dd`. Not the whole chord.

  `none` binds no doubled form, which is right for operators that
  have none: vim has no `zff`, and binding one would shadow the
  longer `zff{char}`.

### record `text-object-spec`

```wit
record text-object-spec {
    args-schema: list<arg-spec>,
}
```

Mirrors `lattice_grammar::registry::TextObjectSpec` (metadata; `apply` is
a guest export).

### record `ex-command-spec`

```wit
record ex-command-spec {
    latency-class: latency-class,
    accepts-bang: bool,
    accepts-range: bool,
    args-schema: list<arg-spec>,
    surface-form: surface-form,
}
```

Mirrors `lattice_grammar::registry::ExCommandSpec` (metadata; `parse_args`
+ `apply` are two guest exports, not fields).

**Fields**

- `latency-class`: [`latency-class`](#enum-latency-class)
- `accepts-bang`: `bool`
- `accepts-range`: `bool`
- `args-schema`: `list<arg-spec>`
- `surface-form`: [`surface-form`](#variant-surface-form)

### record `action-spec`

```wit
record action-spec {
    args-schema: list<arg-spec>,
}
```

Mirrors `lattice_grammar::registry::ActionSpec` (metadata; `apply` is a
guest export).

### record `event-applied-edit`

```wit
record event-applied-edit {
    original-range: range,
    inserted-range: range,
    replaced-text: string,
    inserted-text: string,
}
```

Mirrors `lattice_protocol::event::AppliedEdit`. Distinct from the PH7.3b
`applied-edit` record: the event form carries NO `delta` (the tree-sitter
re-parse delta is a document-actor concern, not published to observers).

**Fields**

- `original-range`: [`range`](#record-range)
- `inserted-range`: [`range`](#record-range)
- `replaced-text`: `string`
- `inserted-text`: `string`

### enum `event-kind`

```wit
enum event-kind {
    document-opened,
    document-closed,
    before-save,
    document-saved,
    document-changed,
    selections-changed,
    modal-mode-changed,
    before-quit,
    option-changed,
    major-entered,
    major-exiting,
    minor-activated,
    minor-deactivated,
    plugin,
    pre-plugin-loaded,
    plugin-loaded,
    plugin-unloaded,
    files-changed,
    job-progress,
    job-output,
    job-finished,
    layout-changed,
    deferred,
}
```

Mirrors `lattice_protocol::EventKind` — the discriminator a subscription
filters on. Each arm pairs 1:1 with an `event` variant arm.

**Cases**

- `document-opened`
- `document-closed`
- `before-save`
- `document-saved`
- `document-changed`
- `selections-changed`
- `modal-mode-changed`
- `before-quit`
- `option-changed`
- `major-entered`
- `major-exiting`
- `minor-activated`
- `minor-deactivated`
- `plugin` — Discriminator for EVERY plugin-defined event (PH7.8b). All plugin
  events share this one kind; the per-event `name` is not a bus
  discriminator — a subscriber filters by name in its `on-event`.
- `pre-plugin-loaded` — OA.14d: a named plugin is about to run the load-time exports that
  read its OWN options. Delivery is awaited — the loader does not
  continue the load until every handler has returned — which is what
  lets an `init.rs` `set-option` reach a value the plugin consumes at
  load. `plugin-loaded` is too late for those.
- `plugin-loaded` — CI.1: plugin-lifecycle signals delivered to guests. An `init.rs`
  subscribes to `plugin-loaded` (filtering by name in its handler) to run
  deferred config against a now-present plugin (`with-eval-after-load`).
- `plugin-unloaded`
- `files-changed` — OR.2: a directory this plugin asked the host to watch changed. One
  kind for every watch; the host addresses each batch to the plugin
  that armed it, so subscribing to this kind never surfaces another
  plugin's watch.
- `job-progress` — LH.0: a long-running host job this plugin started — a download,
  say — has made progress. Addressed the same way: a plugin only ever
  hears about its own jobs.
- `job-output` — LH.0.3: a host job this plugin started wrote output — a
  subprocess's lines.
- `job-finished` — LH.0: a host job this plugin started has ended, one way or the
  other.
- `layout-changed` — A tab's panes changed shape or size, or show other buffers.
- `deferred` — Work this plugin handed itself with `host-services.defer`.

### record `event-filter`

```wit
record event-filter {
    kinds: option<list<event-kind>>,
    path-globs: option<list<string>>,
    major-modes: option<list<string>>,
    minor-modes: option<list<string>>,
}
```

Mirrors `lattice_runtime::EventFilter` — the DECLARATIVE subset a plugin
can express at subscribe time. `kinds = none` is the wildcard (every
kind); `path-globs` / `major-modes` AND-combine on top (each `none` is
unconstrained), matching the native EF.1 semantics. The native
`predicate` (an arbitrary Rust closure) does NOT cross — a plugin that
needs custom logic filters inside its `on-event` handler (the grammar
typed-error-defer precedent).

**Fields**

- `kinds`: `option<list<event-kind>>`
- `path-globs`: `option<list<string>>`
- `major-modes`: `option<list<string>>`
- `minor-modes`: `option<list<string>>` — Restrict minor-mode lifecycle events to ones naming these minors —
  the peer of `major-modes`, and NOT the same field.

  `minor-activated` / `minor-deactivated` carry the MINOR's name, so
  a `major-modes` constraint rejects every one of them. Without this
  a subscriber wanting one specific minor had to subscribe
  unfiltered and compare names in its handler — which wakes the
  plugin's task for every minor activation in every buffer, to do
  nothing.

  Separate rather than merged into one `modes` list because there
  are far more minors than majors and the two ask different
  questions: `major-modes` means *the buffer is entering one of
  these majors*, this means *this specific minor turned on*. A
  merged field would answer both at once and let a subscription fire
  on a name collision across the two namespaces.

  Constraining both matches NOTHING, since no event carries both
  names — the honest reading of "a major event AND a minor event".

### record `event-job-progress`

```wit
record event-job-progress {
    id: u64,
    done: u64,
    total: option<u64>,
}
```

`event.job-progress` payload (LH.0).

**Fields**

- `id`: `u64` — The id the host-service returned.
- `done`: `u64` — Units done so far. The function that started the job says what a
  unit is — bytes received, for `http-download`.
- `total`: `option<u64>` — The total in the same units; `none` when it is not known, in which
  case there is no percentage to show, only a running count.

### record `event-job-output`

```wit
record event-job-output {
    id: u64,
    lines: list<string>,
}
```

`event.job-output` payload (LH.0.3).

**Fields**

- `id`: `u64` — The id the host-service returned.
- `lines`: `list<string>` — Whole lines without their terminators, in arrival order — stdout
  and stderr interleaved, not told apart. Bytes that are not UTF-8
  are replaced, and a line longer than the host's bound is cut short
  and marked with `…`.

### record `event-job-finished`

```wit
record event-job-finished {
    id: u64,
    outcome: result<_, string>,
}
```

`event.job-finished` payload (LH.0).

**Fields**

- `id`: `u64` — The id the host-service returned.
- `outcome`: `result<_, string>` — `ok`: the job did what it was asked. `err`: it did not, the message
  says why, and the function that started it says what is left
  behind — for `http-download`, nothing.

### record `event-plugin-lifecycle`

```wit
record event-plugin-lifecycle {
    name: string,
    id: u32,
}
```

`Event::PluginLoaded` / `Event::PluginUnloaded` payload (CI.1). `name` is
the plugin's manifest id (what a handler matches on); `id` the host-issued
numeric plugin id.

### record `event-document-opened`

```wit
record event-document-opened {
    id: u64,
    path: option<string>,
    version: u64,
    text: string,
}
```

`Event::DocumentOpened` payload. `path` is `none` for scratch buffers.

### record `event-document-path`

```wit
record event-document-path {
    id: u64,
    path: string,
}
```

`Event::BeforeSave` / `Event::DocumentSaved` payload — both always carry a
concrete path (a save target).

### record `event-document-changed`

```wit
record event-document-changed {
    id: u64,
    path: option<string>,
    version: u64,
    edits: list<event-applied-edit>,
}
```

`Event::DocumentChanged` payload. `path` is `none` for scratch buffers.

### record `event-selections-changed`

```wit
record event-selections-changed {
    id: u64,
    version: u64,
    selections: selection-set,
}
```

`Event::SelectionsChanged` payload.

**Fields**

- `id`: `u64`
- `version`: `u64`
- `selections`: [`selection-set`](#record-selection-set)

### record `event-modal-mode-changed`

```wit
record event-modal-mode-changed {
    from-state: string,
    to-state: string,
}
```

`Event::ModalModeChanged` payload — the previous / next modal-state labels.

### record `event-option-changed`

```wit
record event-option-changed {
    name: string,
    old: option<string>,
    new-value: string,
}
```

`Event::OptionChanged` payload. `old` is `none` on the first publish after
registration (default init, no prior value).

### record `event-mode-lifecycle`

```wit
record event-mode-lifecycle {
    buffer: u64,
    mode: string,
}
```

`Event::{MajorEntered,MajorExiting,MinorActivated,MinorDeactivated}`
payload — the buffer + the mode's canonical name.

### record `event-plugin`

```wit
record event-plugin {
    name: string,
    payload: list<u8>,
}
```

`Event::Plugin` payload (PH7.8b) — a plugin-defined event. `name` is the
plugin's event identifier (declared via `host-services register-event`);
`payload` is opaque MessagePack the plugin owns and the host NEVER
interprets. The host is a thin router: it moves the bytes, it does not
parse them (the boundary discipline the plugin host rests on). The
ergonomic typed wrapper (`#[derive(PluginEvent)]`) is a guest-side SDK
layer OVER this opaque wire (PH7.8b.3) — the wire is identical with or
without it.

### variant `event`

```wit
variant event {
    document-opened(event-document-opened),
    document-closed(u64),
    before-save(event-document-path),
    document-saved(event-document-path),
    document-changed(event-document-changed),
    selections-changed(event-selections-changed),
    modal-mode-changed(event-modal-mode-changed),
    before-quit,
    option-changed(event-option-changed),
    major-entered(event-mode-lifecycle),
    major-exiting(event-mode-lifecycle),
    minor-activated(event-mode-lifecycle),
    minor-deactivated(event-mode-lifecycle),
    plugin(event-plugin),
    pre-plugin-loaded(string),
    plugin-loaded(event-plugin-lifecycle),
    plugin-unloaded(event-plugin-lifecycle),
    files-changed(list<string>),
    job-progress(event-job-progress),
    job-output(event-job-output),
    job-finished(event-job-finished),
    layout-changed(u32),
    deferred(list<u8>),
}
```

Mirrors `lattice_protocol::Event` (owned; delivered to `on-event`). Each
multi-field arm carries an explicit payload record (the `effect` mirror
precedent); ids cross as `u64`, paths as `string` (a non-UTF-8 path is a
typed boundary error, never lossy). Text-bearing arms (`document-opened`)
carry the initial content the native event already clones for observers.

**Cases**

- `document-opened`: [`event-document-opened`](#record-event-document-opened)
- `document-closed`: `u64`
- `before-save`: [`event-document-path`](#record-event-document-path)
- `document-saved`: [`event-document-path`](#record-event-document-path)
- `document-changed`: [`event-document-changed`](#record-event-document-changed)
- `selections-changed`: [`event-selections-changed`](#record-event-selections-changed)
- `modal-mode-changed`: [`event-modal-mode-changed`](#record-event-modal-mode-changed)
- `before-quit`
- `option-changed`: [`event-option-changed`](#record-event-option-changed)
- `major-entered`: [`event-mode-lifecycle`](#record-event-mode-lifecycle)
- `major-exiting`: [`event-mode-lifecycle`](#record-event-mode-lifecycle)
- `minor-activated`: [`event-mode-lifecycle`](#record-event-mode-lifecycle)
- `minor-deactivated`: [`event-mode-lifecycle`](#record-event-mode-lifecycle)
- `plugin`: [`event-plugin`](#record-event-plugin)
- `pre-plugin-loaded`: `string` — OA.14d: the manifest id of the plugin whose load-time exports are
  about to run. No numeric id: the plugin has not finished loading, so
  the id its contributions will carry is not yet settled — and a
  handler matches on the name anyway.
- `plugin-loaded`: [`event-plugin-lifecycle`](#record-event-plugin-lifecycle)
- `plugin-unloaded`: [`event-plugin-lifecycle`](#record-event-plugin-lifecycle)
- `files-changed`: `list<string>` — OR.2: absolute paths that changed under a directory this plugin
  watches, coalesced — a `git pull` rewriting two hundred files
  arrives as ONE delivery carrying two hundred paths. Deduplicated and
  sorted; a removal is reported as a change (the consumer stats it),
  because an index that cannot see deletions offers destinations that
  no longer exist. A non-UTF-8 path is skipped rather than failing the
  batch — `walk`'s rule, for `walk`'s reason.

  No plugin id crosses: a guest only ever receives its own watch.
- `job-progress`: [`event-job-progress`](#record-event-job-progress) — LH.0: how far a host job has got. **Coalesced** host-side, so fast
  work is a few deliveries rather than one per step — and a job that
  completes inside one interval sends none at all. Do not wait for
  one before expecting `job-finished`.
- `job-output`: [`event-job-output`](#record-event-job-output) — LH.0.3: output from a host job — what a process started with
  `spawn-process` wrote. **Batched**: a quiet interval's lines arrive
  together, so a chatty tool is a few deliveries a second, and none
  is dropped. All of a job's output is delivered before its
  `job-finished`.
- `job-finished`: [`event-job-finished`](#record-event-job-finished) — LH.0: a host job ended. Exactly one per id a host-service returned
  — a cancelled job reports here too, as `err("cancelled")` — so a
  plugin can drive a state machine off it without a timeout.

  One arm for every kind of job, deliberately. A plugin keys its state
  by the id and already knows what it started; and a new arm per kind
  would be a breaking change to this variant each time the host
  learned to do one more long-running thing.
- `layout-changed`: `u32` — A tab's panes changed shape or size (a split, a close, a resize, an
  applied layout) or show other buffers. Carries the tab's id. At
  most one per tab per keystroke, and `layout.snapshot` already has
  the change, and once for a tab when it opens, with its first
  arrangement. The cursor, scrolling, focus and zoom are not
  changes to a layout.
- `deferred`: `list<u8>` — What this plugin handed itself with `host-services.defer`, as it
  handed it. Only ever this plugin's own: another plugin's is never
  delivered here, and no plugin can publish one.

### enum `gutter-diff-kind`

```wit
enum gutter-diff-kind {
    add,
    remove,
    change,
    conflict,
}
```

Mirrors `lattice_mode::GutterDiffKind` — the diff-sign column.

### enum `gutter-severity-level`

```wit
enum gutter-severity-level {
    hint,
    info,
    warning,
    error,
}
```

Mirrors `lattice_mode::GutterSeverityLevel` — the diagnostic column
(ascending severity; `max()` selects the most severe).

### record `gutter-diff`

```wit
record gutter-diff {
    line: u32,
    kind: gutter-diff-kind,
}
```

`GutterDecoration::Diff { line, kind }` payload.

**Fields**

- `line`: `u32`
- `kind`: [`gutter-diff-kind`](#enum-gutter-diff-kind)

### record `gutter-severity`

```wit
record gutter-severity {
    line: u32,
    level: gutter-severity-level,
}
```

`GutterDecoration::Severity { line, level }` payload.

**Fields**

- `line`: `u32`
- `level`: [`gutter-severity-level`](#enum-gutter-severity-level)

### record `gutter-sign`

```wit
record gutter-sign {
    line: u32,
    name: string,
}
```

SG.3b: `GutterDecoration::Sign { line, sign }` payload — vim's
`:sign place`.

Carries the definition's NAME, not an id. A guest has no id to carry:
ids are interned by the host and the resolution happens ONCE, at this
boundary, off the render path — which is exactly what keeps the native
placement `Copy` and free of a per-line `String`.

`name` is the plugin's own namespaced name as `define-sign` returned it
(`debugger.breakpoint`). A name nothing has defined resolves to nothing
and the placement is SKIPPED — the same answer the native path gives an
unknown id, because a definition that has not registered yet is
recoverable and failing the whole batch would take the plugin's other
marks down with it.

### variant `gutter-decoration`

```wit
variant gutter-decoration {
    diff(gutter-diff),
    severity(gutter-severity),
    sign(gutter-sign),
}
```

Mirrors `lattice_mode::GutterDecoration` — one per-line gutter cell a
provider contributes. Each arm maps to one physical gutter column.

**Cases**

- `diff`: [`gutter-diff`](#record-gutter-diff)
- `severity`: [`gutter-severity`](#record-gutter-severity)
- `sign`: [`gutter-sign`](#record-gutter-sign)

### record `decoration-context`

```wit
record decoration-context {
    buffer-id: u64,
    path: option<string>,
    line-count: u32,
}
```

The owned projection of `lattice_mode::DecorationCtx` (host→guest). The
native ctx is `buffer_id` + a `ServiceRegistry` of render-state snapshots
(host-owned, can't cross); the projection carries the owned scalars a v1
producer computes from — buffer id / path / line count. Bulk buffer text
(a diff producer's input) rides `host-services` or the deferred `document`
handle (the picker/grammar precedent), NOT this record.

### enum `media-fit`

```wit
enum media-fit {
    contain,
    width,
}
```

How a media block's intrinsic size maps into its box. Mirrors
`lattice_cells::MediaFit`.

**Cases**

- `contain` — Scale down to fit, preserving aspect ratio; never scale up.
- `width` — Scale to the pane width, up or down; the height follows.

### record `media-block`

```wit
record media-block {
    anchor-line: u32,
    path: string,
    alt: option<string>,
    fit: media-fit,
}
```

One inline media block a guest wants drawn.

The guest names a FILE and a LINE; it never sends pixels. That keeps the
`fs:read` decision host-side — the host decides whether this plugin may
read that path — and stops a plugin putting arbitrary bytes on screen.
It also avoids copying a decoded image across the boundary per load.

Note what is ABSENT: any notion of size. The host resolves the intrinsic
dimensions and computes the reserved rows, so sizing policy lives in one
place and a guest cannot reserve arbitrary vertical space.

**Fields**

- `anchor-line`: `u32` — 0-based source line the block hangs below.
- `path`: `string` — Path to the image. Relative paths resolve against the buffer's own
  directory, which is what an org `[[file:diagram.png]]` means.
- `alt`: `option<string>` — What a renderer that cannot draw shows instead, and what a screen
  reader reads. `none` falls back to the file name — never nothing,
  because a blank box tells the user nothing about what is missing.
- `fit`: [`media-fit`](#enum-media-fit)

### record `context-scope`

```wit
record context-scope {
    scope-start: u32,
    scope-end: u32,
    header-start: u32,
    header-end: u32,
}
```

One structural scope: the range it spans, plus the line span that NAMES
it. Mirrors `lattice_cells::context::ContextScope` exactly (TC.1).

`header-start ..= header-end` is normally one line and spans several when
a signature wraps. All four are inclusive, 0-based source lines.

A scope is a **pure function of the parse tree** — no viewport, no cursor,
no options. That is what lets the guest compute the set once per parse and
the host resolve it per pane afterwards without another guest call, which
is the whole reason this seam returns scopes rather than finished rows.

### record `context-request`

```wit
record context-request {
    buffer-id: u64,
    path: option<string>,
    line-count: u32,
}
```

The owned projection handed to a context producer (host→guest), same
shape rule as `decoration-context` (§4.2): owned scalars only, bulk text
and structure ride handles instead.

Deliberately NOT reusing `decoration-context` even though the fields
coincide today: the two describe different things (a decoration trigger
vs a context request), and sharing the record would make a field one seam
needs into ABI churn for the other.

No `language` and no `parse-version` field: the guest reads the language
off the `tree-snapshot` it is handed (so the two can never disagree), and
the parse version is host-side cache bookkeeping the guest has no use for.

### enum `ui-zone`

```wit
enum ui-zone {
    left,
    center,
    right,
}
```

A modeline zone (mirrors `lattice_mode::modeline::Zone`).

### record `ui-notification`

```wit
record ui-notification {
    level: echo-level,
    message: string,
}
```

A user notification a plugin emits — reuses the `echo-level` severity the
`effect.echo` path already carries.

**Fields**

- `level`: [`echo-level`](#variant-echo-level)
- `message`: `string`

### enum `llm-tool-kind`

```wit
enum llm-tool-kind {
    read,
    propose,
}
```

What a plugin tool does with its result. There is no exec kind: a
plugin that runs processes holds `proc:spawn`, and the host asks before
each of its calls whatever the kind.

**Cases**

- `read` — Answers from what the plugin reads. Changes nothing.
- `propose` — Returns proposed edits, which the host reviews and applies.

### record `llm-tool`

```wit
record llm-tool {
    name: string,
    description: string,
    input-schema: string,
    kind: llm-tool-kind,
}
```

One tool, in MCP's shape.

**Fields**

- `name`: `string` — Letters, digits, `_` and `-`. The model sees it as
  `<plugin>__<name>`.
- `description`: `string` — What the tool does and when to use it, for the model.
- `input-schema`: `string` — JSON Schema for the input, as text. Must be an object schema.
- `kind`: [`llm-tool-kind`](#enum-llm-tool-kind)

### record `proposed-edit`

```wit
record proposed-edit {
    path: string,
    old-string: string,
    new-string: string,
}
```

One exact replacement, with the semantics of `lattice.edit_file`:
`old-string` must match the file once, as the user has it now.

### record `llm-tool-result`

```wit
record llm-tool-result {
    text: string,
    proposals: list<proposed-edit>,
}
```

What a call returns: text for the model, and the edits it proposes.
The host applies each proposal through `lattice.edit_file` and tells
the model what happened to it after `text`.

### record `llm-profile`

```wit
record llm-profile {
    name: string,
    description: string,
    settings: list<tuple<string, string>>,
}
```

A profile a plugin contributes: a workflow's system prompt and tools.

**Fields**

- `name`: `string` — The name `:llm <name>` selects it by.
- `description`: `string` — One line saying what the workflow is for.
- `settings`: `list<tuple<string, string>>` — Keys as a profile file spells them (`system`, `tools`), each with
  its value as text. Filtered like a project's file: a key a plugin
  may not set is dropped and named.

