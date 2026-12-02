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
edit supersedes it. It did not stand, and that is FI.6, agreed to follow
FI.7 and a new measurement. FI.2 rebuilds when a result lands rather than on the key, so
it does not depend on which thread ran the search.

| Slice | What | Status |
|---|---|---|
| **FI.1** | One `foldingRange` request per text. A request given up, or never sent, is not an answer | ✅ |
| **FI.2** | Folds move with the text on the edit itself. They are worked out again when the parse or the server's answer for that text lands, without a keypress | ✅ |
| **FI.3** | Open/closed state is matched through a lookup, by one helper for the active and inactive paths. Lands before FI.2, which gives server folds identities that repeat | ✅ |
| **FI.3b** | `foldlevel` no longer compares every pair of folds | ✅ |
| **FI.4** | The syntax fold search skips nodes that fit on one line. Kept, because the gain in Lattice is large | ✅ |
| **FI.5** | Release builds before and after: typical and p99 times, held keys, Enter, peak memory. Reported before any release | ✅ |
| **FI.7** | Semantic tokens, inlay hints, pull diagnostics and code lenses send one request per text, and a server's refresh during one asks once more after it. FI.1 to FI.4 made the editor ask far more often, so they do not ship without it | ✅ |
| **FI.6** | The syntax fold search runs on the syntax worker, after the parse is published, and a newer edit stops it. FI.5 is repeated after it | 🚧 |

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

## FI.4 search

Design: `fold-architecture.md` §4.4. `folds_found_by_kind_are_those_the_query_finds`
runs both searches on code in each bundled language, and on that code cut
off, or with a character removed, at every point. Making the walk skip
two-line nodes too fails it. The registry tests cover which query shapes
are read as plain lists, and that every bundled language's query is one.

Measured in Lattice before it was committed: release builds of `5f56ba6f`
with and without it, same compiler and settings, one run each. A second
key was pressed 1 to 150 ms after the first, with syntax folds and no
server. Times are from the key to the screen:

| Lines | Over 8.3 ms: without, with | p95: without, with |
|---|---|---|
| 8,412 | 14 of 90, 0 of 90 | 12.2 ms, 4.4 ms |
| 20,000 | 29 of 90, 4 of 90 | 23.7 ms, 7.9 ms |
| 63,526 | 66 of 90, 33 of 90 | 77.8 ms, 25.8 ms |

It does not bring the two largest files under a frame. That is FI.5's
question.

## FI.5 measurements

Release builds of `ea2c52d0` (before) and `856da6ee` (FI.1 to FI.4), same
compiler and settings, one run each, driven through a terminal. Times are
from the key to the screen. Typical single key:

| Lines | No server | With `rust-analyzer` |
|---|---|---|
| 1,204 | 5.0 → 2.7 ms | not measured |
| 4,578 | 12.4 → 2.2 ms | crashed → 2.4 ms |
| 8,412 | 23.6 → 2.6 ms | 19.2 → 3.6 ms |
| 20,000 | 50.9 → 3.7 ms | 32.2 → 4.7 ms |
| 63,526 | 239.5 → 4.6 ms | 124.4 → 6.7 ms |

The crash was the multi-byte overlay cut, fixed separately. Slowest key
after FI.4, with how many of the run were over 8.3 ms:

| File | Server | Held | During a rebuild | Enter |
|---|---|---|---|---|
| up to 8,412 lines | none | pass | pass | pass |
| 20,000 lines | none | 12.1 ms (1 of 135) | 10.8 ms (5 of 90) | pass |
| 63,526 lines | none | pass | 56.4 ms (30 of 90) | 38.0 ms (9 of 30) |
| 8,412 lines | `rust-analyzer` | pass | pass | 12.3 ms (4 of 30) |
| 20,000 lines | `rust-analyzer` | 10.6 ms (3 of 135) | 13.1 ms (13 of 90) | 14.6 ms (24 of 30) |
| 63,526 lines | `rust-analyzer` | not measured | 24.3 ms (63 of 90) | 23.3 ms (30 of 30) |

**The exception fails** without a server above 8,412 lines: the search
takes 18 ms a parse on the largest file. That is FI.6. With a server the
search does not run, and the slow keys came instead with three times as
many requests as before (FI.7): 45 edits on the largest file sent 289
`semanticTokens` requests, against 100 before.

## FI.7 one request per text

Design: `lsp-architecture.md` §12, *One request per text*. The fold
request's single flight from FI.1 became `lsp_request::PendingLspRequest`,
shared by the four features that still cancelled and resent on every tick.
Two older bugs were found by its tests: inlay hints were asked for on every
tick in any file shorter than the window, and a code-lens request given up
recorded "no lenses".

Tests (`peer_conformance/lsp_requests.rs`, both renderers; unit tests in
`lsp_request.rs`). Each was checked by putting one bug back at a time:
resending on every tick, cancelling on a refresh, no retry, waking before
the request is marked ended, no wake on a refresh, a cancelled code-lens
request recorded as empty, `<C-l>` keeping the delta in flight, an
unclamped hint viewport, a missing diagnostics or code-lens refresh mark,
and a hint request kept after scrolling past it.

**Measured** (release builds, `rust-analyzer`, 45 edits to `dispatch.rs`):
`semanticTokens` requests 289 → 46 and replies 687 MB → 107 MB; inlay
hints 288 → 46, pull diagnostics 275 → 46, code lens 198 → 46; LSP thread
CPU 28.3 s → 5.3 s; time until the server is quiet 39.7 s → 11.6 s. On a
20,000-line file with a server, Enter over 8 ms fell from 24 of 30 to 1.

**Memory.** On the 20,000-line file with a server, FI.7 shows 100–170 MB
more peak than FI.4 with glibc's default allocator. It is not data FI.7
keeps: with `MALLOC_ARENA_MAX=2` both builds peak at about 190 MB and end
at about 100 MB, against 320–470 MB peak by default. FI.7 lets more
replies finish and be decoded on the LSP runtime's threads, and glibc
keeps freed memory in a pool per thread.

| 20,000 lines, server, N=30 | peak MB | end MB | `during` over 8 ms | Enter over 8 ms |
|---|---|---|---|---|
| glibc default | 467–475 | 366–371 | 4–5 / 90 | 1 / 30 |
| glibc, two pools | 185–190 | 95–100 | about the same | about the same |
| mimalloc | 464–472 | 302–317 | 11–13 / 90 | 5–10 / 30 |

Without a server, mimalloc peaked higher (199 MB against 134 MB at
20,000 lines; 288 against 276 at 63,000), so it was not taken. Two runs
with two pools in the last comparison failed with the intermittent
"never went quiet", which also happens with FI.4. Limiting glibc's pools
(one `mallopt` call, an `unsafe` exception) was declined on 2026-12-02:
the allocator stays as it is.

## FI.6 search on the syntax worker

Design: `fold-architecture.md` §4.4, *Where it runs*. The search moved to
`lattice_syntax::folds`; the worker runs it after publishing each parse
and publishes `TreeFolds`, which the editor reads as the `Tree` input
through `FoldContext::tree_folds`. A newer reparse request stops it.

Tests: `lattice-syntax` `handle.rs` (folds follow each parse and wake the
editor, a search overtaken by an edit publishes nothing, a failed search
keeps the folds, code-block lines without folds) and `folds.rs` (both
searches give up for a newer edit). The shared fold scenarios now wait
for a real wake (`settle_woken`) where they say "with no key". Each was
checked by putting one bug back at a time: no check for a newer edit, no
final check, no search after a parse, no wake after a search, turning
folds on asking for nothing, a failure clearing the folds, the walk
never checking, folds from older text taken as current, and folds never
asked for. A missing wake after a search is caught by the worker's test
only: in the scenarios' small files the search ends before the parse's
own tick runs.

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

- **`documentLink` and `documentColor`** still replace their request on
  every tick.
- **A server that attaches late** is not asked for code lenses or pull
  diagnostics until the text changes; only semantic tokens and inlay
  hints are marked to ask again.

- **Media refresh copying the buffer.** It costs time only above about
  10,000 lines with a media plugin. The fix tried for it cost more
  memory than that gain was worth.
