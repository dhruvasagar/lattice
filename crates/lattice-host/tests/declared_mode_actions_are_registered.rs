//! An action a mode declares for a shared verb — what `:w`, `gr` or `<Tab>`
//! runs in its buffers — names a registered command.
//!
//! The host resolves each declaration by name, and a name with no command
//! behind it resolves to nothing without an error: `:w` then writes the
//! listing to a file instead of applying it, `gr` says there is nothing to
//! refresh. The handler binding skips it the same way, with a debug log. So a
//! mode that declares the action but forgets to declare the command looks
//! wired and does the wrong thing, which is exactly how oil's `:w` first
//! failed when it moved onto `write_action`.

use lattice_core::Document as CoreDocument;
use lattice_host::editor::Editor;

#[test]
fn every_declared_mode_action_names_a_registered_command() {
    lattice_plugin_loader::disable_autoload();
    let editor = Editor::boot(CoreDocument::from_text("scratch\n"));
    let commands = editor
        .services
        .get::<lattice_grammar::CommandRegistryHandle>()
        .expect("the command registry is a boot service")
        .load_full();
    let registry = editor.mode_registry.load();

    let mut unregistered: Vec<String> = Vec::new();
    let mut checked = 0;
    for (mode_id, mode) in registry.iter() {
        for (verb, action) in [
            ("write_action", mode.write_action()),
            ("refresh_action", mode.refresh_action()),
            ("fold_toggle_action", mode.fold_toggle_action()),
        ] {
            let Some(action) = action else { continue };
            checked += 1;
            if commands.id_by_name(action).is_none() {
                unregistered.push(format!("{mode_id}::{verb} = {action}"));
            }
        }
    }
    unregistered.sort();

    assert!(
        checked > 0,
        "no mode declared any action — the walk is broken"
    );
    assert!(
        unregistered.is_empty(),
        "these declarations name no registered command, so the verb silently \
         falls back (`:w` writes a file, `gr` refreshes nothing); register \
         the command beside the mode's other actions: {unregistered:#?}"
    );
}
