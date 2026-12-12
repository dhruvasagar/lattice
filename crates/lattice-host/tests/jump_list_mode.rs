//! `jump-list-mode`: `<C-o>` walks back through the jump list, `<C-i>` and
//! `<Tab>` forward, from a buffer of any kind. Driven through real chords, so
//! a key that resolves anywhere but the mode fails here, and so does a mode
//! key that outranks the user's or a major's binding of it.
//!
//! Design: `docs/dev/architecture/jump-list.md`.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::DocumentBuilder;
use lattice_grammar::{AppEffect, CommandInvocation};
use lattice_help::HelpContent;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;
use lattice_host::popup::PopupPlacement;
use lattice_keymap::{BindingMode, ChordPattern, KeymapLayer, LookupResult};
use lattice_protocol::chord::{KeyChord, SpecialKey};
use lattice_protocol::position::Position;

/// Ten lines, in `text-mode`, the cursor on the first.
fn boot() -> Editor {
    lattice_plugin_loader::disable_autoload();
    let text: String = (0..10).map(|i| format!("line {i}\n")).collect();
    let doc = DocumentBuilder::default().with_text(text).build();
    let mut editor = Editor::boot(doc);
    let _ = editor.drain_minor_activation();
    let buffer = lattice_protocol::ids::BufferId::new(editor.document_buffer_id.0 as u64);
    editor
        .event_bus
        .publish(lattice_protocol::Event::MajorEntered {
            buffer,
            major: "text-mode".into(),
        });
    let _ = editor.drain_minor_activation();
    editor
}

fn press(editor: &mut Editor, chord: KeyChord) {
    let mut partial = Vec::new();
    let _ = editor.dispatch_chord(chord, &mut partial);
}

fn type_keys(editor: &mut Editor, keys: &str) {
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

/// What `G` runs, to bind under another key.
fn go_to_end(editor: &Editor) -> CommandInvocation {
    match editor
        .keymap
        .lookup(BindingMode::Normal, &[KeyChord::char('G')])
    {
        LookupResult::Bound { command, .. } => command.command.clone(),
        other => panic!("`G` is a built-in key, got {other:?}"),
    }
}

#[test]
fn ctrl_o_walks_back_and_ctrl_i_and_tab_forward() {
    let mut editor = boot();
    type_keys(&mut editor, "G");
    assert_eq!(line(&editor), 9, "sanity: G");

    press(&mut editor, KeyChord::ctrl('o'));
    assert_eq!(line(&editor), 0, "<C-o> returns to where G jumped from");
    press(&mut editor, KeyChord::ctrl('i'));
    assert_eq!(line(&editor), 9, "<C-i> goes forward again");
    press(&mut editor, KeyChord::ctrl('o'));
    press(&mut editor, KeyChord::special(SpecialKey::Tab));
    assert_eq!(line(&editor), 9, "<Tab> is <C-i>");
    press(&mut editor, KeyChord::ctrl('i'));
    assert!(
        echo(&editor).contains("at end of jump list"),
        "got {:?}",
        echo(&editor)
    );
}

#[test]
fn an_empty_jump_list_says_so() {
    let mut editor = boot();
    press(&mut editor, KeyChord::ctrl('o'));
    assert_eq!(line(&editor), 0);
    assert_eq!(echo(&editor), "no jumps");
}

/// The count a peer's input loop carries arrives on the invocation.
#[test]
fn a_count_steps_that_many_jumps() {
    let mut editor = boot();
    // Jumps from lines 0, 4 and 6; the cursor is set between them, since a
    // typed count rides on the invocation a peer builds, not on the chord.
    type_keys(&mut editor, "G");
    editor.cursor = Position::new(4, 0);
    type_keys(&mut editor, "gg");
    editor.cursor = Position::new(6, 0);
    type_keys(&mut editor, "G");
    assert_eq!(line(&editor), 9, "sanity");
    let back = editor
        .registry
        .load()
        .id_by_name(lattice_mode::modes::jump_list::BACK_ACTION)
        .expect("jump-list-mode registers its actions");
    editor.dispatch_invocation(
        CommandInvocation::of(back).with_count(lattice_grammar::command::Count(2)),
        &mut DispatchOutcome::default(),
    );
    assert_eq!(line(&editor), 4, "2<C-o> skips the newer jump, from line 6");
}

/// The mode's keys are defaults: the user's own binding of one wins.
#[test]
fn a_user_binding_of_ctrl_o_beats_the_mode() {
    let mut editor = boot();
    let invocation = go_to_end(&editor);
    editor.keymap.bind(
        KeymapLayer::User,
        BindingMode::Normal,
        &[ChordPattern::Literal(KeyChord::ctrl('o'))],
        invocation,
        lattice_grammar::SourceLocation::synthetic("init.rs"),
    );

    press(&mut editor, KeyChord::ctrl('o'));

    assert_eq!(line(&editor), 9, "the user's <C-o> ran, not the walk");
}

/// A major's own `<Tab>` (org's cycle, a foldable view's toggle) wins.
#[test]
fn a_major_binding_of_tab_beats_the_mode() {
    let mut editor = boot();
    let id = editor.document_buffer_id;
    let _ = editor.activate_major_for_buffer_kind(id, lattice_core::BufferKind::Document);
    let invocation = go_to_end(&editor);
    let major = editor
        .active_modes
        .get(&editor.active_buffer_id())
        .and_then(|m| m.major())
        .expect("the document has a major mode");
    editor.keymap.bind(
        KeymapLayer::MajorMode(major),
        BindingMode::Normal,
        &[ChordPattern::Literal(KeyChord::special(SpecialKey::Tab))],
        invocation,
        lattice_grammar::SourceLocation::synthetic("text-mode"),
    );

    press(&mut editor, KeyChord::special(SpecialKey::Tab));

    assert_eq!(line(&editor), 9, "the major's <Tab> ran, not the walk");
}

/// The keys work in a buffer of every kind: from a help popup, `<C-o>`
/// returns to the place the popup was opened from.
#[test]
fn ctrl_o_from_a_popup_returns_to_the_document() {
    let mut editor = boot();
    let document = editor.document_buffer_id;
    editor.cursor = Position::new(2, 0);
    editor.open_popup(
        HelpContent::from_lines("h", vec!["help body".into()]),
        PopupPlacement::Centered,
    );
    let _ = editor.drain_minor_activation();
    assert_ne!(editor.active_buffer_id(), document, "sanity: popup focused");
    press(&mut editor, KeyChord::ctrl('o'));

    assert_eq!(editor.active_buffer_id(), document);
    assert_eq!(line(&editor), 2);
}

/// A plugin reaches the walk through `AppEffect`, which runs the mode's
/// action as the key would.
#[test]
fn a_plugins_app_effect_runs_the_modes_walk() {
    let mut editor = boot();
    type_keys(&mut editor, "G");

    editor.apply_app_effect(AppEffect::JumpHistoryBack, &mut DispatchOutcome::default());
    assert_eq!(line(&editor), 0);
    editor.apply_app_effect(
        AppEffect::JumpHistoryForward,
        &mut DispatchOutcome::default(),
    );
    assert_eq!(line(&editor), 9);
}

/// The mark walk steps the named marks in the order they were set; no key
/// binds it, so a plugin's `AppEffect` is its way in.
#[test]
fn the_mark_walk_steps_the_named_marks() {
    let mut editor = boot();
    editor.cursor = Position::new(1, 0);
    type_keys(&mut editor, "ma");
    editor.cursor = Position::new(4, 0);
    type_keys(&mut editor, "mbgg");
    assert_eq!(line(&editor), 0, "sanity");

    editor.apply_app_effect(
        AppEffect::WalkMarkHistoryBack,
        &mut DispatchOutcome::default(),
    );
    assert_eq!(line(&editor), 4, "the newest mark, b");
    editor.apply_app_effect(
        AppEffect::WalkMarkHistoryBack,
        &mut DispatchOutcome::default(),
    );
    assert_eq!(line(&editor), 1, "then a");
    editor.apply_app_effect(
        AppEffect::WalkMarkHistoryForward,
        &mut DispatchOutcome::default(),
    );
    assert_eq!(line(&editor), 4);
}

#[test]
fn an_empty_mark_walk_says_so() {
    let mut editor = boot();
    editor.apply_app_effect(
        AppEffect::WalkMarkHistoryBack,
        &mut DispatchOutcome::default(),
    );
    assert_eq!(echo(&editor), "no marks");
}

/// An entry whose buffer has since been closed is stepped over, not landed
/// on.
#[test]
fn a_jump_into_a_closed_buffer_is_skipped() {
    use lattice_mode::modes::jump_list::{PositionEntry, PositionSource};
    let mut editor = boot();
    type_keys(&mut editor, "G");
    editor.jump_list.lock().push(PositionEntry {
        buffer_id: lattice_core::BufferId(u32::MAX),
        position: Position::new(5, 0),
        source: PositionSource::AutoJump,
        anchor: 0,
    });

    press(&mut editor, KeyChord::ctrl('o'));

    assert_eq!(line(&editor), 0, "past the closed buffer's entry to line 0");
    assert_eq!(editor.active_buffer_id(), editor.document_buffer_id);
}
