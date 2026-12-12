//! `:history` and `:picker` never overlap: a history opens with
//! `:history <kind>` (the kind its source declares) and `:picker` refuses it,
//! naming the command that opens it. Typed through the real `:` line.

use lattice_core::Document as CoreDocument;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;

fn boot() -> Editor {
    lattice_plugin_loader::disable_autoload();
    Editor::boot(CoreDocument::from_text("text\n"))
}

/// Submit `line` on the `:` line; the picker it asks for, if any. Opening a
/// picker is the peer's half (`Effect::OpenPicker`), so the effect is what
/// the host's half answers with.
fn submit(editor: &mut Editor, line: &str) -> Option<String> {
    editor.open_command_line("");
    editor.replace_command_line_text(line);
    let mut out = DispatchOutcome::default();
    editor.do_command_line_submit(&mut out);
    out.effects.iter().find_map(|effect| match effect {
        lattice_grammar::Effect::OpenPicker { source, .. } => Some(source.clone()),
        _ => None,
    })
}

fn echo(editor: &Editor) -> String {
    editor
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

#[test]
fn history_opens_the_source_declaring_the_kind() {
    let mut editor = boot();
    assert_eq!(
        submit(&mut editor, "history searches").as_deref(),
        Some("search-history")
    );
}

#[test]
fn a_bare_history_opens_the_command_history() {
    let mut editor = boot();
    assert_eq!(submit(&mut editor, "history").as_deref(), Some("history"));
}

#[test]
fn an_unknown_kind_says_so_and_opens_nothing() {
    let mut editor = boot();
    assert_eq!(submit(&mut editor, "history files"), None);
    assert!(
        echo(&editor).contains("no history named `files`"),
        "got {:?}",
        echo(&editor)
    );
}

#[test]
fn picker_refuses_a_history_and_names_its_command() {
    let mut editor = boot();
    assert_eq!(submit(&mut editor, "picker search-history"), None);
    assert!(
        echo(&editor).contains(":history searches"),
        "got {:?}",
        echo(&editor)
    );
}

#[test]
fn history_jumps_opens_the_jump_list_and_picker_refuses_it() {
    let mut editor = boot();
    assert_eq!(
        submit(&mut editor, "history jumps").as_deref(),
        Some("jumps-history")
    );
    assert_eq!(submit(&mut editor, "picker jumps-history"), None);
    assert!(
        echo(&editor).contains(":history jumps"),
        "got {:?}",
        echo(&editor)
    );
}

#[test]
fn picker_still_opens_every_other_source() {
    let mut editor = boot();
    assert_eq!(
        submit(&mut editor, "picker buffers").as_deref(),
        Some("buffers")
    );
}

/// A history registered after boot, as a plugin's is, is opened by its
/// declared kind; its id need not end in `-history`.
#[test]
fn a_history_registered_later_is_opened_by_its_kind() {
    let mut editor = boot();
    let pickers = editor
        .services
        .get::<lattice_picker::PickerRegistryHandle>()
        .expect("the picker registry is a service");
    pickers.rcu(|current| {
        let mut next = lattice_picker::PickerRegistry::clone(current);
        next.register(
            lattice_picker::PickerSourceSpec::no_args("captures", "Org captures.")
                .with_history("captures"),
        );
        next
    });

    assert_eq!(submit(&mut editor, "picker captures"), None);
    assert!(
        echo(&editor).contains(":history captures"),
        "got {:?}",
        echo(&editor)
    );
    assert_eq!(
        submit(&mut editor, "history captures").as_deref(),
        Some("captures")
    );
}
