# Opening files off the actor

**Status:** design note, not built. Decision pending (§5). Slice:
`LY.4b` in `docs/dev/operations/slice-plans/layout.md`.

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
  fills the buffer with nothing, clears its loading mark and echoes why; a
  layout's file pane records it as its `LeafProblem`, as now.
- **`:e!` on the current buffer** re-reads in place, the buffer marked loading
  meanwhile and its edits refused, so a reload never blocks either.
- **An open of an already-open file** activates it without a read, as now.

## 5. Recommendation and the question

Recommend **(C)** because it protects the UX court (no flash, nothing
stolen) and paramount #1 together. It removes the landing race by
construction, as (B) does (heuristic #1), instead of handling it in every
caller, as (A) must.

For Dhruva: (C), (B) or (A), and whether the grace period should be one
frame or a fixed few milliseconds independent of the display. Once chosen,
this note's §3 becomes the design and the slice plan carves it: the loading
buffer state, the off-actor read and fill, then each caller moved over
(`:e`, pickers and links, layouts, placement), each its own commit.
