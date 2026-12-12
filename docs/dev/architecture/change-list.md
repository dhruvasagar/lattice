# Change list

**Status:** ✅ complete. Slice plan:
[`slice-plans/archive/change-list.md`](../operations/slice-plans/archive/change-list.md).

Vim's change list: where each buffer was edited, walked with `g;` (older)
and `g,` (newer), and listed across every buffer by `:history edits`.
Owned by **`change-list-mode`**, a minor mode active on every document.

---

## 1. Goal

Get back to where you were working. The jump list answers "where was I
looking"; the change list answers "where did I change something", which is
the question you have after reading code elsewhere and wanting to return to
the edit you left half-done.

| Surface | Scope | Records |
|---|---|---|
| Jump list (`<C-o>` / `<C-i>`) | Global | Big motions: searches, `gg`, marks, go-to-definition |
| Pane buffer history (`<C-6>` / `<C-7>`) | One pane | Buffer visits |
| **Change list** (`g;` / `g,`) | **One buffer** | **Edits** |
| **`:history edits`** | **Every buffer** | **The same edits, newest first** |

---

## 2. The record lives on the document

`lattice_core::change_list::ChangeList`, a field of `Document`, published on
`DocumentSnapshot` as an `Arc`.

- **One entry per undo unit.** An Insert session, one operator, one batch.
  The document already knows the unit: a change made while an undo group
  holds an entry continues that entry. A change on the newest entry's line
  replaces it too, so ten `x` along a line are one stop. Vim adds a
  `'textwidth'` distance to that rule; a line is the unit a reader
  remembers an edit by, so the distance is left out.
- **Positions move with the text.** Every edit, undo and redo moves every
  entry, at the point that already moves the selections and tracked
  ranges (`Document::transform_for_edit`). Undo and redo add nothing:
  they restore text, they are not new changes.
- **Capped at 100**, vim's size; the oldest entry goes first.
- **A process-wide sequence** on each entry orders changes across
  documents, for the picker.

### Why the document, not the host — and not the jump ring

Every edit reaches the document: the user's keys, operators, `:s`, LSP
formatting, a plugin's batch. A host-side recorder would have to be called
from each of those paths, and a missed one is silent. The document is the
one place that cannot miss.

Tagging edits into the global jump ring (§5.1.1 of the design doc) was
rejected:

- **Edits would break `<C-i>`.** A push while walking back truncates the
  forward half of the ring. Editing after `<C-o>` would make `<C-i>` lose
  its way, which vim never does.
- **Edits would evict jumps.** The ring holds 100 entries for every buffer
  together; a typing session elsewhere would push the jumps you wanted
  out of it.
- **The scope is wrong.** Vim's change list is per buffer.

### Cost

Recording is a `VecDeque` push or a replace. Moving the entries is one
position transform per entry per edit, at most 100. The snapshot shares the
`Arc`, so an edit after a publish copies the list once (at most 1.6 KB).
Benchmarked as `document_edit_p99_us::insert_with_change_list`.

---

## 3. The walk is the mode's

`g;` / `g,` follow vim:

- The first `g;` after a change lands on the newest change, or one older
  if the cursor is already there.
- A count past either end stops at that end. Only a walk that starts at
  the end it is heading for goes nowhere, and says so in the echo area.
- A new change resets the walk to just past the newest entry.

The walk itself is a pure function, `ChangeList::walk`. The index the last
walk landed on is the mode's per-buffer state, keyed by the sequence of the
newest change when it was taken: a newer change means the walk starts over.

The handlers return `Effect::CursorMoveIn`; nothing is added to `Editor`.

---

## 4. Mode surface

`change-list-mode`, a minor mode with `ActivationPolicy::Global` (every
document). It owns:

- the `g;` / `g,` chords and their handlers;
- the `edits-history` picker, declaring the `edits` kind, so `:history edits`
  reaches it with no change to `:history`;
- `:help change-list-mode`.

Turning the mode off removes all of it. The record on the document stays:
it is a few hundred bytes, and a document does not know which modes read it.

### `g;` / `g,` used to walk named marks

§5.1.1 bound `g;` / `g,` to a time-ordered walk over `mX` marks. That walk
was a Lattice invention sitting on vim's change-list keys, and the marks
picker and `'x` already reach every mark. The keys are taken back. The walk
itself stays as `action:walk-mark-history-back` / `-forward`, bound to
nothing: its `AppEffect`s are on the plugin API's WIT surface, and removing
them would break that API for no gain. `mX` still records into the jump
ring, where the `jumps-history` picker (`:history jumps`) shows it.

---

## 5. `:history edits`

Every file buffer's change list, merged newest first by sequence. A row
shows the file, the line and column, and the line's text. `<CR>` jumps
there. Buffers with no file (`*messages*`, logs, generated views) are left
out: their changes are a subsystem's, not yours.

The rows come from snapshots the source loads when the picker opens, so
nothing is collected while you type.
