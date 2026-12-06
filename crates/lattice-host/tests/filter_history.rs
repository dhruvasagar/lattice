//! The filter history: every command `:{range}!cmd` filtered lines through
//! is recorded, and the `filter-history` picker puts one back on the `:`
//! line as `.!cmd`.
//!
//! Recording is tested by filtering. The picker tests seed the ring
//! directly: what they test is the listing and the loading. Opening the
//! picker with `q|` or `:history filter` is the renderer's half of
//! `Effect::OpenPicker`, so those are tested in `lattice-ui-tui`.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use lattice_core::Document as CoreDocument;
use lattice_host::chord::KeyChord;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;
use lattice_keymap::{BindingMode, ChordPattern, KeymapLayer};

const TEXT: &str = "delta\ncharlie\nbravo\n";

fn boot() -> Editor {
    lattice_plugin_loader::disable_autoload();
    Editor::boot(CoreDocument::from_text(TEXT))
}

fn ex(editor: &mut Editor, line: &str) {
    let mut out = DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
}

fn echo(editor: &Editor) -> String {
    editor
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

/// Run the tick until the filter's result has been consumed.
async fn land(editor: &mut Editor) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while editor.pending_filter_rx.is_some() && !editor.drain_pending_filter() {
        assert!(Instant::now() < deadline, "the filter never landed");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn rows(editor: &Editor) -> Vec<String> {
    editor
        .picker
        .as_ref()
        .expect("a picker is open")
        .candidates
        .iter()
        .map(|c| c.raw.text.clone())
        .collect()
}

/// A filter records its command, newest last; one refused because another
/// is still running records nothing; a command run with `:!` is not a
/// filter and stays out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_filter_records_its_command() {
    let mut editor = boot();
    ex(&mut editor, "%!sort");
    land(&mut editor).await;
    ex(&mut editor, "1!sleep 1; cat");
    ex(&mut editor, "2!tac");
    assert_eq!(echo(&editor), "!tac: another filter is still running");
    land(&mut editor).await;
    ex(&mut editor, "!echo not-a-filter");
    assert_eq!(editor.filter_history, vec!["sort", "sleep 1; cat"]);
}

/// The picker lists them newest first, and `<CR>` puts `.!cmd` on the `:`
/// line, filtering nothing.
#[test]
fn accepting_loads_dot_bang_and_filters_nothing() {
    let mut editor = boot();
    editor.filter_history = vec!["sort".to_string(), "tr a-z A-Z".to_string()];
    let _ = editor.open_picker("filter-history".to_string(), Vec::new());
    assert_eq!(rows(&editor), vec!["tr a-z A-Z", "sort"]);

    let mut partial = Vec::new();
    let _ = editor.dispatch_chord(
        lattice_protocol::KeyChord::special(lattice_protocol::SpecialKey::Enter),
        &mut partial,
    );
    assert!(editor.picker.is_none(), "accept closes the picker");
    assert_eq!(editor.command_line_text(), ".!tr a-z A-Z");
    assert!(editor.pending_filter_rx.is_none(), "no filter started");
    // Leave the `:` line, which is the focused document while it is open,
    // to read the buffer the filter would have rewritten.
    let _ = editor.dispatch_chord(
        lattice_protocol::KeyChord::special(lattice_protocol::SpecialKey::Esc),
        &mut partial,
    );
    assert_eq!(editor.document.text(), TEXT, "nothing was filtered");
}

/// With nothing filtered the picker says so rather than opening empty.
#[test]
fn an_empty_history_says_so() {
    let mut editor = boot();
    let _ = editor.open_picker("filter-history".to_string(), Vec::new());
    assert!(editor.picker.is_none());
    assert_eq!(echo(&editor), "filter-history: no lines filtered yet");
}

/// `q|` is bound beside `q:` and `q/`, as an exact path, so it is not `q`
/// plus a register.
#[test]
fn q_bar_is_bound_beside_q_colon() {
    let editor = boot();
    let path = [
        ChordPattern::Literal(KeyChord::char('q')),
        ChordPattern::Literal(KeyChord::char('|')),
    ];
    let bound = editor
        .keymap
        .layer_bindings(KeymapLayer::Builtin, BindingMode::Normal)
        .into_iter()
        .any(|(p, _)| p.as_slice() == path);
    assert!(bound);
}
