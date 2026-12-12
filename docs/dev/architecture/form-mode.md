# Form buffers (`form-mode`)

**Status:** ✅ FM.1 (native contract and lifecycle), FM.2 (magit), FM.3 (WIT, plugin API 0.9.0), FM.4 (org capture, and the host-side fixes it needed). Slice plan:
[`slice-plans/archive/form-mode.md`](../operations/slice-plans/archive/form-mode.md).
User page: `docs/user/form-mode.md` (`:help form-mode`).

Some buffers hold a form to submit rather than a file to keep: a commit
message, a note, a rebase todo, an org capture, a system prompt, an issue
draft, the customize view, an oil listing. `form-mode` gives all of them
one lifecycle. The mode that owns a form supplies two bodies, **submit**
and **discard**. `form-mode` owns every way of reaching them (`:w`,
`:wq`, `:x`, `:q`, `:q!`, `C-c C-c`, `C-c C-k`) and everything that
happens around them: closing, marking the buffer clean, and refusing to
lose text.

---

## 1. The gap this closes

As of 2026-12-09 each form had part of the lifecycle, built by hand:

| Form | `:w` | `C-c C-c` / `C-c C-k` | Who closes it |
|---|---|---|---|
| magit commit, notes, rebase todo | no | yes, 12 copied bindings | each confirm and abort body (`KillBuffer`) |
| `:llm-system` | yes (`write_action`) | no | the apply body (`BufferDelete`) |
| `:customize`, oil | yes (`write_action`) | no | nobody (they stay open) |
| org-capture (plugin) | no (WIT cannot say so) | yes, 4 copied bindings | the plugin's finalize and abort |

The holes each copy had:

- `:wq` needed a special case in `:w`'s dispatch arm
  (`effect_closes_buffer`), which recognised `BufferDelete` but not
  `KillBuffer`.
- `:wq` in oil quit even when `:w` had only asked a question.
- `:q` in a commit buffer on the only pane quit the editor, because the
  commit buffer opts out of the unsaved-changes check (`NoFile`).
- **A commit whose git task failed lost its message.** The confirm body
  closed the buffer before the task reported back.

This is the failure the "shared behaviour is a minor mode, never a copied
keymap" rule names. `foldable-view-mode` (`<Tab>`) and
`refreshable-view-mode` (`gr`) solved the same problem for their chords.
This design follows them, and extends the idea from a chord to a
lifecycle.

## 2. The declaration

`Mode::write_action` is replaced by one declaration:

```rust
fn form(&self) -> Option<FormSpec> { None }

pub struct FormSpec {
	/// What a submit does to the buffer afterwards.
	pub kind: FormKind,
	/// The action that submits.
	pub submit: Cow<'static, str>,
	/// Cleanup to run before a discard closes the form, or `None` when
	/// closing is all a discard takes.
	pub discard: Option<Cow<'static, str>>,
}

pub enum FormKind {
	/// Written once, then gone: commit message, note, rebase todo,
	/// capture, system prompt, issue draft. A submit closes it, and so
	/// does every quit.
	Compose,
	/// A view edited and applied repeatedly: customize, oil. A submit
	/// leaves it open and clean; quits keep their vim meaning.
	View,
}
```

- **Declaring `form()` pulls in `form-mode`** through the implies cascade
  in `ModeRegistry`, beside the `refresh_action` and `fold_toggle_action`
  pull-ins. `form-mode` is `ActivationPolicy::Manual` and never attaches
  to an ordinary buffer.
- **Most specific wins.** The host resolves the spec by walking active
  modes (minors most-recently-activated first, then the major), as for
  refresh and fold toggle, with a `debug!` naming any shadowed
  declaration.
- **`Cow<'static, str>`:** a native mode names its actions with literals
  and allocates nothing. A plugin mode's names are strings it sent at
  registration, and it hands out its own.
- **The bodies are the mode's, and only the mode's.**
  - A submit body does the work (commit, file, apply) and reports how it
    went (§3).
  - A discard body is cleanup beyond closing the buffer: restoring a
    rebase, deleting a capture's draft file. It may be absent.
  - Neither body closes its own buffer. Closing is `form-mode`'s,
    decided by the entry point and the kind (§4).

## 3. Outcomes

A body's effects may include one `Effect::Form(FormOutcome)`:

| Outcome | Meaning | Example |
|---|---|---|
| `Done` | Finished | Commit created; values applied; discard cleanup run |
| `Kept` | Nothing here ends the form; the body has said why | Empty commit message refused; issue draft handed to the browser; a yes/no question asked |
| `Pending` | Work started that **always** reports back | A git task; issue filing through `gh` |

- **`form-mode` reads the outcome, not the effects around it.** That is
  what lets `:wq` on a kept or pending form keep the text instead of
  closing it.
- **A body that reports nothing:**
  - **for a submit, counts as `Kept`**, with a `warn!` naming the mode.
    A wiring bug must never cost the user their text.
  - **for a discard, counts as `Done`.** Losing the text is what a
    discard is for.
- **An outcome counts only if it landed.** A write that does not land
  stops the batch it is in, so a body puts its outcome after its write.
  An outcome in a stopped batch never landed, and the form is kept: a
  capture whose filing failed stays on screen with its text instead of
  closing over it.
- **A question is `Kept`, not `Pending`.** Oil's "delete these
  directories?" and the rebase abort's "abort the rebase in progress?"
  can be declined, and a declined question reports nothing. A pending
  form that never settles would refuse every later submit. The
  question's yes-action settles the form instead (below).
- **Settling.** `Effect::FormSettled { buffer, outcome }` carries `Done`
  or `Kept`. It is host-applied, so it works off-keystroke from an
  inbound bus. It names its buffer, because by then the user may be
  anywhere. A pending submit's task settles when it reports; a question's
  yes-action settles when it has run.
  - The bus is `form-mode`'s own: `FormSettleBus`, installed once at
    boot and looked up as a service. A task sends `FormSettle { buffer,
    outcome }` and the send wakes the editor, so a form closes the
    moment its work ends, with no keypress. Every native owner of a
    background submit (magit, the issue filer) uses it, rather than
    each owning a bus for one effect.
  - A body seeds its form's opening text and marks it clean: a seed is
    not a change, so an untouched form closes on `:q` without `!`.
  - `Done` settles the way the entry point that started the work would
    have finished: a compose form closes; a view is marked clean, or
    closes if a `:wq` was waiting on it.
  - `Kept` leaves the form open and clears the pending state.
- **One submit at a time.** While a submit is pending, a second one is
  refused (`form: already submitting`).

## 4. The lifecycle

| Entry point | `Compose` | `View` |
|---|---|---|
| `:w`, `C-c C-c` | submit; on `Done`, close the form | submit; on `Done`, mark clean |
| `:wq`, `:x` | submit; on `Done`, close the form | submit; on `Done`, the ordinary `:q` |
| `C-c C-k` | discard; close the form | discard; close the form |
| `:q` | close the form; refused if modified (§4.1) | the ordinary `:q`; refused if modified |
| `:q!` | discard; close the form | discard; the ordinary `:q!` |

- **"Close the form"** means close *this* buffer by id, after the body's
  effects have been applied, wherever it is shown.
  - If it is active, the pane returns to where it came from, as
    `KillBuffer` does today.
  - If it is shown in another pane, that pane falls back to its previous
    buffer and focus stays where it is.
  - If it is shown nowhere, it leaves the registry.
  - Because the close is by id and comes last, a body can move focus
    (`llm-system` focuses the session it applied to) without the close
    landing on the wrong buffer. This replaces `effect_closes_buffer` and
    every hand-written close.
- **A form that closes leaves no Insert behind.** The modal state is
  the editor's, not the buffer's, so a form closed from Insert would hand
  the next keys to the buffer shown next, as text. A submit or discard
  whose outcome will close the form leaves Insert before its body runs,
  in the form's own document, because a body may move focus first (a
  capture returns to its caller). The close itself leaves Insert too, for
  a settle or a quit.
- **A compose form never quits a pane, a tab or the editor.** Every way
  out of it returns to where it came from. A commit buffer that replaced
  your only pane cannot quit lattice by `:q` or `:wq`.
- **A view's quits are the ordinary ones**, dirty guard included: `:q`
  in oil opened at startup still quits lattice, and with several panes
  it closes the pane. A view is a place, not a message; its quits are
  exactly what they were before it was a form.
- **"Mark clean"** clears the modified flag, as writing a file does, so
  `:q` after `:w` goes through.
- **`Kept` stops the sequence:** the form stays open and modified, and
  the quit of a `:wq` does not run. `Pending` holds it until the form
  settles (§3).
- **`:w <path>`** still writes a copy to `path`, as in vim. Only a bare
  `:w` submits.
- **`:wa` never submits a form.** A form is not a file, and submitting
  every open form as a side effect of saving files would create commits
  and post issues nobody asked for. `:qa` treats a modified form as it
  treats a modified file; a view is left to the ordinary guard.

### 4.1 `:q` on a modified compose form

Refused in every compose form, whatever the pane layout, with vim's E37 wording
adapted: `form has unsubmitted changes (:w submits, :q! or C-c C-k
discards)`. A form usually holds text the user typed, and `:q` landing by
habit must not destroy it. The seeded text a form opens with does not
count as a change: an owner's seed is marked clean (a template, git's
proposed message, the issue environment block).

A view gets no refusal of its own. Its `:q` was the ordinary quit before
it was a form, and a listing the user lives in should not change how it
is left: oil keeps vim's guard (and its pane close with several panes),
customize keeps its `nofile` quit.

### 4.2 A compose form that is a file of its own

An org capture is a draft file: `:w` saves it to come back to later
(`org-capture-drafts.md` §2), and `C-c C-c` files the entry where it
belongs. Making `:w` submit there would take away the only way to save a
draft. So in a compose form whose buffer has a path:

| Entry point | Does |
|---|---|
| `:w` | writes the file; the form stays open, clean |
| `:wq`, `:x` | writes the file, then closes the form; nothing is submitted |
| `C-c C-c` | submits; on `Done`, closes the form |
| `C-c C-k`, `:q!` | discard; close the form |
| `:q` | closes the form; refused while unsaved, saying `:w` saves and `C-c C-c` submits |

The test is a property of the buffer, a path, not of the mode, so any
compose form backed by a file gets it and no form declares it (decided
2026-12-10). It needed no WIT change. A view never qualifies: its buffer
may name a directory, and its `:w` is its apply.

## 5. Chords

`form-mode`'s keymap is four entries: `<C-c><C-c>` and `<C-c><C-k>`,
each in Normal and Insert, naming the generic `action:form-submit` and
`action:form-discard`, which evaluate to `FormSubmit` and `FormDiscard`.
`:w`, `:wq`, `:q` and `:q!` reach the same lifecycle through the host's
handling of `SaveBuffer` and `QuitEditor`. `C-c C-c` has an effect of its
own, not `:w`'s, because in a form that is a file of its own the two do
different things (§4.2).

- **Insert mode is safe** for the reason org-capture's comment gives:
  `<C-c>` is a prefix there, not a terminal (`keymap_insert` binds no
  `<C-c>c`), so nothing that already works is shadowed. The chat modes'
  depth-1 Insert `<C-c>` is never active on a form.
- **Contextual `C-c C-c` still wins where it should.** `table-mode`'s
  realign declines outside a table, so in a markdown form `C-c C-c`
  inside a table realigns it and anywhere else submits. That is org's
  context-dependent `C-c C-c`, through the keymap's existing
  fall-through.
- **A guard test** keeps `<C-c><C-c>` and `<C-c><C-k>` from being bound
  again outside `form-mode` (and `table-mode`'s realign), as
  `gr_is_declared_once.rs` does for `gr`.

### 5.1 The hint row

Every form names its keys in a headerline, as org-capture does in Emacs's
header line: `C-c C-c submit   C-c C-k discard`. The wording follows
the form: a view's `C-c C-c` applies, and a compose form that is a file of its
own leads with `:w save`, the one form where `:w` and `C-c C-c` part ways. A
plugin's form gets the row from its declaration, like the chords.

`form-mode` registers the row in `on_activate`, through the generic headerline
(`headerline.md`): `HintRow` implements `Headerline` and a
`HeaderlineProvider` puts it on the buffer, so it owns the whole surface;
no form's own mode carries a copy. It learns which form it serves from
`ModeContext::implied_by`, the mode whose declaration pulled it in, recorded by
the registry as it walks a cascade (the same walk that pulls the shared minor
in), and reads the form's kind from that mode's `form()`. Whether it is a file
is whether the buffer has a path. The row is fixed once the form opens: its
version is the theme's plus `form.show-hints`, so it never changes as the user
types and costs nothing per keystroke. `form.show-hints` (default on) hides it
on open forms too. A mode's own headerline (magit's commit summary, the
customize counts) stays its own row, beside this one.

## 6. What each form declares, and what it deletes

| Mode | Kind | Submit | Discard | Deleted |
|---|---|---|---|---|
| `magit-commit-mode` | Compose | `action:magit-commit-confirm` (`Pending`, settled by the git task) | none | 4 bindings, the abort action, the confirm's `KillBuffer` |
| `magit-notes-mode` | Compose | `action:magit-note-confirm` (`Pending`) | none | same |
| `magit-rebase-mode` | Compose | `action:magit-rebase-confirm` (`Pending`) | `action:magit-rebase-abort`: asks before `git rebase --abort` when one is in progress (`Kept`, the yes-action settles `Done`) | 4 bindings, the closes |
| `llm-system-mode` | Compose | `action:llm-system-apply` | none | the apply's `BufferDelete` |
| `customize-mode` | View | `action:customize-apply` | none | its own `mark_clean` after apply |
| oil | View | `action:oil-write` (`Kept` while it asks; the confirmed write settles `Done`) | none | — |
| `org-capture-mode` (plugin) | Compose | `org-capture-finalize` | `org-capture-abort` only if it does more than close | 4 bindings, the plugin's own close |
| `report-issue-mode` | Compose | file the draft (`Pending` through `gh`, `Kept` to the browser) | none | — |

`:w` in a commit buffer then commits, as `:wq` does in fugitive. A
commit that git refuses leaves the message in its buffer.

## 7. Plugin modes: WIT

`mode-declaration` gains a `form` field, the two view verbs that sit beside
it, and plugin effects gain the outcomes:

```wit
enum form-kind { compose, view }

record form-spec {
	kind: form-kind,
	/// The command that submits. It reports a `form-outcome`.
	submit: string,
	/// Cleanup before a discard closes the form; `none` when closing is
	/// all it takes.
	discard: option<string>,
}

enum form-outcome { done, kept, pending }

record mode-declaration {
	// ... existing fields ...
	/// Makes this mode's buffers forms; pulls in `form-mode`.
	form: option<form-spec>,
	/// What `gr` runs; pulls in `refreshable-view-mode`.
	refresh-action: option<string>,
	/// What `<Tab>` runs; pulls in `foldable-view-mode`.
	fold-toggle-action: option<string>,
}

record form-settled-payload { buffer: u32, outcome: form-outcome }
```

Plus `form(form-outcome)` and `form-settled(form-settled-payload)` in the
plugin effect vocabulary, mirroring §3. `form-discard` does not cross: it
is `C-c C-k`'s own effect, raised by `form-mode`'s native action, and a
plugin's say in a discard is the cleanup its form names.

A plugin's submit is a grammar action, not an action handler. The host
runs a form's commands the way a chord runs them: a mode's action handler
if one is registered under the name, else the command's grammar
evaluation against the active buffer, which is the form whenever one of
its ways in or out runs. Natively, `Mode::refresh_action` and
`fold_toggle_action` return `Cow<'static, str>` so a plugin mode can
answer with a name it was handed at load.

- **A breaking change, chosen deliberately** (2026-12-09). Fields on the
  record keep a mode's whole declaration in one value. The rejected
  alternative was an additive call at a patch version: no plugin rebuild,
  but a declaration split in two. Plugin API **0.9.0**, following
  `releasing.md`. Every external plugin re-pins and re-releases,
  including `org` and `org-clients`, and the user's `init.rs` world if it
  registers modes.
- **Names resolve as keymap commands do.** The loader checks every
  declared name against the `CommandRegistry` `bind_mode_keymap` binds
  through, so `"org-capture-finalize"` means the same command in both
  places. An unknown name drops that one declaration with a `warn!` naming
  the mode and the field, and the mode still registers: an unknown submit
  drops the whole form (a form that cannot submit would refuse every
  `:w`), an unknown discard leaves the form closing without cleanup.
- **`refresh-action` and `fold-toggle-action` ride the same break**
  (decided 2026-12-09, "one break is enough"). No plugin needs them today:
  org's agenda gets `<Tab>` and `gr` from its native view mode. Carrying
  them now means a later need costs no second generation.

## 8. Tests

- **Conformance, generated from the registry:** for every registered
  mode that declares `form()`, open a buffer with it and drive every
  entry point in §4 against recording bodies. Assert the body reached,
  the close or clean that follows, and that nothing else changed. A new
  form gets the whole lifecycle checked without anyone writing a test
  for it.
- **Lifecycle unit tests per row** of §4 for both kinds, and per outcome:
  - `Kept` keeps the form open and modified, and stops `:wq`'s quit;
  - `Pending` then `FormSettled(Done)` closes a `:wq`-started form
    **without a keypress**;
  - a submit reporting nothing counts as `Kept`;
  - a discard reporting nothing closes.
- **Focus:** a submit body that focuses another buffer still closes the
  form, not the focused buffer. A form settling while the user is in
  another pane leaves that pane and focus untouched.
- **Quits:**
  - `:q` on a modified compose form is refused, with one pane and with
    several; a view's `:q` is the ordinary quit;
  - on a seeded but untouched compose form, `:q` returns to the origin;
  - in a compose form on the only pane, `:wq` does not quit lattice;
  - in a view on the only pane, `:q` quits.
- **`:wa`** with a form open submits nothing.
- **Table realign** inside a markdown form; submit outside the table.
- **The chord guard** (§5).
- **The hint row** (§5.1): worded per kind and for a form that is a file;
  `form.show-hints` off hides it on an open form; it goes with the form.
- **Plugin fixture guest** declaring a form: every entry point runs its
  bodies; an unknown command name drops the form with a warning.

## 9. Paramount goals

- **UX (higher court):** one lifecycle in every form, in both
  vocabularies users arrive with. No entry point can lose typed text:
  kept, pending, an unreported submit and a modified `:q` all keep it,
  and a failed commit no longer loses its message. A compose form can
  never quit the editor. Nothing changes in a buffer that is not a form.
- **#1 Performance:** no per-keystroke cost. The rewrite is one
  name-to-id comparison per action dispatch, already paid by the refresh
  and fold rewrites.
- **#2 Extensibility:** a plugin form gets the same lifecycle from one
  declaration, at the price of a plugin API break.
- **#3 Modal editing:** `:w`, `:wq`, `:x`, `:q` and `:q!` keep their vim
  meanings, read for a form. A view keeps the window meaning of the
  quits; a compose form reads them as "done with this message".
- **#4 Async:** a pending submit settles through a host-applied effect,
  so the result lands without a keypress.
- Heuristic #1 decided both the WIT shape (the record, despite the break)
  and the move of closing into `form-mode`. The bodies lose code, and the
  lifecycle has one owner.

## 10. Not done

- **`ZZ` and `ZQ`** do not exist in lattice. They are universal vim
  grammar, not a form feature, and belong to a vim-parity slice. When
  they land as `:x` and `:q!`, forms get them through this lifecycle
  with no further work.
