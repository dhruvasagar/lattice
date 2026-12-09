# Slice plan: form buffers (FM)

Design: [`docs/dev/architecture/form-mode.md`](../../architecture/form-mode.md).

| Slice | What | Status |
|---|---|---|
| FM.1 | The contract and the lifecycle, native: `Mode::form()`, `form-mode`, outcomes, every entry point, close-by-id; `write_action` removed and its three users (`llm-system`, customize, oil) moved over | 📝 |
| FM.2 | Magit's commit, notes and rebase-todo buffers declare forms; their 12 copied bindings and hand-written closes go | 📝 |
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
  - the implies-cascade pull-in beside refresh and fold toggle;
  - `refresh_action` and `fold_toggle_action` return `Option<&str>`.
- **`lattice-grammar`:**
  - `Effect::Form(FormOutcome)` and `Effect::FormSettled { buffer,
    outcome }`;
  - both are host-applied;
  - both are listed in `effect_completeness.rs`;
  - both peers' classifiers are audited in the same commit (`grep -rn
    'Effect::Form' crates/lattice-ui-gpui crates/lattice-ui-tui`).
- **`lattice-host`:**
  - spec resolution (most specific wins);
  - the `action:form-submit` / `action:form-discard` rewrite;
  - the lifecycle table for `:w`, `:wq`, `:x`, `ZZ`, `:q`, `:q!`,
    `C-c C-c` and `C-c C-k`;
  - close-by-id after the body's effects;
  - mark clean;
  - pending state per form;
  - `:wa` and `:wqa` skip forms;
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
  - `:wa` and `:wqa`;
  - table realign.
  - The existing suites for `llm-system`, customize and oil run
    unchanged apart from closing.
- **Docs:**
  - user page `docs/user/form-mode.md`;
  - `customize-mode.md`, the llm user pages and oil's page say `C-c C-c`
    and `C-c C-k` work;
  - `mode-architecture.md` §5.5 names `form()` beside `refresh_action`;
  - CHANGELOG.

## FM.2

- `magit-commit-mode`, `magit-notes-mode` and `magit-rebase-mode` declare
  `Compose` forms.
- Delete their `<C-c><C-c>` and `<C-c><C-k>` bindings (12) and the
  `KillBuffer` in their bodies.
- Confirm bodies report `Submitted`, or `Kept` when git refuses: an
  empty message, a failed hook.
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
