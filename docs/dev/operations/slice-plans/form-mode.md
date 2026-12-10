# Slice plan: form buffers (FM)

Design: [`docs/dev/architecture/form-mode.md`](../../architecture/form-mode.md).

| Slice | What | Status |
|---|---|---|
| FM.1 | The contract and the lifecycle, native: `Mode::form()`, `form-mode`, outcomes, every entry point, close-by-id; `write_action` removed and its three users (`llm-system`, customize, oil) moved over | ✅ |
| FM.2 | Magit's commit, notes and rebase-todo buffers declare forms; their 12 copied bindings and hand-written closes go | ✅ |
| FM.3 | WIT: `form-spec`, `refresh-action` and `fold-toggle-action` on `mode-declaration`, the outcome effects, loader; plugin API 0.9.0 | ✅ |
| FM.4a | A submit whose write fails keeps its form (the outcome after a stopped batch never landed) | ✅ |
| FM.4b | `C-c C-c` gets its own effect, `FormSubmit`; a compose form that is a file of its own keeps `:w`, `:wq` and `:x` for the file | ✅ |
| FM.4c | A form closed from Insert returns to Normal, even when its body moved focus first | ✅ |
| FM.4 | org-capture (org repo) declares its form; its 4 copied bindings and own close go; org and org-clients re-pin to 0.9.0 | 🚧 |

FM.1 removes `write_action` outright, so it cannot compile without moving
that declaration's three users with it. Those migrations are mechanical
and ship in FM.1 for that reason. FM.3 is the plugin API break, one
publish for the whole feature, which Dhruva makes. FM.4 waits on that
publish.

`report-issue` builds on FM.1: its draft declares a `Compose` form (see
[`report-issue.md`](archive/report-issue.md)).

## FM.1

- **`lattice-mode`:**
  - `FormSpec`, `FormKind`, `Mode::form()`;
  - `form-mode` (Manual, four keymap entries);
  - the implies-cascade pull-in beside refresh and fold toggle.
  - `FormSpec` holds `Cow<'static, str>` names, so a plugin's runtime
    strings fit in FM.3; `refresh_action` / `fold_toggle_action` keep
    `&'static str` until FM.3 moves them to `Cow` too.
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

Decided: `refresh-action` and `fold-toggle-action` ride this break
(design §7, 2026-12-09).

- **`lattice-wit`:** `form-kind`, `form-spec`, and the `form`,
  `refresh-action` and `fold-toggle-action` fields on `mode-declaration`
  (`modes.wit`); the `form` / `form-settled` effects and `form-outcome`
  (`types.wit`). `form-discard` stays native.
- **`lattice-mode`:** `Mode::refresh_action` / `fold_toggle_action`
  return `Option<Cow<'static, str>>`; every implementor and the host's
  two resolvers follow.
- **`lattice-plugin-host`:** `PluginModeDecl` and `PluginMode` carry the
  three declarations; `check_declared_commands` drops each unknown name
  with a `warn!` before registration (an unknown submit drops the form, an
  unknown discard only the cleanup); `boundary_effect.rs` maps the form
  effects both ways.
- **`lattice-host`:** a form's command runs a mode's action handler, else
  the command's grammar evaluation (`execute_grammar_action`, extracted
  from the dispatcher's Action gate), so a plugin's submit is its grammar
  action.
- **SDK:** nothing to add. Guests build the WIT record directly, and the
  SDK has no mode builder.
- **Version:** plugin API 0.9.0 (`cargo xtask bump-plugin-api 0.9.0`),
  prose pins by hand. The init world imports `modes`, so the CHANGELOG's
  re-pin note covers `init.rs`.
- **Tests:** `multiseam-guest` declares `multiseam-form-mode` (a compose
  form, a plugin `gr`) and `multiseam-unknown-commands-mode`;
  `lattice-host/tests/plugin_form.rs` drives `:w`, `:wq` on a kept
  submit, `C-c C-k` and `gr`, and checks the unknown-name drop; unit tests
  in `mode_host.rs` and `boundary_effect.rs`.
- **CHANGELOG:** the break and the re-pin note for plugin authors.

## FM.4a and FM.4b

Found while starting FM.4, both host-side, so neither touches the WIT:

- **FM.4a.** Org's finalize puts its outcome after its write, relying on
  a failed write stopping the batch. The lifecycle read the outcome
  before applying the batch and closed the form anyway. Every body now
  goes through one apply that keeps the form when its batch stopped.
- **FM.4b.** A capture is a draft file, and `:w` saves it
  (`org-capture-drafts.md` §2). A compose form whose buffer has a path
  keeps `:w`, `:wq` and `:x` for its file, and `C-c C-c` raises its own
  `FormSubmit` so it can still submit. Decided by Dhruva 2026-12-10 over
  a WIT flag or a third form kind: the buffer's path already says it.
  Design: `form-mode.md` §4.2.
- **FM.4c.** Org's test of filing from Insert caught it: the editor stayed
  in Insert after the form closed. Org's own close used to go through
  `BufferDelete`, which leaves Insert first; form-mode's close did not,
  and a body that focuses another buffer (org's caller, `:llm-system`'s
  session) would have left Insert in the wrong buffer anyway. A closing
  submit or discard now leaves Insert before its body runs.

## FM.4

In `lattice-org-plugin`, after 0.9.0 is published:

- `org-capture-mode` declares a `Compose` form.
- Delete its four bindings and its own close.
- Finalize reports its outcome; abort stays only if it does more than
  close (removing a draft).
- Re-pin `lattice-wit` and run the org integration suite.
- `org-clients` re-pins in the same release.
