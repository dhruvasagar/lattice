//! A plugin's form, refresh and fold declarations work as a native mode's do.
//!
//! The `multiseam-guest` fixture declares `multiseam-form-mode`, a compose
//! form whose submit and discard cleanup are the plugin's own grammar actions
//! and whose `gr` is another, and `multiseam-unknown-commands-mode`, whose
//! every declaration names a command nothing registered. Everything goes
//! through the chords and ex lines a user types. Skips when the fixture was
//! not built (no `wasm32-wasip2` target), as every multiseam-guest test does.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use lattice_config::ConfigRegistry;
use lattice_core::Document as CoreDocument;
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;
use lattice_mode::ModeId;
use lattice_plugin_host::{PluginHost, TrustTier};
use lattice_plugin_loader::{LoaderServices, PluginLoader};

fn multiseam_guest_wasm() -> Option<Vec<u8>> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lattice-plugin-host/tests/fixtures/multiseam-guest/target/wasm32-wasip2/release/multiseam_guest.wasm"
    );
    std::fs::read(path).ok()
}

/// A sealed editor with the fixture loaded, or `None` when it was not built.
async fn boot() -> Option<Editor> {
    let wasm = multiseam_guest_wasm()?;
    lattice_plugin_loader::disable_autoload();
    let base = tempfile::tempdir().unwrap();
    let plugins = base.path().join("plugins");
    let dir = plugins.join("multiseam");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        "id = \"multiseam\"\nprovides = [\"grammar\", \"modes\", \"config\"]\n",
    )
    .unwrap();
    std::fs::write(dir.join("component.wasm"), wasm).unwrap();

    let mut editor = Editor::boot(CoreDocument::from_text("scratch\n"));
    let host = Arc::new(
        PluginHost::with_dirs(base.path().join("cache"), base.path().join("data")).unwrap(),
    );
    let loader = PluginLoader::with_services(
        host,
        LoaderServices {
            runtime: Some(tokio::runtime::Handle::current()),
            bus: Some(editor.event_bus.clone()),
            command_registry: Some(editor.registry.clone()),
            mode_registry: Some(editor.mode_registry.clone()),
            keymap: Some(editor.keymap.clone()),
            config_registry: Some(Arc::new(ConfigRegistry::default())),
            ..Default::default()
        },
    );
    let loaded = loader.discover_and_load(&plugins, TrustTier::Bundled).await;
    assert_eq!(loaded, 1, "the multiseam plugin loads");
    // Nothing reads the plugin directory after the load.
    std::mem::forget(base);
    editor.cursor = lattice_protocol::position::Position::new(0, 0);
    Some(editor)
}

/// Open a buffer holding `text` with the plugin's form mode on it; returns
/// (origin, form).
fn open_form(editor: &mut Editor, text: &str) -> (lattice_core::BufferId, lattice_core::BufferId) {
    let origin = editor.active_pane_buffer_id();
    editor.open_synthetic_buffer_seeded(
        "*multiseam-form*",
        "text-mode",
        Some(text),
        None,
        Some("multiseam-form-mode"),
    );
    let form = editor.active_pane_buffer_id();
    assert_ne!(form, origin, "the form opened");
    assert!(
        editor.form_spec(form).is_some(),
        "the plugin mode's form is declared on the buffer"
    );
    editor.cursor = lattice_protocol::position::Position::new(0, 0);
    (origin, form)
}

fn ex(editor: &mut Editor, line: &str) -> DispatchOutcome {
    let mut out = DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
    out
}

fn keys(editor: &mut Editor, chords: &str) {
    let mut partial = Vec::new();
    for chord in lattice_protocol::chord::parse_chord_sequence(chords).unwrap() {
        let _ = editor.dispatch_chord(chord, &mut partial);
    }
}

fn echo(editor: &Editor) -> String {
    editor
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn declaring_a_form_pulls_in_form_mode() {
    let Some(mut editor) = boot().await else {
        return;
    };
    let (_, form) = open_form(&mut editor, "hello form\n");
    assert!(
        editor
            .active_modes
            .get(&form)
            .is_some_and(|m| m.has_minor(lattice_mode::FormMode::mode_id())),
        "the implies cascade pulls form-mode in for a plugin mode too"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn w_runs_the_plugins_submit_on_the_forms_text_and_closes_it() {
    let Some(mut editor) = boot().await else {
        return;
    };
    let (origin, form) = open_form(&mut editor, "hello form\n");

    ex(&mut editor, "w");

    assert_eq!(echo(&editor), "multiseam-form submitted: hello form");
    assert!(
        !editor.buffers.contains(form),
        "a submit reporting done closes a compose form"
    );
    assert_eq!(editor.active_pane_buffer_id(), origin);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_submit_reporting_kept_leaves_the_form_open() {
    let Some(mut editor) = boot().await else {
        return;
    };
    let (_, form) = open_form(&mut editor, "\n");

    let out = ex(&mut editor, "wq");

    assert_eq!(echo(&editor), "multiseam-form: nothing to submit");
    assert!(editor.buffers.contains(form), "a kept form stays open");
    assert_eq!(editor.active_pane_buffer_id(), form);
    assert!(
        !out.effects
            .iter()
            .any(|e| matches!(e, lattice_grammar::Effect::QuitEditor { .. })),
        "`:wq` on a kept form does not quit"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_ctrl_k_runs_the_plugins_cleanup_then_closes() {
    let Some(mut editor) = boot().await else {
        return;
    };
    let (origin, form) = open_form(&mut editor, "never submitted\n");

    keys(&mut editor, "<C-c><C-k>");

    assert_eq!(echo(&editor), "multiseam-form-cleaned");
    assert!(!editor.buffers.contains(form));
    assert_eq!(editor.active_pane_buffer_id(), origin);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gr_runs_the_plugins_refresh() {
    let Some(mut editor) = boot().await else {
        return;
    };
    let (_, form) = open_form(&mut editor, "hello form\n");

    keys(&mut editor, "gr");

    // `multiseam-read` echoes the character under the cursor.
    assert_eq!(echo(&editor), "h");
    assert!(editor.buffers.contains(form), "a refresh is not a submit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn declarations_naming_unknown_commands_are_dropped_and_the_mode_registers() {
    let Some(editor) = boot().await else {
        return;
    };
    let registry = editor.mode_registry.load();
    let mode = registry
        .get(ModeId::new("multiseam-unknown-commands-mode"))
        .expect("a mode with bad declarations still registers");
    assert!(mode.form().is_none(), "an unknown submit drops the form");
    assert!(mode.refresh_action().is_none());
    assert!(mode.fold_toggle_action().is_none());
}
