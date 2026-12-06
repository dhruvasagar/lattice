# Editing bug queue (BQ) — slice plan

Bugs found while building `:customize` and the shell-command series,
queued on 2026-12-05 to be fixed once that series was done. None needs a
design change, so there is no design fragment: each slice is a bug, its
failing-first test, its fix and its CHANGELOG `Fixed` line, one commit.

A suspected bug is reproduced before it is fixed. One that does not
reproduce is marked ❌ with what was tried.

## Slices

| Slice | Status | What |
|---|---|---|
| BQ.1 | ✅ | `dd` on an empty line does nothing; it must delete the line. `yy` there yanked nothing either: both operators returned on the empty range before the linewise extension took in the line break. |
| BQ.2 | ✅ | In Normal mode the cursor can rest past the last character, on the line break: `$` lands there, and so does `j`/`k` onto a shorter line. From there `ciw` takes the line break and joins the next line on (reported 2026-12-05 as `$ciw`; the resting place reported 2026-12-06). Fixed as a rule of the mode, not of `$`: after every dispatch in Normal mode the host puts a cursor past the last character back on it (`Editor::rest_normal_cursor_on_a_character`), leaving the goal column alone. Motions keep targeting the line end, which `d$` and Insert need. |
| BQ.3 | ❌ | `dd` and the other operators in a read-only buffer are refused without a word; the echo line should say why. Does not reproduce: in a `read-only-mode` buffer `dd` echoes "buffer is read-only" as `x` does, now pinned by `dd_in_a_read_only_buffer_says_why_it_did_nothing`. It was seen in `*customize*` while that view was read-only; it has since become a form edited as text, so `dd` there edits. |
| BQ.4 | ✅ | oil: `cc` drops out of Insert instead of leaving the line empty to type into. Oil's invocation runner applied only an operator's top-level effect, and an operator says several things through `Effect::Many`: `cc` lost its Insert, and `dd` its yank, so `p` after it put back the wrong text. |
| BQ.5 | ✅ | The `oil.confirm-delete` option is registered but nothing reads it. It was not registered either: only the user page named it, and `:w` deleted a non-empty directory without asking. Now an oil option, default on: `:w` asks, naming the directories, before deleting one that holds something; the deleting write is a separate action the question's `y` runs. A confirm's execute half now gets its buffer's locals, which oil reads its directory from. |
| BQ.6 | ✅ | On exit, every process the editor started (LSP servers and their helpers, shell and compile runs, plugin-spawned processes) is reaped. Verify first: open a Rust file, `:q`, look for orphans re-parented to init. Reproduced: after `:q` rust-analyzer was re-parented to init and its `cargo check` ran on; `kill_on_drop` never fires because nothing drops the child at exit, and it would kill the server alone. Fixed with an exit reaper in `lattice-core::process` (`reap_on_exit` / `reap_all_on_exit`, design in `cancellation.md` §9.3b): language servers now lead their own process group, every long-lived child registers its group, and `main` reaps them once the renderer returns. |

Order is the queue's order: the two editing bugs users hit most, then the
read-only echo, then oil, then process cleanup.
