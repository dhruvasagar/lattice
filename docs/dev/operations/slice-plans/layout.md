# Layouts — slice plan

> **Status: 🚧 ACTIVE (2026-12-23).** LY.0 ✅ (design), LY.1 ✅, LY.2 ✅, LY.3 ✅, LY.4 ✅, LY.5a ✅, LY.5b ✅, LY.5c ✅, LY.6 ✅, LY.7 ✅, LY.8a ✅, LY.4c ✅.
> Sequencing companion to the design fragment
> [`../../architecture/layout.md`](../../architecture/layout.md).
> Session persistence ([`../../architecture/session-persistence.md`](../../architecture/session-persistence.md))
> follows this plan and builds on LY.1 and LY.4.

The host half lands first (LY.1–LY.7), then the plugin API in one shape
(LY.8), then the `layout` plugin (LY.9–LY.13). Every WIT change in the plan
is in LY.8 and ships in **one** plugin-API version at LY.14, so the WIT is
audited against every later slice before LY.8 starts, not grown slice by
slice. Each slice lands green as its own commit, with its doc, bench, test
and error handling, and a `## Unreleased` CHANGELOG entry where a user
would notice it.

| Slice | What | Crates | Status |
|---|---|---|---|
| LY.0 | Design fragment + this plan | docs | ✅ |
| LY.1 | `LayoutSpec`, lowering, capture | core | ✅ |
| LY.2 | `<C-w>=` sizes by span, as vim does | core | ✅ |
| LY.3 | Pinned sizes | core, both peers verified | ✅ |
| LY.4 | Apply + snapshot | host | ✅ |
| LY.4c | Command panes fill their own pane: host-applied opens | host, both peers | ✅ |
| LY.4b.1 | `Document::fill`: a document's text arrives whole | core, runtime | ✅ |
| LY.4b.2 | Read off the actor with a bounded wait; the loading buffer and its fill | host | ✅ |
| LY.4b.3 | Callers on a loading buffer: held cursor, deferred minors | host | ✅ |
| LY.4b.4 | Layouts read their files at once, under one deadline | host | ✅ |
| LY.4b.5 | `:e!` re-reads in place | runtime, host | ✅ |
| LY.4b.6 | Autoread's content check reads off the actor | host | ✅ |
| LY.5a | One placement vocabulary, one entry point, rule table | core, grammar, host, ai, plugin-host | ✅ |
| LY.5b | The ten display categories become sources; options retired | core, host, config, help, both peers | ✅ |
| LY.5c | Remaining host-chosen opens, `Side`, `reuse`, audit | host, core | ✅ |
| LY.6 | `layout-changed` event | protocol, host | ✅ |
| LY.7 | `{project}` grant template | plugin-host, plugin-loader, plugin-manager | ✅ |
| LY.8a | WIT: placement, source, `apply-layout`, `layout-changed` | wit, grammar, host, plugin-host | ✅ |
| LY.8b | WIT: the `layout` interface (snapshot, rules) | wit, host, plugin-host | ✅ |
| LY.9 | `layout` plugin: mode, presets, cycle | plugins/layout, xtask | ✅ |
| LY.10a | Command panes a plugin may run: aliases, viewers, `terminal <cmd>` | lattice-grammar, plugin-host | ✅ |
| LY.10b | `{config}` grant template and `host-services.config-dir` | plugin-host, lattice-config | ✅ |
| LY.10c | Layout files: read, apply, `:layout-tab` | plugins/layout | ✅ |
| LY.10d | Suspended project command panes | plugins/layout, lattice-core, lattice-host | ✅ |
| LY.10e | `:layout` picker | plugins/layout | ✅ |
| LY.11 | Capture: save and delete | plugins/layout | ✅ |
| LY.12a | A project's rules are scoped to its root | core, wit, host, plugin-host | ✅ |
| LY.12b | Rules from files | plugins/layout | ✅ |
| LY.13 | Layout history | plugins/layout, plugin-host, host, protocol, wit | ✅ |
| LY.14 | User docs, API version, release notes (publish is Dhruva's) | docs, wit | ✅ |
| LY.15 | Recreate synthetic buffers from a capture | host | ⛔ deferred to session persistence |
| LY.16 | Apply a project's layout when it opens | plugins/layout | ⛔ deferred (design §11) |

## LY.1 — `LayoutSpec`, lowering, capture

Design §4.1–4.2.

- `lattice-core/src/ui/layout.rs`: `LayoutSpec`, `TabSpec`, `NodeSpec`,
  `SizedNode`, `Size`, `PaneSpec`, `PaneContent`, `BufferRef`. No serde
  yet: the plugin parses its own TOML, and session persistence adds the
  derives when it has a format to write.
- `PaneTree::from_parts`, the validated constructor apply builds a lowered
  tree with.
- `lower(&NodeSpec) -> PaneNode` plus the leaf list, n-ary to right-folded
  binary, with sized children taking their share and the rest sharing.
  `Cells` lowered to a ratio against a given area; since LY.3 it is a pin.
- `capture(&PaneTree) -> NodeSpec` with `Existing` leaves, folding same-axis
  chains back into one n-ary split.
- Invalid specs are a typed error, never a panic: an empty split, sizes over
  100%, a `Percent` of 0, more than one `focus`.
- Tests: round-trip (spec → tree → spec) for 1–6 leaves and nested mixes;
  chain folding; every invalid case.
- Bench: lower + capture of a 12-leaf tree (`lattice-core` benches).

## LY.2 — `<C-w>=` sizes by span, as vim does

Design §5.2. `equalize_ratios` already weighted by leaf count (equal area,
since 2026-06-30), which is right for one-way splits and not for mixed ones.
It now weights each child by its span along the split's cut. Pinned splits
arrive in LY.3 and are skipped from then on.

- Tests: the existing three-column test still holds; `A | (B over C)` gives A
  half; a column holding two side-by-side panes spans two; zoomed still
  refuses.
- `docs/user/buffers.md` `<C-w>=` row; CHANGELOG (a chord changes
  behaviour, toward vim's).

## LY.3 — Pinned sizes

Design §5.3. `PaneNode` splits carry `SplitSize::{Ratio, Pinned}`.

- `compute_rects` honours pins; the pinned child shrinks only when the area
  cannot hold it plus the other child's minimum.
- `resize_active_split` adjusts cells on a pinned split (one cell per
  press); `equalize_ratios` skips it. The rewrite also fixed a latent bug:
  a resize applied at the nearest matching split went on to the next one up
  as well, so one press could move two splits.
- `lower` emits `Pinned` for `Cells`, splitting a pinned last child off
  first; `capture` reads it back as `Cells`.
- GPUI does not use `compute_rects`: it walks `PaneNode` through
  `render_root`. Both of its walks (`collect_pane_geometries`,
  `paint_pane_tree`) size splits through `SplitSize::first_share` in pixels.
- Tests: a 30-cell pane holds across 80 → 200 → 60 → 35 cells; a pinned last
  pane leaves the others equal; a too-small window shrinks the pin and keeps
  both panes; `<C-w>>` moves a pin by cells and `<C-w>=` leaves it; capture
  round-trips a pin; GPUI and `compute_rects` give a pinned pane the same
  columns at every width.
- Bench: `pane::compute_rects_pinned`, against `compute_rects_unzoomed`.

## LY.4 — Apply + snapshot

Design §5.1, §5.4.

- `Editor::apply_layout(spec, ApplyTarget) -> ApplyReport` and
  `Editor::layout_snapshot() -> LayoutSnapshot`. Generic pane-tree
  primitives, no layout-feature logic.
- One publish per apply; zoom cleared; displaced buffers hidden, never
  closed.
- `File` leaves open as `:e` opens them, on the actor, before the one
  publish (decided 2026-12-24: no async open path exists to reuse; see
  LY.4b). Focus ends on the `focus` leaf. `Empty` and failed leaves get a
  new empty buffer.
- `Command` leaves are not run by the apply (decided 2026-12-24): most
  commands open their buffer through effects the peer completes after the
  host returns, so they would land in the wrong pane. The pane starts empty
  and the command comes back in `ApplyReport::commands`; LY.4c runs them.
- The publish cache counts real publishes (`PublishCache::published`) so a
  test can prove one apply is one publish.
- Per-leaf degradation into `ApplyReport`.
- Tests: the design §14 list for apply (one publish, nothing closed,
  degradation, `Existing` keeps cursor / scroll /
  pane-buffer history, `NewTab` with labels).
- Bench: apply a 12-pane, 3-tab spec of open buffers (`lattice-host`
  benches). Keystroke ratchet unaffected.

## LY.4c — Command panes fill their own pane: host-applied opens

Dhruva's call (2026-12-24): host-apply the opens. The plan first had the
plugin issue `navigate-pane` + `invoke-command` after the apply, but the
plugin never learns the ids of the panes the apply makes, so it could not
name them. `Effect::ApplyLayout` (LY.8a) runs each command host-side
instead, in its pane, inside `Editor::in_explicit_pane`
(`Editor::apply_layout_and_run`). A command whose work finishes in the
peers would still land in the focused pane, so:

- The buffer-opening effects whose peer arms only call an `Editor` method
  move into the host's `handle_effect`, and both peers no-op them:
  `OpenMessages`, `OpenFileTree`, `OpenOil`, `OpenHelpTopic`, `OpenLspLog`,
  `OpenAiLog`, `OpenLspTraceLog`, `OpenBuffer` (`do_edit`, with the
  directory → oil follow-up), `Tutor`, and any peer of theirs the audit
  finds. Posted opens stop being dropped as a side effect.
- `run_command_here` loses its `OpenBuffer` special case; re-dispatched
  actions (`:terminal`) stay.
- Tests: a layout of `terminal`, `messages`, `Tree`, `help`, `e <file>`
  panes fills each in its own pane, focus ends on the marked one, and a
  rule for the command's buffer does not move it; both peers' effect tails
  leave the moved arms to the host (no double open).

**Landed.** Host-applied in `handle_effect`, peers' arms no-ops:
`OpenBuffer`, `OpenBufferAt`, `OpenInTarget` (both of which the audit added:
the same shape, one host body each), `OpenMessages`, `OpenFileTree`,
`OpenOil`, `OpenHelpTopic`, `OpenLspLog`, `OpenLspTraceLog`, `OpenAiLog`,
`Tutor`. `Editor::finish_do_edit` is the one place an open's outcome becomes
signals (a directory → oil). The off-renderer drain's own `OpenBufferAt`
arm went with it: `handle_effect` has run by then, and a second open would
have repeated it. A display request a command signals (`:help`,
`:describe-*`) is answered in the command's pane by `run_command_here`,
since its producers hand it to the peers as a `RendererSignal` rather than
an effect. Both peers' queued-effect tests now queue a prompt, which the
peers still own. The TUI wrappers left with no caller (`do_open_help_topic`,
`do_open_lsp_trace_log`) are gone; those tests still call stay.

## LY.4b — Open files off the actor

Not layout-specific: `:e`, layout `File` leaves and session restore all read
files synchronously on the editor actor today. One host primitive reads off
the actor and lands the opened buffer through the inbound seam into the pane
that asked for it, without a keypress, so all three use it. Needs its own
design note (the pane a result lands in may have changed since it asked)
before it is built.

Design note drafted 2026-12-25: `docs/dev/architecture/async-open.md`, three
options. It recommends a buffer that loads, shown only if the read outlasts a
frame, which removes the landing race by construction.

**Decided 2026-12-25:** Dhruva chose (C). The grace period is an 8 ms
bounded wait on the actor (design note §6, which says why it is not a
timer). Carved into five slices:

- **LY.4b.1:** `lattice_core::Document::fill(loaded)` takes a document read
  elsewhere as this one's content. It keeps the id, moves both versions
  forward, and leaves the document clean with no undo. Also
  `DocumentHandle::fill` through the actor, so a large rope is moved, not
  rebuilt.
  **Landed 2026-12-25.** Review: an undo group opened before the fill (an
  `i` on the loading buffer) was dropped by it, so each keystroke after
  became its own undo step; the group now carries over. The doc names the
  caller's contract: no edit or save until the fill.
- **LY.4b.2:** `open_fresh_into_active_slot` reads on a blocking thread and
  waits up to the grace, then either finishes as today or shows a loading
  buffer: read-only, `:w` refused, a headerline, no major. The fill is
  drained from `run_tick_pending` with the editor woken by the reader. A
  failed read echoes and leaves the buffer read-only, its headerline
  saying why. The test-only
  `deterministic-open` feature. Bench: the actor's time on a cold, large
  open.
  **Landed 2026-12-27.** The first test run hung for five hours: a second
  `:e` of the loading file is a reload, which read the pipe synchronously
  with no writer yet. Opening or reloading a loading file now reads nothing,
  and each test has a watchdog that fails a hang in a minute. Review found
  that an unread buffer (loading, or its read failed) could be written by
  `:w <its path>` or by a language server's workspace edit and save, which
  would replace the file with the empty text; every write and save of one is
  refused and workspace edits skip it. It also found the major went missing
  when the read landed with the pane unfocused or the command line open:
  the fill activates it by buffer id, and the language is read from that
  buffer's path, not the active document's. The fill publishes
  `DocumentChanged`, so a diff against the buffer sees the file. A failed
  read gets no major when shown again. The bench found the fill at 22 ms
  for 8 MiB, two text copies and a hash on the actor; the reader does them
  now, and the fill is 9 ms. A slow file that turns out not to be text
  stays a read-only buffer saying so (`gf`'s hand-off to the system opener
  needs the answer within the grace). The cursor a `:e +N` asks for is
  still lost on a slow open: LY.4b.3.
- **LY.4b.3:** `land_cursor_at` on a loading buffer holds the position for
  the fill. Minor activations asked for on it (`open_buffer_at`'s
  `activate_minor`) are deferred to the fill. Covers `:e +N`, pickers, links
  and language-server jumps.
  **Landed 2026-12-27.** The callers each clamped their line and column
  against the loaded text before landing, so a hold inside `land_cursor_at`
  would have held 0:0. A jump now says where in the terms it was given
  (`CursorTarget`: a byte column, a character column or first non-blank, a
  UTF-16 column), and `land_cursor` works it out against the text, or holds
  it for the fill. Six callers moved onto it, and the two helpers that did
  their own conversion went (`move_cursor_to_utf16_column`, `gf`'s
  `land_at_line`). There is no `:e +N` to cover; the plan named it in error. Review: a jump was lost
  if the `:` line or a popup was open when the read landed (closing it
  restored the 0:0 it saved), and in a pane on another tab; both now get it.
  A jump whose own open failed fell through and held its line on the
  loading buffer it started in; a caller lands only on an open that
  succeeded. A UTF-16 column on a line past the text lands at the last
  line's start, as a language-server jump did.
- **LY.4b.4:** `apply_layout` starts every `file` leaf's read before
  building the tree, and each open waits on the one shared deadline.
  Placement-chosen opens already go through `do_edit`; a test pins that.
  **Landed 2026-12-27.** `apply_layout` prestarts a read for each `File`
  pane an `:e` would read off the actor (not open already, not a directory,
  not presented), keyed by the path the open will name; `start_file_read`
  takes it. Reads not used by the end of the apply are dropped. The test
  makes the second file answer only once it has a reader and the first only
  after it, so reading one open at a time leaves the first loading.
- **LY.4b.5:** `:e!` re-reads into the same buffer through `fill`, marked
  loading meanwhile, instead of a fresh buffer and id.
  **Landed 2026-12-28.** `Document::fill` is on the runtime's `Document`
  trait (refused by default; the rope handle delegates), so the host fills
  the buffer through the registry's handle. `reload_in_place` waits the
  grace like an open; a slow read leaves the earlier text up, read-only,
  under `reading <file> again…`. The fill replaces the text as one
  `DocumentChanged` (and `LspDocumentChanged` under `lsp-mode`) instead of a
  second `DocumentOpened`. A failed re-read returns the buffer to its
  earlier text, writable. Presented files keep the fresh-buffer reopen.
  Mutations: the old path hangs on a slow re-read (the watchdog fires);
  announcing an open, or keeping a failed re-read read-only, each fail a
  test. Review (Sonnet) found four, all fixed and tested: re-reading a
  buffer whose first read failed took reload rules, so a second failure
  made the empty buffer writable (now first-read rules, `DocumentOpened` on
  success); autoread acted on a buffer mid-read (it now waits, and its
  change survives the fill so a write made during the read is not lost); a
  jump into a buffer being re-read was held and then dropped (it lands at
  once now). The pipe tests turn autoread off: its check reads on the actor.
- **LY.4b.6:** autoread's content gate (`apply_pending_autoread_for_active`)
  reads the changed file with `read_to_string` on the actor, so a change to
  a slow file holds the editor up as an open used to. The read moves to the
  reader thread; the gate (same content, clean reload, dirty conflict)
  runs when it lands, without marking the buffer loading, since a dirty
  buffer is being typed in.
  **Landed 2026-12-28.** `check_autoread_change` starts the read and waits
  the grace; `drain_file_loads` weighs checks that land later. A clean
  buffer is filled with the text read (no second read); a dirty one opens
  the resolver with that text as its disk side (`DiffBaseline::Text`), since
  the `Disk` baseline read the file on the actor too. A check landing after
  the user left the buffer re-queues its change. The pipe tests keep
  autoread off for another reason: a pipe the watcher saw appear would be
  read by a check and the open at once. Mutations: waiting on the actor for
  the check, and the resolver reading disk, each hang a test. Review
  (Sonnet) found two, both fixed and tested: a check landing after a `:w`
  or reload replaced the buffer with older text (a check now records the
  fingerprint it started from and is re-queued if the buffer synced since);
  the reader stat the file after reading it, so a write during the read
  got the old hash with the new stat and the pre-gate dropped it (it stats
  first now, `OnDiskFingerprint::from_metadata_and_text`).

## LY.5a — One placement vocabulary, one entry point, rule table

Design §8.1–8.3. Dhruva's call (2026-12-23): one mechanism for placement,
nothing duplicated.

- `lattice-core`: `Placement` (`ActivePane`, `Split`, `Side`, `Tab`,
  `Popup`, `Floating`), `DisplayRequest`, `DisplaySource` (string id).
- `lattice-host`: `Editor::display(DisplayRequest)` with the one resolution
  order (already shown → first matching rule → `fallback`); the rule table
  keyed by publisher, matching `source` / `major` / `name` / `path`, order
  project → user → `init.rs` → host.
- `Effect::DisplayBuffer` goes through `display`; `display_elsewhere` is
  deleted in this slice, its behaviour pinned first by the existing
  `display-buffer` tests, which must pass unchanged.
- Bench: match against 50 rules on open.

**Landed 2026-12-24.** The twelve `display-buffer` tests pass with their
assertions untouched (only the effect they build changed shape);
`placement_rules.rs` adds eleven for the rules and the new placements. Bench:
1.59 µs to walk 50 rules on an open (`benchmarks.md`). What moved from
neighbouring slices, and why:

- **`DisplayTarget` was deleted here, not in LY.5b.** `Effect::DisplayBuffer`
  was its only user, so once the effect carried a `Placement` nothing was
  left to keep it for.
- **`Side` and `focus` landed here, not in LY.5c.** `display` has to place
  every `Placement` a rule can name, and a `Side` it could not place would
  have been a rule that silently did nothing. `PaneTree::add_at_edge` is the
  core op; a `Cells` size pins the side pane (LY.3). `focus` is a field of
  the request, so the code had to honour it. `reuse` stays in LY.5c.
- **`lattice_grammar::DisplaySource` became `lattice_core::ui::display::DisplayContent`**,
  freeing the name for the string id the design gives it. `lattice-ai`'s
  four producers carry `llm.chat` or `llm.inspect`.
- **A plugin's request has source `plugin`** until LY.8 adds a source to
  the WIT payload. A `Placement` the WIT cannot name (`Side`, `ActivePane`,
  overlays) is refused at the boundary, never sent as some other placement.
- **A rule that puts a buffer in an overlay is passed over**, and the
  request's fallback applies. Overlay content reaches `display` in LY.5b.

## LY.5b — The ten display categories become sources; options retired

Design §8.2, §8.4.

- **Parity tests first:** for each of the ten categories, where it lands
  today under its default, written and green before anything moves.
- Every `BufferDisplayCategory` call site (45 at the time of writing) builds
  a `DisplayRequest` with its source id instead.
- Host seeds default rules reproducing `BufferDisplayPreference::resolve`.
  The parity tests stay green.
- Retire the ten `*.display` options; setting one is refused with a message
  naming its replacement rule, with TOML to paste. `picker.display` stays.
  (The message was dropped on 2026-12-28: a removed option is simply unknown.)
- Delete `Editor::display_buffer`, `resolve_display`, `BufferDisplay`,
  `BufferDisplayPreference`, `BufferDisplayCategory` (`DisplayTarget` went
  in LY.5a).
  Done when a grep for each finds nothing.
- Both peers: the popup and floating signals each renderer consumes keep
  their shapes; grep `crates/lattice-ui-gpui/` and `crates/lattice-ui-tui/`
  for every deleted type.
- User docs that name the retired options updated; CHANGELOG entry marked
  breaking.

**Landed 2026-12-24.** The parity tests (`display_sources_parity.rs`, eight
cases) were green on the category code and are green unchanged on the rules.
What the survey found, and what changed from the plan because of it:

- **Seven categories had producers, not ten.** `LspLog` and `Messages` had
  none: `:lsp-log` and `:messages` open their synthetic buffers in the
  current pane whatever the option said. `Signature` had none either:
  signature help used `Hover`, as did the `gl` line-diagnostics popup. So
  `lsp.log.display`, `messages.display` and `signature.display` were dead
  options. The host now has nine sources: the seven, plus `signature` and
  `diagnostics.line` split off hover. The two dead options' refusal says they
  had no effect rather than naming a rule that would not move anything.
- **`DisplayRequest` moved from core to the host.** A request now carries help
  content (`Displayed::Help`) as well as a buffer, and `lattice-help` sits
  above `lattice-grammar`, so core cannot name it. Core keeps the plain data
  that crosses the plugin boundary and the rule files. The signal is
  `RendererSignal::DisplayBuffer(Box<DisplayRequest>)`, the same variant
  both peers already matched; each hands it to `Editor::display`.
- **Host defaults are `PlacementRules::default()`**, so every editor starts
  with them without boot wiring, and `PlacementRules::empty()` is the
  table with none.
- **An overlay rule no longer shadows a later rule for a buffer.** The walk
  skips a rule that cannot place this content and goes on, where LY.5a
  stopped at it and took the fallback.
- **Retired names are refused before a file's value can be held** for a
  plugin that has not loaded: with the ten gone, `hover.*` and the rest are
  namespaces nothing registers, which the loader would otherwise have taken
  for a plugin's.
- **No TOML-to-paste in the message.** The echo area is one line, so the
  refusal names the `source` its rule matches. The rule file's syntax is
  LY.12's, and the user docs for it (LY.14) are where the TOML belongs;
  the CHANGELOG entry needs saying where rules are written once they can be.

## LY.5c — Remaining host-chosen opens, `Side`, `reuse`, audit

Design §8.3, §8.5.

- Synthetic-buffer opens (`OpenSyntheticBuffer` and peers, fallback
  `ActivePane`) and picker `<CR>` go through `display`.
- `reuse` (`Side` and `focus` landed in LY.5a).
- **Open-path audit:** every path that puts a buffer in a pane, classified
  explicit or host-chosen, written into design §8.5 as a table, with one test
  per row (explicit: never redirected; host-chosen: redirected by a matching
  rule, unchanged without one).

**Landed 2026-12-24.** `open_path_audit.rs` has one test per row of the §8.5
table, plus a terminal a rule puts in a side pane (it gets `terminal-mode`
there, and a second terminal does not take its pane); `placement_rules.rs` adds `reuse` (one pane for repeated
opens, a new pane once it has closed, forgotten when its set is published
again), a tree in a side pane keeping its kind, and the active-pane rule
below. Beyond the plan's list, `:messages`, `:lsp-log`, `:lsp-trace-log`,
`:ai-log`, `:compile`, `:!cmd`, `:Tree` and `:terminal` turned out to be
host-chosen opens too, and go through `display` as `Displayed::Existing`
(the producer made the buffer) via `Editor::display_buffer`. Three things
the audit settled:

- **`ActivePane` shows the buffer here even when another pane has it.**
  The design's resolution order put "a pane already showing it" first,
  which would have moved focus to that pane where `:messages` used to show
  it in the current one. §8.5 promises that with no rule nothing moves, so
  the existing-pane step applies only to placements that make a pane.
- **Opens aimed at a pane are pinned** (`Editor::in_explicit_pane`):
  `Effect::InTarget` (picker `<C-v>`) and `:tabterminal`. LY.4c's command
  panes use the same pin.
- **Picker `<CR>` keeps readying the pane** by its `picker.result` rule, matched
  on the source alone, rather than becoming a `display` of the result: the
  result is an arbitrary effect (a file, a buffer, a location), and showing a
  file another pane already has would otherwise move focus there, which no
  picker does. `:Oil`/`-` and `:dashboard` are explicit, with the reasons in
  §8.5.

A placed pane now carries its buffer's own kind and has its major activated,
as showing it in the active pane would (a tree in a side pane read as a
document, and a terminal there had no `terminal-mode`). A seeded synthetic buffer's caret, like its text,
applies only when the buffer is fresh, so reopening `*org-capture*` no longer
moves a caret the user left mid-note.

## LY.6 — `layout-changed` event

Design §5.5. A typed event on the bus, fired on tree shape or size change,
coalesced to one per dispatch; not on in-pane buffer switch or scroll.
Tests: one event for `<C-w>v`, one for `<C-w>>`, one for an apply, none for
`:bn` or `<C-e>`.

**Landed 2026-12-24.** `Event::LayoutChanged { tab }` carries the tab's
`TabId`. Coalescing comes from a shape clock in `lattice-core`
(`pane::shape_clock`, a tree's `shape_stamp`) read by the host's real
publish, so the unchanged case is one atomic load (design §5.5).
`layout_changed_event.rs` has eight tests: split, resize, close and apply
are one event each; several changes in one dispatch are one; `:bn`, scroll,
motion, `<C-w>w` and zoom are none; a change in another tab names that tab,
and a new tab is no event. The plugin boundary refuses the event, typed,
until LY.8 adds `event-kind::layout-changed`.

## LY.7 — `{project}` grant template

Design §10. A reserved template in `lattice-plugin-host`'s capability
parser, resolved per call against the project root of the path being read
or written (project resolution's `root-for-path`).

- `:plugins` shows it expanded per known project.
- Refusal names the grant, as templated grants already do.
- Tests: reads inside `<root>/.lattice/layouts` pass; `<root>/src` and
  `<root>/.lattice/llm.toml` refuse; a path in no project refuses; `..`
  traversal and symlinks out refuse.
- `plugin-manifest.md` §2 gains the template.

**Landed.** `Capability::FsReadProject` / `FsWriteProject` carry the
directory below the root; the parser refuses `{project}` alone and any
component that is not a plain name. The grant carries `project_fs` and the
editor's resolver (`ProjectRoots`, stamped in `new_store` from the same
context the `project` seam answers from), and `CapabilityGrant::project_permits`
is the one check: `grant_permits_walk` (so read, write, delete, walk, watch,
extract) and `EffectAuthorizer`'s open and write gates call it on the
canonical path. Not a preopen, by construction. "Expanded per known project"
became "expanded against the project the editor is in now": the host knows
no list of projects (the `project` plugin keeps that), so `:plugins` reads
the current root live per render (`PluginStatus::project_root`) and says the
grant is the same in each. After review: the resolver is stamped in
`PluginHost::grant_for`, not only in `new_store`, because a multibuffer
view's excerpt check uses a grant that never reaches a store. The granted
directory is deliberately not canonicalized (a repo's `.lattice/layouts ->
~/.ssh` must not widen the grant); a user-symlinked `.lattice` is refused as
the price, pinned by `a_linked_layouts_or_lattice_directory_is_not_followed_out`.

## LY.8 — WIT for the whole feature

Landed as two commits. **LY.8a ✅**: `placement` (with `side`, sizes and
edges) replaces `display-target` in `display-buffer-payload`, whose
`source` field (the old content variant) is now `content`, beside a new
`source: option<string>` for rules; `effect::apply-layout` with the flat
node list (`boundary_layout.rs` checks range, double parents, the root
named as a child, orphans and detached loops, and caps a tab at 1024
nodes); `event-kind::layout-changed` and `event::layout-changed(tab)`. A
posted `apply-layout` holds file panes to the plugin's grants and refuses
command panes, and must open a new tab. A returned one has each command
pane checked by the command gate under its name (`command_parts`), and the
host runs exactly that name (`parse_named`), so a command pane is a name
plus arguments, not a `:` line. Nesting through command panes stops at four
levels; a tab's splits at 32 deep; a layout at 64 tabs. The
buffer-opening natives a command pane needs were closed to plugins; LY.10a
opens them. `apply-layout` is an
`effect` variant rather than an
`app-effect` one: it is host-applied, as `display-buffer` is, so a posted
layout applies.

**Landed (LY.8b).** `layout.wit` (`snapshot`, imported by every world) and
`effect::set-placement-rules` with `rule-tier`, `rule-match` and
`placement-rule`. The snapshot is answered from `RenderState.layout`, built
under its own publish-cache key (the tabs key, the shape clock, buffers,
modes, the screen size), through `HostLayoutQuery` registered at boot as
`LayoutQueryHandle`. Rules are an effect, not an import: the authorizer
stamps the publisher (and `init.rs`'s tier), the host compiles and publishes
the set (`set_placement_rules`, which echoes a refusal), and the loader's
unload (and a failed load) sends the host-only `WithdrawPlacementRules`
through the effect sink, moving the plugin's posting generation on under the
same lock so an in-flight post cannot land after it. A path lives on the
document, so the snapshot key hashes each pane's path.
Walking LY.9–LY.13 found nothing else on the API: suspended panes are an
`open-synthetic-buffer` plus a buffer pane, and `:layout-rules` shows the
plugin's own rules, so there is no read-back call.

Design §3, §4.1 (flat node list).

Before starting: walk LY.9–LY.13 and list every call, type and event they
use; this slice lands all of it.

- `layout.wit`: `snapshot`, `set-placement-rules`; the flat `layout-node`
  list and its records.
- `app-effect::apply-layout(apply-layout-payload)`, appended last.
- `placement` replaces `display-target` in `display-buffer-payload`, which
  gains `source`. Breaking: the API version is a minor bump.
- `event-kind::layout-changed`, appended last.
- Host side in `lattice-plugin-host`: validation of the node list (range,
  cycle, reachability; whole-tree refusal with a reason), conversion to
  `LayoutSpec`.
- Generated plugin-API reference regenerated; `scripts/docs-check.sh`.
- Not published here: LY.14 publishes once.

## LY.9 — `layout` plugin: mode, presets, cycle

Design §6, §7.

- `plugins/layout/` standalone `wasm32-wasip2` workspace, the `lighthouse`
  shape (`toml` with `parse` only arrives in LY.10).
- Named everywhere a bundled plugin is: `CORE_PLUGINS` in
  `xtask/src/main.rs`, `crates/lattice-plugin-host/build.rs`,
  `site/data/plugins.toml`, the demo-script check
  (`docs/media/series/README.org`, guarded by
  `the_demo_script_names_every_bundled_plugin.rs`), and the
  plugin-manager list.
- `layout-mode` global minor; the five presets; `:layout <preset>`,
  `:layout-next`, `:layout-prev`; `<C-w><Space>` at
  `MinorMode(layout-mode)`; `layout.main-size`, `layout.cycle` options.
- `plugins/layout/doc/layout.md` as `:help layout`.
- Tests: each preset for 1–7 panes (shape and that every pane keeps its
  cursor and scroll); cycle wraps; the chord is absent with the mode off.

**Landed (LY.9).** `plugins/layout` on its own `layout-plugin` world
(grammar, layout, modes, config, help). The presets are pure functions in
`presets.rs`, unit-tested for 1–7 panes and every active pane; `lib.rs`
flattens them into `apply-layout` over `existing` panes. `layout-mode` is
`universal` rather than `global`, so the key works from a file tree or a help
pane too. `layout.cycle` is a structured list of names, not an enum, so saved
layouts can join it in LY.10. Per-tab cycle state is keyed by the tab's id,
which needed the snapshot to carry it (a follow-up commit to LY.8b), and every
apply carries the tab's version so a stale snapshot is refused rather than
dropping a pane (`if-unchanged`). Until LY.10's picker, a bare `:layout` names
the presets. TUI end-to-end tests (`lattice-ui-tui` `app/layout_plugin.rs`)
load the shipped component: re-tiling keeps every pane's view, `<C-w><Space>`
and `:layout-prev` step from the last layout, an unknown name is refused, and
the key goes with the mode.

## LY.10a — Command panes a plugin may run

Decided 2026-12-25 (Dhruva, option A): the viewers and a bare `terminal` are
opened to every plugin; `terminal <cmd>` takes `proc:spawn`, which `layout`
declares. Rejected: refusing `terminal <cmd>` panes outright (the common
"editor beside a watcher" layout could not be written), and a
`layout:commands` grant (a second, broader authority path beside the
command gate).

- The ex alias table moves from `lattice-host` into `lattice-grammar`
  (`ex_aliases`), and `CommandRegistry::resolve` reads it. The gate,
  `parse_named` and `invoke_command_named` all resolve through it, so a
  user's `terminal` / `Tree` in a layout file is checked as the command that
  runs.
- `PluginAccess { Closed, Open, SpawnsWithArgs }` replaces the
  `plugin_invokable` bool; `allow_plugin_invocation_spawning` opens a
  command bare. The gate's `check_invocation(name, bare)` asks for
  `proc:spawn` when a `SpawnsWithArgs` command has arguments, or when they
  are unknown.
- Opened: `ex:filetree`, `ex:oil`, `ex:messages`, `ex:help`, `ex:lsp-log`,
  `ex:lsp-trace-log`, `ai-log`; spawning: `ex:terminal`, `ex:tabterminal`.
- Tests: aliases resolve (registered wins); the builtins' access table;
  the gate on `terminal` bare / with a command / with `proc:spawn`, by
  `invoke-command` and by a layout pane; `Tree` through `invoke-command`.

## LY.10b — The user's layouts directory

The user's layouts sit beside `lattice.toml`, which honours
`$XDG_CONFIG_HOME`, so a manifest cannot name them with a path. A reserved
`{config}/<dir>` grant template (like `{project}`, it must name one
directory below, never the lattice directory, which holds `init.rs`),
never an entry the editor owns there (`LATTICE_HOME_RESERVED`: settings,
`init`, `plugins`, `cache`, snippets), resolved when the grant is made
through `lattice_config::lattice_home`;
`host-services.config-dir` tells the guest where it is, granting nothing.
`:plugins` shows the grant expanded. Tests: parse and refusals, the grant's
prefix, `config-dir` through a real guest (`host_info_seam`).

## LY.10 — Layout files, picker, suspended panes

Design §4.3–4.4, §10. Carved into LY.10a–e: the gate and grant work it
needed landed first (10a, 10b), then the files (10c), suspended panes
(10d) and the picker (10e).

**Landed (LY.10e).** The plugin's world exports `picker-source` and
imports `picker-registry`; one source, `layouts`, lists the presets (with
what each does) and the layout files (with their `description`, whose they
are, or why they do not read; a file named as a preset takes its row).
Files are read once per open. A bare `:layout` opens it; a bare
`:layout-tab` opens it with `new-tab`, which lists files only and runs
`:layout-tab`. It is not the `:layout` argument's picker: an argument's
picker fills the `:` line with a value, and this one runs the layout. With
`layout-mode` off it refuses to open; a layouts directory that could not be
listed gets a row saying why (accepting it opens `:help layout`); an empty
`:layout-tab` picker refuses with where to write one. Tests: the rows
natively; TUI end to end, the listing (a broken file annotated with its
line) and `:layout-tab`'s picker opening a file in a new tab on `<CR>`.

**Landed (LY.10d).** Two host commits went first. `pane-content::synthetic`
(core `PaneContent::Synthetic`, sharing `SyntheticBuffer` with
`DisplayContent`, the host's `ensure_synthetic` factored out of `display`)
lets a mode's own buffer land in a layout pane; making it through
`display-buffer` first would have placed it somewhere else first. And a
fix: a pane naming the buffer already showing was reported "cannot show",
because the fill read `activate_buffer`'s "nothing more to run" as a
refusal. The plugin then declares `layout-pending-mode` (major, manual,
implies `read-only-mode`, `<CR>` → `:layout-run-pending`). A project
layout's command pane gets a `*layout: <command>*` buffer saying what it
runs, and `<CR>` re-applies the snapshot's tree with that pane's content
the command. What runs comes from the plugin's own record of what it held,
not the buffer's text, and only from a `layout-pending-mode` buffer whose
text is exactly what was seeded. After review: commands may not hold
control characters, are held as their words and shown wrapped, so the
pane shows everything that runs; and a synthetic pane whose mode is not
registered is reported (own host commit). Tests: lowering and the `<CR>` tree natively; TUI
end to end, covering the held buffer and its text, `<CR>` in another pane
running nothing, `dd` refused, and `<CR>` turning the pane into the file
tree with the other panes kept.

**Landed (LY.10c).** `files.rs` parses a layout file into the presets'
`Node`, now generic over what a pane holds, so one `flatten` lowers both;
serde with `deny_unknown_fields` and `Spanned` nodes, so every error names
its line. Files are read on each command rather than watched (design §4.4):
always current, nothing to go stale, and a few small reads on an explicit
command. A name resolves project file, then user file, then preset.
`:layout-tab` opens a file in new tabs and refuses a preset. Until 10d, a
project layout's command panes came up empty with a warning naming them.
The world gains `host-services` and `project` (not `logging`: the grammar
linker does not carry it). Review fixes, landed with it or just before:
- `host-services.list-dir` (own commit): `walk` is the picker's walk, which
  skips dotfiles and symlinked files, honours ignore files (a dotfiles repo
  ignoring `*` hid every user layout) and recurses 5000 entries deep on a
  keystroke; a layouts directory wants its own files and nothing else.
- Filling a layout's panes no longer echoes each buffer switch (own
  commit), which buried the held-commands warning.
- The cycle steps over a file that does not read instead of retrying it on
  every press, and gives a multi-tab file's first tab only, so stepping
  through it again does not open its other tabs again.
- The parser checks the host's caps (64 tabs, 1024 nodes, depth 32) and
  `size` shares over 100%, so those errors name a line too.
- Windows paths: names are taken after either separator, and `C:\x` /
  `\\server` count as absolute.
- A layouts directory that cannot be listed (a grant refusal) is named in
  the listing and in "no layout called", not swallowed.
- Precedence and lowering are pure (`merge`, `lower`) and tested natively,
  which covers the user-layout path (its commands run, a project's file
  wins its name) that the TUI tests cannot reach hermetically. Tests: the parser natively (every error path,
the design example, names, path resolution); TUI end to end with a hermetic
project (`.lattice` is a root marker), covering a file pane, focus, the
held-back command, precedence over a preset, read-when-asked, a bad file
naming its file and line, the bare listing, and `:layout-tab`. The user's
directory is not driven end to end, since it follows the process's
`$XDG_CONFIG_HOME`; the `{config}` grant is tested in the plugin host.

- Read `~/.config/lattice/layouts/*.toml` and
  `<project>/.lattice/layouts/*.toml` (project wins on a clash); watch both.
- `:layout` with no argument: picker over presets and files with
  descriptions. `:layout-tab <name>`.
- Parse errors name the file, line and key; a bad file is skipped, the rest
  still list.
- Project command panes open as `layout-pending-mode` buffers; `<CR>` runs
  the command in that pane. User command panes run at once.
- Tests: precedence, watch picks up an edit without reload, every parse
  error path, suspended vs immediate commands, a missing directory is not an
  error.

## LY.11 — Capture: save and delete

Design §7.

- `:layout-save <name>`, `:layout-save-project <name>` write TOML from a
  snapshot (`file` for files, `buffer` for synthetic buffers, sizes as
  captured); refuse to overwrite without `!`.
- `:layout-delete <name>` after a confirm.
- Tests: save → apply round-trips shape and sizes; a capture with a
  synthetic buffer that is gone applies with an empty pane and a report
  line; the project write stays inside the grant.

Five host commits went first: `host-services.make-dir` (a layouts
directory that is not there yet); a fix to the walk gate (a missing granted
directory under a linked one was refused); `host-services.defer`, because
the save's write ran on the grammar seam and under load overran its 250 ms
wall-clock budget and quarantined the plugin; a fix so a project's links do
not lend another grant (a `.lattice/layouts` linked to the user's layouts
let a project save write there); and a fix so a confirm's single argument
reaches its yes-action.

**Landed.** `save.rs` captures a tab as TOML (`check_name`, `capture`:
files relative to the project, a held pane's command for a project save,
named buffers by name, shares written only where they differ) and reads
back through `files::parse` in its tests. The commands decide on the
keystroke and defer the disk work: `deferred.rs` is the payload (a
length-prefixed list of fields, no serialiser), and the plugin gained an
events seam whose `on-event` makes the directory, writes or deletes, and
posts the echo. `:layout-save` and `:layout-save-project` refuse a file
that is there without `!` (checked again in the handler); a user save
writes a held command's pane empty, with a warning. `:layout-delete`
confirms, naming the file; bare, it opens the `layouts` picker over files
only; its `y` runs `layout-delete-file`, which deletes only a listed layout
file. Tests: natively, the capture round-trip, cells, labels, shares,
names and the payload; in the TUI, a project save that reads back as the
tab, its refusal and `!`, and a delete's `n` and `y`, each echo awaited
without a key. The TUI harness now wires `post-effects` as production's
`install` does. Not tested: a user save in the TUI, since the config
directory is process-global there.

## LY.12a — A project's rules are scoped to its root

Design §8.3. The rule table was global and had one project tier, so a
plugin could hold one project's rules at a time: with no event when focus
crosses into another repository, the last repository's rules would place
the next one's buffers. Chosen over republishing on a focus event (rules
lag the switch, and a second tab's opens follow whichever repository has
focus) and over shipping only the user's rules.

`RuleTier::Project` carries the root, and so does WIT `rule-tier`, now a
variant (`project(string)`, absolute, refused otherwise). `RuleQuery` gains
the open's `project`, which `Editor::rule_project` resolves by marker (the
file's, else the active buffer's scope directory or path), only while some
project set exists. A project set whose root is not the query's is skipped, and an empty set
is removed rather than kept, so a project whose file is gone costs an open
nothing. Tests: two projects' sets and the user's, each query answered by its own
and the user's for neither, republishing one leaving the other; end to end,
a file under one marker project opening under its rule and a file in
another not; the boundary refusing a relative root. Bench:
`placement::find/10-other-projects-then-50-rules`.

## LY.12b — Rules from files

Design §8.

- Parse both `rules.toml` files (every match field, `source` included, and
  every `Placement`); publish through `set-placement-rules` on load and on
  every watched change.
- `:layout-rules`: the rules in force, in order, with their source file.
- Tests: file-tree pinned left at 30 and reused across reopenings;
  `*compilation*` at the bottom without focus; a bad rule is refused with
  its file and the rest apply; unloading the plugin removes its rules.

Landed. `rules.rs` reads a file into rules, refusing the file whole on a
rule that does not read and naming its line, so the set the host holds
from that file stays (design §8.3's whole-set rule, applied at the file).
The events instance publishes at load through a deferral to itself, the
load not waiting on the disk: the user's set, and each marker project the
tabs show. A project is read the first time a buffer opens in it, its
`.lattice/layouts` watched; `files-changed` and a `document-saved`
`rules.toml` publish the changed file again, and a file that is gone
publishes an empty set, which the host drops. `:layout-rules` writes
`*layout-rules*` with `output-append` (the active project's rules, then
the user's, each with its line, then a line saying `init.rs`'s and the
editor's defaults follow) and publishes what it read, the resync for a
directory made after the plugin loaded, which no watch covers. Tests:
natively, the design's example, every error with its line, the cap and the
listing line; in the TUI, a project's file tree at the left 30 wide and
reopened into its pane, `*compilation*` at the bottom with focus kept, a
bad edit refused with its file and line while the rules before still
place the tree, a removed file leaving no project rules, and
`:layout-rules`' listing. The first two TUI tests fail with nothing
published at load, the edit test with `files-changed` ignored. Unloading
withdraws the plugin's sets, covered by `post_effects_seam`. The TUI
harness now wires the plugin-output store as production's `install` does.

Review fixes, in the same commit. A bad glob is the host's to find (the
plugin carries no glob compiler, and a second one could drift from the
host's): its refusal now says whose set (`for <root>`, `of yours`,
`from init.rs`) and that the set before stays, and `:layout-rules`
numbers its rules as the refusal counts them. A watch is re-armed on each
change, since a directory removed and made again has lost its watch while
the host takes a second `watch` of a path as held; a save in a watched
directory is left to the watch, so a bad edit warns once; paths compare
with either separator. The host keeps a `reuse` rule's pane when the same
set is published again (`:layout-rules` republishes what it read), with
`the_same_set_again_keeps_its_reused_panes`, which fails without it.

## LY.13 — Layout history

Design §9. Per-tab ring fed by `layout-changed` and pre-apply snapshots;
`:layout-undo` / `:layout-redo`; `layout.history-size`.
Tests: undo after a preset restores shape and sizes exactly; undo after a
close brings the pane back if its buffer is open, skips it otherwise; redo
after a new change is cleared.

**Landed 2026-12-25.** The ring (`plugins/layout/src/history.rs`) and the
restore are pure and tested natively; the plugin keeps one per tab in its
events instance, fed by `layout-changed`, and `:layout-undo` / `:layout-redo`
defer the walk to it. What the slice needed beyond the plugin:

- **A command's deferral keeps its authority** (Dhruva's call, 2026-12-25,
  option A over the plugin store as IPC and a host-kept ring): the host marks
  a deferral made inside a grammar callback, and the first post handling it
  may lay out the current tab under `if-unchanged`. Host-internal, no WIT
  change beyond the docs of `defer` and `post-effects`.
- **`layout-changed` follows the snapshot** (fix, own commit): it was
  published before the render state the snapshot reads was stored, so the
  ring heard every change one step late.
- **`layout-changed` fires when panes show other buffers.** §5.5 had said
  not, but a pane closed since an arrangement comes back with what it showed
  last, and only the event can tell the plugin that; a same-shape entry
  refreshes the ring's current one and is not history. A pointer compare on
  an unchanged snapshot, and O(panes) only when it was rebuilt.
- **The snapshot's rebuild key is per editor** (fix, own commit): it hashed
  the process-wide shape clock, which parallel tests moved.
- **A new tab is announced**, so its ring starts from its first arrangement:
  its tree carries no stamp, so it is found by its absence from the last
  snapshot.

Review fixes, before the commit: a walk is recognised by the tree it
applied rather than by its pane count, so a refused walk no longer takes the
user's next resize as its own; a walk that never landed is forgotten at the
next command; panes brought back are renamed in every held arrangement;
only the tab in front is walked; a step that would change nothing is
skipped; and the ring hears the live tab before stepping, so a change not yet
heard is not skipped. The TUI harness waits for boot's tasks to let go of
the service registry before registering into it (an `Arc::get_mut` that
sometimes found a clone).

Tests: natively, the walk, redo cleared, a refused walk not swallowing the
next change, a walk to nothing discarded, same-shape refresh, and the
restore (exact, closed pane back with its buffer or left out, splits closing
up, focus moving), recognising a landing and renaming the panes it
brought back, forgetting a walk that never landed. In the TUI the three the
plan names, plus a new tab's first split undone (fails without the host
announcing the tab). Host: buffer changes
are a change, the caret is not. Plugin host: the authorizer's three cases
(answering with and without `if-unchanged`, alone), and a grammar deferral
marked asked.

## LY.14 — User docs, API publish, release notes

- `docs/user/layouts.md` (presets, files, rules, trust), linked from
  `docs/user/buffers.md`; site nav.
- Feature checklist and `implementation.md` entry closed out.
- One plugin-API version for LY.8's WIT, a minor bump; Dhruva runs the
  publish. org posts `display-buffer` (export output, `src/export/sink.rs`
  and `pdf.rs`) and moves to `placement` when it re-pins; org-clients does
  not use it.

**Landed 2026-12-25, but for the publish.** The plan's `docs/user/layouts.md`
became the plugin's own manual: a bundled plugin's site page body *is*
`plugins/<id>/doc/<id>.md` (`sync-docs.sh`), so a second user page would say
the same things twice and drift. The manual already covers presets, files,
saving, rules and trust; this slice adds the pointer from `buffers.md` and
brings the `core-plugins.md` row and the site's catalogue line up to what
shipped. The feature checklist in `implementation.md` is kept for history
and not maintained, so it gains no row; the Layouts section there is
updated instead. The API goes to **0.12.0**: lattice-wit, lattice-plugin-sdk
and its derive, the WIT package, the README and guide pins, and the
lockfiles of the bundled plugins and test guests. LY.8 changed records a
plugin sends, so this is a new generation. Published to crates.io 2026-12-28.

**`docs/user/layouts.md` added 2026-12-29 after all**, as a guide: with only
the plugin's page, nothing in the site's docs sidebar or the user-docs index
led to layouts. To keep the two from drifting, the guide holds the tasks and
worked examples, and the manual stays the only full reference (every file
key, every `source`, how a pane is chosen). It also carries what neither did:
which layout changes a diff survives.

## Afterwards

Session persistence (`session-persistence.md`) needs its own slice plan. It
reuses `LayoutSpec` (LY.1), apply and snapshot (LY.4), and picks up LY.15.
