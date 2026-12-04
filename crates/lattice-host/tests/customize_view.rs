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
use lattice_host::chord::KeyChord;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;
use lattice_mode::modes::customize::{CustomizeMode, OPEN_ACTION, PICKER_SOURCE, view};

fn boot() -> Editor {
    lattice_plugin_loader::disable_autoload();
    Editor::boot(CoreDocument::from_text("scratch\n"))
}

fn ex(editor: &mut Editor, line: &str) -> DispatchOutcome {
    let mut out = DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
    out
}

fn press(editor: &mut Editor, keys: &str) {
    let mut partial = Vec::new();
    for c in keys.chars() {
        let _ = editor.dispatch_chord(KeyChord::char(c), &mut partial);
    }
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

/// The view is not editable until `:w` applies what is typed in it: `x` and
/// `dd` leave the text as it was, and `x` says why.
#[test]
fn a_view_refuses_edits_it_could_not_apply() {
    let mut editor = boot();
    let _ = ex(&mut editor, "customize window");
    let before = text(&editor);
    editor.last_message = None;
    press(&mut editor, "x");
    assert_eq!(text(&editor), before);
    assert!(
        echo(&editor).contains("read-only"),
        "the user is told why `x` did nothing: {:?}",
        echo(&editor)
    );
    press(&mut editor, "dd");
    assert_eq!(text(&editor), before);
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
