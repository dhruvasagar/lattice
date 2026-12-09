# Slice plan: form buffers (FM)

Design: [`docs/dev/architecture/form-mode.md`](../../architecture/form-mode.md).

| Slice | What | Status |
|---|---|---|
| FM.1 | The contract and the lifecycle, native: `Mode::form()`, `form-mode`, outcomes, every entry point, close-by-id; `write_action` removed and its three users (`llm-system`, customize, oil) moved over | ✅ |
| FM.2 | Magit's commit, notes and rebase-todo buffers declare forms; their 12 copied bindings and hand-written closes go | ✅ |
| FM.3 | WIT: `form-spec` on `mode-declaration`, the outcome effects, loader and SDK; plugin API 0.9.0 | 📝 |
| FM.4 | org-capture (org repo) declares its form; its 4 copied bindings and own close go; re-pin to 0.9.0 | 📝 |

FM.1 removes `write_action` outright, so it cannot compile without moving
that declaration's three users with it. Those migrations are mechanical
and ship in FM.1 for that reason. FM.3 is the plugin API break, one
publish for the whole feature, which Dhruva makes. FM.4 waits on that
publish.

`report-issue` builds on FM.1: its draft declares a `Compose` form (see
[`report-issue.md`](report-issue.md)).

## FM.1

- **`lattice-mode`:**
  - `FormSpec`, `FormKind`, `Mode::form()`;
  - `form-mode` (Manual, four keymap entries);
  - the implies-cascade pull-in beside refresh and fold toggle.
  - `FormSpec` holds `Cow<'static, str>` names, so a plugin's runtime
    strings fit in FM.3; `refresh_action` / `fold_toggle_action` keep
    `&'static str`.
- **`lattice-grammar`:**
  - `Effect::Form(FormOutcome)`, `Effect::FormSettled { buffer,
    outcome }` and `Effect::FormDiscard` (`C-c C-k`'s effect);
  - all three are host-applied;
  - all three are listed in `effect_completeness.rs` (the safe `false`
    band);
  - both peers' classifiers are audited in the same commit (`grep -rn
    'Effect::Form' crates/lattice-ui-gpui crates/lattice-ui-tui`);
  - the WIT boundary refuses them until FM.3.
- **`lattice-host`:**
  - spec resolution (most specific wins);
  - `action:form-submit` evaluates to a bare `SaveBuffer`, and
    `action:form-discard` to `FormDiscard`, so the chords need no
    interception;
  - the lifecycle table for `:w`, `:wq`, `:x`, `:q`, `:q!`, `:qa`,
    `C-c C-c` and `C-c C-k`, in `lattice-host/src/form.rs`;
  - close-by-id after the body's effects;
  - mark clean;
  - pending state per form;
  - `:wa` skips forms (it writes only buffers with a path);
  - `:qa` refuses while a form holds unsubmitted text;
  - seeded text counts as clean.
  - `effect_closes_buffer` and its `:wq` special case are deleted.
- **Migrations** (delete each mode's own close):
  - `llm-system-mode`: Compose; `close_and_say` stops closing, and its
    focus-then-set order stays.
  - `customize-mode`: View, no discard body.
  - oil: View, no discard body. Closing the listing drops its pending
    edits.
- **Tests:**
  - the registry-generated conformance test;
  - per-row lifecycle tests for both kinds;
  - per-outcome tests, including an unreported outcome counting as
    `Kept`;
  - `Pending` then `FormSettled` closing a `:wq`-started form without a
    keypress;
  - the focus-moving body;
  - modified `:q`;
  - `:qa`.
  - Moved out: the chord guard goes to FM.2, since it can only pass once
    magit's copied `<C-c><C-c>` / `<C-c><C-k>` are gone; the table-realign
    test goes to RI.1, whose issue draft is the first native markdown
    form.
  - The existing suites for `llm-system`, customize and oil run
    unchanged apart from closing.
- **Docs:**
  - user page `docs/user/form-mode.md`;
  - `customize-mode.md`, the llm user pages and oil's page say `C-c C-c`
    and `C-c C-k` work;
  - `mode-architecture.md` §5.5 names `form()` beside `refresh_action`;
  - CHANGELOG.

## FM.1 follow-up: a view's `:q`

Dhruva, after FM.1: `:q` in oil quits the editor as it did before. A
view's quits are now exactly the ordinary ones, dirty guard included;
the form's own `:q` refusal and the `:qa` check cover compose forms
only. Customize keeps its `nofile` quit.

## FM.2

Landed as planned, plus:

- **`FormSettleBus`** in `lattice-mode` (`form_mode.rs`): one inbound
  bus, installed at boot, that a background submit settles on. Owned by
  `form-mode` rather than magit because the issue filer (RI.3) needs
  the same thing.
- **magit's `submit_compose`**: runs the repository task through
  `spawn_repo_task_then` and settles `Done` on success or a stop (the
  message was consumed), `Kept` on failure.
- **Seeds are clean** (`buffer_io::seed_form_text`), so an untouched
  commit buffer closes on `:q`.
- The commit and note aborts only closed, so they are deleted; the
  rebase abort is the declared discard.

The plan as written:

- `magit-commit-mode`, `magit-notes-mode` and `magit-rebase-mode` declare
  `Compose` forms.
- Delete their `<C-c><C-c>` and `<C-c><C-k>` bindings (12) and the
  `KillBuffer` in their bodies.
- The chord guard (design §5): a source test, like
  `gr_is_declared_once.rs`, that only `form-mode` and `table-mode` bind
  `<C-c><C-c>` / `<C-c><C-k>`.
- Confirm bodies report `Pending`; the git task settles with
  `FormSettled` (`Done`, or `Kept` when git refuses: an empty message,
  a failed hook), so a refused commit no longer loses its message.
- Audit each abort: one that only closed is deleted; one that restores
  state stays as the declared discard.
- **Tests:**
  - the existing magit commit, notes, rebase and concluding-commit
    suites, adjusted only where they asserted the old close;
  - `:w` commits;
  - `:wq` after a refused commit keeps the buffer.
- **Docs:** the magit user pages say `:w` commits.

## FM.3

Decide first: whether `refresh-action` and `fold-toggle-action` ride
this break (design §7).

- **`lattice-wit`:** `form-kind`, `form-spec`, the `form` field on
  `mode-declaration`, and the `form` / `form-settled` effects.
- **`lattice-plugin-host`:** `PluginMode` carries the spec; the names
  resolve through `bind_mode_keymap`'s path; an unknown name drops the
  form with a `warn!`.
- **SDK:** the builder field, plus the generated plugin-API reference
  (`scripts/docs-check.sh`).
- **Version:** plugin API 0.9.0 per `releasing.md`, and the user world
  (`init.wit`) checked for mode registration.
- **Tests:** a fixture guest declaring a form, driven through every entry
  point; the unknown-name skip.
- **CHANGELOG:** the break and the re-pin note for plugin authors.

## FM.4

In `lattice-org-plugin`, after 0.9.0 is published:

- `org-capture-mode` declares a `Compose` form.
- Delete its four bindings and its own close.
- Finalize reports its outcome; abort stays only if it does more than
  close (removing a draft).
- Re-pin `lattice-wit` and run the org integration suite.
- `org-clients` re-pins in the same release.
