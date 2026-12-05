# Slice plan: customize (CU)

Design: [`docs/dev/architecture/customize.md`](../../../architecture/customize.md).

| Slice | What                                                                                                                                                                                                  | Status |
|-------|-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|--------|
| CU.0  | Design fragment and this plan; §5.12.7 and §6.7 point to it                                                                                                                                           | ✅     |
| CU.1  | A startup-only option says its change needs a restart: `pending_restart`, the `:set` / `:setglobal` warning, `:describe-option`, `:reload-config`                                                     | ✅     |
| CU.2  | Oil's `:w` moves onto `Mode::write_action()` (the seam already existed, for the LLM system-prompt buffer); the `BufferKind::Oil` branch in `do_write` goes; the write action gets the buffer's locals | ✅     |
| CU.3  | `customize-mode` renders a group or mode view as TOML (design §2); `:customize` with no name is a picker; the help-page builders and `customize:` / `customize-edit:` links retire                    | ✅     |
| CU.3b | One fold per option, so `<Tab>` collapses an option's doc block                                                                                                                                       | ✅     |
| CU.4  | `:w` applies: parse, check every changed key, all or none, diagnostics on failures, re-render; `:customize-reset`; headerline state; re-render on an option change from elsewhere                     | ✅     |
| CU.5a | Live checking: an error sign on each line `:w` would refuse, the problem in the headerline                                                                                                            | ✅     |
| CU.5b | Value completion: enum values with their docs, `true` / `false`                                                                                                                                       | ✅     |
| CU.6  | `:customize-save`: `toml_edit` write to the user `lattice.toml`, refused with unapplied edits; the registry records options `init.rs` set, and saving one warns                                       | ✅     |
| CU.7a | Field spans on the display row: `lattice_core::fields` (`FieldSource`, `FieldSources`), `DisplayLine::fields` built by the cells worker, customize-mode's source                                      | ✅     |
| CU.7b | A click on a field is a text edit, resolved once in the host for both peers: a toggle writes the other value, a choice opens the value completion at the span                                         | ✅     |
| CU.7c | The paint: GPUI draws a box under each value over exactly its cells, the TUI styles the value by kind; paint bench                                                                            | ✅     |
| CU.8  | `:help customize`, the user page, design §5.12.7 and mode-architecture §6.7 reconciled with what landed                                                                                               | ✅     |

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

Read-only until CU.4 wires `:w` (`read-only-mode` implied). The buffer is
`toml-mode` with `customize-mode` as a minor (design §2, §7).

Folds moved to CU.3b: the views that fold today get their blocks from a
grouped buffer's structure, and a TOML buffer has none to give, so one fold
per option needs a fold source of its own rather than a line in this slice.

Found while testing, fixed here:

- Five option groups (`magit`, `notifications`, `project`, `pane`, `plugin`)
  were declared but never linked into `GROUP_DECLS`, so `:customize` (old and
  new) refused them. The picker test, which asks for every customizable
  option's group, caught it.
- `display.indent-guides` is a value and the parent of two more options, which
  no TOML can write as dotted keys; such names render as one quoted key.

Tests: `customize_view.rs` (lattice-host): every view the picker lists renders
TOML that reads back as the values the registry holds, each accepted by its
option, and loads through `load_file` without a warning (no option holds a
list or record today, so "a composite renders" is covered by the loop rather
than by a case); the picker lists every group with a customizable option and
opens the one accepted; a re-open shows values `:set` since, and leaves the
buffer clean; `dd` changes nothing; unknown names open nothing; a mode view
says what the mode sets; `Effect::Customize` opens the same view.
`sticky_context_layer.rs` covers a plugin namespace.

## CU.3b

The value line now comes first and its comments after it, so a fold starts on
the line the cursor is on (design §2): the fold source reads the view's text
on each recompute (`view::option_folds`), registered through the
`FoldOverlayService` by the mode's activation and removed by its guard. The
fold's identity is the option's name. `<Tab>` is the shared
`foldable-view-mode` toggle (`fold_toggle_action`), with no handler of the
view's own.

Tests: `option_folds` (spans, a key with no comments, identity across a
move); `customize_view.rs` `tab_on_a_value_folds_its_doc_and_the_fold_survives_a_refresh`.

## CU.4

Tests, including the failures: one bad value among good ones applies none and
puts a diagnostic on its line; a TOML syntax error applies none; a removed line
changes nothing; an unknown key is refused; a startup-only option written here
gives CU.1's warning; an option `:set` elsewhere while the view is open shows
in it without a keypress.

Landed as: `ErasedOption::check` in lattice-config (`parse_and_set` split at
the store, so the check and the set cannot disagree); `customize/apply.rs`
(read the text back: changes, refusals, the `:set` spelling of each value);
`customize/rows.rs` (the headerline and the refusal rows, one virtual-row
provider per open view, on the rows worker); the sync from `OptionChanged`
through the inbound primitive, so a value changed elsewhere shows without a
keypress. The view lost its read-only declarations.

The headerline's change count is live already, computed off-thread from the
snapshot, because the headerline is always shown and only its words change.
Refusal rows are from the last `:w` only: CU.5's live checking must mark lines
without adding rows (design §4).

`gr` and re-open keep a view's unapplied edits rather than re-reading over
them; a sync for a view with edits only recounts its headerline.

Tests (`customize_view.rs`): apply; one refused value applies none, marked
under its line; not-TOML applies none; an unknown key is refused; a deleted
line changes nothing; a startup-only option says it needs a restart;
`:customize-reset` then `:w`; `gr` keeps unapplied edits; an option changed
elsewhere shows without a keypress (asserts the wake, then one tick).

## CU.5a / CU.5b

CU.5 split in two when it was built: the live marks and the completion source
share nothing but the view, and each is reviewable alone.

CU.5a: the rows provider already ran `:w`'s check on each text version for
the headerline's count; it now keeps the lines that check fails on in the
view's marks, and `customize-mode`'s `gutter_decorations` maps them to the
built-in `diagnostic.error` sign. The headerline names the first problem.
No new host seam: the mode instance holds the marks the gutter reads. Test:
`a_value_w_would_refuse_is_marked_in_the_gutter_without_moving_the_text`
(sign on the line, headline, row count unchanged, cleared once fixed).

CU.5b: `customize/complete.rs`, a sync completion source over the option on
the cursor's line (`enumerate_values_with_docs`, or `true` / `false`); the
mode implies `completion-mode`, which a synthetic buffer does not get by
itself. Paths dropped from the slice: a path option has no fixed set to
offer, and path completion is its own mode. Found while testing, fixed
here: the host's "inside a string only paths complete" rule fired in buffers
without the path source and silenced every source there; it now requires the
buffer to have the path source. Test: `a_value_completes_from_what_its_option_allows`
(quoted and bare enum values, a bool, the doc carried).

Live checking runs off the keystroke path; the test asserts the diagnostic
appears without another key, the way async results are tested. It marks a line
without adding a row (a sign, or end-of-line text): a row that came and went
per keystroke would move the text below it.

## CU.6

The plan had tests run on a temporary config home. They name the file instead,
through `:customize-save <file>`: the config home is read from the environment,
which a test cannot set safely beside others running in the same process, and
writing another file is worth having on its own. The registry already held what
`init.rs` sets (`HeldSource::Init`, for options a plugin registers later), so
recording it meant a query, `ConfigRegistry::held_by`, not new state.

The review found the mode read the file at the raw path while the host wrote
the path resolved against `:cd`'s directory, so `~/x.toml` read nothing and
then replaced the file with only the changed values. The path is now resolved
once, and a relative one is refused. It also found the merge read only one key
form; it now reads as the loader does and writes back in the file's form.

Tests: `save.rs` unit tests (comments kept, a key added above the tables, what
the file already means not written, a default the file overrides written back,
a whole-name key, each key form, a `[table]` / `[[array]]` value, a value the
loader rejects, the report following the write, the `init.rs` warning); in
`customize_view.rs`, a save to disk and a second save writing nothing, the
refusals (unapplied edits, a file open with unsaved changes, a relative path),
and the `init.rs` line and warning.

## CU.7

Both peers in lock step: the field decorations are host-side content and only
the paint differs. Tests: the click-to-edit path as a peer-conformance scenario
run by both peers; the widgets occupy the value's cells exactly. Bench: the
per-frame field paint for a full view.

Decided 2026-12-05 (Dhruva): fields live on the display row, built by the cells
worker, rather than coming from a per-frame `Mode` method; a choice opens the
value completion at the span (design §5). Split in three so each lands green.

### CU.8

`docs/user/customize.md` is the view's page, so `:help customize` opens
it; it took over the section `options.md` carried, which now points to it,
and the site lists it after Options. design.md §5.12.7 and
mode-architecture §6.7 now describe what was built (the text is the form,
`:w` all-or-none, `:customize-save` through `toml_edit`, fields in place of
per-type widgets) rather than the pre-build sketch.

### CU.7c

The value's look is shared, the widget is the window peer's. The cells
worker lays a `Style::Element` span per field over the line's spans (first
match wins), from five builtin theme elements: `field.toggle.on` / `.off`,
`field.choice`, `field.text`, and `field.widget` for the widget's fill. Both
peers already resolve element runs, so the terminal styles values by kind
with no renderer change, and the colours follow a theme switch the way
syntax does.

The window peer adds the widget in `overlay_quads_for_row`: a rounded body in
`field.widget`'s bg and a rounded outline in the kind's fg, over exactly the
value's combined columns (`push_field_quads`), pushed under every highlight.
They ride the existing `(start, end, colour)` quad as flag bits
(`OVERLAY_FIELD`, `OVERLAY_FIELD_EDGE`), as `OVERLAY_STRIKE` does, so the
wrap and pan splitters carry them untouched. The widgets are read from the
display matrix, which the window peer holds for the active pane; an inactive
pane shows the values coloured, without widgets.

Departure from §5's sketch: no checkbox or ▾ glyph. The value's text stays
visible under a tinted, outlined box, because those characters are what `cw`
and `x` act on, and a ▾ needs a cell the value does not have. A glyph widget
that hides the text is a possible follow-up.

Accepted limits, from review: a field that soft-wrap splits is outlined on
each of its rows, as two boxes; and a tab earlier on the line counts as one
column, so a widget after it sits short of its value. The second is shared
by every overlay quad in the window peer (`byte_to_combined_col` counts
chars), so it is that function's to fix, not the widget's. Neither occurs in
a customize view.

Bench: `editor_element_frame_with_fields` (24 / 60 / 120 rows, one widget per
row). Tests: `a_values_text_takes_its_kinds_theme_element` (host: the row's
runs, and a toggle reads as on at once), `a_field_widget_covers_exactly_its_values_columns`
and `a_concealed_field_gets_no_widget` (GPUI).

### CU.7b

The click is resolved in the host's `MouseGoto` arm, after the cursor moves,
beside the help-link follow, so both peers share it. A toggle's other text
comes from `FieldSource::toggled`, whose default swaps `true` and `false`. A
choice reuses the value completion, marked as a field's
(`InsertCompletionState::on_field`), with the cursor at the value's start so
the query starts empty and lists every value. Accepting reads the field from
the line again, deletes what is left of the old value after the cursor, then
inserts the pick through whichever accept path the candidate takes, and
leaves Insert; if the cursor has left the value it picks nothing. Counting
the old value's bytes at click time was the first cut; review showed a
cursor move made that count delete the wrong text. A click ends the offer.
Typing that closes the popup (a space, Backspace past the start) leaves the
user in Insert editing the text, as typing does anywhere. Tests in
`customize_view.rs`: a toggle click edits and `:w` applies it, a choice click
offers every value and the pick replaces the old one, cancelling changes
nothing, typing or moving within the offer still replaces the whole value,
`<C-Space>` keeps the offer the field's, a click elsewhere ends it, one `u`
undoes a pick, a click beside a field only moves the cursor.

### CU.7a

The stamp of a buffer's source is added into the matrix's syntax axis rather
than a new `MatrixVersion` axis: fields are rebuild-class, as the static spans
and diff refinement already added there are, and a new axis would touch every
literal that builds one. Tests: `fields.rs` (registry stamps, the click lookup)
in lattice-core; the value extent in customize's `fields.rs`; in
`customize_view.rs`, each value a field of its option's kind, a field following
its text through an edit and a line added above, the source removed with the
view.
