# Slice plan: reporting an issue from the editor (RI)

Design: [`docs/dev/architecture/report-issue.md`](../../architecture/report-issue.md).

| Slice | What | Status |
|---|---|---|
| RI.1 | `report-issue-mode`, the draft as a `Compose` form, `parse_draft`, the `IssueFiler` seam, and filing through the browser: usable on its own, with no `gh` needed | 📝 |
| RI.2 | `Effect::KillBufferIn` | ❌ absorbed into form-mode before it was built: closing a form when an async submit lands is `FormSettled`, part of every form's lifecycle |
| RI.3 | Filing through `gh`, with the browser as fallback only when `gh` certainly filed nothing; `Pending`, then `FormSettled` closes the draft on success | 📝 |

**Depends on FM.1** ([`form-mode.md`](form-mode.md)), which supplies the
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
- **Docs:** user page `docs/user/report-issue.md` (`:help
  report-issue`), a row in `docs/user/README.md`, a CHANGELOG entry, and
  the `implementation.md` entry moved to 🚧.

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
