---
summary: "report-issue-mode: `:report-issue` opens a draft GitHub issue for lattice with the `:version` page attached; `:w` opens GitHub's new-issue page filled in from it."
related: [ex:report-issue, version-mode, form-mode]
---

# report-issue-mode

`:report-issue` opens `*report-issue*`, a draft bug report for lattice.
The draft already carries the [`:version`](help:version-mode) page, so the
report arrives with the build, renderer, OS and paths it was written on.
Write what went wrong, then `:w`: GitHub's new-issue page opens in your
browser with the title and description filled in, ready to post.

```
:report-issue                   open an empty draft
:report-issue Folding crashes   open a draft starting with that text
```

## The draft

```markdown
<!-- Describe the problem. A first line followed by a blank line is the
     title; otherwise one is made from your first sentence. … -->

Folding an empty org heading crashes the editor

Open a file with `* ` on its own line, press `za`.

<details><summary>Environment (<code>:version</code>)</summary>
…
</details>
```

The caret starts below the comment, in Normal mode. The draft is an
ordinary markdown buffer: the whole vim grammar works in it, and a table
in it realigns with `C-c C-c` as in any markdown file.

**The title** follows git's commit-message rules:

| You write | Title | Description |
|---|---|---|
| A first line, then a blank line (or only one line) | That line, without a leading `#` | Everything after the blank line, then the environment |
| A paragraph | Its first sentence, cut to 72 characters at a word | Everything you wrote, then the environment |

The guidance comment at the top is left out of the issue, edited or not;
a comment you write further down is sent as written (GitHub hides it).
The environment block is sent as it stands: delete or change anything in it
you would rather not post. Everything you write is posted publicly.

## Keys and commands

The draft is a [form](help:form-mode), so it has the keys every form has:

| | |
|---|---|
| `:w`, `C-c C-c` | File it: open the pre-filled new-issue page |
| `:q!`, `C-c C-k` | Discard the draft and close it |
| `:q` | Close it, unless you have typed in it |
| `:report-issue-in-browser` | File it through the browser (in the draft) |

`:report-issue` while a draft is open shows that draft rather than
starting another; text given to it is not added, and lattice says so.

## Filing through the browser

`:w` opens `https://github.com/dhruvasagar/lattice/issues/new` with the
title and description in the address, through your system's URL handler.
Check it, sign in if GitHub asks, and press **Submit new issue**.

- **A long report goes on the clipboard.** GitHub refuses very long
  addresses, and an address spells out most punctuation, spaces and line
  breaks as three characters each (a newline is `%0A`). So a report of
  more than a few thousand characters, environment included, opens the
  page with a note in the description, and the report itself is on your
  clipboard to paste there. The echo line says when this happens.
- **No browser, no page.** Where nothing can open a link (over SSH, say),
  the echo line says so, and the draft stays as it is.
- **The draft stays open.** Lattice cannot tell whether you posted the
  issue, so once you have, close the draft with `:q!` or `C-c C-k`.
- **An empty report is refused** — `report-issue: write what went wrong
  first` — and the draft stays as it is.

Lattice never sees a GitHub token: the browser uses its own sign-in.

## See also

- [`version-mode`](help:version-mode) — the page the draft carries.
- [`form-mode`](help:form-mode) — the keys every form shares.
