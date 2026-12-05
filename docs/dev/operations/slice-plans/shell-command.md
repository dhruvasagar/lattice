# Shell commands — slice plan

Design: [`docs/dev/architecture/shell-command.md`](../../architecture/shell-command.md).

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
| SH.3  | The shell history: `ShellHistoryHandle` ring in `lattice-compilation`, recorded where the shell service resolves its command; `shell-history` picker loading `!cmd`; `q!` in `shell-exec-mode`; `:history shell` (`:history <kind>` maps an unnamed kind to `<kind>-history`); the one-row `:` line shows `+N lines` for a script (TUI + GPUI); picker-init bench | 📝     |
| SH.4  | The filter history: a host ring recorded in `do_filter_lines`; `filter-history` picker (through `PickerContext`) loading `.!cmd`, the cursor before the `.`; `q\|` beside `q:`; `:history filter` | 📝     |
| SH.5  | `:!!` runs the last run; `:{range}!!` filters through the last filter; `E34` on an empty ring            | 📝     |
| SH.6  | User docs: `shell-command-mode.md` (`g!`, `:!!`, both histories), `ex-commands.md`, `picker.md` and `picker-shell-history.md` / `picker-filter-history.md` pages, `:help` index | 📝     |

Order: SH.2 lands before SH.3 so a multi-line entry loads and runs whole the
moment the picker can load one. Each slice adds its CHANGELOG line; SH.6 is
the pages.

## Notes

- Neither renderer changes: the operator, the ring, the picker and the `:`
  line are host or mode machinery both peers already draw.
- Verify per slice with `crates/lattice-host/tests/` files the slice touches
  plus the compilation crate's tests; whole-crate suites are a batch
  operation.
