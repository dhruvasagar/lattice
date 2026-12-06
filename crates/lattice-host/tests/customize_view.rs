//! `:customize` shows a group of options as a `lattice.toml` buffer.
//!
//! The text being valid `lattice.toml` is the property the rest of the design
//! stands on: `:w` will apply it by parsing it, and `:customize-save` will write
//! it back to the user's file. So the round trip is checked for every view the
//! picker lists, through the same loader `lattice.toml` goes through, and not
//! for a hand-picked one.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_grammar::Args;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;
use lattice_mode::modes::customize::{CustomizeMode, OPEN_ACTION, PICKER_SOURCE, view};

fn boot() -> Editor {
    lattice_plugin_loader::disable_autoload();
    Editor::boot(CoreDocument::from_text("scratch\n"))
}

/// Run an ex line, then the actions it queued, as the runtime does after a
/// command (an edit an action returns is one of them).
fn ex(editor: &mut Editor, line: &str) -> DispatchOutcome {
    let mut out = DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
    let mut queued: std::collections::VecDeque<_> = out.next_actions.drain(..).collect();
    while let Some(action) = queued.pop_front() {
        queued.extend(editor.dispatch(action).next_actions);
    }
    out
}

fn text(editor: &Editor) -> String {
    editor.document.snapshot().buffer.as_string()
}

fn echo(editor: &Editor) -> String {
    editor
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

fn active_name(editor: &Editor) -> Option<String> {
    editor.buffers.name_of(editor.active_pane_buffer_id())
}

/// The text of the buffer named `name`, open or not.
fn text_of(editor: &Editor, name: &str) -> String {
    let id = editor.buffers.by_name(name).expect("the view is open");
    editor
        .buffers
        .document_handle(id)
        .expect("the view is a document")
        .snapshot()
        .buffer
        .as_string()
}

fn dirty(editor: &Editor) -> bool {
    editor.document.dirty()
}

fn option(editor: &Editor, name: &str) -> String {
    editor.config.lookup(name).unwrap().get_formatted()
}

/// The rows beside the active view: its headerline first, then the
/// refusals under their lines, as `(anchor line, text)`.
fn rows(editor: &Editor) -> Vec<(u32, String)> {
    editor
        .virtual_row_providers
        .snapshot(editor.active_pane_buffer_id())
        .iter()
        .flat_map(|p| p.collect())
        .map(|row| {
            let text = row
                .cells
                .iter()
                .filter_map(|c| char::from_u32(c.codepoint))
                .collect::<String>();
            (row.anchor_line, text)
        })
        .collect()
}

fn headline(editor: &Editor) -> String {
    rows(editor)
        .first()
        .map(|(_, t)| t.clone())
        .unwrap_or_default()
}

fn line_of(editor: &Editor, starts: &str) -> u32 {
    text(editor)
        .lines()
        .position(|l| l.starts_with(starts))
        .unwrap_or_else(|| panic!("no line starts with {starts:?}")) as u32
}

fn modes_here(editor: &Editor) -> (Option<String>, Vec<String>) {
    let modes = editor
        .active_modes
        .get(&editor.active_pane_buffer_id())
        .expect("the view has modes");
    (
        modes.major().map(|m| m.as_str().to_string()),
        modes
            .minors()
            .iter()
            .map(|m| m.as_str().to_string())
            .collect(),
    )
}

/// `:customize window` opens `*customize:window*`: TOML, in `toml-mode` with
/// `customize-mode` on it, each option's value on its own line under its doc,
/// and the cursor on the first value.
#[test]
fn customize_a_group_opens_its_options_as_toml() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");

    assert_eq!(active_name(&editor).as_deref(), Some("*customize:window*"));
    let (major, minors) = modes_here(&editor);
    assert_eq!(major.as_deref(), Some("toml-mode"));
    assert!(
        minors
            .iter()
            .any(|m| m == CustomizeMode::mode_id().as_str()),
        "{minors:?}"
    );
    let body = text(&editor);
    assert!(body.starts_with("# customize :: window — "), "{body}");
    assert!(
        body.contains("\nui.window.decorations = \"full\"\n"),
        "{body}"
    );
    assert!(
        body.contains("\nui.window.start-maximized = false\n"),
        "{body}"
    );
    assert!(
        body.contains("# default full · default · one of "),
        "the default, the source and the allowed values: {body}"
    );
    let line = body.lines().nth(editor.cursor.line as usize).unwrap_or("");
    assert!(
        line.starts_with("ui.window.decorations = "),
        "the cursor starts on the first value, not in the header: {line:?}"
    );
}

/// An option `:set` this session says so, and opening the view again shows the
/// value it holds now rather than the one it held when the view was first
/// opened.
#[test]
fn opening_a_view_again_shows_the_values_as_they_are_now() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let _ = ex(&mut editor, "b 1");
    let _ = ex(&mut editor, "set ui.window.start-maximized=true");
    let _ = ex(&mut editor, "customize window");

    let body = text(&editor);
    assert!(
        body.contains("\nui.window.start-maximized = true\n"),
        "re-read on open: {body}"
    );
    assert!(
        !editor.document.dirty(),
        "a re-render is the view's baseline, not an unapplied edit"
    );
    assert!(
        body.contains("# default false · set this session"),
        "{body}"
    );
}

/// A name that is no group, namespace or mode opens nothing and says so.
#[test]
fn an_unknown_name_opens_nothing() {
    let mut editor = boot();
    let before = editor.active_pane_buffer_id();
    let _ = ex(&mut editor, "customize no-such-group");
    assert_eq!(editor.active_pane_buffer_id(), before);
    assert!(
        echo(&editor).contains("no group or mode named `no-such-group`"),
        "{}",
        echo(&editor)
    );
    let _ = ex(&mut editor, "customize no-such-mode");
    assert_eq!(editor.active_pane_buffer_id(), before);
    assert!(
        echo(&editor).contains("no mode named `no-such-mode`"),
        "{}",
        echo(&editor)
    );
}

/// A mode's view lists what the mode sets, and says the mode outranks the
/// global value while it is active.
#[test]
fn a_mode_view_says_what_the_mode_sets() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize line-numbers-mode");
    let body = text(&editor);
    assert!(body.contains("\nnumber = "), "{body}");
    assert!(
        body.contains("# while the mode is active it sets true, over the value here"),
        "{body}"
    );
}

/// Every view's text parses back to the values the registry holds, each value
/// is one its option accepts, and the whole text loads through the
/// `lattice.toml` loader without a warning — for every view the picker lists:
/// native groups, plugin namespaces and modes.
#[test]
fn every_view_is_lattice_toml_that_reads_back_as_what_it_shows() {
    let editor = boot();
    let config = &editor.config;
    let modes = editor.mode_registry.load();
    let entries = view::entries(config, &modes);
    let dir = tempfile::tempdir().unwrap();
    let mut checked = 0;
    for entry in &entries {
        let resolved = view::resolve(&entry.name, config, &modes)
            .unwrap_or_else(|e| panic!("{}: {e}", entry.name));
        assert_eq!(resolved.options.len(), entry.count, "{}", entry.name);
        let body = view::render(&resolved, config);
        let tree: toml::Table = toml::from_str(&body)
            .unwrap_or_else(|e| panic!("{} is not TOML: {e}\n{body}", entry.name));
        for item in &resolved.options {
            let option = &item.option;
            let raw = view::value_in(&tree, option.name())
                .unwrap_or_else(|| panic!("{}: `{}` is missing", entry.name, option.name()));
            let value = lattice_config::schema::toml_to_config_value(raw)
                .unwrap_or_else(|e| panic!("{}: {e}", option.name()));
            assert_eq!(value, option.get_value(), "{}", option.name());
            option
                .set_value(&value)
                .unwrap_or_else(|e| panic!("{} refuses its own value: {e}", option.name()));
            checked += 1;
        }
        let path = dir.path().join(format!("{}.toml", entry.name));
        std::fs::write(&path, &body).unwrap();
        let loaded = lattice_config::load_file(config, &path, &[]);
        assert!(
            loaded.messages.is_empty(),
            "{} does not load as lattice.toml: {:?}",
            entry.name,
            loaded.messages
        );
    }
    // Every option, so a list or record option is covered the day one
    // exists; none holds one today (list-shaped options hold strings).
    assert!(checked > 50, "only {checked} options checked");
}

/// The picker lists every group with a customizable option and every mode
/// that sets one, and accepting a row opens that view.
#[test]
fn the_picker_lists_every_view_and_opens_the_one_accepted() {
    let mut editor = boot();
    let entries = view::entries(&editor.config, &editor.mode_registry.load());
    for decl in lattice_config::OPTION_DECLS
        .iter()
        .filter(|d| d.customizable)
    {
        assert!(
            entries.iter().any(|e| e.name == decl.group_name),
            "group `{}` (of `{}`) is missing",
            decl.group_name,
            decl.name
        );
    }
    assert!(entries.iter().any(|e| e.name == "line-numbers-mode"));
    assert!(entries.iter().all(|e| e.count > 0));

    let out = ex(&mut editor, "customize");
    assert!(
        out.effects.iter().any(|e| matches!(
            e,
            lattice_grammar::Effect::OpenPicker { source, .. } if source == PICKER_SOURCE
        )),
        "{:?}",
        out.effects
    );
    let _ = editor.open_picker(PICKER_SOURCE.to_string(), Vec::new());
    let picker = editor.picker.as_mut().expect("the picker opened");
    let _ = picker.paste_query("window");
    while picker
        .selected_candidate()
        .is_some_and(|c| c.raw.text != "window")
    {
        picker.select_next();
    }
    let _ = editor.do_picker_accept();
    assert_eq!(active_name(&editor).as_deref(), Some("*customize:window*"));
}

/// A plugin opens a view with `Effect::Customize`, which runs the same action
/// `:customize` does.
#[test]
fn a_plugins_customize_effect_opens_the_same_view() {
    let mut editor = boot();
    let _ = editor.invoke_command_named(OPEN_ACTION, Args::String("window".into()));
    let by_action = text(&editor);
    let _ = ex(&mut editor, "b 1");
    let _ = editor.handle_effect(lattice_grammar::Effect::Customize {
        name: Some("window".into()),
    });
    assert_eq!(active_name(&editor).as_deref(), Some("*customize:window*"));
    assert_eq!(text(&editor), by_action);
}

/// `:w` applies every value the text changes, through `:set`, and reads the
/// values back: the option holds the new value, the buffer is clean, and the
/// echo names what was applied.
#[test]
fn w_applies_the_values_the_text_changes() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    assert_eq!(headline(&editor).trim(), "no changes");
    let _ = ex(
        &mut editor,
        "%s/start-maximized = false/start-maximized = true/",
    );
    assert!(dirty(&editor), "an edit waits for :w");
    assert_eq!(option(&editor, "ui.window.start-maximized"), "false");
    assert_eq!(headline(&editor).trim(), "1 changed · :w applies");

    let _ = ex(&mut editor, "w");

    assert_eq!(option(&editor, "ui.window.start-maximized"), "true");
    assert!(!dirty(&editor), "applied text is the view's baseline");
    assert!(
        text(&editor).contains("# default false · set this session"),
        "read back after applying: {}",
        text(&editor)
    );
    assert_eq!(
        echo(&editor),
        "customize: applied ui.window.start-maximized"
    );
    assert_eq!(headline(&editor).trim(), "no changes");
}

/// One value its option refuses means nothing applies, the good change
/// included; the refused line is marked, and the buffer keeps the edits.
#[test]
fn one_refused_value_applies_none() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let _ = ex(
        &mut editor,
        "%s/start-maximized = false/start-maximized = true/",
    );
    let _ = ex(
        &mut editor,
        "%s/decorations = \"full\"/decorations = \"nonee\"/",
    );

    let _ = ex(&mut editor, "w");

    assert_eq!(option(&editor, "ui.window.start-maximized"), "false");
    assert_eq!(option(&editor, "ui.window.decorations"), "full");
    assert!(dirty(&editor), "refused text stays as it was typed");
    assert!(
        echo(&editor).starts_with("customize: nothing applied: ui.window.decorations: "),
        "{}",
        echo(&editor)
    );
    let line = line_of(&editor, "ui.window.decorations = ");
    let rows = rows(&editor);
    assert!(
        rows.iter()
            .any(|(at, text)| *at == line && text.contains("✗ not applied: ")),
        "the refusal is under its line: {rows:?}"
    );
    assert!(rows[0].1.contains("1 not applied"), "{rows:?}");
}

/// Text that is not TOML applies nothing and says so.
#[test]
fn text_that_is_not_toml_applies_none() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let _ = ex(
        &mut editor,
        "%s/start-maximized = false/start-maximized = tru/",
    );
    let _ = ex(&mut editor, "w");
    assert_eq!(option(&editor, "ui.window.start-maximized"), "false");
    assert!(echo(&editor).contains("not TOML"), "{}", echo(&editor));
    assert!(dirty(&editor));
}

/// A key that is not one of the view's options is refused, not applied
/// somewhere else.
#[test]
fn a_key_the_view_does_not_show_is_refused() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let before = option(&editor, "tabstop");
    let _ = ex(
        &mut editor,
        "%s/ui.window.start-maximized = false/tabstop = 2/",
    );
    let _ = ex(&mut editor, "w");
    assert_eq!(option(&editor, "tabstop"), before);
    assert!(
        echo(&editor).contains("`tabstop` is not an option of this view"),
        "{}",
        echo(&editor)
    );
}

/// A deleted line asks for nothing: the option keeps its value, and the
/// view, read back, shows the line again.
#[test]
fn a_deleted_line_changes_nothing() {
    let mut editor = boot();
    let _ = ex(&mut editor, "set ui.window.start-maximized=true");
    let _ = ex(&mut editor, "customize window");
    let _ = ex(&mut editor, "g/^ui.window.start-maximized/d");
    let _ = ex(&mut editor, "w");
    assert_eq!(option(&editor, "ui.window.start-maximized"), "true");
    assert_eq!(echo(&editor), "customize: nothing to apply");
    assert!(text(&editor).contains("\nui.window.start-maximized = true\n"));
}

/// An option read only at startup says, after `:w`, that it waits for a
/// restart — the same notice `:set` gives.
#[test]
fn a_startup_only_option_says_it_needs_a_restart() {
    let mut editor = boot();
    // The window peer marks it when it reads it; a bare editor has no window.
    editor.config.mark_startup_only("ui.window.decorations");
    let _ = ex(&mut editor, "customize window");
    let _ = ex(
        &mut editor,
        "%s/decorations = \"full\"/decorations = \"none\"/",
    );
    let _ = ex(&mut editor, "w");
    assert_eq!(option(&editor, "ui.window.decorations"), "none");
    assert!(
        echo(&editor).contains("ui.window.decorations needs a restart"),
        "{}",
        echo(&editor)
    );
}

/// `:customize-reset` puts the option's default on the cursor's line, as an
/// edit `:w` applies.
#[test]
fn customize_reset_writes_the_default_for_w_to_apply() {
    let mut editor = boot();
    let _ = ex(&mut editor, "set ui.window.start-maximized=true");
    let _ = ex(&mut editor, "customize window");
    editor.cursor =
        lattice_protocol::position::Position::new(line_of(&editor, "ui.window.start-maximized"), 0);
    let _ = ex(&mut editor, "customize-reset");
    assert!(
        text(&editor).contains("\nui.window.start-maximized = false\n"),
        "{}",
        text(&editor)
    );
    assert_eq!(option(&editor, "ui.window.start-maximized"), "true");
    let _ = ex(&mut editor, "w");
    assert_eq!(option(&editor, "ui.window.start-maximized"), "false");

    editor.cursor = lattice_protocol::position::Position::new(0, 0);
    let _ = ex(&mut editor, "customize-reset");
    assert!(
        echo(&editor).contains("not on an option's line"),
        "{}",
        echo(&editor)
    );
}

/// Type `keys` in Normal mode as one chord sequence, the way `gr` arrives
/// from a keyboard: through the shared `refreshable-view-mode` binding.
fn press(editor: &mut Editor, keys: &str) {
    let mut partial = Vec::new();
    for c in keys.chars() {
        let _ = editor.dispatch_chord(lattice_protocol::chord::KeyChord::char(c), &mut partial);
    }
}

/// The question on screen, if a dialog is open.
fn question(editor: &Editor) -> Option<String> {
    editor
        .picker
        .as_ref()
        .and_then(|p| p.transient.as_ref())
        .map(|t| t.title.clone())
}

/// A view with one edit `:w` has not applied.
fn edited_view() -> (Editor, String) {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let _ = ex(
        &mut editor,
        "%s/start-maximized = false/start-maximized = true/",
    );
    let edited = text(&editor);
    (editor, edited)
}

/// `gr` over edits `:w` has not applied asks before it throws them away,
/// rather than doing nothing; `n` keeps them.
#[test]
fn gr_over_unapplied_edits_asks_and_no_keeps_them() {
    let (mut editor, edited) = edited_view();

    press(&mut editor, "gr");

    assert_eq!(
        question(&editor).as_deref(),
        Some("Discard 1 change :w has not applied, and read the values again?"),
        "echo: {}",
        echo(&editor)
    );
    assert_eq!(text(&editor), edited, "nothing is lost before the answer");
    press(&mut editor, "n");
    assert_eq!(question(&editor), None);
    assert_eq!(text(&editor), edited);
    assert!(dirty(&editor), "the edit still waits for :w");
}

/// `y` reads the values again over the edits, and applies none of them.
#[test]
fn gr_then_yes_reads_the_values_again() {
    let (mut editor, _) = edited_view();

    press(&mut editor, "gr");
    press(&mut editor, "y");

    assert_eq!(question(&editor), None);
    assert!(
        text(&editor).contains("\nui.window.start-maximized = false\n"),
        "{}",
        text(&editor)
    );
    assert!(!dirty(&editor), "the view is its values again");
    assert_eq!(option(&editor, "ui.window.start-maximized"), "false");
}

/// A view with nothing unapplied is read again at once: `gr` asks only when
/// there is something to lose. The option is set behind the view's back, so
/// only `gr` can bring the new value in.
#[test]
fn gr_on_a_clean_view_reads_the_values_without_asking() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    editor
        .config
        .lookup("ui.window.start-maximized")
        .unwrap()
        .set_value(&lattice_config::ConfigValue::Bool(true))
        .unwrap();
    assert!(text(&editor).contains("\nui.window.start-maximized = false\n"));

    press(&mut editor, "gr");

    assert_eq!(question(&editor), None);
    assert!(
        text(&editor).contains("\nui.window.start-maximized = true\n"),
        "{}",
        text(&editor)
    );
}

/// Opening a view again is not a request to replace what was typed in it:
/// the edits stay, and nothing asks.
#[test]
fn opening_an_edited_view_again_keeps_its_edits() {
    let (mut editor, edited) = edited_view();
    let _ = ex(&mut editor, "b 1");

    let _ = ex(&mut editor, "customize window");

    assert_eq!(active_name(&editor).as_deref(), Some("*customize:window*"));
    assert_eq!(question(&editor), None);
    assert_eq!(text(&editor), edited);
}

async fn quiesce(editor: &Editor) {
    while tokio::time::timeout(
        std::time::Duration::from_millis(100),
        editor.async_landed.notified(),
    )
    .await
    .is_ok()
    {}
}

/// An option changed somewhere else shows in an open view of it, without a
/// keypress: the change wakes the editor, and the view is read again.
#[tokio::test]
async fn an_option_changed_elsewhere_shows_in_the_view_without_a_keypress() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let _ = ex(&mut editor, "b 1");
    quiesce(&editor).await;

    let _ = ex(&mut editor, "set ui.window.start-maximized=true");
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            editor.async_landed.notified()
        )
        .await
        .is_ok(),
        "the change must wake the editor"
    );
    editor.run_tick_pending();

    assert!(
        text_of(&editor, "*customize:window*").contains("\nui.window.start-maximized = true\n"),
        "{}",
        text_of(&editor, "*customize:window*")
    );
}

/// Text typed and then put back by hand is the view's baseline again: `:w`
/// finds nothing to apply and leaves the view clean, so later reads of the
/// values reach it.
#[test]
fn text_put_back_by_hand_is_clean_after_w() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let _ = ex(
        &mut editor,
        "%s/start-maximized = false/start-maximized = true/",
    );
    let _ = ex(
        &mut editor,
        "%s/start-maximized = true/start-maximized = false/",
    );
    assert!(dirty(&editor));
    let _ = ex(&mut editor, "w");
    assert_eq!(echo(&editor), "customize: nothing to apply");
    assert!(!dirty(&editor));

    let _ = ex(&mut editor, "set ui.window.start-maximized=true");
    let _ = editor.invoke_command_named(lattice_mode::modes::customize::REFRESH_ACTION, Args::None);
    assert!(text(&editor).contains("\nui.window.start-maximized = true\n"));
}

/// Each option folds from its value over its doc. `<Tab>` on the value line
/// hides the doc and leaves the value, and the fold stays closed when the
/// view is read again.
#[test]
fn tab_on_a_value_folds_its_doc_and_the_fold_survives_a_refresh() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    editor.recompute_folds();
    let key = line_of(&editor, "ui.window.start-maximized = ");
    let fold = editor
        .folds
        .iter()
        .find(|f| f.start_line == key)
        .cloned()
        .expect("the value line starts a fold");
    assert!(!fold.closed, "a view opens with its docs shown");
    assert!(
        text(&editor)
            .lines()
            .skip(key as usize + 1)
            .take((fold.end_line - key) as usize)
            .all(|l| l.starts_with('#')),
        "the fold covers the comments under the value and nothing else"
    );

    editor.cursor = lattice_protocol::position::Position::new(key, 0);
    let mut partial = Vec::new();
    let _ = editor.dispatch_chord(
        lattice_protocol::chord::KeyChord::special(lattice_protocol::chord::SpecialKey::Tab),
        &mut partial,
    );
    let closed = |editor: &Editor| editor.folds.iter().any(|f| f.start_line == key && f.closed);
    assert!(closed(&editor), "<Tab> closes the option's fold");

    let _ = editor.invoke_command_named(lattice_mode::modes::customize::REFRESH_ACTION, Args::None);
    editor.recompute_folds();
    assert!(closed(&editor), "reading the values again keeps it closed");
}

/// The error signs `customize-mode` places in the active view's gutter.
fn signs(editor: &Editor) -> Vec<u32> {
    let mut services = lattice_mode::ServiceRegistry::new();
    services.register(editor.builtin_sign_ids);
    let ctx = lattice_mode::DecorationCtx::new(editor.active_pane_buffer_id(), &services);
    let registry = editor.mode_registry.load();
    let mode = registry
        .get(CustomizeMode::mode_id())
        .expect("customize-mode is registered");
    mode.gutter_decorations(&ctx)
        .into_iter()
        .map(|deco| match deco {
            lattice_mode::GutterDecoration::Sign { line, sign } => {
                assert_eq!(sign, editor.builtin_sign_ids.diagnostic_error);
                line
            }
        })
        .collect()
}

/// A value `:w` would refuse is marked as it is typed: an error sign on its
/// line and the problem in the headerline, both from the check the rows
/// provider runs off the keystroke. No row is added, so nothing below the
/// line moves; fixing the value clears the mark.
#[test]
fn a_value_w_would_refuse_is_marked_in_the_gutter_without_moving_the_text() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let rows_before = rows(&editor).len();
    let _ = ex(
        &mut editor,
        r#"%s/ui.window.decorations = "full"/ui.window.decorations = "sideways"/"#,
    );
    let line = line_of(&editor, "ui.window.decorations = ");

    // Collect as the rows worker does after an edit; it is what checks the text.
    let after = rows(&editor);
    assert_eq!(after.len(), rows_before, "no row is added for the mark");
    assert_eq!(signs(&editor), vec![line]);
    let head = headline(&editor);
    assert!(
        head.contains("`ui.window.decorations`:") && head.contains("marked in the gutter"),
        "{head}"
    );

    let _ = ex(
        &mut editor,
        r#"%s/ui.window.decorations = "sideways"/ui.window.decorations = "none"/"#,
    );
    let _ = rows(&editor);
    assert!(signs(&editor).is_empty(), "a fixed value is not marked");
    assert_eq!(headline(&editor).trim(), "1 changed · :w applies");
}

/// Open the Insert-mode completion popup with the cursor at the end of the
/// line that starts with `starts`, and return what it offers from the view's
/// own source: `(value, inserted text, doc)`.
fn complete_at_end_of(editor: &mut Editor, starts: &str) -> Vec<(String, String, String)> {
    let line = line_of(editor, starts);
    let len = text(editor).lines().nth(line as usize).map_or(0, str::len) as u32;
    editor.cursor = lattice_protocol::position::Position::new(line, len);
    editor.modal = lattice_grammar::ModalState::Insert;
    editor.do_completion_trigger();
    let Some(state) = editor.insert_completion.as_ref() else {
        return Vec::new();
    };
    state
        .rendered
        .iter()
        .filter(|c| {
            c.raw.source.as_ref().map(|s| s.as_str())
                == Some(lattice_mode::modes::customize::complete::SOURCE_ID)
        })
        .map(|c| {
            let doc = match &c.raw.data {
                lattice_completion::CandidateData::OptionValue { doc, .. } => doc.clone(),
                _ => String::new(),
            };
            let inserted = c
                .raw
                .insert_text
                .clone()
                .unwrap_or_else(|| c.raw.text.clone());
            (c.raw.display.clone(), inserted, doc)
        })
        .collect()
}

/// A value completes from what its option allows. Inside the quotes the
/// candidate is the bare word; typed bare, an enum's value comes with its
/// quotes, so accepting leaves valid TOML. A bool completes `true` /
/// `false`; each enum value carries its doc.
#[test]
fn a_value_completes_from_what_its_option_allows() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");

    let _ = ex(
        &mut editor,
        r#"%s/ui.window.decorations = "full"/ui.window.decorations = "n/"#,
    );
    let offered = complete_at_end_of(&mut editor, "ui.window.decorations = ");
    let none = offered
        .iter()
        .find(|(value, ..)| value == "none")
        .unwrap_or_else(|| panic!("`none` is offered: {offered:?}"));
    assert_eq!(none.1, "none", "inside the quotes, the bare word");
    assert!(!none.2.is_empty(), "the value carries its doc");
    assert!(
        offered.iter().all(|(value, ..)| value != "full"),
        "the popup narrows to what was typed: {offered:?}"
    );
    editor.do_completion_accept();
    let line = line_of(&editor, "ui.window.decorations = ");
    assert_eq!(
        text(&editor).lines().nth(line as usize),
        Some(r#"ui.window.decorations = "none"#)
    );

    let _ = ex(
        &mut editor,
        "%s/ui.window.decorations = .*/ui.window.decorations = t/",
    );
    let offered = complete_at_end_of(&mut editor, "ui.window.decorations = ");
    assert!(
        offered
            .iter()
            .any(|(value, inserted, _)| value == "transparent" && inserted == "\"transparent\""),
        "typed bare, an enum's value comes with its quotes: {offered:?}"
    );

    let _ = ex(
        &mut editor,
        "%s/ui.window.start-maximized = false/ui.window.start-maximized = t/",
    );
    let offered = complete_at_end_of(&mut editor, "ui.window.start-maximized = ");
    assert_eq!(
        offered
            .iter()
            .map(|(value, inserted, _)| (value.as_str(), inserted.as_str()))
            .collect::<Vec<_>>(),
        vec![("true", "true")]
    );
}

/// A value with a `-` in it completes after the `-`, where the word the
/// popup replaces starts, without repeating what was typed before it. After
/// the value's closing quote there is nothing to complete.
#[test]
fn a_hyphenated_value_completes_and_a_closed_one_does_not() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize diagnostics");
    let _ = ex(
        &mut editor,
        r#"%s/ui.diagnostics.inline = .*/ui.diagnostics.inline = "cursor-/"#,
    );
    let offered = complete_at_end_of(&mut editor, "ui.diagnostics.inline = ");
    assert!(
        offered
            .iter()
            .any(|(value, inserted, _)| value == "cursor-line" && inserted == "line"),
        "{offered:?}"
    );
    assert!(
        offered
            .iter()
            .all(|(value, ..)| value.starts_with("cursor-")),
        "{offered:?}"
    );
    editor.do_completion_accept();
    let line = line_of(&editor, "ui.diagnostics.inline = ");
    assert_eq!(
        text(&editor).lines().nth(line as usize),
        Some(r#"ui.diagnostics.inline = "cursor-line"#)
    );

    let _ = ex(
        &mut editor,
        r#"%s/ui.diagnostics.inline = .*/ui.diagnostics.inline = "all"/"#,
    );
    assert!(complete_at_end_of(&mut editor, "ui.diagnostics.inline = ").is_empty());
}

/// With completion opening as you type, typing a value's opening quote
/// offers every value its option allows.
#[test]
fn typing_a_values_opening_quote_offers_them_all() {
    let mut editor = boot();
    let _ = ex(&mut editor, "set completion.auto_trigger=true");
    let _ = ex(&mut editor, "customize window");
    let _ = ex(
        &mut editor,
        r#"%s/ui.window.decorations = "full"/ui.window.decorations = /"#,
    );
    let line = line_of(&editor, "ui.window.decorations = ");
    let len = text(&editor).lines().nth(line as usize).map_or(0, str::len) as u32;
    editor.cursor = lattice_protocol::position::Position::new(line, len);
    editor.modal = lattice_grammar::ModalState::Insert;
    let mut partial = Vec::new();
    let _ = editor.dispatch_chord(lattice_protocol::chord::KeyChord::char('"'), &mut partial);
    let mut offered: Vec<String> = editor
        .insert_completion
        .as_ref()
        .map(|state| {
            state
                .rendered
                .iter()
                .filter(|c| {
                    c.raw.source.as_ref().map(|s| s.as_str())
                        == Some(lattice_mode::modes::customize::complete::SOURCE_ID)
                })
                .map(|c| c.raw.text.clone())
                .collect()
        })
        .unwrap_or_default();
    offered.sort();
    assert_eq!(offered, vec!["full", "none", "transparent"]);
}

/// Run `:customize-save` against `path`, then let the read land and apply
/// what it returns, as the editor's wake does.
async fn save_to(editor: &mut Editor, path: &std::path::Path) {
    let _ = ex(editor, &format!("customize-save {}", path.display()));
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            editor.async_landed.notified()
        )
        .await
        .is_ok(),
        "the read of the file must wake the editor"
    );
    editor.run_tick_pending();
}

/// `:customize-save` writes what the options hold and the file does not:
/// a value the file sets changes where it is, a value it lacks is added, and
/// its comments and tables stay. Saved again, there is nothing to write.
#[tokio::test]
async fn customize_save_writes_what_the_file_does_not_hold_and_keeps_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lattice.toml");
    std::fs::write(
        &path,
        "# my settings\n[ui.window]\n# chrome\ndecorations = \"full\" # keep\n\n[lsp]\nenabled = true\n",
    )
    .unwrap();
    let mut editor = boot();
    let _ = ex(&mut editor, "set ui.window.decorations=none");
    let _ = ex(&mut editor, "set ui.window.start-maximized=true");
    let _ = ex(&mut editor, "customize window");

    save_to(&mut editor, &path).await;

    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with("# my settings\n"), "{saved}");
    assert!(
        saved.contains("# chrome\ndecorations = \"none\" # keep\n"),
        "{saved}"
    );
    assert!(saved.contains("[lsp]\nenabled = true\n"), "{saved}");
    let tree: toml::Table = saved.parse().unwrap();
    assert_eq!(
        view::value_in(&tree, "ui.window.start-maximized"),
        Some(&toml::Value::Boolean(true))
    );
    assert!(
        echo(&editor).contains("wrote 2 options to"),
        "{}",
        echo(&editor)
    );

    // Saved again, the file holds every value already: nothing is written.
    save_to(&mut editor, &path).await;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    assert!(
        echo(&editor).contains("already has these values"),
        "{}",
        echo(&editor)
    );
}

/// The values saved are what the options hold, so a view holding edits `:w`
/// has not applied is refused rather than saving the values it hides.
#[tokio::test]
async fn customize_save_refuses_a_view_with_unapplied_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lattice.toml");
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let _ = ex(
        &mut editor,
        "%s/start-maximized = false/start-maximized = true/",
    );

    let _ = ex(&mut editor, &format!("customize-save {}", path.display()));

    assert!(
        echo(&editor).contains("edits :w has not applied; :w applies them, u undoes them"),
        "{}",
        echo(&editor)
    );
    // Let anything in flight land: nothing was read, so nothing is written.
    quiesce(&editor).await;
    editor.run_tick_pending();
    assert!(!path.exists(), "nothing is written");
}

/// `init.rs` applies after `lattice.toml` at every start, so an option it sets
/// says so in the view, and saving it warns: the saved value is not what the
/// option will hold.
#[tokio::test]
async fn saving_an_option_init_rs_sets_warns_that_init_rs_wins() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lattice.toml");
    let mut editor = boot();
    editor.config.hold(
        "ui.window.start-maximized",
        "true",
        lattice_config::HeldSource::Init,
    );
    let _ = ex(&mut editor, "set ui.window.start-maximized=true");
    let _ = ex(&mut editor, "customize window");
    // The view says so before a save is tried, under that option only.
    let said = "# init.rs sets this too, after lattice.toml, at every start";
    let view_text = text(&editor);
    let at = view_text.find(said).expect("the view says init.rs sets it");
    let owner = view_text[..at]
        .lines()
        .rev()
        .find(|l| !l.starts_with('#') && l.contains('='))
        .unwrap();
    assert!(
        owner.starts_with("ui.window.start-maximized"),
        "{view_text}"
    );
    assert_eq!(view_text.matches(said).count(), 1, "{view_text}");

    save_to(&mut editor, &path).await;

    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("start-maximized = true"),
    );
    assert!(
        echo(&editor).contains("init.rs also sets ui.window.start-maximized"),
        "{}",
        echo(&editor)
    );
}

/// A `lattice.toml` open with unsaved changes is not written over: saving
/// writes the file whole, which would bury those changes in its undo.
#[tokio::test]
async fn customize_save_refuses_a_file_open_with_unsaved_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lattice.toml");
    std::fs::write(&path, "tabstop = 4\n").unwrap();
    let mut editor = boot();
    editor.do_edit(Some(path.clone()), false);
    assert_eq!(text(&editor), "tabstop = 4\n", "the file is open");
    let _ = ex(&mut editor, "%s/4/8/");
    assert!(dirty(&editor), "the file's buffer holds an unsaved change");
    let _ = ex(&mut editor, "set ui.window.start-maximized=true");
    let _ = ex(&mut editor, "customize window");

    let _ = ex(&mut editor, &format!("customize-save {}", path.display()));

    assert!(
        echo(&editor).contains("has unsaved changes in a buffer"),
        "{}",
        echo(&editor)
    );
    quiesce(&editor).await;
    editor.run_tick_pending();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "tabstop = 4\n");
}

/// A relative file is refused: the host resolves it against the directory
/// `:cd` set, so it could read one file and write another.
#[test]
fn customize_save_refuses_a_relative_file() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");

    let _ = ex(&mut editor, "customize-save some/lattice.toml");

    assert!(
        echo(&editor).contains("absolute path or under ~/"),
        "{}",
        echo(&editor)
    );
}

/// The fields the cells worker built for the active view, as the text each
/// one covers and its kind, by line.
fn fields(editor: &mut Editor) -> Vec<(u32, String, lattice_core::FieldKind)> {
    let rs = editor.build_render_state();
    editor.render_state.store(std::sync::Arc::new(rs));
    lattice_host::cells_worker::recompute(&editor.render_state);
    let buffer = editor.active_pane_buffer_id();
    let cells = editor.render_state.load().cells.load();
    let pane = cells
        .panes
        .iter()
        .find(|p| p.buffer_id == buffer)
        .expect("a pane shows the view");
    let matrix = pane.display_matrix.load();
    let source = text(editor);
    let lines: Vec<&str> = source.lines().collect();
    matrix
        .chunks
        .iter()
        .flat_map(|chunk| chunk.rows.iter())
        .flat_map(|row| {
            let line = lines[row.source_line as usize];
            row.fields
                .iter()
                .map(|f| {
                    (
                        row.source_line,
                        line[f.start as usize..f.end as usize].to_string(),
                        f.kind,
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Each value in a view is a field the window peer can draw a widget over,
/// typed by its option: a switch a toggle, an enum a choice, a number text.
/// Comments are not fields.
#[test]
fn each_value_is_a_field_typed_by_its_option() {
    use lattice_core::FieldKind;
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let found = fields(&mut editor);
    assert_eq!(
        found,
        vec![
            (
                line_of(&editor, "ui.window.decorations"),
                "\"full\"".to_string(),
                FieldKind::Choice
            ),
            (
                line_of(&editor, "ui.window.start-maximized"),
                "false".to_string(),
                FieldKind::Toggle { on: false }
            ),
        ]
    );

    let _ = ex(&mut editor, "customize completion");
    let found = fields(&mut editor);
    let min_chars = line_of(&editor, "completion.min_chars");
    assert!(
        found
            .iter()
            .any(|(line, _, kind)| *line == min_chars && *kind == FieldKind::Text),
        "{found:?}"
    );
}

/// A field follows its text: editing a value retypes its field, and a line
/// added above moves the fields below it with their lines.
#[test]
fn a_field_follows_its_text_through_an_edit() {
    use lattice_core::FieldKind;
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let _ = fields(&mut editor);
    let _ = ex(
        &mut editor,
        "%s/start-maximized = false/start-maximized = true/",
    );
    // Built once per edit, as the editor publishes after each: every edit's
    // delta reaches the worker.
    let _ = fields(&mut editor);
    lattice_runtime::block_on(
        editor
            .document
            .apply_edit(lattice_protocol::edit::Edit::insert(
                lattice_protocol::position::Position::new(0, 0),
                "# added\n",
            )),
    )
    .expect("the edit applies");
    // What the editor records for an edit it applies, so the worker takes
    // its incremental path: reuse the rows below the edit, shifted down.
    editor.last_edit_for_cells = Some(lattice_cells::EditDelta {
        start_line: 0,
        lines_removed: 0,
        lines_added: 1,
        old_end_at_bol: true,
    });

    let found = fields(&mut editor);

    assert_eq!(
        found,
        vec![
            (
                line_of(&editor, "ui.window.decorations"),
                "\"full\"".to_string(),
                FieldKind::Choice
            ),
            (
                line_of(&editor, "ui.window.start-maximized"),
                "true".to_string(),
                FieldKind::Toggle { on: true }
            ),
        ]
    );
}

/// A buffer whose mode marks no fields has none, and a view's source goes
/// when the view does.
#[test]
fn only_a_view_has_fields_and_only_while_it_is_open() {
    let mut editor = boot();
    assert!(
        fields(&mut editor).is_empty(),
        "the scratch buffer has none"
    );
    let _ = ex(&mut editor, "customize window");
    assert!(!fields(&mut editor).is_empty());
    let view = editor.active_pane_buffer_id();
    let sources = editor
        .services
        .get::<lattice_core::FieldSourcesHandle>()
        .expect("the host registers the field sources");
    assert!(sources.get(view).is_some());

    let _ = ex(&mut editor, "bd!");

    assert!(sources.get(view).is_none(), "the view's source is removed");
}

/// Rows built with a source are rebuilt when it goes or comes back: its stamp
/// is part of the matrix's version, so the cache cannot keep stale fields.
#[test]
fn setting_or_removing_a_source_rebuilds_the_rows() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    assert!(!fields(&mut editor).is_empty());
    let view = editor.active_pane_buffer_id();
    let sources = editor
        .services
        .get::<lattice_core::FieldSourcesHandle>()
        .expect("the host registers the field sources");
    let (stamp, source) = sources.get(view).expect("the view has a source");

    sources.remove(view, stamp);
    assert!(fields(&mut editor).is_empty(), "rebuilt without the source");
    let _ = sources.set(view, source);
    assert!(!fields(&mut editor).is_empty(), "rebuilt with it again");
}

/// Press the mouse at `byte` of the line starting `starts`, as either peer
/// reports a click, and run what it queues.
fn click(editor: &mut Editor, starts: &str, byte: u32) {
    let line = line_of(editor, starts);
    let pane = editor.pane_tree.active().id;
    let out = editor.dispatch(lattice_host::action::Action::MouseGoto {
        pane,
        line,
        byte,
        extend: false,
    });
    let mut queued: std::collections::VecDeque<_> = out.next_actions.into_iter().collect();
    while let Some(action) = queued.pop_front() {
        queued.extend(editor.dispatch(action).next_actions);
    }
}

fn line_text(editor: &Editor, starts: &str) -> String {
    let at = line_of(editor, starts) as usize;
    text(editor).lines().nth(at).unwrap().to_string()
}

/// A click on a switch's value writes its other value, as an edit: the
/// buffer is modified, `:w` applies it, and `u` would undo it. The cursor
/// stays in Normal mode.
#[test]
fn a_click_on_a_toggle_writes_its_other_value() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    // On the `l` of `false`.
    click(&mut editor, "ui.window.start-maximized", 30);

    assert_eq!(
        line_text(&editor, "ui.window.start-maximized"),
        "ui.window.start-maximized = true"
    );
    assert!(dirty(&editor), "a click is an edit, waiting for :w");
    assert_eq!(editor.modal, lattice_grammar::ModalState::Normal);

    let _ = ex(&mut editor, "w");
    assert_eq!(option(&editor, "ui.window.start-maximized"), "true");
}

/// A click on a choice offers its option's values at the value, all of them,
/// in Insert mode; accepting one replaces the old value whole, keeps its
/// quotes, and returns to Normal mode.
#[test]
fn a_click_on_a_choice_offers_its_values_and_the_pick_replaces_it() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    // On the `u` of `"full"`.
    click(&mut editor, "ui.window.decorations", 26);

    assert_eq!(editor.modal, lattice_grammar::ModalState::Insert);
    let offered: Vec<String> = editor
        .insert_completion
        .as_ref()
        .expect("the values are offered")
        .rendered
        .iter()
        .map(|c| c.raw.display.clone())
        .collect();
    assert!(
        ["full", "none", "transparent"]
            .iter()
            .all(|v| offered.iter().any(|o| o == v)),
        "every value, not only those starting like the old one: {offered:?}"
    );

    while editor
        .insert_completion
        .as_ref()
        .and_then(|s| s.selected_candidate())
        .is_some_and(|c| c.raw.display != "none")
    {
        editor.do_completion_next();
    }
    editor.do_completion_accept();

    assert_eq!(
        line_text(&editor, "ui.window.decorations"),
        "ui.window.decorations = \"none\""
    );
    assert_eq!(editor.modal, lattice_grammar::ModalState::Normal);
}

/// Leaving the offer leaves the value as it was, and Insert with it.
#[test]
fn leaving_a_choices_offer_changes_nothing() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let before = text(&editor);
    click(&mut editor, "ui.window.decorations", 26);
    assert!(editor.insert_completion.is_some());

    editor.do_completion_cancel();

    assert_eq!(text(&editor), before);
    assert!(!dirty(&editor));
    assert_eq!(editor.modal, lattice_grammar::ModalState::Normal);
}

/// A click beside a field (its key, a comment) only positions the cursor.
#[test]
fn a_click_beside_a_field_only_moves_the_cursor() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let before = text(&editor);

    click(&mut editor, "ui.window.start-maximized", 3);
    click(&mut editor, "# ", 4);

    assert_eq!(text(&editor), before);
    assert!(editor.insert_completion.is_none());
    assert_eq!(editor.modal, lattice_grammar::ModalState::Normal);
    assert_eq!(editor.cursor.byte, 4);
}

/// Typing in the offer narrows it, and the pick still replaces the whole old
/// value, not only what was typed.
#[test]
fn typing_in_a_choices_offer_still_replaces_the_old_value() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    click(&mut editor, "ui.window.decorations", 26);

    let mut out = DispatchOutcome::default();
    editor.do_insert_text("tr", &mut out);
    let offered: Vec<String> = editor
        .insert_completion
        .as_ref()
        .expect("still offered while typing")
        .rendered
        .iter()
        .map(|c| c.raw.display.clone())
        .collect();
    assert!(offered.iter().any(|o| o == "transparent"), "{offered:?}");
    while editor
        .insert_completion
        .as_ref()
        .and_then(|s| s.selected_candidate())
        .is_some_and(|c| c.raw.display != "transparent")
    {
        editor.do_completion_next();
    }
    editor.do_completion_accept();

    assert_eq!(
        line_text(&editor, "ui.window.decorations"),
        "ui.window.decorations = \"transparent\""
    );
}

/// `<C-Space>` in the offer opens it again, and it is still the field's: the
/// pick replaces the whole old value.
#[test]
fn reopening_a_choices_offer_keeps_it_the_fields() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    click(&mut editor, "ui.window.decorations", 26);

    editor.do_completion_trigger();
    while editor
        .insert_completion
        .as_ref()
        .and_then(|s| s.selected_candidate())
        .is_some_and(|c| c.raw.display != "none")
    {
        editor.do_completion_next();
    }
    editor.do_completion_accept();

    assert_eq!(
        line_text(&editor, "ui.window.decorations"),
        "ui.window.decorations = \"none\""
    );
    assert_eq!(editor.modal, lattice_grammar::ModalState::Normal);
}

/// Moving within the value before picking still replaces all of it.
#[test]
fn a_pick_after_moving_within_the_value_still_replaces_it_whole() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    click(&mut editor, "ui.window.decorations", 26);
    let mut out = DispatchOutcome::default();
    editor.do_insert_text("n", &mut out);
    // Over the `f` the old value still starts with.
    editor.cursor.byte += 1;
    pick(&mut editor, "none");

    assert_eq!(
        line_text(&editor, "ui.window.decorations"),
        "ui.window.decorations = \"none\""
    );
}

/// A click elsewhere ends the offer, so nothing is picked into the place the
/// click left.
#[test]
fn a_click_elsewhere_ends_a_choices_offer() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let before = text(&editor);
    click(&mut editor, "ui.window.decorations", 26);

    click(&mut editor, "ui.window.start-maximized", 3);

    assert!(editor.insert_completion.is_none());
    assert_eq!(editor.modal, lattice_grammar::ModalState::Normal);
    assert_eq!(text(&editor), before);
}

/// A pick is one change: `u` restores the old value.
#[test]
fn one_undo_restores_the_value_a_pick_replaced() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let before = line_text(&editor, "ui.window.decorations");
    click(&mut editor, "ui.window.decorations", 26);
    pick(&mut editor, "none");
    assert_ne!(line_text(&editor, "ui.window.decorations"), before);

    let _ = editor.dispatch(lattice_host::action::Action::Undo);

    assert_eq!(line_text(&editor, "ui.window.decorations"), before);
}

/// Select `value` in the open offer and accept it.
fn pick(editor: &mut Editor, value: &str) {
    while editor
        .insert_completion
        .as_ref()
        .and_then(|s| s.selected_candidate())
        .is_some_and(|c| c.raw.display != value)
    {
        editor.do_completion_next();
    }
    editor.do_completion_accept();
}

/// Style of the display run covering column `col` of the row for `line`.
fn style_at(editor: &mut Editor, line: u32, col: u32) -> lattice_syntax::Style {
    let rs = editor.build_render_state();
    editor.render_state.store(std::sync::Arc::new(rs));
    lattice_host::cells_worker::recompute(&editor.render_state);
    let buffer = editor.active_pane_buffer_id();
    let cells = editor.render_state.load().cells.load();
    let pane = cells
        .panes
        .iter()
        .find(|p| p.buffer_id == buffer)
        .expect("a pane shows the view");
    let matrix = pane.display_matrix.load();
    let row = matrix
        .row_at_source_line(line)
        .expect("the line has a row")
        .clone();
    let mut at = 0;
    for run in row.runs.iter() {
        if col < at + run.len {
            return run.style;
        }
        at += run.len;
    }
    panic!("no run covers column {col}");
}

/// Each value's text takes its kind's theme element, from the row the worker
/// builds, so both peers colour it alike; the key beside it keeps the
/// grammar's colour.
#[test]
fn a_values_text_takes_its_kinds_theme_element() {
    use lattice_syntax::Style;
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let decorations = line_of(&editor, "ui.window.decorations");
    let maximized = line_of(&editor, "ui.window.start-maximized");
    let _ = style_at(&mut editor, decorations, 0);
    // The ids the worker resolved against, which must be real and distinct
    // for the assertions below to say anything.
    let ids = editor.render_state.load().cells.load().theme_ids;
    let kinds = [
        ids.field_toggle_on,
        ids.field_toggle_off,
        ids.field_choice,
        ids.field_text,
    ];
    for (i, a) in kinds.iter().enumerate() {
        assert!(kinds[i + 1..].iter().all(|b| a != b), "{kinds:?}");
    }

    assert_eq!(
        style_at(&mut editor, decorations, 26),
        Style::Element(ids.field_choice)
    );
    assert_eq!(
        style_at(&mut editor, maximized, 30),
        Style::Element(ids.field_toggle_off)
    );
    let key = style_at(&mut editor, maximized, 2);
    assert!(
        kinds.iter().all(|id| key != Style::Element(*id)),
        "the key is not a field: {key:?}"
    );

    click(&mut editor, "ui.window.start-maximized", 30);
    assert_eq!(
        style_at(&mut editor, maximized, 29),
        Style::Element(ids.field_toggle_on),
        "a toggled switch reads as on at once"
    );
}
