//! An action a mode declares for a shared verb — a form's submit and discard,
//! what `gr` or `<Tab>` runs in its buffers — names a registered command.
//!
//! The host resolves each declaration by name, and a name with no command
//! behind it resolves to nothing: a form's `:w` then submits nothing, `gr`
//! says there is nothing to refresh. The handler binding skips it the same
//! way, with a debug log. So a mode that declares the action but forgets to
//! declare the command looks wired and does the wrong thing, which is exactly
//! how oil's `:w` first failed when it was moved onto a declared action.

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
        let form = mode.form();
        let refresh = mode.refresh_action();
        let fold = mode.fold_toggle_action();
        for (verb, action) in [
            ("form.submit", form.as_ref().map(|f| f.submit.as_ref())),
            (
                "form.discard",
                form.as_ref().and_then(|f| f.discard.as_deref()),
            ),
            ("refresh_action", refresh.as_deref()),
            ("fold_toggle_action", fold.as_deref()),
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
         falls back (a form submits nothing, `gr` refreshes nothing); register \
         the command beside the mode's other actions: {unregistered:#?}"
    );
}
