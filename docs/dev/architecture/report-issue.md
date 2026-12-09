# Reporting an issue from the editor (`:report-issue`)

**Status:** 📝 designed 2026-12-09, not started. Slice plan:
[`slice-plans/report-issue.md`](../operations/slice-plans/report-issue.md).
User page, when it lands: `docs/user/report-issue.md` (`:help report-issue`).

`:report-issue` opens a draft, and writing the draft files it as a GitHub
issue on lattice's repository. The draft already carries the `:version`
page, so a report arrives with the build, renderer, OS and paths it was
written on. Filing goes through the GitHub CLI (`gh`) when it is installed
and logged in, and through a pre-filled new-issue page in the browser when
it is not. Lattice links no GitHub library and never holds a credential.

---

## 1. Where it lives, and why

One minor, **`report-issue-mode`**, in
`lattice-mode/src/modes/report_issue/`, beside `version-mode`. It owns the
whole surface: `:report-issue`, `:report-issue-in-browser`, the draft
buffer's production, the submit and abort chords and their handler
bodies, the filer, and what each outcome does.

- **Beside `version-mode`, because the environment block is its page.**
  `version-mode` exists to describe the build for a bug report
  (`VersionReport`, handed over by the binary before boot), and
  `version_page()` is what the draft embeds. A report issued from the
  editor and the page describing the editor are one domain.
- **Not a new crate** (heuristic #6). The dependency surface is
  `std::process` and effects that already exist. There is no boundary to
  enforce structurally.
- **Not `lattice-host`.** The mode-ownership acid test holds: the feature
  adds no `Editor::` method and no `Action` variant. Its single host
  addition is a generic effect, `Effect::KillBufferIn` (§6), which any
  async producer can use.
- **Not a core plugin.** The environment block is held natively. A plugin
  would need it exposed over WIT, which means an API publish for one
  feature, and it would need a process-spawn capability granted only to
  run `gh`. Decided native, 2026-12-09.

## 2. The draft

`*report-issue*`, major `markdown-mode`, with `report-issue-mode` active
beside it (the `version-mode` shape):

```markdown
<!-- Describe the problem. A first line followed by a blank line is the
     title; otherwise one is made from your first sentence. Everything
     below is posted publicly to github.com/dhruvasagar/lattice.
     :w files it, :q! discards it. -->

Folding an empty org heading crashes the editor

Open a file with `* ` on its own line, press `za`.

<details><summary>Environment (<code>:version</code>)</summary>

### Lattice 0.10.11

#### Build
- **Version:** 0.10.11
…
</details>
```

- **Seed.** A guidance comment, then the text given to
  `:report-issue <text>` (if any), then the environment block. The block
  is `version_page()` with its headings demoted two levels, so the
  issue's own headings stay on top. The caret starts on the first line
  after the comment, in Normal mode, as a vim commit buffer does.
- **One draft at a time.** A second `:report-issue` shows the existing
  draft without re-seeding it (`Effect::OpenSyntheticBuffer` already
  behaves this way). If the second call carries text, an echo says the
  text was not added, rather than dropping it silently.
- **Chords.** `:w` and `C-c C-c` file the draft. `:w` is claimed through
  `Mode::write_action`, so nothing touches the disk. `C-c C-k` and `:q!`
  discard it. Both chords are on the mode's own keymap layer, and are the
  same pair the magit commit buffer and capture drafts use.
- **Convention.** Emacs's `report-emacs-bug` also composes in a buffer
  with the environment pre-filled. VS Code's issue reporter posts
  directly when signed in and falls back to a pre-filled browser page
  (§4.2 borrows its clipboard step). Zed opens a pre-filled browser page
  only. Vim, Neovim and Helix offer an environment dump to paste
  (`:version`, `:checkhealth`, `hx --health`), which lattice already has.

## 3. Reading the draft

`parse_draft(text) -> Result<Draft, DraftError>` is a pure function,
tested without an editor.

- **The guidance comment** is dropped when it is byte-for-byte the seeded
  one. An edited copy is sent as written; GitHub does not render HTML
  comments.
- **Report and environment.** Everything above the `<details>` marker
  line is the report. The marker and everything below it are sent
  unchanged after it. If the marker has been deleted, the whole text is
  the report.
- **Title.** Taken from the report:

  | The report | Title | Body |
  |---|---|---|
  | Its first non-blank line is followed by a blank line, or it is the only line | That line, with a leading `#`-heading marker stripped | The rest of the report, then the environment |
  | Otherwise (it opens with a paragraph) | The paragraph's first sentence (ends at `.`, `?` or `!` followed by a space or line end), cut at a word boundary to 72 characters with `…` | The whole report, then the environment |

  A first line over GitHub's 256-character title limit is treated as a
  paragraph. These are git's commit-message rules, which the user
  already knows from the commit buffer.
- **Refused:** a report that is empty once the comment is dropped
  (`report-issue: write what went wrong first`). The draft stays open.

## 4. Filing

The filer sits behind a service, **`IssueFilerHandle =
Arc<dyn IssueFiler>`** (the ServiceRegistry `Arc` convention), with the
real implementation registered at install. Tests and peer-conformance
boots swap in a recorder, as they already do for `ExternalOpener`, so no
test runs `gh` or opens a browser.

### 4.1 Through `gh`

```
gh issue create --repo github.com/<owner>/<repo> --title <title> --body-file -
```

- **The body goes through stdin.** Arguments are passed as a vector,
  never through a shell, so nothing in the draft is interpreted, and
  there is no `ARG_MAX` limit to reach.
- **The host is named** (`github.com/…`), so a `GH_HOST` set for GitHub
  Enterprise cannot redirect the report.
- **Environment:** `GH_PROMPT_DISABLED=1` (`gh` never waits on a prompt
  nobody can see), `GH_NO_UPDATE_NOTIFIER=1` and `NO_COLOR=1` (stderr
  stays readable as an error message).
- **No labels or templates.** Someone without triage rights cannot set a
  label, and `gh` would fail the whole create. The repository's issue
  forms (`.github/ISSUE_TEMPLATE/bug_report.yml` and its peers) apply
  only on GitHub's web form, so an issue filed from the editor arrives
  without the form's `bug` label, for a maintainer to triage. The draft's
  environment block carries what the form's required `Version` and
  `Platform` fields ask for, and more.
- **Deadline: 60 s.** After that the child is killed.

What each outcome does:

| `gh` | Result |
|---|---|
| exits 0 and prints an issue URL | The draft closes (`KillBufferIn`, §6). The echo says `report-issue: filed <url>` at `Info`, so `*messages*` keeps it |
| cannot be started (not installed) | Browser fallback (§4.2) |
| exits 4 (`gh`'s documented "authentication required") | Browser fallback; the echo names `gh auth login` |
| exits 0 without a URL | Draft kept; warns that it may have been filed and to check before retrying |
| exits with any other code | Draft kept; error echo with `gh`'s last stderr line and a pointer to `:report-issue-in-browser` |
| deadline passes | Draft kept; warns that it may have been filed and to check before retrying |

**The fallback runs only when `gh` certainly filed nothing.** A network
failure or a timeout may already have created the issue on the server,
and falling back would then post it twice. In those cases the user
decides, with `:report-issue-in-browser` available.

**One submit at a time.** While a filing is in flight, a second `:w`
echoes `report-issue: already filing` and does nothing. Draft text
changed after submitting does not affect what is sent: the text is
snapshotted when `:w` runs.

### 4.2 Through the browser

`https://github.com/<owner>/<repo>/issues/new?title=<t>&body=<b>` is
opened with `Effect::OpenExternalUri`, which goes through the host's
`ExternalOpener`. With no `template=` parameter GitHub opens a blank
issue, which the repository allows (`blank_issues_enabled: true`), and
the issue form's fields are not involved. The URL is built by a pure
function that percent-encodes everything outside RFC 3986's unreserved
set. That is about fifteen lines, so it adds no `url` dependency.

- **Length budget.** GitHub refuses a new-issue URL well short of what
  browsers accept (HTTP 414). RI.1 measures the actual ceiling and sets
  the budget below it. Over budget, the full body goes to the system
  clipboard (`Effect::Yank` to `Register::System`, as `:version`'s `Y`
  does), and the URL carries a one-line body asking the user to paste
  it. The echo says the clipboard now holds the report.
- **The draft stays open.** Lattice cannot know whether the browser form
  was submitted, and a browser that failed to start is only logged. The
  echo says to close the draft with `:q!` once the issue is posted.
- **`:report-issue-in-browser`** takes this path without trying `gh`.
  Ex-commands get no buffer context, so it returns
  `Effect::InvokeCommand` naming the mode's
  `action:report-issue-browser`, whose handler reads the draft through
  `BufferStoreHandle`, as `llm-system-mode` does. Outside a draft it
  echoes an error.

## 5. Off the actor, back without a keypress

The submit handler snapshots the draft, parses it, and starts the filer
on `spawn_blocking`, through the runtime handle `install` takes from
`SubsystemBoot::runtime_handle`. It returns at once with
`report-issue: filing…`. The deadline is enforced by polling
`try_wait` inside that blocking task, never on the actor.

The outcome is sent on a bus made with `SubsystemBoot::inbound`, whose
handler maps it to effects. The wake is part of the send, so the result
reaches the screen without the user pressing anything. Off-keystroke
effects go through `handle_effect`, and anything left for a renderer is
queued for both peers. Neither peer needs code for this feature.

## 6. `Effect::KillBufferIn { buffer }`

The filing lands seconds after `:w`. By then the user may be in another
buffer, and `Effect::KillBuffer` and `BufferDelete` both act on the
*active* one. `KillBufferIn` closes the named buffer wherever it is:

- If it is active, it behaves exactly as `KillBuffer`: the pane returns
  to where it came from.
- If it is shown in another pane, that pane falls back to its previous
  buffer and focus does not move.
- If it is shown nowhere, it is removed from the registry.
- An id that no longer names a buffer is a no-op logged at `debug!`, as
  for `FocusBuffer`.

It is host-applied, so it works off-keystroke. It is the `CursorMoveIn`
of buffer lifetime, and is generic: capture drafts and anything else that
closes its buffer when async work finishes can use it.

**Rejected:**
- **`FocusBuffer(draft)` then `KillBuffer`.** It moves the user's view to
  the draft for one application, then returns the pane to the draft's
  origin rather than to where the user was. That is a visible change to
  content the user did not touch.
- **Leaving the filed draft open, marked as filed.** A stale buffer that
  looks editable invites a second `:w`. Closing the compose buffer is
  also the convention (`report-emacs-bug`, the commit buffer).

## 7. Target repository

`owner/repo` is parsed at compile time from the workspace `repository`
field (`https://github.com/dhruvasagar/lattice`). `lattice-mode`'s
manifest gains `repository.workspace = true` so the field is visible to
`env!("CARGO_PKG_REPOSITORY")`. A fork that changes the field files
against itself. There is no option: one constant answers "where do
lattice's bugs go", and an option would be surface nobody needs.

## 8. What is sent, and consent

- Everything posted is visible in the draft and can be edited, including
  the environment block. The `:version` page already contracts `$HOME`
  to `~` in its paths.
- `:w` is the consent. The guidance comment says the issue is public and
  names the repository. A y/n confirmation after `:w` was rejected: the
  draft *is* the review, and a second gate only adds friction.
- Lattice never reads, stores or logs a GitHub token. `gh` authenticates
  itself, and the browser path uses the browser's session.
- Nothing is attached automatically beyond the `:version` page: no
  `*messages*` excerpt and no file contents.

## 9. Paramount goals

- **UX (higher court):** a draft is never lost. Every failure path keeps
  it open and says why. Success closes it without moving the user's view
  (§6). Nothing on screen changes except the draft and the echo line.
- **#1 Performance:** nothing here is on the typing path. Building and
  parsing the draft is one `O(draft)` pass when `:w` runs. The process
  runs on the blocking pool. No benchmark is added, for the same reason
  `goto-file` adds none: there is no hot path to ratchet.
- **#2 Extensibility:** `KillBufferIn` is a generic effect. A plugin that
  wants a bug-report flow of its own can already emit `InvokeCommand`
  with `report-issue`.
- **#3 Modal editing:** the draft is an ordinary markdown buffer with the
  full grammar. Its two chords live on the mode's own layer.
- **#4 Async:** the result comes back through the inbound primitive, the
  sanctioned way to wake without a keypress.

## 10. Rejected alternatives

- **The REST API directly, with `ureq`** (already a workspace dependency)
  and a token from `GH_TOKEN` or `gh auth token`. Lattice would hold a
  credential, and every log line near the code would have to keep it
  out. In practice it still needs `gh` for the token, so it gains nothing
  over §4.1.
- **`git credential fill`.** SSH users have no stored HTTPS credential,
  and a stored token's scopes are unknown.
- **OAuth device flow.** It needs a registered OAuth app plus token
  storage: exactly the footprint this feature avoids.
- **Ex-command arguments only, no buffer** (`:report-issue title | body`).
  A multi-line description does not fit on the `:` line, and the user
  could not see the environment block before posting it.
- **The browser path through the bug-report form**
  (`?template=bug_report.yml&what=…`). It would carry the `bug` label,
  but GitHub's prefilling of form fields from the query string does not
  cover every field type reliably (the `Platform` dropdown is required),
  and a form the user must still complete by hand defeats the point.

## 11. Not done

- **Loaded plugins in the environment.** They are the likeliest cause of
  a bug, but `VersionReport` is assembled before plugins load. The fix
  belongs in `:version` (a host service listing loaded plugins and their
  versions), and the draft inherits it for free.
- **Filing against a plugin's own repository** when the report concerns
  a plugin, read from its manifest.
- **A duplicate search** (`gh issue list --search`) shown in the draft
  before filing.
- **Recent `*messages*` lines** as an opt-in block.
