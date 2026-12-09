# Form buffers (`form-mode`)

**Status:** 📝 designed 2026-12-09, not started. Slice plan:
[`slice-plans/form-mode.md`](../operations/slice-plans/form-mode.md).
User page, when it lands: `docs/user/form-mode.md` (`:help form-mode`).

Some buffers hold a form to submit rather than a file to keep: a commit
message, a note, a rebase todo, an org capture, a system prompt, an issue
draft, the customize view, an oil listing. `form-mode` gives all of them
one lifecycle. The mode that owns a form supplies two bodies, **submit**
and **discard**. `form-mode` owns every way of reaching them (`:w`,
`:wq`, `:x`, `ZZ`, `:q`, `:q!`, `C-c C-c`, `C-c C-k`) and everything
that happens around them: closing, marking the buffer clean, and refusing
to lose text.

---

## 1. The gap this closes

As of 2026-12-09 each form had part of the lifecycle, built by hand:

| Form | `:w` | `C-c C-c` / `C-c C-k` | Who closes it |
|---|---|---|---|
| magit commit, notes, rebase todo | no | yes, 12 copied bindings | each confirm and abort body (`KillBuffer`) |
| `:llm-system` | yes (`write_action`) | no | the apply body (`close_and_say`) |
| `:customize`, oil | yes (`write_action`) | no | nobody (they stay open) |
| org-capture (plugin) | no (WIT cannot say so) | yes, 4 copied bindings | the plugin's finalize and abort |

On top of that, `:w`'s dispatch arm special-cases "a claimed write that
closes its own buffer" (`effect_closes_buffer`) so that `:wq` does not
quit a second buffer. Every form re-derived the same lifecycle, and each
copy had a different hole. This is the failure the "shared behaviour is a
minor mode, never a copied keymap" rule names. `foldable-view-mode`
(`<Tab>`) and `refreshable-view-mode` (`gr`) solved the same problem for
their chords; this design follows them and extends the idea from a chord
to a lifecycle.

## 2. The declaration

`Mode::write_action` is replaced by one declaration:

```rust
fn form(&self) -> Option<FormSpec<'_>> { None }

pub struct FormSpec<'a> {
	/// What a submit does to the buffer afterwards.
	pub kind: FormKind,
	/// The action that submits.
	pub submit: &'a str,
	/// Cleanup to run before a discard closes the form, or `None` when
	/// closing is all a discard takes.
	pub discard: Option<&'a str>,
}

pub enum FormKind {
	/// Written once, then gone: commit message, note, rebase todo,
	/// capture, system prompt, issue draft. A submit closes it.
	Compose,
	/// A view edited and applied repeatedly: customize, oil. A submit
	/// leaves it open and clean. Discarding still closes it.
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
- **The bodies are the mode's, and only the mode's.** A submit body does
  the work (commit, file, apply) and reports how it went (§3). It never
  closes its own buffer: closing is `form-mode`'s, decided by the entry
  point and the kind (§4). A discard body is cleanup that must happen
  beyond closing the buffer (a capture deleting a draft file, a rebase
  restoring state), or is absent. It never decides whether the form
  closes: a discard always closes.

## 3. A submit reports how it went

A submit body's effects end with one `Effect::Form(FormOutcome)`:

| Outcome | Meaning | Example |
|---|---|---|
| `Submitted` | Done | Commit created; values applied |
| `Kept` | Nothing here ends the form; the body has said why | Empty commit message refused; issue draft handed to the browser |
| `Pending` | Started; the result comes later | Issue filing through `gh` |

`form-mode` reads the outcome, not the effects around it. That is what
lets `:wq` on a kept or pending form keep the text instead of closing
it. **A body that reports nothing counts as `Kept`, with a `warn!`
naming the mode.** A wiring bug must never cost the user their text.

**Async completion** comes back as `Effect::FormSettled { buffer,
outcome }`, with `Submitted` or `Kept`. It is host-applied, so it
works off-keystroke from an inbound bus, and it names its buffer, because
by then the user may be anywhere. While a submit is pending, `form-mode`
remembers which entry point started it, so a `:wq` that was waiting
closes the form when `Submitted` lands. A second submit while one is
pending is refused (`form: already submitting`).

## 4. The lifecycle

| Entry point | `Compose` | `View` |
|---|---|---|
| `:w`, `C-c C-c` | submit; on `Submitted`, close | submit; on `Submitted`, mark clean |
| `:wq`, `:x`, `ZZ` | submit; on `Submitted`, close | submit; on `Submitted`, close |
| `C-c C-k`, `:q!` | discard; close | discard; close |
| `:q` | clean: close. Modified: refuse (§4.1) | same |

**One convention per verb, whatever the form.** Discarding always
closes: `C-c C-k` behaves the same in an org capture, a commit message,
the customize view and an oil listing, as `:q!` does. A form's kind
changes only what follows a *submit*: a composed text is finished, while
a view is something you keep applying edits to (emacs's customize
`C-c C-c` and wdired's both leave the buffer open). Closing a view drops
its unapplied edits along with the buffer, so neither customize nor oil
needs a discard body.

- **"Close"** means close *this* form by id, after the body's effects
  have been applied, wherever it is shown. If it is active, the pane
  returns to where it came from (`KillBuffer`'s behaviour). If it is in
  another pane, that pane falls back and focus stays where it is. If it
  is shown nowhere, it leaves the registry. Because the close is by id
  and comes last, a body can move focus (`llm-system` focuses the session
  it applied to) without the close landing on the wrong buffer. This
  replaces `effect_closes_buffer` and every hand-written close.
- **"Mark clean"** clears the modified flag, as writing a file does, so
  `:q` after `:w` closes without complaint.
- **`Kept`** stops the sequence: the form stays open and modified,
  and the quit of a `:wq` does not run. **`Pending`** also stops it
  until the form settles (§3).
- **`:w <path>`** still writes a copy to `path`, as in vim. Only a bare
  `:w` submits.
- **`:wa` and `:wqa` do not submit forms.** A form is not a file, and
  submitting every open form as a side effect of saving files would post
  issues and create commits nobody asked for. `:qa` treats a modified
  form as it treats a modified file.

### 4.1 `:q` on a modified form

Refused, with vim's E37 wording adapted: `form has unsubmitted changes
(:w submits, :q! or C-c C-k discards)`. A form usually holds text the
user typed, and `:q` landing by habit must not destroy it. The seeded
text a form opens with (a template, git's proposed message, the issue
environment block) does not count as a change.

## 5. Chords

`form-mode`'s keymap is four entries: `<C-c><C-c>` and `<C-c><C-k>`,
each in Normal and Insert, naming the generic `action:form-submit` and
`action:form-discard`. The host rewrites the invocation to the declared
body in the same place it rewrites `action:view-refresh`. The quit
commands consult `form-mode` through the host's existing `:w` / `:q`
resolution, so every entry point goes through one lifecycle.

- **Insert mode is safe** for the reason org-capture's comment gives:
  `<C-c>` is a prefix there, not a terminal (`keymap_insert` binds no
  `<C-c>c`), so nothing that already works is shadowed. The chat modes'
  depth-1 Insert `<C-c>` is never active on a form, and the conformance
  test (§8) would catch it if it were.
- **Contextual `C-c C-c` still wins where it should.** `table-mode`'s
  realign declines outside a table, so in a markdown form `C-c C-c`
  inside a table realigns it and anywhere else submits. That is org's
  context-dependent `C-c C-c`, through the keymap's existing
  fall-through.

## 6. What each form declares, and what it deletes

| Mode | Kind | Submit | Discard | Deleted |
|---|---|---|---|---|
| `magit-commit-mode` | Compose | `action:magit-commit-confirm` | none | 4 bindings; the bodies' `KillBuffer`; the abort action if closing was all it did |
| `magit-notes-mode` | Compose | `action:magit-note-confirm` | none | same |
| `magit-rebase-mode` | Compose | `action:magit-rebase-confirm` | `action:magit-rebase-abort` only if it does more than close | same |
| `llm-system-mode` | Compose | `action:llm-system-apply` | none | `close_and_say`'s close |
| `customize-mode` | View | apply | none | — |
| oil | View | `action:oil-write` | none | — |
| `org-capture-mode` (plugin) | Compose | `org-capture-finalize` | `org-capture-abort` only if it does more than close | 4 bindings; the plugin's own close |
| `report-issue-mode` | Compose | file the draft (`Pending` when `gh` runs) | none | — |

Every body is audited in its slice: a discard body that only closed is
deleted outright, and one that does real work (a rebase abort that
restores state, a capture abort that removes a draft) stays as the
declared discard. `:w` in a commit buffer then commits, as `:wq` does in
fugitive.

## 7. Plugin modes: WIT

`mode-declaration` gains a `form` field, and plugin effects gain the
outcome:

```wit
enum form-kind { compose, view }

record form-spec {
	kind: form-kind,
	/// The command that submits. It reports `form-outcome`.
	submit: string,
	/// The command that discards; `none` when closing is all it takes.
	discard: option<string>,
}

record mode-declaration {
	// ... existing fields ...
	/// Makes this mode's buffers forms; pulls in `form-mode`.
	form: option<form-spec>,
}
```

Plus `form(form-outcome)` and `form-settled(…)` in the plugin effect
vocabulary, mirroring §3.

- **A breaking change, chosen deliberately** (2026-12-09). Fields on the
  record keep a mode's whole declaration in one value. The rejected
  alternative was an additive call at a patch version: no plugin rebuild,
  but a declaration split in two. Plugin API **0.9.0**, following
  `releasing.md`. Every external plugin re-pins and re-releases,
  including `org` and `org-clients`, and the user's `init.rs` world if it
  registers modes.
- **Names resolve as keymap commands do.** The loader resolves `submit`
  and `discard` through the path `bind_mode_keymap` uses, so
  `"org-capture-finalize"` means the same action in both places. An
  unknown name drops the form declaration with a `warn!` naming the mode
  and the field, and the mode still registers.
- **Open before FM.4:** whether `refresh-action` and `fold-toggle-action`
  ride this break too. No plugin needs them today (org's agenda gets
  `<Tab>` and `gr` from its native view mode). The question is whether to
  carry them now so a later need costs no second break.

## 8. `&'static str` becomes `&str`

`refresh_action` and `fold_toggle_action` return `Option<&'static str>`,
and `FormSpec` borrows. A plugin's names are strings sent at
registration, so the signatures borrow from `&self`. Every native impl
still returns a literal; `PluginMode` returns its stored `String`. The
resolvers already hold the registry guard across their walk, so the
borrow needs no `Box::leak`. Leaking would grow on every plugin reload.

## 9. Tests

- **Conformance, generated from the registry:** for every registered
  mode that declares `form()`, open a buffer with it and drive every
  entry point in §4 against a recording submit and discard. Assert the
  body reached, the close or clean that follows, and that nothing else
  changed. It follows `declared_mode_actions_are_registered.rs`'s
  approach: a new form gets the whole lifecycle checked without anyone
  writing a test for it.
- **Lifecycle unit tests per row** of §4 for both kinds, and for each
  outcome: `Kept` keeps the form open and modified and stops `:wq`'s
  quit; `Pending` then `FormSettled(Submitted)` closes a `:wq`-started
  form **without a keypress**; a body reporting nothing counts as
  `Kept`.
- **Focus:** a submit body that focuses another buffer still closes the
  form, not the focused buffer. A form settling while the user is in
  another pane leaves that pane and focus untouched.
- **`:q` on a modified form is refused;** on a seeded-but-untouched one
  it closes.
- **`:wa` and `:wqa`** with a form open submit nothing.
- **Table realign** inside a markdown form; submit outside the table.
- **Plugin fixture guest** declaring a form: every entry point runs its
  bodies; an unknown command name drops the form with a warning.

## 10. Paramount goals

- **UX (higher court):** one lifecycle in every form, in both
  vocabularies users arrive with. No entry point can lose typed text:
  kept, pending, an unreported outcome and a modified `:q` all keep
  it. Nothing changes in a buffer that is not a form.
- **#1 Performance:** no per-keystroke cost. The rewrite is one
  name-to-id comparison per action dispatch, already paid by the refresh
  and fold rewrites.
- **#2 Extensibility:** a plugin form gets the same lifecycle from one
  declaration, at the price of a plugin API break.
- **#3 Modal editing:** `:w`, `:wq`, `:x`, `ZZ`, `:q` and `:q!` keep
  their vim meanings, read for a form.
- **#4 Async:** a pending submit settles through a host-applied effect,
  so the result lands without a keypress.
- Heuristic #1 decided both the WIT shape (the record, despite the break)
  and the move of closing into `form-mode`. The bodies lose code, and the
  lifecycle has one owner.
