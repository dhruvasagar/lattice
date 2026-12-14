# Mode styling, owned implications — slice plan

> **Status: ✅ COMPLETE (2026-12-14), archived.** Sequencing companion to the design
> fragment [`../../../architecture/mode-styling.md`](../../../architecture/mode-styling.md)
> and to [`../../../architecture/mode-architecture.md`](../../../architecture/mode-architecture.md)
> §7.2 ("Implied minors are owned").

Came out of reviewing the LLM chat buffer. Its markdown, fenced code and
code-block tint were right, but two things were not:

- **Turn labels:** `you:` and the model's name were plain text, so a long chat
  could not be scanned.
- **Tables:** they were unstyled in every markdown buffer.

Both need a mode to style text it does not own the grammar for, kept in step
with every edit and in every pane. The range-highlight seam paints
backgrounds only, and in the active pane only, so it is the wrong home.

`table-mode` owns table styling (decided 2026-12-14). Other modes switch it on
through `implies()` instead of `table-mode` listing them. That made two gaps in
`implies` load-bearing:

- a major swap left the minors the old major implied running;
- plugin-declared modes could not imply at all.

Prefixes: **MI** for the implication fixes, **TS** for the styling.

| Slice | What | Status |
|---|---|---|
| MI.1 | A mode going away takes the minors it switched on, and only those | ✅ |
| MI.2 | Plugin modes declare `implies` (WIT `mode-declaration.implies`, plugin API 0.11.0) | ✅ |
| TS.1 | The style layer: modes contribute per-line spans and a row tint, built with the rows | ✅ |
| TS.2 | Chat turn labels: label styles plus a full-width band, LLM chat and opencode | ✅ |
| TS.3 | Turn navigation: a shared minor with `]]` / `[[`, implied by both chat majors | ✅ |
| TS.4 | Table styling in `table-mode`, behind `table.highlight` | ✅ |
| TS.5 | Both chat majors imply `table-mode`; the transcript's tables are read-only | ✅ |

## MI.1 — implied minors are owned

- `ActiveModes` records `(minor, by)` for each minor an `implies` cascade
  switched on, including the shared minors a declaration implies (`gr`,
  `<Tab>`, form).
- These turn off the minors that mode pulled in, and nothing else:
  - `deactivate_minor`,
  - a major swap,
  - `deactivate_major`.
- These minors stay on:
  - one that was already active, or that was claimed by name (`activate_minor`);
  - one the incoming major, or another active mode, also pulls in. It is handed
    over still running, and its Guard is not rebuilt.
- A major reload keeps its minors.
- Tests: the registry tests listed in the commit, covering
  - a swap,
  - deactivating the major,
  - a minor the user had on first,
  - a minor claimed after,
  - a minor handed to the incoming major,
  - a reload,
  - a minor another mode still implies,
  - a dependency kept when its minor goes,
  - a shared minor released when its mode goes.

## MI.2 — plugin modes imply

- WIT `mode-declaration` gains `implies: list<string>`. Adding a record field
  is an ABI change, so it is a minor bump: plugin API 0.11.0 (lattice-wit and
  both SDK crates).
- `mode_host` keeps an id that names a registered minor, or a minor the same
  plugin declares in the same load, and drops anything else (a major, the mode
  itself, an unknown name) with a warning, the way it treats an unknown
  `refresh-action`. The mode still loads.
- The bundled plugins, the test guests and the scaffold add `implies: vec![]`.
  All six plugins and four guests were type-checked against 0.11; the
  scaffold's compile test (`the_scaffolds_compile`) is left to CI.
- After this ships, org can imply `table-mode` itself (org repo, after the
  publish). Until then `table-mode`'s policy keeps naming `org-mode`.

## TS.1 — the style layer

See the design fragment. Seam in `lattice-mode`, built in `lattice-host`'s cells
worker, painted by both renderers.

- A source answers from a `StyleContext`: the snapshot, plus the buffer's
  code-block lines from the syntax tree. The table source needs to leave code
  alone, and it runs on the edit path for the rows an edit rebuilds. Counting
  fences from the top of the file would cost the file on every keystroke,
  while the code-block lines are already kept, reparse-driven, for the
  code-block tint. They join the matrix version only for a styled buffer.
- Both renderers read a row's band through `DisplayMatrix::row_tint_bg`, so
  they agree on which rows have one. GPUI's per-row lane is `row_tints`.
- Tests:
  - the worker: a source styles its spans and tints its rows, is asked only for
    the window, and a buffer with none builds rows as before;
  - the host: both panes on a buffer get the styles, a restyle (a version bump)
    reaches both without an edit, and removing the source leaves the rows plain;
  - the TUI peer paints the band to the pane's edge and no other row;
  - the GPUI peer's lane carries the band, which wins over a code-block tint.
- Bench: `cells_worker_windowed_build_styled` at 5k and 100k lines, against
  `cells_worker_windowed_build`.

## TS.2–TS.5

Specified in the design fragment §4–§6. TS.3 binds its chords on a shared minor
that both chat majors imply. Binding them on each major separately would copy
the keymap.
