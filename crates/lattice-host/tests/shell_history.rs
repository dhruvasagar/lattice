//! The shell history: every command run through the shell is recorded, and
//! the `shell-history` picker lists them to put back on the `:` line.
//!
//! Recording is the shell service's, so each way of running is tested by
//! running, not by pushing into the ring. The picker tests seed the ring
//! directly: what they test is the listing and the loading. Opening the
//! picker with `q!` or `:history shell` is the renderer's half of
//! `Effect::OpenPicker`, so those are tested in `lattice-ui-tui`.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_compilation::ShellHistoryHandle;
use lattice_completion::Annotation;
use lattice_core::Document as CoreDocument;
use lattice_host::chord::KeyChord;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;
use lattice_keymap::{BindingMode, ChordPattern, KeymapLayer};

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

fn history(editor: &Editor) -> ShellHistoryHandle {
    (*editor
        .services
        .get::<ShellHistoryHandle>()
        .expect("lattice-compilation registers the shell history"))
    .clone()
}

fn press(editor: &mut Editor, keys: &str) {
    let mut partial = Vec::new();
    for c in keys.chars() {
        let _ = editor.dispatch_chord(KeyChord::char(c), &mut partial);
    }
}

fn enter(editor: &mut Editor) {
    let mut partial = Vec::new();
    let _ = editor.dispatch_chord(
        lattice_protocol::KeyChord::special(lattice_protocol::SpecialKey::Enter),
        &mut partial,
    );
}

fn open(editor: &mut Editor) {
    let _ = editor.open_picker("shell-history".to_string(), Vec::new());
}

fn submit(editor: &mut Editor, line: &str) {
    editor.open_command_line("");
    editor.replace_command_line_text(line);
    let mut out = DispatchOutcome::default();
    editor.do_command_line_submit(&mut out);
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

/// Run the tick until `*shell-command*` shows `needle` and the command has
/// finished.
async fn settle(editor: &mut Editor, needle: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        editor.run_tick_pending();
        let text = editor
            .buffers
            .by_name("*shell-command*")
            .map(|buffer| {
                editor
                    .buffers
                    .document_handle(buffer)
                    .unwrap()
                    .snapshot()
                    .buffer
                    .as_string()
            })
            .unwrap_or_default();
        if text.contains(needle)
            && (text.contains("Command finished") || text.contains("Command exited"))
        {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "`{needle}` never finished: {text:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// `:!` records what it runs, and the picker lists it newest first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_is_recorded_and_q_bang_lists_it() {
    let mut editor = boot("scratch\n");
    submit(&mut editor, "!echo first-run");
    settle(&mut editor, "first-run\n").await;
    submit(&mut editor, "!echo second-run");
    settle(&mut editor, "second-run\n").await;
    assert_eq!(
        history(&editor).entries(),
        vec!["echo first-run", "echo second-run"]
    );

    open(&mut editor);
    assert_eq!(rows(&editor), vec!["echo second-run", "echo first-run"]);
}

/// `g!` records the script it ran, every line of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn g_bang_records_the_script_it_ran() {
    let mut editor = boot("echo one\necho two\n");
    press(&mut editor, "g!ip");
    settle(&mut editor, "two\n").await;
    assert_eq!(history(&editor).entries(), vec!["echo one\necho two"]);
}

/// `<CR>` puts the command on the `:` line as `!<command>` and runs nothing.
#[test]
fn accepting_loads_it_and_runs_nothing() {
    let mut editor = boot("scratch\n");
    history(&editor).push("echo loaded");
    open(&mut editor);
    enter(&mut editor);
    assert!(editor.picker.is_none(), "accept closes the picker");
    assert_eq!(editor.command_line_text(), "!echo loaded");
    assert!(
        editor.buffers.by_name("*shell-command*").is_none(),
        "nothing ran"
    );
}

/// A script is listed by its first line with the count of the rest, loads
/// whole, and the one-row `:` line says how many lines it is not showing.
#[test]
fn a_script_is_listed_by_its_first_line_and_loads_whole() {
    let mut editor = boot("scratch\n");
    history(&editor).push("X=1\necho $X\necho done");
    open(&mut editor);
    assert_eq!(rows(&editor), vec!["X=1"]);
    let annotations = &editor.picker.as_ref().unwrap().candidates[0]
        .raw
        .annotations;
    assert_eq!(annotations, &vec![Annotation::Kind("+2 lines".into())]);

    enter(&mut editor);
    assert_eq!(editor.command_line_text(), "!X=1\necho $X\necho done");
    assert_eq!(
        (editor.cursor.line, editor.cursor.byte),
        (0, 4),
        "the cursor is at the end of the line the `:` line shows"
    );
    editor.publish_render_state();
    let state = editor.render_state.load();
    assert_eq!(&*state.modeline.cmdline_text, "!X=1");
    assert_eq!(state.modeline.cmdline_more_lines, 2);
}

/// `q!` belongs to `shell-exec-mode`, not the universal grammar.
#[test]
fn q_bang_is_the_modes() {
    let editor = boot("\n");
    let path = [
        ChordPattern::Literal(KeyChord::char('q')),
        ChordPattern::Literal(KeyChord::char('!')),
    ];
    let under = |layer: KeymapLayer| {
        editor
            .keymap
            .layer_bindings(layer, BindingMode::Normal)
            .into_iter()
            .filter(|(p, _)| p.as_slice() == path)
            .count()
    };
    assert_eq!(under(KeymapLayer::Builtin), 0);
    assert_eq!(
        under(KeymapLayer::MinorMode(
            lattice_compilation::ShellExecMode::mode_id()
        )),
        1
    );
}

fn echo(editor: &Editor) -> String {
    editor
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

/// `:!!` runs the last command again, and the ring keeps it once. The
/// command counts its own runs in a file, so the second output can only
/// come from a second run.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bang_bang_runs_the_last_command_again() {
    let counter = std::env::temp_dir().join(format!("lattice-bang-bang-{}", std::process::id()));
    let _ = std::fs::remove_file(&counter);
    let command = format!(
        // `$(( ))` because macOS's `wc` pads its count with spaces.
        "printf x >> {0}; echo runs=$(( $(wc -c < {0}) ))",
        counter.display()
    );
    let mut editor = boot("scratch\n");
    submit(&mut editor, &format!("!{command}"));
    settle(&mut editor, "runs=1").await;
    submit(&mut editor, "!!");
    settle(&mut editor, "runs=2").await;
    let _ = std::fs::remove_file(&counter);
    assert_eq!(history(&editor).entries(), vec![command]);
}

/// With nothing run, `:!!` is vim's `E34` on the echo line, and no
/// `*shell-command*` buffer opens to say so instead.
#[test]
fn bang_bang_with_nothing_run_is_e34() {
    let mut editor = boot("scratch\n");
    submit(&mut editor, "!!");
    assert_eq!(echo(&editor), "E34: No previous command");
    assert!(editor.buffers.by_name("*shell-command*").is_none());
}

/// `!!` with more after it is refused, not handed to the shell.
#[test]
fn bang_bang_takes_nothing_after_it() {
    let mut editor = boot("scratch\n");
    history(&editor).push("echo earlier");
    submit(&mut editor, "!! more");
    assert!(
        echo(&editor).contains("takes nothing after it"),
        "{}",
        echo(&editor)
    );
    assert!(editor.buffers.by_name("*shell-command*").is_none());
}
