# Shell commands — slice plan

Design: [`docs/dev/architecture/shell-command.md`](../../../architecture/shell-command.md).

Decided 2026-12-05 with Dhruva: the operator is `g!{motion}` (`!` keeps
vim's filter meaning); picking a history entry loads it onto the `:` line
unexecuted; the history is session-only until the global store exists; a
multi-line `:` line submits whole; running and filtering keep separate
histories, and `:!!` / `:{range}!!` each repeat their own; `q!` opens the
shell history and `q|` the filter history (`qf` would steal macro register
`f`); `:history` keeps named kinds, no mixed `all`.

| Slice | What                                                                                                   | Status |
|-------|--------------------------------------------------------------------------------------------------------|--------|
| SH.1  | `g!{motion}` / `g!!` / Visual `g!`: `operator:shell-execute` + `shell-exec-mode` (a minor mode on in every buffer) in `lattice-compilation`; the headerline shows a multi-line command's first line and count | ✅     |
| SH.2  | The `:` line submits every line; `:!` / `:shell-command` take the whole text, any other command refuses more than one line | ✅     |
| SH.3  | The shell history: `ShellHistoryHandle` ring in `lattice-compilation`, recorded where the shell service resolves its command; `shell-history` picker loading `!cmd`; `q!` in `shell-exec-mode`; `:history shell` (`:history <kind>` maps an unnamed kind to `<kind>-history`); the one-row `:` line shows `+N lines` for a script (TUI + GPUI); picker-init bench; the `picker-shell-history` help page (every builtin picker needs one) | ✅     |
| SH.4  | The filter history: a host ring recorded in `do_filter_lines`; `filter-history` picker (through `PickerContext`) loading `.!cmd`, the cursor at its end (see the design: a cursor before the `.` would put a typed range beside it); `q\|` beside `q:`; `:history filter`; the `picker-filter-history` help page | ✅     |
| SH.5  | `:!!` runs the last run (`:shell-command-rerun`, `lattice-compilation`); `:{range}!!` filters through the last filter (`ex:filter` with no command); `E34` on an empty ring; `!!` with anything after it refused | ✅     |
| SH.6  | User docs: `shell-command-mode.md` (`g!`, `:!!`, both histories), `ex-commands.md`, `picker.md`'s history section, the `:help` index; drop the wrong "`cmd /C` on Windows" line (runs are `sh -c` everywhere; only a filter uses `cmd /C` on Windows) | ✅     |

Order: SH.2 lands before SH.3 so a multi-line entry loads and runs whole the
moment the picker can load one. Each slice adds its CHANGELOG line and any
picker's help page; SH.6 is the rest of the pages.

Two fixes landed ahead of SH.3, each its own commit, because SH.3 depends
on them:

- `}` / `ip` / `ap` took the last paragraph of a newline-ended file to end
  a line early, so `g!ip` on it ran only its first line.
- Boot pushed a mode's declared keymap over its layer, erasing chords an
  install had bound there with `bind_operator`; giving `shell-exec-mode` a
  declared `q!` erased `g!`. The declared keymap is now laid over them.

## Notes

- The renderers change in one place: the one-row `:` line's trailing hints
  gain `+N lines`. The hint's content is the host's (`cmdline_row`); each
  peer only styles the new kind, so TUI and GPUI show the same text.
- Verify per slice with `crates/lattice-host/tests/` files the slice touches
  plus the compilation crate's tests; whole-crate suites are a batch
  operation.
