# Slice plan: reporting an issue from the editor (RI)

Design: [`docs/dev/architecture/report-issue.md`](../../architecture/report-issue.md).

| Slice | What | Status |
|---|---|---|
| RI.1 | `report-issue-mode`, the draft, `parse_draft`, the `IssueFiler` seam, and filing through the browser: usable on its own, with no `gh` needed | 📝 |
| RI.2 | `Effect::KillBufferIn { buffer }`: a host-applied close of a named buffer, wherever it is shown | 📝 |
| RI.3 | Filing through `gh`, with the browser as fallback only when `gh` certainly filed nothing; the draft closes on success | 📝 |

Ordered so each slice ships something that works. RI.1 is the whole
feature for a user without `gh`. RI.2 is groundwork with no change a
user sees. RI.3 makes `gh` the primary path. Nothing here touches WIT, so
there is no API publish.

## RI.1

- **Mode** `report-issue-mode` (minor, beside `markdown-mode`) in
  `lattice-mode/src/modes/report_issue/`, installed from `editor_boot`
  next to `version::install`. `:report-issue [text]` returns
  `Effect::OpenSyntheticBuffer` seeded with the guidance comment, the
  text, and the environment block (`version_page()`, headings demoted
  two levels).
- **Chords on the mode's layer:** `C-c C-c` and `write_action` (`:w`)
  submit; `C-c C-k` discards. `:report-issue-in-browser` returns
  `Effect::InvokeCommand` naming `action:report-issue-browser`.
- **Pure functions, unit-tested:**
  - `parse_draft`: both title rules, the `#` strip, the 72-character
    cut at a word boundary, the 256-character fallback to a paragraph,
    an edited versus an unchanged guidance comment, a deleted
    `<details>` marker, and the empty-report refusal.
  - The URL builder and percent-encoder: reserved characters, multi-byte
    UTF-8, newlines.
  - The budget split: under budget the body goes in the URL; over it,
    the clipboard plus a paste note.
- **Measure GitHub's new-issue URL ceiling** before fixing the budget:
  `curl -o /dev/null -w '%{http_code}'` at increasing body lengths
  against `issues/new`, logged out, looking for the length where 414
  starts. Record the number and the date in the module doc.
- **The `IssueFiler` seam:** `IssueFilerHandle` registered at install. In
  this slice the real filer is the browser path only.
- **`repository.workspace = true`** in `lattice-mode/Cargo.toml`, and
  `owner/repo` parsed from `CARGO_PKG_REPOSITORY`. A unit test asserts it
  parses to `dhruvasagar/lattice`.
- **Peer-conformance scenarios** (`peer_conformance/report_issue.rs`),
  run by both peers through their real key paths with a recording
  opener:
  - `:report-issue text` seeds the draft;
  - `:w` records the URL with the title and body, and the draft stays
    open;
  - an over-budget body records a clipboard yank plus the short URL;
  - an empty report is refused;
  - a second `:report-issue foo` shows the existing draft and says so;
  - `C-c C-k` discards;
  - `:report-issue-in-browser` outside a draft echoes an error.
- **Docs:** user page `docs/user/report-issue.md` (`:help
  report-issue`), a row in `docs/user/README.md`, a CHANGELOG entry, and
  the `implementation.md` entry moved to 🚧.

## RI.2

- `Effect::KillBufferIn { buffer: BufferId }` in `lattice-grammar`,
  host-applied in `handle_effect`, listed in `effect_completeness.rs`.
  Audit both peers' effect classifiers (`grep -rn KillBufferIn
  crates/lattice-ui-gpui crates/lattice-ui-tui`) in the same commit.
- **Tests (`lattice-host`):**
  - active buffer: behaves exactly as `KillBuffer`, returning to the
    origin;
  - shown in a non-active pane: that pane falls back, focus does not
    move, and the active pane's pixels are untouched;
  - shown in no pane: removed from the registry, `:ls` no longer lists
    it;
  - stale id: no-op, no panic;
  - applied from an inbound bus with no keypress after it.
- Design note only: the effect's doc comment names the async-producer
  case it exists for.

## RI.3

- **The `gh` filer:**
  - argv as a vector, the body on stdin, the host named in `--repo`, the
    `GH_*` and `NO_COLOR` environment;
  - a 60 s deadline enforced by `try_wait` polling inside
    `spawn_blocking`;
  - the URL read from the last `https://` line of stdout.
- **The outcome mapping** (design §4.1 table) as a pure function from
  `FileOutcome` to effects, unit-tested row by row. Only *not installed*
  and *exit 4* fall back to the browser.
- **The in-flight guard:** a second submit while one is running echoes
  `already filing`.
- **Results through `SubsystemBoot::inbound`;** success emits
  `KillBufferIn` for the draft and an `Info` echo with the URL.
- **Peer-conformance scenarios** with a recording filer:
  - success closes the draft and echoes the URL **without another
    keypress** (the test asserts before dispatching anything else, so it
    fails on a missing wake);
  - success while the user is in another buffer leaves that buffer and
    focus untouched;
  - not installed → browser URL recorded;
  - exit 4 → browser plus a `gh auth login` echo;
  - exit 1 → draft kept, stderr line echoed;
  - timeout and exit 0 without a URL → draft kept, warning, no browser;
  - double submit refused.
- **A real-`gh` check by hand,** not in CI: an `#[ignore]` test that
  runs the `gh` filer against a scratch repository named by
  `LATTICE_REPORT_ISSUE_SMOKE_REPO`, so verifying the real path never
  posts to lattice's tracker. Its result goes in the commit message.
- **Docs:** the user page gains the `gh` path and the fallback rules; a
  CHANGELOG entry.
