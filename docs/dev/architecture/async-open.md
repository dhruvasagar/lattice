# Opening files off the actor

**Status:** ✅ built: option (C), decided 2026-12-25, with the grace period as
a bounded wait (§6). Slices `LY.4b.1`–`LY.4b.6` in
`docs/dev/operations/slice-plans/layout.md`.

## 1. The problem

Every open that shows a file in a pane reads it on the editor actor.
`Document::open` does a `read_to_string` (`lattice-core/src/document.rs`),
called through `do_edit_seeded` → `open_fresh_into_active_slot`, and after it,
still on the actor: the rope is built, the language detected and, for a file
up to 128 KiB, parsed synchronously; the document actor is spawned, the
buffer registered, the pane switched, `DocumentOpened` published (which
copies the whole text once more). `:e`, a picker's accept, a link, a layout's
`file` pane (`layout.rs` `show_file`) and a placement-chosen open
(`placement.rs` `place_unopened_file`) all take this path, and so will
session restore.

On a warm cache and a small file this is well under a frame. It is not on
the two cases paramount goal #1 is about: a cold read on a slow disk (tens
to hundreds of milliseconds on the WSL vhdx this project is developed on),
and a large file (100 MB builds its rope in 55–74 ms before it is read).
Neither blocks a typed glyph today only because nobody types during an open;
a layout with four file panes reads four files back to back, and a keystroke
queued behind them waits for all four.

## 2. What must stay true

- **No flicker** (UX, the higher court). A pane must not flash empty for a
  frame and then fill. An open that finishes within a frame looks exactly as
  it does today.
- **Nothing lands where the user has moved on.** The result arrives later;
  by then the pane may show another buffer, may be closed, or its tab may be
  gone. A result never replaces what the user chose since.
- **Callers that act on the opened buffer in the same step keep working**:
  `jump_to_lsp_location` positions the cursor after the open, diffsplit reads
  the pane's buffer id straight after, a layout installs its command panes
  after its file panes. Each of these, today, assumes the open completed.
- **Edit-applying opens stay synchronous.** `open_hidden_for_edit` (a
  workspace edit) and `resolve_path_to_buffer_creating` (`WriteToFile`) need
  the text to apply an edit to it in the same step. They show nothing, are
  rare, and are out of scope.

## 3. Options

### (A) Keep the pane as it is until the read lands, then land by pane id

The open starts the read with `spawn_blocking` and returns. The pane keeps
its buffer. The result returns through the inbound seam carrying the
`PaneId` (process-monotonic, never reused) and installs the buffer there,
if the pane still exists and still shows what it showed when the open
started; otherwise the buffer is registered (listed, so `:ls` / `:b` find
it) and not shown.

> **UX:** no flash, and the user's later choice wins. But a slow open shows
> nothing at all until it lands: `:e big.log` looks ignored for a second, and
> pressing it again starts a second read.
> **Paramount goals:** protects #1 (the actor never reads) and #4; sacrifices
> nothing structural.
> **Heuristic #1:** a real fit for the race, but every caller that acts on the
> opened buffer needs a continuation, since the buffer does not exist when
> the open returns. That is the largest rewrite of the three.
> **Heuristic #3:** (C) below combines (A)'s no-flash with (B)'s
> buffer-exists-now.
> **Heuristic #6:** host-only, no crate.
> **Mode ownership:** untouched; this is host substrate.

### (B) A buffer that loads: the result lands in a buffer, not a pane

The open creates the buffer at once, with its path and name, empty and
read-only, and marked loading (its headerline says so, as an async buffer's
status does). It shows it in the pane as today, and returns. The read fills
**that buffer** in place when it lands, wherever it is shown, or nowhere:
the same `BufferId` throughout. There is no landing race, because nothing
lands in a pane: the user who switched away left the loading buffer, and it
fills where it is (hidden or listed). A caller acting on the buffer gets its
id now; a cursor position asked for (`+N`, an LSP location) is held by the
buffer and applied when its text arrives, in each pane still showing it whose
cursor has not moved. `DocumentOpened`, the language, the parse and the LSP
`didOpen` happen at fill time, since they are about the text.

> **UX:** the pane changes at once, and the buffer exists for `:ls`, `:bd`,
> switching back. But a fast open flashes the empty loading buffer for a
> frame before its text, the flicker §2 forbids, on nearly every open.
> **Paramount goals:** protects #1 and #4, and #3's "everything is a buffer":
> loading is a buffer state any kind can have, not a pane special case.
> **Heuristic #1:** the cleaner model: one buffer id from the start removes
> the race instead of handling it.
> **Heuristic #6:** host plus a buffer flag in core; no crate.
> **Mode ownership:** a major activating on a loading buffer must not read
> its text until it fills; majors that present a file (image, PDF) already
> work this way, filling later, so the precedent exists.

### (C) A buffer that loads, shown only if it is slow

(B), with the pane switch held back: the buffer is created and the read
started at once, and the pane switches to it when the text lands or when a
grace period passes, whichever is first. The grace period is one frame at
the display's rate (8 ms at 120 Hz). An open that lands within it switches
once, straight to the text, as today: no flash. A slow one shows the loading
buffer after a frame, then fills in place. The actor is free during the
grace period; a key pressed in it applies to the pane as it was, and a pane
whose buffer the user changed meanwhile is not switched (the open's buffer
stays listed).

> **UX:** the best of the three. Fast opens look exactly as now, slow ones
> answer within a frame, and no open steals a pane the user moved.
> **Paramount goals:** protects #1, #4 and #3, as (B).
> **Heuristic #1:** (B)'s model plus one timer; the timer is the price of
> "no flash", which UX makes non-negotiable.
> **Heuristic #6:** host plus core, no crate.
> **Mode ownership:** as (B).

## 4. Shared decisions, whichever option

- **The read runs on `spawn_blocking`**, never a `tokio::spawn` on the
  actor's current-thread runtime, and returns through `SubsystemBoot::inbound`
  so the fill wakes the editor without a keypress (the inbound primitive;
  a bare tick callback would wait for the next key).
- **The rope is built off the actor too**, in the same blocking task: for a
  large file it costs more than the read.
- **The synchronous parse cap stays** (128 KiB), at fill time. Moving the
  parse is the incremental-highlight work's business, not this.
- **A read that fails** (permissions, a directory raced in, invalid UTF-8)
  echoes why and leaves the buffer read-only (§6). A layout's file pane
  records an immediate failure as its `LeafProblem`, as now.
- **`:e!` on the current buffer** re-reads in place, the buffer marked loading
  meanwhile and its edits refused, so a reload never blocks either.
- **An open of an already-open file** activates it without a read, as now.

## 5. Recommendation and the question

Recommend **(C)** because it protects the UX court (no flash, nothing
stolen) and paramount #1 together. It removes the landing race by
construction, as (B) does (heuristic #1), instead of handling it in every
caller, as (A) must.

Dhruva chose (C) on 2026-12-25.

## 6. The design as built

**The grace period is a bounded wait, not a timer.** The read starts on a
blocking thread and the actor waits for it, for at most 8 ms. That is one
frame at 120 Hz and less than one at 60 Hz, so it is a fixed number rather
than the display's rate: the TUI has no display rate to read. An open whose
read lands in time finishes exactly as it does today, on the same code path,
with the document built off the actor. One that does not shows a loading
buffer and returns.

Waiting rather than returning at once and switching the pane later changes
one property §3 claimed for (C), that the actor is free during the grace
period, and buys three things:

- **Typeahead goes where it was meant.** A `j` typed straight after
  `:e foo<CR>` is meant for `foo`, as it is in vim. With a free actor it
  would move the cursor in the buffer the user just left.
- **Every caller keeps its contract.** When `do_edit` returns, the pane shows
  the buffer, filled or loading, so a caller reading the pane's buffer or
  landing a cursor needs no continuation.
- **The block is the one the open already had.** The synchronous parse is
  capped to fit a frame for the same reason (`SYNC_PARSE_MAX_BYTES`); this
  caps the read the same way, where today it is unbounded.

A layout reads all its files at once, under one shared deadline, so four
file panes wait one grace period, not four.

**A loading buffer** is a document buffer with its path, empty, and:

- read-only, by both declarations a read-only buffer needs: `ReadOnly` and
  `read-only-mode`;
- *unread*: it does not hold its file's text, and everything that would put
  the empty text in the file's place refuses it. Any write is refused, to
  its own path or another (`:w %` would truncate the file as surely as
  `:w`), and so is a save from elsewhere (`:wa`, a workspace edit's save).
  A language server's workspace edit skips the file and says so: its edits
  are positioned in text the buffer does not have, so landed they would be
  lost to the read, and saved they would replace the file;
- a headerline that says it is loading, as an async buffer's status does;
- no major mode until its text arrives. A major reads the text it activates
  on (folds, presentation, the language server's `didOpen`), and empty text
  is not the file.

Opening it again finds it by its path, as any open buffer is found. Opening
or reloading it while it is the buffer shown reads nothing more: the read in
flight is the newest the file can be, and a second read would wait behind
the first on the same slow file.

**The fill** swaps the read document into the buffer's actor whole
(`Document::fill`). The buffer keeps its id, and its versions move forward
so no cache keyed by version mistakes the text for the empty one. The work
that is about the text then runs as an immediate open would: the language,
the parse, the on-disk fingerprint, the major and its minors, then
`DocumentOpened`. The major is activated by the buffer's id, whether or
not the buffer is shown when its read lands: a pane focused elsewhere, or
the command line open, would otherwise leave it with no major until it was
next opened by name. The fill is also published as a `DocumentChanged`
that inserts the whole text, so what follows the buffer's text (a diff
against it, an excerpt of it) sees the file rather than the empty text it
saw. A cursor position asked for while it loaded (`+N`, a jump
to a language server's location) is held and applied in each pane still
showing the buffer whose cursor has not moved. The fill comes back through a
channel whose sender wakes the editor, so it reaches the screen without a
keypress.

**A failed read** echoes why, as an immediate failure does. The buffer
stays read-only, and its headerline says it could not be read. Closing it
instead would mean choosing another buffer for every pane that shows it,
which `:bd`'s rules (the only buffer, the pane it is in) do not fit. Making
it writable would leave an empty buffer whose first `:w` overwrites a file
that could not be read. `:bd` closes it as it closes any other buffer. It
stays unread, so it gets no major when shown again. A file that turns out
not to be text is such a failure; an open that knew so within its grace
returns `NotText` as before, which is what lets `gf` hand the file to the
system's opener, but one that learns it later can only say so in the
buffer.

**A reload** (`:e!`, and autoread's reload of a clean buffer) reads the
file again into the buffer it is in, through the same read and the same
fill. The buffer keeps its id, its modes and its cursor, clamped to the file
if it shrank. While the read is out the buffer shows the text it had,
read-only, with a headerline that says it is being read again: an edit made
then would be lost to the fill. The fill is announced as a `DocumentChanged`
that replaces the earlier text with the file's, and a language server that
has the file open is told its text changed; nothing is opened a second time.
A re-read that fails leaves the earlier text, which is still the file as
last read, and the buffer writable again. A buffer whose first read failed
has no such text, so reading it again is an open: it stays read-only if
this read fails too. A jump into a buffer being read again lands at once,
in the text it has, and the fill clamps it. Autoread waits for the read,
and a change it saw meanwhile is weighed against what was read. A file a major presents (an image,
a PDF) is read its own way, so it still reopens into a fresh buffer.

**What stays on the actor:** the `stat` that tells a directory from a file,
and, at fill time, the synchronous parse of a file up to 128 KiB and the two
events that carry the whole text, `DocumentChanged` and `DocumentOpened`,
which the bus clones once per subscriber. The copy of the text those take
and the fingerprint's hash are the reader's: it works them out beside the
read, and the fill and an open that lands in time both use them. At 8 MiB
the fill is about 9 ms on the actor (`benchmarks.md`); an `Arc<str>` text
in the two events is what would take it lower.

**Tests** cannot have their opens fall into the slow path by accident, or
every test that opens a file and reads it at once becomes subject to the
scheduler. The test-only `deterministic-open` feature makes the grace
unbounded; the slow path is tested by setting it to zero, which makes it
deterministic too.
