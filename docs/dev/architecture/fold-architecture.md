# Fold architecture

Authoritative design for Lattice's fold engine: the provider
abstraction underneath `:set foldmethod=`, how multiple fold
sources compose into one per-buffer fold list, and the
contracts that keep the `z*` grammar surface source-agnostic.

This document is a *companion* to `design.md` (§5.2 modal
engine, §5.9 buffer model), to `diff-system.md` (§6.5 hunk
foldability — first overlay consumer), and to
`multibuffer-views.md` (§6.5 excerpt + file-boundary
foldability — second and third overlay consumers).

## 1. The design goal

Folds in Lattice are **range-based decoration** over a
buffer's line space. The user-facing grammar (`za` / `zo` /
`zc` / `zR` / `zM`, `:set foldmethod=`, `:set foldlevel=N`,
`:foldopen` / `:foldclose`) is intentionally fold-source-
agnostic — it operates on `Fold` entries without caring who
produced them.

That agnosticism is the load-bearing property. It is what
lets the diff subsystem add hunk folds, the multibuffer
subsystem add excerpt and file-boundary folds, and a plugin
add a custom fold source — all without touching the `z*`
arms or growing new ex-commands.

Two saved invariants frame the choices:

> Don't add features beyond what the task requires.
> -- `CLAUDE.md`, design discipline rule

> Buffers must not have kind-specific logic. -- saved
> feedback `feedback_buffers_no_special_case.md`

The first rules out per-source `:hunk-fold` / `:excerpt-fold`
ex-commands. The second rules out branching `recompute_folds`
on `BufferKind`. Both push the same way: one substrate, many
providers, uniform downstream.

## 2. The shape

```
                ┌──────────────────────────────────────┐
                │     FoldRegistry (per Editor)        │
                │                                       │
                │   primaries: HashMap<FoldMethod, P>   │
                │   overlays:  Vec<O>                   │
                └─────────────┬────────────────────────┘
                              │
                  ┌───────────┴────────────┐
                  │                        │
                  ▼                        ▼
       ┌──────────────────┐     ┌──────────────────┐
       │ Primary provider │     │ Overlay provider │
       │  (one runs)      │     │  (all run)       │
       └──────────────────┘     └──────────────────┘
            │                          │
            │                          │
            ▼                          ▼
       Manual / Indent /          Hunk + Unchanged
       Markdown / Syntax /        (D.3.f / D-fix.5),
       Lsp                        Excerpt (M.7),
                                  FileBoundary (M.8),
                                  plugin overlays
```

`:set foldmethod=` picks one primary. Overlays always
contribute. The registry merges, dedupes, and carries
closed-state across recomputes.

## 3. The data model

### 3.1 `Fold`

Unchanged from today (`lattice-core::Fold`): a tuple of
`(start_line, end_line, closed, identity)`. `identity` is
the cache key that survives recompute — adding a provider
doesn't change the shape of a fold, only who emits it.

### 3.2 `ProviderKind`

```rust
pub enum ProviderKind {
    Primary,  // mutually exclusive; :set foldmethod= picks one
    Overlay,  // always composes
}
```

### 3.3 `ProviderId`

```rust
pub struct ProviderId(pub u64);
```

Stable identifier for a registered provider. Used by the
registry for lookup, and by `Fold::identity` so the
recompute can attribute a fold back to its provider when
diagnostics need it. Two distinct providers must produce
distinct `ProviderId`s; a single provider produces the same
id across recomputes.

### 3.4 `FoldProvider` trait

Lives in `lattice-host` (not `lattice-core`) because
providers typically need host-side state (the folds the syntax
worker found, the LSP fold cache, `HunkIndex`). `lattice-core` stays free of
host dependencies; the trait sits a layer up.

```rust
pub struct FoldContext<'a> {
    pub buffer: &'a Buffer,
    pub buffer_id: BufferId,
    pub path: Option<&'a Path>,
    pub tree_folds: Option<&'a [Fold]>,
    pub lsp_folds: Option<&'a [Fold]>,
    pub diff_hunks: Option<&'a HunkIndex>,
}

pub trait FoldProvider: Send + Sync {
    fn id(&self) -> ProviderId;
    fn kind(&self) -> ProviderKind;
    fn compute(&self, ctx: &FoldContext<'_>) -> Vec<Fold>;
}
```

Providers are pure functions of the context — no
back-references to `Editor`. The dispatcher (the registry
itself) pre-loads what each provider needs, then drives the
compute. This keeps providers cheap to test in isolation
and keeps the threading story simple (no `&mut Editor`
inside compute paths).

### 3.5 `FoldRegistry`

```rust
pub struct FoldRegistry {
    primaries: HashMap<FoldMethod, Arc<dyn FoldProvider>>,
    overlays: Vec<Arc<dyn FoldProvider>>,
}
```

Owned by `Editor`. Constructed at editor boot with the five
built-in `Primary` providers (one per `FoldMethod` variant)
already registered. Overlay providers are added/removed as
their subsystems open/close — `HunkFoldProvider` registers
when `DiffSubsystem::open_session` runs, deregisters when
`drop_session` runs.

## 4. Recompute algorithm

`Editor::recompute_folds()` runs when what the folds were worked
out from changes (§4.3), after a diff publish, and on a
`:set foldmethod=` change:

1. Build `FoldContext` by gathering inputs that any
   registered provider might need: the document snapshot,
   the path, the syntax snapshot (if any), and the server's
   answer, if it is for this text.
2. Look up the primary provider keyed on `self.foldmethod`.
   Run it. (`Manual` returns `vec![]`.) If its input has not
   arrived yet, use the main folds it produced last (§4.3).
3. Iterate `overlays` in registration order. Run each.
4. Concatenate the results into one `Vec<Fold>`.
5. Carry over closed-state (§4.2): each new fold takes the
   `closed` flag of the previous fold it replaces, if any.
6. Carry over user `zf` folds (identity = `None`) from the
   previous `self.folds` verbatim — primary and overlay
   providers don't emit them.
7. Sort: ascending `start_line`, then descending `end_line`
   (existing convention so larger enclosing folds sort
   before their children when start lines match).
8. Store as `self.folds`.

With P primary folds, O overlay folds and F previous folds, the
merge is a sort and a set of lookups: O((P + O + F) log(P + O + F)).
Fold counts are not small. A 63,500-line Rust file has about 10,300
syntax folds and 13,000 server folds, so nothing here may compare
every fold with every other. The primary's own work comes on top,
and for a large file it is the bigger part.

### 4.1 Server folds

`foldmethod=lsp` reads `lsp_folds_cache`, and the cache holds
**answers**. Two things are not answers, and neither writes an
entry:

- a request given up because the text moved on;
- a file with no server that folds.

An **empty** answer is one: the server says the file has no folds,
so the buffer uses its syntax folds. That is why the distinction
matters. Recording "gave up" as "none" swaps a buffer's fold source
while the user types. The folds change on screen and change back
when the server catches up, and the source it swaps to searches the
whole file. A server error is logged and recorded as empty, because
a buffer must not wait on a server that cannot answer. The exception
is `ContentModified`, which is retried first (three attempts in
all): the server gave up because its copy of something changed, and
that can be another file, so no edit here may follow to ask again.

**One request per text.** The pump runs on every tick, several times
per keystroke, so it must not treat "no answer yet" as "ask again".
A request in flight for the current text is left alone; only newer
text cancels it. Cancelling to ask the same question again starves a
server slower than the ticks: it never gets to answer.

### 4.2 Which fold replaces which

`folds::carry_closed_state` does the matching, for the active
buffer and for inactive ones. Every fold is tried at one step
before any is tried at the next:

1. the same identity on the same lines;
2. the same identity with the same first line, when only its end
   moved;
3. the same identity anywhere, in order down the buffer;
4. the same lines, whatever the identity: its first line was edited.

**Identity is not unique.** It is a block's kind and first line, so
every `fn new() -> Self {` in a file shares one. A previous fold is
replaced by at most one new fold in steps 1 to 3. Without that
limit, every block with the same first line takes the state of the
first one, and the next rebuild undoes a `zc` on any of the others.

Step 4 has no such limit. Two sources can emit the same range, and
those folds open and close together.

A server fold's identity is its region's kind and first line, as for
a syntax fold. It used to be the region's lines, which a line added
above changes, so one Enter reopened every server fold below it.

Last, by identity alone, come folds that edits have dropped since
the main folds were last up to date. Formatting can delete a block
and put it back in one edit, and its fold should come back closed if
it was. Never by lines: what is on them now is something else.

### 4.3 Folds follow edits first, results second

A parse and a server's answer both arrive after the edit they are
for. Working folds out during the keystroke therefore read a tree
for the text before the edit: the folds were on its lines, closed
over the wrong ones, and nothing corrected them until the next
edit. So there are two steps.

**The edit moves the folds.** `publish_document_changed` passes each
`EditDelta` to `folds::move_folds`, in the order applied. Folds
below the edit shift, folds around it grow or shrink, and a fold
left with one line or none is dropped. A computed fold is also
dropped with its first line, because without it the block is not
that block. A `zf` fold is over lines rather than a block, so it
keeps the rest. Replaced text is mostly text that was kept, such as
by formatting, so folds in it stay as far as the new text reaches.
This is one pass, and none for an edit that keeps the line count.

**The result rebuilds them.** `Editor::folds_from` records the
buffer, the text version, and the *input* the main folds came from:

| Input | Means |
|---|---|
| `Text` | the text alone (`indent`, `markdown`, or a language with no fold query) |
| `Tree` | the folds the syntax worker found in a finished parse of this text (`SyntaxHandle::tree_folds`, §4.4) |
| `Server` | the server's non-empty answer for this text |
| `Pending` | a parse or an answer for this text that has yet to arrive |

Every tick compares that with what the input would be now
(`maybe_refold`) and rebuilds when they differ. The worker's folds
and a server's answer each wake a tick, so neither needs a key, and
neither rebuilds twice. With `foldmethod=lsp`, an answer for older
text means `Pending`, because the server has folds for this file. An
empty answer, or none, means the tree.

While the input is `Pending`, the main folds are the ones last
worked out, moved with the edits since (`Editor::held_folds`, one
entry per buffer, used only for the text version it is right for).
Overlays still run. With no overlay folds there is nothing to do at
all, and that is the path a key takes. With nothing held, such as
when a file has just opened, folds come from whatever there is.

Code-block tint comes from the same search, so it refreshes once per
parse too, whatever `foldmethod` is.

**Cost.** For `syntax` and `lsp`, the key pays for moving folds only.
A rebuild costs the merge, on the actor thread, once per result: the
search itself is on the syntax worker (§4.4). A key that arrives
during a merge waits for the rest of it. `indent` and `markdown` have
nothing to wait for, so they still rebuild on the key.

### 4.4 Finding syntax folds

A fold query visits every node in the tree. Most nodes are inside a
single line, where nothing can fold, and a query cannot be told to
skip them.

A query that only lists node kinds, such as
`[(block) (enum_item)] @fold`, needs no query engine. Walking the tree
finds the same nodes, and it can skip a node that fits on one line
along with everything inside it, because a child is never larger than
its parent. Every bundled language's fold query is such a list.

`LangRegistry::fold_kinds` works this out once, when a language's
queries compile. A compiled query does not say which nodes its
patterns match, so it reads the query's text. It accepts only
`(kind) @name` and `[(kind) (kind)] @name`. Anything else, such as a
parent, a field, a predicate, a quantifier, a wildcard or a supertype,
gives `None`, and the query runs as before. So a plugin language's
more complex query still works and is only slower: a shape that is not
recognised costs time, and never gives wrong folds.

Both searches visit a parent before its children. That matters when
nested nodes cover the same lines, because the first one found names
the fold. A test runs both on code in each bundled language, including
that code cut off, or with a character removed, at every point, and
checks that they give the same folds and identities.

**Where it runs.** On the syntax worker (`lattice_syntax::folds`),
after each parse is published, so highlighting never waits for it and
the editor thread never runs it. Even by kind, the search is the
largest cost in a rebuild: 18 ms per parse on a 63,000-line file, and
on the editor thread a key arriving during it waited for it.

- The worker publishes the parse and wakes the editor, then searches,
  then publishes `TreeFolds { text_version, folds, code_block_lines }`
  and wakes it again. Until the second wake, the input for this text
  is `Pending`, and the folds the edit moved stand.
- `SyntaxHandle::want_folds` says whether the buffer's `foldmethod`
  reads the tree (`syntax`, or `lsp` before the server answers).
  `maybe_refold` sets it each tick. Without it the worker finds only
  code-block lines, and only for a language whose fold query
  captures `@codeblock`. Turning it on searches the current parse
  straight away.
- A reparse request raises the newest text version asked for before
  it is sent. The search checks it every 4,096 nodes by kind, from
  the query's progress callback otherwise, and once at the end. A
  search of older text gives up and publishes nothing; the parse of
  the newer text searches instead. Typing faster than the search
  costs only searches that are abandoned.
- A search that panics is logged. The folds already published stay,
  the editor keeps moving its own with the text, and the next parse
  searches again.
- A buffer that is not the active one reads the latest folds the
  worker found, as it has always read the tree as it stood. The first
  time its folds are wanted there are none yet, and its tree is
  searched on the editor thread, once.

Matching folds to old ones, levels and sorting stay on the editor
thread: they need its folds, and they are a small part of the cost.

## 5. Composition rules

Mostly the rules vim already uses, generalised:

- **Smallest enclosing fold wins on `za`.** When two folds
  cover row R, repeated `za` walks innermost-to-outermost.
  Today's selection helpers (`innermost_fold_idx`,
  `fold_to_close_at`, `outermost_fold_idx` in
  `app/folds.rs`) already implement this — they read
  `self.folds` without caring about source.
- **`zR` opens every fold; `zM` closes every fold.** No
  source distinction.
- **`zj` / `zk` step between VISIBLE fold edges.** Vim's "a
  closed fold is counted as one fold", stated as a rule about
  rows rather than about line numbers: candidates are compared
  by `FoldIndex::visible_anchor` — the row a line is actually
  drawn on — and an edge sharing the cursor's row is not a
  destination. Without it, `zj` on a collapsed section with
  sub-headings picked the nested fold's head, which renders on
  the section's own row: the motion reported success and moved
  the cursor zero rows.

  The anchor **climbs to the outermost** closed fold rather than
  asking `enclosing_closed_fold` once, because closed folds nest
  and a sub-fold's head is itself hidden when its parent is
  closed; only the outermost head is on screen.

  Stepping *into* a closed fold is still a stop — `zk` from
  below lands on the fold's last line, putting the cursor on the
  collapsed row, as vim does. What is rejected is a step that
  cannot be seen, not a step into a fold. Source-agnostic like
  the rest of the `z*` family, and identity under
  `:set nofoldenable`.
- **`:set foldlevel=N` honours nesting depth.** The depth
  computation walks `self.folds` and counts enclosing
  folds; source-agnostic. Built in FL.1 —
  `folds::fold_levels` / `apply_fold_level`. A fold's level
  is `1 + the number of folds that PROPERLY contain it`, and
  *properly* is load-bearing: two providers routinely emit
  folds over the identical range (a multibuffer file with
  exactly one excerpt gets a file fold and an excerpt fold
  with the same bounds), and under a non-strict test each
  would contain the other, putting both at level 2 and making
  `foldlevel=1` collapse a view with one level of structure.
  Equal ranges are siblings. This is the level-side
  counterpart to the identity-collision rule below, which
  answers the same question for closed-state.

- **`foldlevel` applies as a bulk action, not a standing
  invariant.** Setting it opens/closes to match, once.
  Afterwards `za` / `zo` / `zc` adjust individual folds
  without changing the option, and a rebuild carries that
  state over by identity — `foldlevel` decides only the
  initial state of folds that appear later
  (`apply_fold_level_to_new`). A standing invariant would
  mean every reparse, and every async excerpt batch landing
  during a scan, silently undid the fold the user had just
  toggled.

- **…and "appear later" excludes folds the user's own edit
  created.** `recompute_folds_because` takes a
  `FoldRecomputeCause`: `Populate` (activation, a late syntax
  attach, an async provider batch) lets `foldlevel` seed what it has not seen;
  `Edit` — passed by the one caller on the edit path,
  `maybe_reparse_syntax` — does not.

  The exception above had grown back into the invariant it was
  carved out of. A fold that exists because a keystroke just
  created it is not structure the user has yet to see: they are
  looking at it, usually typing inside it. At org's
  `foldlevel=0` that shut the fold under the cursor on every
  edit that changed the buffer's shape. `o` on a bare headline
  was the purest case — a headline with no body produces no
  fold at all, so opening a line under it made one appear for
  the very first time, mid-insert, and it closed immediately.
  New list items did the same one level down.

  Emacs (`#+STARTUP: overview`) and vim (`foldlevelstart`) both
  treat level-driven collapse as an opening act; vim's
  `foldlevel` standing over `foldmethod=syntax` is the source of
  the InsertEnter/InsertLeave `foldmethod=manual` hack in every
  other vimrc, which is the behaviour this rules out rather than
  reproduces.

  The cause belongs to the text, not to one rebuild. The first
  rebuild for a text version records it (`Editor::fold_cause`),
  and a parse or a server's answer that arrives later for that
  version rebuilds for the same reason. Otherwise a block the
  user typed would open on the edit and close when its parse
  landed: a flicker, and worse than the bug.

  Providers that want their folds collapsed regardless say so
  themselves with `closed: true` — diff-mode's unchanged
  regions and the agent transcript's tool-call folds already
  do, so neither depends on which cause is in play.

- **The default is `99`, not vim's `0`.** Vim's `0` default
  is why practically every vimrc carries
  `set foldlevelstart=99`. Lattice would wear it worse:
  `foldmethod` defaults to `manual`, so an ordinary document
  has no folds, but overlay fold sources are registered
  regardless of foldmethod — a `0` default would open every
  search result, project diff and agent transcript collapsed
  to nothing. `99` is the effective-infinity value the vim
  idiom settled on, and it preserves shipped behaviour.

  Being deeper than any real nesting does **not** make the
  level pass free. `level >= folds.len()` skips it without
  knowing any depths, which at 99 covers only files with few
  folds. So the pass is also skipped when no fold is new, and
  otherwise `fold_levels` is O(n log n).
- **Identity collisions resolve last-write-wins on
  closed-state.** When two providers emit folds with the
  same `(start_line, end_line)` (rare — would require a
  syntactic node coinciding exactly with a hunk), the
  later-registered provider's `closed` flag wins. Identity
  hashes are namespaced per provider so true identity
  collisions across providers don't occur in practice.

### 5.1 Fold-aware viewport scrolling

The host scroll model keys `scroll` on a **source** line and
measures the visible window in **display** rows
(`Editor::bottom_anchored_scroll`). Soft-wrap and virtual rows
(excerpt headers, HUDs) only ever *add* display rows to a source
line, so the historical `1`-per-source-line cost held with an
upward `+segment_count` term bolted on. A closed fold is the one
construct that goes the other way: it *removes* rows — the whole
body collapses onto the single visible head row.

So the bottom-anchor walk skips a closed fold's body entirely. It
hops from a hidden line straight up to the fold head via
`FoldIndex::enclosing_closed_fold`, counting the head as one row
and the body as zero. Counting collapsed lines as one row each
burns the row budget on invisible content and scrolls a buffer
whose unfolded text already fits — `j` over a deeply-folded
document jumping the viewport for no reason. The walk stays
`O(budget · log folds)` regardless of how many lines a fold hides;
`nofoldenable` / no closed folds degrade it to the historical
per-line walk byte-for-byte.

The dual of that walk is `folds::fold_aware_visible_end` — how far
*down the buffer* a viewport of N rows reaches. Anything sizing a
range off the viewport must ask it rather than compute
`scroll + viewport_height`, because the two agree only while nothing
is collapsed. Three consumers today: the syntax parse window
(`Editor::fold_aware_highlight_end_line`), and the cell matrix's
chunk window plus the worker's coverage gate (see
[cell-grid-renderer.md](cell-grid-renderer.md) § Chunking policy).
They share the one walk deliberately — when the parse window reached
further than the matrix covered, the screen below the first closed
fold painted uncoloured (FW.1).

### 5.1a Multibuffer grouping is declared, not inferred (AF.1)

A multibuffer registers two fold sources: one fold per excerpt, and one per
*group*. What a group IS varies by provider, so the second is chosen from a
`FoldGrouping` the provider declares at `create_multibuffer_view`:

- **`SourceFile`** (the default) — one fold per source file, spanning its first
  excerpt to its last. Correct wherever excerpts arrive grouped by file.
- **`HeaderRuns`** — one fold per header run, i.e. per group the user sees.

The distinction is load-bearing rather than cosmetic. A file-boundary fold
spans from a file's first row to its last, so on a view whose rows *interleave*
across files — the org agenda, which groups by date across the whole corpus —
one file's fold swallows every other file's rows lying between its own. That is
not a tuning difference; it is a fold whose header claims rows that belong to a
different group.

No heuristic over excerpt shape gets all three shipped providers right: search
headers every excerpt with its path, project-diff headers each hunk with its
line NUMBER, and the agenda headers only the first row of each run. A guess is
right for two and silently wrong for the third. So the provider — the only
thing that knows what its rows mean — says.

`HeaderGroupFoldProvider` reads both header conventions with one rule: a
non-empty title differing from the current group starts one, an equal title
continues it, and an **empty** title continues it. The last clause reuses an
encoding the renderer already depends on ("empty title ⇒ no header row ⇒ I
belong to the group above"), which is what keeps this a shared mechanism.
Identity is the group's title, for the reason §PD.5a gives for paths.

See [org-mode.md](org-mode.md) §6.1a.

### 5.2 Gutter marker rendering

Both renderers draw a fold marker on **every foldable head row**
while `foldenable` is on — `▾` on an open (expanded) head, `▸` on a
closed (collapsed) one — so the affordance is visible before you
fold, not only after. The host answers the per-row question with
`FoldIndex::fold_start_kind_at(line) -> Option<FoldMarker>`
(`Open` / `Closed` / `None`); each renderer maps that to its glyph.
The TUI's `fold_glyph_for` and the GPUI gutter-meta build call the
same predicate, so the two peers never disagree on which rows carry
a marker.

**Placement.** The marker sits **between the line number and the
code** (`… 99 ▸ code`), not in a leading fold column — a separator
space before the glyph and a trailing gap after it. Both gutters
reserve that three-cell trailing slot unconditionally (even with
`nonumber`), so toggling line numbers or folding a region never
shifts the body column.

**Colour is themed, muted by convention.** The glyphs resolve
through two theme elements — `gutter.fold.open` (default `overlay`,
the dim gutter tone) and `gutter.fold.closed` (default `subtext`,
the line-number tone, a step brighter so a collapsed fold reads as
"content hidden here"). This follows the cross-editor convention:
VS Code, Zed, JetBrains, Sublime, and Neovim all render fold
controls as a low-emphasis gray, never an accent. A theme that
leaves the elements unset falls back to the historical dim gutter
colour, so the marker never vanishes. The `⋯ N lines` collapsed
summary carries the rest of the "hidden content" signal via text
rather than a loud glyph colour, and resolves through a third
element — `gutter.fold.summary` (default `overlay`, the dim tone),
read by both renderers. It is registered rather than hardcoded for
the usual reason: the TUI painted it as a literal `DarkGray` and
GPUI had no summary at all, which is precisely the drift the
registry exists to prevent.

**One text, one count, both peers.** The trailer's wording comes
from `lattice_host::folds::fold_summary_text` and its count from
`folded_line_span` — both shared, so neither renderer can invent
its own spacing or chain sibling folds differently. Pinned by
`fold_summary_text_is_the_one_shared_trailer`.

**The summary is decoration, not source text — it never costs a
display row.** A source line occupies exactly
`wrap_segments(col_count, wrap_width)` display rows under `:set
wrap`, where `col_count` is the width the `DisplayMatrix` measured.
That count is shared: the host's scroll model sizes the viewport by
it, and the renderer's caret walk
(`buffer_line_to_visible_row_with`) sums it over every line above
the cursor. Anything the compose loop appends *past* the source
axis — the fold summary, completion ghost text, the cursorline's
right-edge pad — rides the final wrap segment and is clipped at the
pane edge; it must not break a new one. A folded heading that fit
on one row before the summary still occupies one row after it. The
TUI enforces this with `split_body_into_segments`'s `wrap_cols`
argument (the source-axis width, captured before any trailing
decoration is pushed).

Getting this wrong is silent and only shows up in narrow panes: in
a vertical split the summary pushes a heading past the wrap width,
the body gains a row the segment count does not know about, and
every line below a closed fold paints its caret one row *above* the
cursorline. Regression coverage:
`closed_fold_summary_does_not_add_a_wrap_row` and
`split_body_trailing_decoration_never_breaks_a_segment` in
`crates/lattice-ui-tui/src/render.rs`.

**Why this is a TUI-shaped hazard specifically.** The exposure is
not the summary, it is that the TUI derives display rows *twice*:
`compose_visible_lines_inner` builds them by splitting a composed
span list, and `buffer_line_to_visible_row_with` re-derives the
same geometry for the caret from `wrap_segments`. Any decoration
that reaches one and not the other drifts them apart. GPUI has no
second derivation — `push_wrapped_doc_row` expands each line into
`wrap_segments(body_cols, wrap_width)` rows and records the row
index of segment 0 in `doc_to_shaped_row_local` *as it pushes*; the
caret reads that recorded index and adds its own segment, and the
cursorline quad paints at `prepaint.cursor_layout`'s row — the same
value. Caret and cursorline cannot disagree there by construction.

That is why GPUI's summary is an **end-of-row overlay** rather than
text: `GutterLineMeta::fold_summary` is shaped in prepaint and
painted at the row's end-of-content x
(`EditorElementPrepaintState::fold_summary_overlays`), alongside
the inline diagnostic summary which uses the same placement. It
never reaches `build_runs`, so it never reaches `body_cols`, so it
can never add a display row. Folding it into the column model
instead would leave the host's scroll model wrong even though the
caret would still track it — a quieter failure than the TUI's,
because caret and cursorline would still agree with each other
while both sat on the wrong row. The TUI's `wrap_cols` seam is the
equivalent guarantee on that side.

Anchoring: both peers put the trailer after the *last* visible row
of the head line (`rposition` over `row_meta`), so a heading that
wraps carries its summary at the end of the whole line, not
stranded on segment 0. Coverage:
`fold_summary_is_a_trailer_not_gutter_text` in
`crates/lattice-ui-gpui/src/editor_element.rs`.

**The visible-line walk is shared, and must stay shared.** Which
source lines a pane shows is `lattice_host::folds::
visible_source_lines` — walk from `scroll` until `height` VISIBLE
lines are collected, skipping collapsed bodies in one jump. The
bound is display rows, not source lines. Taking `[scroll, scroll +
height)` and filtering the folded lines out afterwards looks
equivalent and is not: every collapsed line still spends a window
slot, so the pane under-fills as soon as a fold closes and nothing
past the window is even considered — a half-blank screen that stops
at an arbitrary line, with the cursor able to move somewhere it
cannot be drawn. GPUI shipped exactly that (2026-08-09) while the
TUI had the correct walk inline; both now call the one function.
Coverage: `visible_walk_fills_the_viewport_past_a_closed_fold` and
peers in `crates/lattice-host/src/folds.rs`.

A second-order consequence worth remembering: with folds closed the
visible set is **not contiguous**, so `line_idx - scroll` stops
being a valid index into any per-visible-row array. GPUI conflated
that source offset with the visible position, which silently shifted
the diff line-tints onto the wrong rows whenever something was
folded. The two indices are now named apart (`src_off` for the
overlay worker's bucket, which really is source-offset keyed in both
peers; `vis_row` for the caller-built arrays).

**The cursor must never rest on a hidden line — twice over.**
`snap_cursor_past_closed_folds` keeps it out of collapsed bodies,
and a fold running to the last addressable line is the awkward case:
there is no `end_line + 1` to land on. It used to park the cursor at
`last`, *inside* the fold, which was a trap as much as a glitch —
`k` moved to `last - 1`, also inside, and the same branch snapped it
straight back down. The cursor was pinned on an invisible line until
an absolute motion (`gg`) escaped. It now falls back to the fold's
**head** in both directions, which is where vim leaves it when `j`
has nowhere below to go. Pinned by
`cursor_never_parks_inside_a_fold_that_runs_to_eof`.

Renderers keep a projection as the second layer: a cursor inside a
closed fold draws on that fold's head row. The TUI has always done
this in its caret walk; GPUI matched `line_idx` against the visible
gutter exactly, so a hidden cursor produced *no caret at all* — the
same host bug looked like a cosmetic offset in one renderer and a
vanished cursor in the other. Both project now. The projection is
deliberately defence-in-depth, not the fix: any future code path
that moves the cursor without snapping lands on it.

**Not yet at parity:** the summary rides GPUI's gutter-driven walk,
so a pane rendering without gutter metadata (`self.gutter` empty)
shows no trailer. Fold data isn't plumbed to that path at all
today; it needs `fold_summary` on the no-gutter walk's row source
before the trailer can follow.

## 6. Grammar surface impact

**None — from the provider refactor.** That is the whole point. The
`z*` family, the `:foldopen` / `:foldclose` ex-commands, the
`foldmethod=` / `foldlevel=` options — all unchanged. The
refactor is purely under-the-hood.

`:set foldmethod=` still parses to `FoldMethod` (the
existing enum); the registry resolves the enum to its
registered primary provider. Adding a new primary in the
future means adding a `FoldMethod` variant *and* a
`FoldProvider` impl; the enum stays the user-facing surface.
Adding an overlay needs no enum or option work — the
subsystem owns lifecycle.

(The one *later* feature that did add `z`-grammar — org-mode
cycling — is §6.1. It adds keys/commands but no new provider,
method, option, or `Fold` field.)

### 6.1 Org-mode visibility cycling

`za` toggles a fold between two states (open / closed). Org-mode
**cycling** walks a heading — or the whole buffer — through *three*
progressive states with one key. It is an **operation over the fold
list**, not a new provider or `FoldMethod`: it lives host-side beside
`do_set_fold_state_at_cursor` (`za`) / `do_set_all_folds` (`zR`/`zM`)
as `Editor::do_cycle_fold_at_cursor` / `do_cycle_folds_global`, wired
through the same `AppEffect → Action → Editor::do_*` path. Universal
`z*` grammar (Builtin layer), so no mode owns it.

**No new `Fold` state — hierarchy by containment, state by inference.**
This is the load-bearing design choice:

- `Fold` is unchanged (`{start_line, end_line, closed, identity}`). There
  is **no depth field**. Parent/child is derived on demand by *range
  containment* — `A` is `B`'s ancestor iff `A.start ≤ B.start && B.end ≤
  A.end` — the same derivation `:set foldlevel=N` already does. Direct
  children of a fold are its descendants not contained by any *other*
  descendant; a *leaf* is a fold containing no other fold.
- The cycle **state is inferred from the current `closed` flags**, not
  stored. The local cycle reads the root + its descendants; the global
  cycle reads the whole list. Statelessness is the win: it needs no
  reconciliation across recompute (the providers re-emit folds every
  edit; a stored cycle-state would fight the `identity` carry-over), and
  it composes cleanly with `za`/`zo`/`zR` — a manual tweak just changes
  what the next cycle press infers, exactly like emacs.

**The states** (each is a `closed`-flag pattern the operation *writes*):

- **Local** (`z<Space>` / `:fold-cycle`), on the innermost fold under the
  cursor (the "root"): **FOLDED** (root closed) → **CHILDREN** (root
  open, every descendant closed) → **SUBTREE** (root + descendants open).
  A leaf root degenerates to FOLDED ↔ open (a toggle), matching org.
- **Global** (`z<Tab>` / `:fold-cycle-global`), over every fold:
  **OVERVIEW** (all closed) → **CONTENTS** (each fold closed *iff* it is a
  leaf — structural headings open, leaf bodies folded) → **SHOW-ALL** (all
  open). With no nesting (a flat list) OVERVIEW and CONTENTS coincide, so
  the cycle degenerates to OVERVIEW ↔ SHOW-ALL.

`z<Space>` is **contextual**: when the cursor is not inside any fold it
falls back to the global cycle, so one key serves both; `z<Tab>` is the
explicit-global escape hatch (the contextual key does the *local* cycle
while on a heading).

**Outline navigation companion.** `zp` / `:fold-goto-parent`
(`do_goto_parent_fold`) moves the cursor *up* one level — emacs
`outline-up-heading` — using the same containment derivation: the
innermost fold containing the cursor, then the start of the innermost
fold strictly containing *that*. It's a cursor move (no fold-state
change), distinct from `zj`/`zk` (which step to a sibling fold edge), and
wired the same `AppEffect → Action → Editor::do_*` way.

**The one deviation from emacs.** Because the providers emit
*subtree-spanning* folds (a heading's fold covers its whole subtree, not
just its body), CHILDREN / CONTENTS leave the heading's own intro text
(above its first child) visible, where org hides it. Closing that gap
would need the providers to emit a separate *body* fold per heading — a
deliberate non-goal (more folds, more recompute) for a cosmetic
difference.

**Performance.** The cycle is a **one-shot per keypress**, off the render
path (a command, like `za` — not per-frame). Cost is `O(n²)` containment
math over `n` = folds *in the buffer*, which §4 bounds at ≈≤300 even at
extreme scale — microseconds, the same class as the existing
`innermost_fold_idx` / `outermost_fold_idx` scans and the `foldlevel`
depth walk. A fold op already forces a one-shot display-matrix recompute
(fold elision) that dwarfs it. (If `n` ever justified it, the global
`is_leaf` could drop to `O(n log n)` with a sort + stack; premature for
≤300.)

**Rejected alternative — store depth / cycle-state on `Fold`.** It would
make the inference trivial but adds per-fold bookkeeping that must be
recomputed and reconciled with `identity` on every provider re-emit, and
a stored state desyncs from reality the moment the user runs a plain
`za`. Heuristic #1: the genuinely-better long-term design is the
stateless one; the derivation cost is negligible (above).

## 7. Plugin path (forward-looking)

A WIT-registered fold provider falls naturally out of this
shape. The plugin's `FoldProvider` impl is a thin shim that
calls into wasmtime; the registry treats it the same as a
built-in. `kind: Primary` plugin providers register a new
`FoldMethod` variant at boot (the enum gains an `Extension`
arm carrying the plugin-supplied label); `kind: Overlay`
plugin providers register/deregister around their lifecycle
events. Both reuse the merge pipeline.

Plugin host enforcement (fuel limits, crash isolation, etc.)
applies uniformly because `compute()` is a single typed
call. No diff-aware or excerpt-aware plumbing on the plugin
side.

## 8. Open questions

- **Per-overlay enable flag**. Should `:set
  diffopt-=folds` (or similar) let a user disable hunk-fold
  overlay without closing the diff session? Probably yes
  for v1 — the option lives on the diff subsystem, not the
  fold engine. Deferred to D.3.f.1's decision moment.
- **Provider ordering deterministic vs. registration-
  order**. Today's plan uses registration order. If two
  overlays produce identity collisions, that order
  determines who wins. Alphabetical-by-provider-id may be
  more deterministic; revisit if it bites.
- **Async compute**. Providers are sync, and their inputs are
  async (§4.3). A search of a very large file's tree can
  still take longer than a frame on the actor thread. If
  measurement confirms it, the search belongs on the syntax
  worker, so that its result arrives with the parse: see
  [`fold-integrity.md`](../operations/slice-plans/fold-integrity.md).
  Plugin providers that need async resolution would need a
  Promise-shaped variant; deferred until one asks.

## 9. Slice plan

Sequencing lives in
[`docs/dev/operations/slice-plans/fold-architecture.md`](../archive/fold-architecture.md);
authoritative status per slice lives in
[`docs/dev/operations/implementation.md`](../operations/implementation.md).
This fragment owns *what* and *why*; the slice plan owns
*when* and *in what order*.

## 10. Testing strategy

- **Unit tests on the registry**: primary swap reproduces
  today's behaviour exactly (existing fold tests stay
  green); overlay add → recompute → fold appears; overlay
  drop → recompute → fold gone; closed-state survives
  primary swap; closed-state survives overlay re-emit;
  identity-collision last-write-wins resolves predictably.
- **Per-provider tests** (already exist for indent /
  markdown / syntax in `lattice-host::folds`): preserved
  verbatim — the providers wrap today's pure functions.
- **End-to-end** (D.3.f.1): open a file with a hunk, `za`
  on a row inside the hunk collapses it; `zR` reopens;
  `:set foldmethod=indent` then `:set foldmethod=syntax`
  swaps primaries without losing hunk overlay.
- **Bench** (D.3.f.2): `fold_recompute_p99_us` at 100
  hunks overlaid on top of a syntax primary. CI gate
  catches registry-indirection regression.
- **Org-cycle** (§6.1): on a nested parent + children fold set, the
  local cycle walks FOLDED → CHILDREN → SUBTREE → FOLDED via the
  `closed`-flag patterns; a leaf root toggles; the global cycle walks
  OVERVIEW → CONTENTS → SHOW-ALL; off-fold `z<Space>` falls back to the
  global cycle. (Tests in `lattice-ui-tui::app::folds`.)

## 11. Risks

- **Refactor blast radius.** `recompute_folds()` is called
  from many sites (document edit, foldmethod change,
  document open). Each site must still work after the
  refactor. Mitigation: the trait wraps the existing
  `compute_*_folds` functions unchanged; the dispatch
  shape stays the same; tests stay green.
- **Identity-hash collision across providers.** A syntax
  fold and a hunk fold sharing `(start_line, end_line)`
  could collide on identity if both providers hash the same
  inputs. Mitigation: providers namespace their identity
  hashes (`hash(("hunk", start, end))`,
  `hash(("syntax", node_kind, line_text))`); the
  `ProviderId` salt makes accidental collision essentially
  impossible.
- **Overlay registration leaks.** A subsystem that registers
  an overlay but never deregisters leaves stale folds.
  Mitigation: subsystem lifecycle owns registration —
  `DiffSubsystem::drop_session` is the symmetric point.
  Editor close drains the registry.

## 12. Cross-references

- `lattice-core/src/folding.rs` — `Fold`, `FoldMethod`,
  `ProviderKind`, `ProviderId` (data types only).
- `lattice-host/src/fold_provider.rs` (new) —
  `FoldProvider`, `FoldContext`, `FoldRegistry`.
- `lattice-host/src/folds.rs` — primary provider impls
  wrapping `compute_indent_folds` /
  `compute_markdown_folds` / `compute_syntax_folds`.
- `lattice-host/src/dispatch.rs` — `Editor::recompute_folds`
  drives the registry; LSP fold cache plumbing stays put.
  `do_cycle_fold_at_cursor` / `do_cycle_folds_global` (§6.1)
  live here beside the `za` / `zR` handlers.
- `crates/lattice-ui-tui/src/app/folds.rs` — unchanged for the
  provider model (reads `self.folds` source-agnostically); also
  holds the org-cycle tests (§6.1).
- `docs/user/folding.md` — the user-facing folding guide,
  including the "Org-style cycling" section (§6.1's surface).
- `docs/dev/architecture/diff-system.md` §6.5 — first
  overlay consumer (hunk folds).
- `docs/dev/architecture/multibuffer-views.md` §6.5 — M.7
  and M.8 overlay consumers (excerpt + file boundary).
