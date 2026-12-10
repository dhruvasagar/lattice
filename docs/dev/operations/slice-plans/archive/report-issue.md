# Slice plan: reporting an issue from the editor (RI)

Design: [`docs/dev/architecture/report-issue.md`](../../../architecture/report-issue.md).

| Slice | What | Status |
|---|---|---|
| RI.1 | `report-issue-mode`, the draft as a `Compose` form, `parse_draft`, and filing through the browser: usable on its own, with no `gh` needed | ✅ |
| RI.2 | `Effect::KillBufferIn` | ❌ absorbed into form-mode before it was built: closing a form when an async submit lands is `FormSettled`, part of every form's lifecycle |
| RI.3 | The `IssueFiler` seam and filing through `gh`, with the browser as fallback only when `gh` certainly filed nothing; `Pending`, then `FormSettled` closes the draft on success | ✅ |

**Depends on FM.1** ([`form-mode.md`](../form-mode.md)), which supplies the
lifecycle the draft declares. Ordered so each slice ships something that
works: RI.1 is the whole feature for a user without `gh`, and RI.3 makes
`gh` the primary path. Nothing here touches WIT.

## RI.1

- **Mode** `report-issue-mode` (minor, beside `markdown-mode`) in
  `lattice-mode/src/modes/report_issue/`, installed from `editor_boot`
  next to `version::install`. `:report-issue [text]` returns
  `Effect::OpenSyntheticBuffer` seeded with the guidance comment, the
  text, and the environment block (`version_page()`, headings demoted
  two levels).
- **The form declaration:** `form()` returns `Compose` with
  `action:report-issue-submit` and no discard body. The browser path
  reports `Kept`, so the draft stays open. `:report-issue-in-browser`
  returns `Effect::InvokeCommand` naming `action:report-issue-browser`.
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
  - an empty report is refused (`Kept`), including through `:wq`;
  - a second `:report-issue foo` shows the existing draft and says so;
  - the draft is covered by form-mode's registry-generated conformance
    test, with no lifecycle test of its own;
  - `:report-issue-in-browser` outside a draft echoes an error;
  - `C-c C-c` inside a markdown table in the draft realigns it, and
    outside the table submits (form-mode design §5; the draft is the
    first native markdown form).
- **Docs:** user page `docs/user/report-issue-mode.md` (`:help
  report-issue-mode`), a row in `docs/user/README.md`, a CHANGELOG entry, and
  the `implementation.md` entry moved to 🚧.

**As built (2026-12-09):**

- **`IssueFiler` moved to RI.3.** With the browser as the only filer, the
  seam would have had one implementation and no caller that swaps it: the
  browser path is already `Effect::OpenExternalUri`, recorded through the
  host's `ExternalOpener` in tests. It lands with `gh`, its first real
  second implementation.
- **`:report-issue` hands over to a mode action.** Ex-commands get no
  services, and telling a fresh draft from one already open needs the
  buffer store, so `:report-issue [text]` returns `InvokeCommand` naming
  `action:report-issue-open`, as `:report-issue-in-browser` does for its
  action.
- **The ceiling,** measured 2026-12-09 against a public repository's
  `issues/new`, logged out: 6,855 bytes load, 6,955 answer 500, then
  dropped connections, then 414 from about 8,250. Budget: 6,000 bytes of
  encoded URL (`browser::URL_BUDGET`).
- **The user page** is `report-issue-mode.md`, named for the mode as its
  siblings are (`version-mode`, `form-mode`).
- **The guidance comment names the repository** from
  `CARGO_PKG_REPOSITORY`, so a fork's draft names the fork.
- **The opening comment is dropped edited or not** (design updated). The
  design kept an edited copy, which the title rule then made the title.
- **A link nothing can open is said.** The host's `OpenExternalUri` arm
  discarded the opener's answer, so a headless session was told the page
  had opened. It now warns on the echo line, for every caller, and the
  draft orders its own echo first so the warning has the last word.
- **Scenarios:** the seven listed above, plus the opener failing, in
  `lattice-host/src/peer_conformance/report_issue.rs`, run by both peers.
  The form lifecycle itself is form-mode's, covered by its own suites.

## RI.2

Dropped (❌). Its `Effect::KillBufferIn` became `form-mode`'s
`FormSettled` and close-by-id (FM.1), because closing a form when an
async submit lands is every form's lifecycle, not this feature's.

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
- **The submit reports `Pending`** when `gh` starts. `form-mode`'s
  in-flight guard refuses a second submit.
- **Results through `SubsystemBoot::inbound`:** success emits
  `FormSettled { draft, Submitted }` and an `Info` echo with the URL;
  every "draft kept" row settles as `Kept`.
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
  - `:wq` while filing: closes on success, keeps the draft on failure.
- **A real-`gh` check by hand,** not in CI: an `#[ignore]` test that
  runs the `gh` filer against a scratch repository named by
  `LATTICE_REPORT_ISSUE_SMOKE_REPO`, so verifying the real path never
  posts to lattice's tracker. Its result goes in the commit message.
- **Docs:** the user page gains the `gh` path and the fallback rules; a
  CHANGELOG entry.

**As built (2026-12-09):**

- **The service is a slot, `IssueFilerHandle = Arc<IssueFilerSlot>`,**
  holding the filer behind a mutex, not `Arc<dyn IssueFiler>` as the design
  first said. The service registry is fixed once the editor runs, and the
  peer-conformance `boot` must put a "not installed" filer in `gh`'s place
  for every scenario, so a draft written in a test can never file a real
  issue; the slot is what makes the swap possible after boot. Closures
  implement `IssueFiler`, so a scenario's filer is a closure.
- **The success settle is `FormOutcome::Done`;** the design's `Submitted`
  was a placeholder name from before form-mode settled its vocabulary.
- **The process path is tested without `gh`:** `GhFiler` takes the program
  and the deadline, and Unix unit tests run it against shell scripts that
  print a URL, exit 4, fail with stderr, print nothing, or sleep past a
  200 ms deadline. The argument test passes a title of `Crash; rm -rf
  $HOME` and checks it arrives as one uninterpreted argument.
- **From review:** a filer that panics settles as a failure
  (`file_guarded`), since the form would otherwise stay pending for good;
  `gh`'s output is collected over a channel for two seconds after it
  exits or is stopped, as a grandchild holding a pipe pinned the blocking
  thread and kept `TimedOut` from ever landing; the stdin writer is not
  joined, for the same reason; a draft discarded while filing gets no
  browser fallback; the failure echo says to check before filing again;
  `GH_DEBUG` is not passed on; the fake-`gh` tests serialise behind a lock
  (writing an executable while another test forks makes exec fail with
  "text file busy").
- **The real-`gh` check** (`real_gh_files_an_issue`, `#[ignore]`, needs
  `LATTICE_REPORT_ISSUE_SMOKE_REPO`) was **not run**: it posts a real issue,
  so it waits for a scratch repository to be named.
- **Scenarios:** the seven listed above, plus a draft discarded while
  filing (with a second `:w` refused), as seven functions (failure and
  timeout share one), plus the RI.1 set adapted: `:w` without `gh` now
  lands asynchronously, and the budget and opener-failure scenarios use
  `:report-issue-in-browser`.
