//! An option its owner reads once, at startup, says so when it is changed.
//!
//! The GUI reads `ui.window.decorations` before the window opens and never
//! again, so `:set ui.window.decorations=none` changes nothing on screen. And
//! `:set` lasts the session while the next start reads the config files again,
//! so unless they hold the new value the change never shows at all. An echo of
//! the new value, like any other option's, leaves the user wondering why the
//! window has not changed.

#![allow(clippy::unwrap_used)]

use lattice_core::Document as CoreDocument;
use lattice_host::action::EchoLevel;
use lattice_host::editor::Editor;

const OPTION: &str = "ui.window.decorations";

/// An editor whose owner has read `ui.window.decorations` at its default,
/// `full`, the way the GUI marks it after the window opens.
fn editor() -> Editor {
    let editor = Editor::boot(CoreDocument::from_text("scratch\n"));
    editor.config.mark_startup_only(OPTION);
    editor
}

fn echo(editor: &Editor) -> (EchoLevel, String) {
    let msg = editor.last_message.as_ref().expect("`:set` echoes");
    (msg.level, msg.text.clone())
}

#[test]
fn a_change_warns_that_it_needs_a_restart_and_a_config_file() {
    let mut editor = editor();
    let _ = editor.do_set(&format!("{OPTION}=none"));
    let (level, text) = echo(&editor);
    assert_eq!(level, EchoLevel::Warn, "{text}");
    assert!(text.contains("restart"), "says it needs a restart: {text}");
    assert!(
        text.contains("lattice.toml"),
        "says a session-only change is lost at the restart: {text}"
    );
    assert!(
        text.contains("in effect now: full"),
        "names the value on screen: {text}"
    );
}

#[test]
fn putting_back_the_value_in_effect_is_an_ordinary_set() {
    let mut editor = editor();
    let _ = editor.do_set(&format!("{OPTION}=none"));
    let _ = editor.do_set(&format!("{OPTION}=full"));
    let (level, text) = echo(&editor);
    assert_eq!(
        level,
        EchoLevel::Info,
        "nothing waits for a restart: {text}"
    );
    assert!(!text.contains("restart"), "{text}");
}

#[test]
fn an_option_nobody_marked_is_an_ordinary_set() {
    let mut editor = editor();
    let _ = editor.do_set("tabstop=3");
    let (level, text) = echo(&editor);
    assert_eq!(level, EchoLevel::Info, "{text}");
    assert!(!text.contains("restart"), "{text}");
}

#[test]
fn setglobal_warns_too() {
    let mut editor = editor();
    let _ = editor.do_set_global(&format!("{OPTION}=transparent"));
    let (level, text) = echo(&editor);
    assert_eq!(level, EchoLevel::Warn, "{text}");
    assert!(text.contains("restart"), "{text}");
}

#[test]
fn describe_option_shows_the_value_in_effect_beside_the_next_one() {
    let mut editor = editor();
    let lines = editor
        .build_describe_option_content(OPTION)
        .unwrap()
        .lines();
    assert!(
        lines.iter().any(|l| l.contains("read once, at startup")),
        "a startup-only option says so even unchanged: {lines:#?}"
    );
    assert!(
        !lines.iter().any(|l| l.starts_with("in effect:")),
        "no second value while nothing waits: {lines:#?}"
    );

    let _ = editor.do_set(&format!("{OPTION}=none"));
    let lines = editor
        .build_describe_option_content(OPTION)
        .unwrap()
        .lines();
    assert!(lines.iter().any(|l| l == "current: none"), "{lines:#?}");
    assert!(
        lines.iter().any(|l| l.starts_with("in effect: full")),
        "the value on screen until a restart: {lines:#?}"
    );
}
