//! `change-list-mode`: `g;` / `g,` walk the places a buffer was changed, and
//! `:history edits` lists them. Driven through real chords and the real `:`
//! line, so a binding that resolves elsewhere (the Builtin layer used to send
//! `g;` to the named-mark walk) fails here.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::DocumentBuilder;
use lattice_host::chord::KeyChord;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;

/// A file-backed buffer, so `:history edits` lists it.
fn boot() -> (Editor, std::path::PathBuf) {
    lattice_plugin_loader::disable_autoload();
    let dir = std::env::temp_dir().join(format!("lattice-cl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("notes-{:?}.txt", std::thread::current().id()));
    let text: String = (0..10).map(|i| format!("line {i}\n")).collect();
    std::fs::write(&path, &text).unwrap();
    let doc = DocumentBuilder::default()
        .with_path(path.clone())
        .with_text(text)
        .build();
    let mut editor = Editor::boot(doc);
    // Bring the buffer into a major mode as opening a file does: that is
    // when `change-list-mode` (a global minor) activates on it.
    let _ = editor.drain_minor_activation();
    let buffer = lattice_protocol::ids::BufferId::new(editor.document_buffer_id.0 as u64);
    editor
        .event_bus
        .publish(lattice_protocol::Event::MajorEntered {
            buffer,
            major: "text-mode".into(),
        });
    let _ = editor.drain_minor_activation();
    (editor, path)
}

fn press(editor: &mut Editor, keys: &str) {
    let mut partial = Vec::new();
    for c in keys.chars() {
        let _ = editor.dispatch_chord(KeyChord::char(c), &mut partial);
    }
}

fn line(editor: &Editor) -> u32 {
    editor.cursor.line
}

fn echo(editor: &Editor) -> String {
    editor
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

/// Change lines 0, 4 and 8 with `x`, then go back to the top.
fn three_changes(editor: &mut Editor) {
    press(editor, "xjjjjxjjjjxgg");
    assert_eq!(line(editor), 0, "sanity: gg");
}

/// `g;` is a default: the mode ranks its keys beneath the always-on layers,
/// so a user who binds `g;` in `init.rs` gets their binding (here, `G`'s)
/// rather than the change-list walk.
#[test]
fn a_user_binding_of_g_semicolon_beats_the_mode() {
    use lattice_keymap::{BindingMode, ChordPattern, KeymapLayer, LookupResult};
    let (mut editor, _path) = boot();
    let go_to_end = match editor
        .keymap
        .lookup(BindingMode::Normal, &[KeyChord::char('G')])
    {
        LookupResult::Bound { command, .. } => command.command.clone(),
        other => panic!("`G` is a built-in key, got {other:?}"),
    };
    editor.keymap.bind(
        KeymapLayer::User,
        BindingMode::Normal,
        &[
            ChordPattern::Literal(KeyChord::char('g')),
            ChordPattern::Literal(KeyChord::char(';')),
        ],
        go_to_end,
        lattice_grammar::SourceLocation::synthetic("init.rs"),
    );
    three_changes(&mut editor);

    press(&mut editor, "g;");

    assert_eq!(
        line(&editor),
        9,
        "the user's `g;` ran, not the walk to line 8"
    );
}

#[test]
fn g_semicolon_walks_back_and_g_comma_forward() {
    let (mut editor, _path) = boot();
    three_changes(&mut editor);

    press(&mut editor, "g;");
    assert_eq!(line(&editor), 8, "the first g; lands on the newest change");
    press(&mut editor, "g;");
    assert_eq!(line(&editor), 4);
    press(&mut editor, "g,");
    assert_eq!(line(&editor), 8);
}

/// The count a peer's input loop carries arrives on the invocation, so it is
/// dispatched with one here; typing `2g;` through a peer is in the peer
/// conformance suite.
#[test]
fn a_count_steps_that_many_and_stops_at_the_end() {
    let (mut editor, _path) = boot();
    three_changes(&mut editor);

    press(&mut editor, "g;");
    let older = editor
        .registry
        .load()
        .id_by_name("action:change-list-older")
        .expect("change-list-mode registers its actions");
    editor.dispatch_invocation(
        lattice_grammar::CommandInvocation::of(older)
            .with_count(lattice_grammar::command::Count(9)),
        &mut DispatchOutcome::default(),
    );
    assert_eq!(line(&editor), 0, "a count past the oldest stops there");
    press(&mut editor, "g;");
    assert_eq!(line(&editor), 0);
    assert!(
        echo(&editor).contains("at start of change list"),
        "got {:?}",
        echo(&editor)
    );
}

#[test]
fn a_new_change_starts_the_walk_over() {
    let (mut editor, _path) = boot();
    three_changes(&mut editor);
    press(&mut editor, "g;g;");
    assert_eq!(line(&editor), 4);

    // A change on line 2 is now the newest; the next g; lands on it, not on
    // the change before line 4.
    press(&mut editor, "ggjjx");
    press(&mut editor, "Gg;");
    assert_eq!(line(&editor), 2);
}

#[test]
fn an_unchanged_buffer_says_so() {
    let (mut editor, _path) = boot();
    press(&mut editor, "g;");
    assert_eq!(line(&editor), 0);
    assert!(
        echo(&editor).contains("change list is empty"),
        "got {:?}",
        echo(&editor)
    );
}

#[test]
fn history_edits_lists_the_changes_newest_first() {
    let (mut editor, _path) = boot();
    three_changes(&mut editor);

    let mut out = DispatchOutcome::default();
    editor.execute_ex_line("history edits", &mut out);
    assert!(
        out.effects.iter().any(|e| matches!(
            e,
            lattice_grammar::Effect::OpenPicker { source, .. } if source == "edits-history"
        )),
        "`:history edits` must open `edits-history`: {:?}",
        out.effects
    );

    // Opening it is the renderer's half of `OpenPicker`; open it here.
    let _ = editor.open_picker("edits-history".to_string(), Vec::new());
    let picker = editor
        .picker
        .as_ref()
        .unwrap_or_else(|| panic!("`edits-history` must open: {:?}", echo(&editor)));
    let lines: Vec<u32> = picker
        .candidates
        .iter()
        .map(|c| match c.raw.accept_action.as_deref() {
            Some(lattice_completion::AcceptAction::JumpInBuffer { line, .. }) => *line,
            other => panic!("a row must jump to its change, got {other:?}"),
        })
        .collect();
    assert_eq!(lines, vec![8, 4, 0]);
}
