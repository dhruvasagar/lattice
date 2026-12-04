# Slice plan: customize (CU)

Design: [`docs/dev/architecture/customize.md`](../../architecture/customize.md).

| Slice | What | Status |
|---|---|---|
| CU.0 | Design fragment and this plan; §5.12.7 and §6.7 point to it | ✅ |
| CU.1 | A startup-only option says its change needs a restart: `pending_restart`, the `:set` / `:setglobal` warning, `:describe-option`, `:reload-config` | ✅ |
| CU.2 | Oil's `:w` moves onto `Mode::write_action()` (the seam already existed, for the LLM system-prompt buffer); the `BufferKind::Oil` branch in `do_write` goes; the write action gets the buffer's locals | ✅ |
| CU.3 | `customize-mode` renders a group or mode view as TOML (design §2), one fold per option; `:customize` with no name is a picker; the help-page builders and `customize:` / `customize-edit:` links retire | 📝 |
| CU.4 | `:w` applies: parse, check every changed key, all or none, diagnostics on failures, re-render; `:customize-reset`; headerline state; re-render on an option change from elsewhere | 📝 |
| CU.5 | Help while editing: value completion (enum values with docs, bools, paths), live per-line checking | 📝 |
| CU.6 | `:customize-save`: `toml_edit` write to the user `lattice.toml`, refused with unapplied edits; the registry records options `init.rs` set, and saving one warns | 📝 |
| CU.7 | Field decorations: the mode publishes typed value spans; GPUI paints checkbox / chip / field in the same cells; a click in either peer is a text edit; paint bench | 📝 |
| CU.8 | `:help customize`, the user page, design §5.12.7 and mode-architecture §6.7 reconciled with what landed | 📝 |

Each slice adds its own CHANGELOG entry when a user sees the change.

## CU.1

`258694d2`. Tests: `startup_only_options_say_they_need_a_restart.rs`
(lattice-host) and the loader's
`a_startup_only_change_waits_for_a_restart_and_says_if_it_is_kept` /
`a_startup_only_option_that_changed_is_named` (lattice-config).

## CU.2

The plan assumed the seam had to be added; `Mode::write_action()` already
existed for the LLM system-prompt form, but ran its handler without the
buffer's locals, which oil needs (its directory and the snapshot `:w` diffs
against). It now passes them, as the chord path does. Oil's handler returns
`Effect::OilNavigate` focused on the cursor's entry, so the re-list after an
apply keeps the cursor on that entry. `:w <path>` in oil now writes a copy
rather than applying, which is the seam's rule for every form.

Tests: `oil_write_is_the_modes.rs` (an apply through the real `:w`, the cursor
following its entry, `:w <path>` applying nothing); the read-only refusal in
`oil_lists_from_its_source.rs` now goes through `:w`; `llm_system_write.rs`
unchanged.

## CU.3

Read-only until CU.4 wires `:w` (`read-only-mode` implied, so `dd` says why).
Tests: the TOML of a view parses back to the values the registry holds, for a
native group, a plugin namespace and a mode view; a composite renders as a TOML
value the option's own parser accepts; the picker lists every group and every
mode with a customizable option.

## CU.4

Tests, including the failures: one bad value among good ones applies none and
puts a diagnostic on its line; a TOML syntax error applies none; a removed line
changes nothing; an unknown key is refused; a startup-only option written here
gives CU.1's warning; an option `:set` elsewhere while the view is open shows
in it without a keypress.

## CU.5

Live checking runs off the keystroke path; the test asserts the diagnostic
appears without another key, the way async results are tested.

## CU.6

Tests on a temporary config home: comments, order and tables survive a save; a
dotted key the file lacks is added; the project file is never written; a save
with unapplied edits is refused; an option `init.rs` set warns.

## CU.7

Both peers in lock step: the field decorations are host-side content and only
the paint differs. Tests: the click-to-edit path as a peer-conformance scenario
run by both peers; the widgets occupy the value's cells exactly. Bench: the
per-frame field paint for a full view.
