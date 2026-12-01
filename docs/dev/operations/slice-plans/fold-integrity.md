# Fold integrity (FI series)

Design: [`fold-architecture.md`](../../architecture/fold-architecture.md)
(§4 how folds are worked out, §5 how they combine and keep their
open/closed state).

Folds must stay on their own lines and stay open or closed as the user
left them through any edit, and working them out must not slow typing.
Two bugs reproduced in 0.10.8 on a 25-line Rust file (`zM`, `ggO`,
Escape) show they did not:

- with server folds, every fold reopened;
- with `foldmethod=syntax`, the folds stayed closed on the wrong lines,
  and stayed wrong.

Folds are still worked out on the editor thread, which is an agreed
exception to "move slow work off the thread first", and only a
provisional one. A background job and a delay after typing were left out
of this series for now: the syntax worker and the server already run
off-thread and already wake the editor, so the work can be tied to their
results and made cheaper first. FI.1 to FI.3 are needed wherever the
search runs. FI.4 makes it cheaper wherever it runs.

**FI.5 decides whether the exception stands.** The test is paramount goal
1's ceiling: a key pressed while folds are being worked out, or while a
key is held, must still reach the screen within one 120 Hz frame
(8.3 ms), in every file size measured. If folds are why it does not, the
exception fails. The proposal is then to run the syntax fold search on
the existing syntax worker, so that it lands with the parse and a newer
edit supersedes it. That is a new design choice, to be confirmed before
it is built. FI.2 rebuilds when a result lands rather than on the key, so
it does not depend on which thread ran the search.

| Slice | What | Status |
|---|---|---|
| **FI.1** | One `foldingRange` request per text. A request given up, or never sent, is not an answer | ✅ |
| **FI.2** | Folds move with the text on the edit itself. They are worked out again when the parse or the server's answer for that text lands, without a keypress | ✅ |
| **FI.3** | Open/closed state is matched through a lookup, by one helper for the active and inactive paths. Lands before FI.2, which gives server folds identities that repeat | ✅ |
| **FI.3b** | `foldlevel` no longer compares every pair of folds | ✅ |
| **FI.4** | The syntax fold search skips nodes that fit on one line. Kept only if the gain in Lattice is worth it | 📝 |
| **FI.5** | Release builds before and after: typical and p99 times, held keys, Enter, peak memory. Reported before any release | 📝 |

## FI.1 server requests

The pump cancelled and resent its request on every tick, and the
cancelled task wrote an empty entry. Tests (`peer_conformance/folds.rs`,
so both renderers run them): `a_text_change_asks_the_server_for_folds_once`
fails when a request for the same text is replaced, and
`typing_ahead_of_the_server_keeps_its_folds` fails when a cancelled one
is recorded. `a_server_that_attaches_late_still_gives_its_folds` fails
when "no server yet" is.

**Ships with FI.2, not alone.** Recording "no folds" for a file with no
server also caused one more rebuild a tick after each edit, which could
land after the parse and correct folds worked out from the old tree.
Nothing replaces that until FI.2 rebuilds on the parse itself.

## FI.2 folds follow edits

Design: `fold-architecture.md` §4.3. Unit tests in `folds.rs` cover each
rule for moving a fold, and undo. Scenarios on both renderers:

- `closed_syntax_folds_follow_their_text` and
  `closed_server_folds_follow_their_text`: eleven edits (open a line
  above and below, Enter, paste, a counted paste, delete, delete across a
  fold, undo, redo). Each checks the lines and that every fold is still
  closed, on the edit and again after the result, with no key between.
- `a_typed_block_folds_open_once_parsed`: a new block folds with no
  further key, open even at `foldlevel=0`.

Each of these parts was turned off on its own, and at least one scenario
failed each time: moving folds, rebuilding on the tick, keeping folds
while waiting, and keeping the cause.

A `zf` fold left with one line is dropped, because the rest of the fold
code expects folds to span at least two.

## FI.3 matching

`folds::carry_closed_state` replaces two copies of a scan of every
previous fold for each new one. It also fixes blocks with the same first
line taking each other's state. Unit tests cover each step, and 20,000
folds that share one identity.

In a separate program, matching `dispatch.rs`'s 10,309 folds took 11 to
13 ms after a letter and 26 to 27 ms after Enter. A lookup took 0.2 to
0.4 ms. The `carry_closed_state` benchmark covers the shipped code.

## FI.3b fold levels

Found while designing FI.2. At the default `foldlevel`, 99, working out
how deeply each fold is nested was meant to be skipped, since no fold is
that deep. The check compares 99 with the number of folds, so any file
with a hundred folds or more ran it, comparing every pair. Each server
reply rebuilds as `Populate`, which runs it even when no fold is new.

In a separate program, 12,985 folds (`dispatch.rs`, from the server) took
about 60 ms and take 0.5 ms; 4,000 took 5.6 ms and take 0.09 ms.
`fold_levels_match_their_definition` checks random nested, overlapping
and repeated folds against the definition.

## Not in this series

- **Media refresh copying the buffer.** It costs time only above about
  10,000 lines with a media plugin. The fix tried for it cost more
  memory than that gain was worth.
