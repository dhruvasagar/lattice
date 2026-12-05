//! `g!{motion}` runs the text it covers as a shell command, into
//! `*shell-command*`, the way `:!cmd` runs a typed one.
//!
//! Each test types the chord as a user would and waits for the output with
//! the tick alone, dispatching nothing more: the output reaching the buffer
//! without a keypress is part of what is being tested.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_host::chord::KeyChord;
use lattice_host::editor::Editor;
use lattice_keymap::{BindingMode, ChordPattern, KeymapLayer};
use lattice_mode::ModeActivator;

/// An editor over `text`, its buffer entered into a major mode as a file's
/// is when it opens, which is when minor modes auto-activate.
fn boot(text: &str) -> Editor {
    lattice_plugin_loader::disable_autoload();
    let mut editor = Editor::boot(CoreDocument::from_text(text));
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

fn press(editor: &mut Editor, keys: &str) {
    let mut partial = Vec::new();
    for c in keys.chars() {
        let _ = editor.dispatch_chord(KeyChord::char(c), &mut partial);
    }
}

fn echo(editor: &Editor) -> String {
    editor
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

/// Run the tick until `*shell-command*` reports the command finished.
async fn settled_output(editor: &mut Editor) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        editor.run_tick_pending();
        if let Some(buffer) = editor.buffers.by_name("*shell-command*") {
            let text = editor
                .buffers
                .document_handle(buffer)
                .unwrap()
                .snapshot()
                .buffer
                .as_string();
            if text.contains("Command finished") || text.contains("Command exited") {
                return text;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the command never finished"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// The lines are one script, run by one shell: a variable set on the first
/// line is there on the second. A line outside the paragraph is not run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paragraph_runs_as_one_script() {
    let mut editor = boot("X=shared\necho \"got $X\"\n\necho outside\n");
    press(&mut editor, "g!ip");
    let out = settled_output(&mut editor).await;
    assert!(out.contains("got shared"), "{out:?}");
    assert!(!out.contains("outside"), "{out:?}");
}

/// `g!!` runs the cursor's line, and only it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_doubled_form_runs_the_cursor_line() {
    let mut editor = boot("echo first-line\necho second-line\n");
    press(&mut editor, "jg!!");
    let out = settled_output(&mut editor).await;
    assert!(out.contains("second-line"), "{out:?}");
    assert!(!out.contains("first-line"), "{out:?}");
}

/// In Visual, `g!` runs the selection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visual_runs_the_selection() {
    let mut editor = boot("echo one\necho two\necho three\n");
    press(&mut editor, "Vjg!");
    let out = settled_output(&mut editor).await;
    assert!(out.contains("one") && out.contains("two"), "{out:?}");
    assert!(!out.contains("three"), "{out:?}");
}

/// Running text changes none of it, so a read-only buffer runs it too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_only_buffer_runs_it() {
    let mut editor = boot("echo from-read-only\n");
    let buffer = editor.document_buffer_id;
    editor.activate_minor_by_id(buffer, lattice_mode::modes::ReadOnlyMode::mode_id());
    press(&mut editor, "g!!");
    let out = settled_output(&mut editor).await;
    assert!(out.contains("from-read-only"), "{out:?}");
}

/// A blank line runs nothing, and says so.
#[test]
fn a_blank_line_runs_nothing() {
    let mut editor = boot("\n");
    press(&mut editor, "g!!");
    assert!(editor.buffers.by_name("*shell-command*").is_none());
    assert_eq!(echo(&editor), "g!: nothing to run");
}

/// `g!` belongs to `shell-exec-mode`: its chords sit in that mode's layer,
/// none in the universal grammar's.
#[test]
fn the_chord_is_the_modes() {
    let editor = boot("\n");
    let prefix = [
        ChordPattern::Literal(KeyChord::char('g')),
        ChordPattern::Literal(KeyChord::char('!')),
    ];
    let under = |layer: KeymapLayer| {
        editor
            .keymap
            .layer_bindings(layer, BindingMode::Normal)
            .into_iter()
            .filter(|(path, _)| path.starts_with(&prefix))
            .count()
    };
    assert_eq!(under(KeymapLayer::Builtin), 0);
    assert!(
        under(KeymapLayer::MinorMode(
            lattice_compilation::ShellExecMode::mode_id()
        )) > 0
    );
}

/// `shell-exec-mode` is on in an ordinary buffer from the start.
#[test]
fn the_mode_is_on_in_a_document() {
    let editor = boot("\n");
    let active = editor
        .active_modes
        .get(&editor.document_buffer_id)
        .map(|m| m.keymap_gated_ids())
        .unwrap_or_default();
    assert!(
        active.contains(&lattice_compilation::ShellExecMode::mode_id()),
        "{active:?}"
    );
}
