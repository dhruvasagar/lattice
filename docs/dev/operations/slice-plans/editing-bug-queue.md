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
| BQ.1 | 📝 | `dd` on an empty line does nothing; it must delete the line. |
| BQ.2 | 📝 | `$` then `ciw` at the end of a line joins the next line on (suspected; reproduce first). |
| BQ.3 | 📝 | `dd` and the other operators in a read-only buffer are refused without a word; the echo line should say why. |
| BQ.4 | 📝 | oil: `cc` drops out of Insert instead of leaving the line empty to type into. |
| BQ.5 | 📝 | The `oil.confirm-delete` option is registered but nothing reads it. |
| BQ.6 | 📝 | On exit, every process the editor started (LSP servers and their helpers, shell and compile runs, plugin-spawned processes) is reaped. Verify first: open a Rust file, `:q`, look for orphans re-parented to init. |

Order is the queue's order: the two editing bugs users hit most, then the
read-only echo, then oil, then process cleanup.
