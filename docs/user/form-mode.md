---
summary: "form-mode: one way in and out of every buffer that is a form to submit — :w and C-c C-c submit, C-c C-k discards, :q never loses typed text."
related: [customize-mode, oil-mode, foldable-view-mode, refreshable-view-mode, ex:write, ex:quit]
---

# form-mode

Some buffers are not files. A commit message, a note or a rebase todo in
magit, a system prompt (`:llm-system`), an issue draft (`:report-issue`), an
org capture, the customize view and an oil listing are **forms**: their text is something to submit,
and writing it to disk would mean nothing. This mode gives every form the
same keys and the same rules, so you learn them once.

## Keybindings

In Normal and Insert:

- `C-c C-c` — submit the form. Exactly what a bare `:w` does.
- `C-c C-k` — discard the form and close it.

Every form says so in a row at its top: `C-c C-c submit   C-c C-k discard`.
In a view it reads `C-c C-c apply`, and in a form that is also a file it
starts with `:w save`. Once you know the keys, `:set noform.show-hints` (or
`form.show-hints = false` in `lattice.toml`) takes the row away.

## Two kinds of form

A **compose** form is written once and then it is gone: the system prompt, a
commit message and an issue draft are. Submitting it closes it and returns you to where you opened it from.

A **view** is edited and applied again and again: customize and oil. Submitting
it applies your edits and leaves it open.

## What each command does

| Command | Compose form | View |
|---|---|---|
| `:w`, `C-c C-c` | submit, then close | submit, stay open |
| `:wq`, `:x` | submit, then close | submit, then the usual `:q` |
| `C-c C-k` | discard, close | discard, close |
| `:q` | close (refused with unsubmitted text) | the usual `:q` |
| `:q!` | discard, close | discard, the usual `:q!` |

A compose form never closes your window, your tab or the editor: every way out
of it puts back what was there before. `C-c C-c` and `C-c C-k` work in Insert
mode too, and a form that closes returns you to Normal mode.

If a submit is refused — a value customize cannot apply, an oil change it has
to ask you about, a file it could not write to — the form stays open with your
text, and a `:wq` does not quit. Some forms submit in the background; while one is submitting, a second
`:w` says `form: already submitting`, and a `:q` waits for it to land.

`:q` on a compose form with text you have not submitted says
`form has unsubmitted changes (:w submits, :q! or C-c C-k discards)`. Text a form
opened with does not count: closing an untouched form needs no `!`. `:qa` treats
a compose form with unsubmitted text the way it treats a file with unsaved
changes.

A view's `:q` is the one you know from every other buffer: it closes the window,
or on the last window quits lattice, under the usual unsaved-changes check. Oil
opened at startup still quits lattice on `:q`.

`:w <path>` still writes a copy of the text to a file, as in vim, and submits
nothing. `:wa` never submits a form.

## A form that is also a file

An org capture is a draft saved as a file. In a form like that, `:w` saves
the draft, as it would any file, so you can close it and come back to it
later. `C-c C-c` is what submits it. `:wq` saves and closes without
submitting, and `:q` with unsaved text says
`form has unsaved changes (:w saves, C-c C-c submits, :q! or C-c C-k discards)`.

## Activation

Automatic. A mode whose buffers are forms says so, and this mode comes with it;
it never attaches to an ordinary file.

## Options

| Option | Default | Effect |
|---|---|---|
| `form.show-hints` | `true` | Show the row naming a form's keys at its top |

## See also

- [customize-mode](help:customize-mode) and [oil-mode](help:oil-mode) — the views.
- [foldable-view-mode](help:foldable-view-mode) and
  [refreshable-view-mode](help:refreshable-view-mode) — the same shape, for
  `<Tab>` and `gr`.
