# Slice plan: opening the file under the cursor (GF)

Design: [`docs/dev/architecture/goto-file.md`](../../architecture/goto-file.md).

| Slice | What | Status |
|---|---|---|
| GF.1 | `DoEditOutcome::NotText` from the failed UTF-8 read; `Editor::external_opener` as the one way to the system's handler, replaceable in tests | ✅ |
| GF.2 | `gf`, `gF`, `<C-w>f`, `gx`, and Visual `gf` / `gF` / `gx`: name reading, the file / project / cwd lookup, `NotText` and URLs to the system's handler, jumps, user page, CHANGELOG | ✅ |
| GF.3 | Language-aware lookup (`suffixesadd`-style): a per-buffer option the language modes set, read by `find` | 📝 |

## GF.1

Groundwork with no change a user sees: `:e` on a non-text file reports
the same error. Test: `opening_a_file_that_is_not_text_says_so`
(lattice-host), which fails when the outcome is reported as `Failed`.

## GF.2

- Pure parsing and lookup in `lattice-host::goto_file`, with unit tests
  for each name form, the position forms, URLs, Windows drives (run on
  every platform through a `windows` parameter), selections and the
  lookup order.
- Behaviour as peer-conformance scenarios
  (`peer_conformance/goto_file.rs`), run by both the terminal and the
  window peers through their real key paths: beside-the-file and
  project lookup with `<C-o>` back, `gF` line and column, `gF` inside
  the open file with unsaved changes, `<C-w>f`, a missing name (no
  split, no jump), a non-text file to the system with the split undone,
  `gx` and `gf` on a URL, Visual charwise and linewise with a spaced
  name, and a mode's own `gx` (the image viewer's) winning.

Found while testing, not fixed here: a count in Visual mode is dropped
(`v3l` moves one character; `3l` in Normal moves three).

## GF.3

Not started. Needs a design decision on the option's shape (a list of
suffixes as vim has, or a function a language mode supplies) before it
is sliced.
