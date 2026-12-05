//! The `:` line submits every line it holds, not the first.
//!
//! A script of several lines reaches the `:` line two ways: loaded from a
//! history, or written in the expanded band (`<C-x><C-e>`). Submit used to
//! read the first line alone, so the rest of the script vanished without a
//! word. Now `:!` runs the whole script, and any command not made to take one
//! refuses the text rather than running part of it.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;

fn boot(text: &str) -> Editor {
    lattice_plugin_loader::disable_autoload();
    Editor::boot(CoreDocument::from_text(text))
}

fn submit(editor: &mut Editor, line: &str) {
    editor.open_command_line("");
    editor.set_command_line_text(line);
    let mut out = DispatchOutcome::default();
    editor.do_command_line_submit(&mut out);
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

/// `:!` over a script runs all of it, in one shell, and the history keeps
/// the whole of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_runs_whole() {
    let mut editor = boot("scratch\n");
    let script = "!X=shared\necho \"got $X\"";
    submit(&mut editor, script);
    let out = settled_output(&mut editor).await;
    assert!(out.contains("got shared"), "{out:?}");
    assert_eq!(
        editor.command_history.last().map(String::as_str),
        Some(script)
    );
}

/// A command not made to take a script refuses one, and nothing of it runs.
#[test]
fn another_command_refuses_several_lines() {
    let mut editor = boot("abc\n");
    submit(&mut editor, "s/abc/xyz/\nignored");
    assert_eq!(editor.document.snapshot().text(), "abc\n");
    assert_eq!(
        echo(&editor),
        ":substitute takes one line; only :! runs several"
    );
}

/// One line with a trailing blank is still one line.
#[test]
fn a_trailing_blank_line_is_not_a_second_line() {
    let mut editor = boot("abc\n");
    submit(&mut editor, "s/abc/xyz/\n");
    assert_eq!(editor.document.snapshot().text(), "xyz\n");
}

/// Walking the history past a script and back to a one-line entry leaves
/// none of the script's tail behind, and a draft of several lines comes back
/// whole.
#[test]
fn walking_the_history_keeps_each_entry_whole() {
    let mut editor = boot("scratch\n");
    editor.command_history.push("w".to_string());
    editor.command_history.push("!one\ntwo\nthree".to_string());
    editor.open_command_line("");
    editor.replace_command_line_text("!draft\nline");
    editor.do_command_history_step(true);
    assert_eq!(editor.command_line_text(), "!one\ntwo\nthree");
    editor.do_command_history_step(true);
    assert_eq!(editor.command_line_text(), "w");
    editor.do_command_history_step(false);
    editor.do_command_history_step(false);
    assert_eq!(editor.command_line_text(), "!draft\nline");
}

/// Editing the line being typed (here a backspace, which reads the first
/// line and writes it back) keeps the lines after it.
#[test]
fn editing_the_first_line_keeps_the_rest() {
    let mut editor = boot("scratch\n");
    editor.open_command_line("");
    editor.replace_command_line_text("!echo ab\necho c");
    editor.do_command_line_backspace();
    assert_eq!(editor.command_line_text(), "!echo a\necho c");
}
