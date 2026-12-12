//! `form-mode`'s lifecycle, driven through real forms on a booted editor:
//! `llm-system` as the compose form, oil as the view.
//!
//! Each test is a row of the lifecycle table in
//! `docs/dev/architecture/form-mode.md` §4: what `:w`, `:wq`, `:q`, `:q!`,
//! `:qa`, `C-c C-c` and `C-c C-k` do to a form, and that a compose form's quit
//! never reaches a peer, which would close the pane or the editor.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_ai::llm::options::LlmSystem;
use lattice_core::Document as CoreDocument;
use lattice_grammar::{Effect, FormOutcome};
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;
use lattice_protocol::edit::Edit;
use lattice_protocol::position::{Position, Range};

fn boot() -> Editor {
    lattice_plugin_loader::disable_autoload();
    Editor::boot(CoreDocument::from_text("scratch\n"))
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

fn quits(out: &DispatchOutcome) -> bool {
    out.effects
        .iter()
        .any(|e| matches!(e, Effect::QuitEditor { .. }))
}

/// Open `:llm-system` over the scratch buffer; returns (origin, form).
fn compose_form(editor: &mut Editor) -> (lattice_core::BufferId, lattice_core::BufferId) {
    let origin = editor.active_pane_buffer_id();
    let out = ex(editor, "llm-system");
    for effect in out.effects {
        if let Effect::OpenSyntheticBuffer {
            name,
            mode_id,
            content,
            cursor,
            activate_minor,
        } = effect
        {
            editor.open_synthetic_buffer_seeded(
                &name,
                &mode_id,
                content.as_deref(),
                cursor,
                activate_minor.as_deref(),
            );
        }
    }
    let form = editor.active_pane_buffer_id();
    assert_ne!(form, origin, "`:llm-system` opened its form");
    assert!(
        editor.form_spec(form).is_some(),
        "llm-system declares a form"
    );
    (origin, form)
}

fn type_into_form(editor: &mut Editor, text: &str) {
    editor
        .apply_edit_blocking(Edit::insert(Position::new(0, 0), text))
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn declaring_a_form_activates_form_mode() {
    let mut editor = boot();
    let (_, form) = compose_form(&mut editor);
    assert!(
        editor
            .active_modes
            .get(&form)
            .is_some_and(|m| m.has_minor(lattice_mode::FormMode::mode_id())),
        "the implies cascade pulls form-mode in"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_ctrl_c_submits_like_w_and_closes_a_compose_form() {
    let mut editor = boot();
    let (origin, form) = compose_form(&mut editor);
    type_into_form(&mut editor, "Be brief.");

    keys(&mut editor, "<C-c><C-c>");

    assert_eq!(
        editor.resolved_option::<LlmSystem>(origin).as_str(),
        "Be brief."
    );
    assert!(
        !editor.buffers.contains(form),
        "a submitted compose form closes"
    );
    assert_eq!(editor.active_pane_buffer_id(), origin);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_ctrl_k_discards_and_closes_without_submitting() {
    let mut editor = boot();
    let (origin, form) = compose_form(&mut editor);
    type_into_form(&mut editor, "never applied");

    keys(&mut editor, "<C-c><C-k>");

    assert_eq!(editor.resolved_option::<LlmSystem>(origin).as_str(), "");
    assert!(!editor.buffers.contains(form));
    assert_eq!(editor.active_pane_buffer_id(), origin);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn q_on_a_modified_form_refuses_and_keeps_the_text() {
    let mut editor = boot();
    let (_, form) = compose_form(&mut editor);
    type_into_form(&mut editor, "half written");

    let out = ex(&mut editor, "q");

    assert!(!quits(&out), "the refusal never reaches a peer");
    assert!(editor.buffers.contains(form));
    assert_eq!(editor.active_pane_buffer_id(), form);
    assert!(
        echo(&editor).contains("form has unsubmitted changes"),
        "{}",
        echo(&editor)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn q_on_an_untouched_compose_form_closes_it_and_never_the_pane() {
    let mut editor = boot();
    let (origin, form) = compose_form(&mut editor);

    let out = ex(&mut editor, "q");

    assert!(!quits(&out), "a compose form's quit closes the form only");
    assert!(!editor.buffers.contains(form));
    assert_eq!(editor.active_pane_buffer_id(), origin);
}

/// A form whose name does not say what it edits has nowhere to apply to, so
/// its submit reports `Kept`: the text stays and the `:wq` does not quit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_submit_leaves_the_form_open_and_wq_does_not_quit() {
    let mut editor = boot();
    editor.open_synthetic_buffer_seeded("*not-a-form*", "llm-system-mode", Some("x"), None, None);
    let form = editor.active_pane_buffer_id();
    type_into_form(&mut editor, "typed ");

    let out = ex(&mut editor, "wq");

    assert!(!quits(&out), "a kept form's `:wq` does not quit");
    assert!(editor.buffers.contains(form));
    assert_eq!(editor.active_pane_buffer_id(), form);
    assert!(
        editor.buffers.document_dirty(form),
        "the text is still unsubmitted"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn qa_refuses_while_a_form_holds_unsubmitted_text() {
    let mut editor = boot();
    let (_, form) = compose_form(&mut editor);
    type_into_form(&mut editor, "half written");

    let out = ex(&mut editor, "qa");
    assert!(
        !quits(&out),
        "`:qa` treats a modified form as a modified file"
    );
    assert!(
        echo(&editor).contains(&format!("#{}", form.0)),
        "{}",
        echo(&editor)
    );

    let out = ex(&mut editor, "qa!");
    assert!(quits(&out), "`:qa!` still quits");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_submit_refuses_a_second_and_holds_the_quit_until_it_settles() {
    let mut editor = boot();
    let (origin, form) = compose_form(&mut editor);
    editor
        .pending_forms
        .insert(form, lattice_host::form::PendingForm::default());

    let _ = ex(&mut editor, "w");
    assert_eq!(echo(&editor), "form: already submitting");

    let out = ex(&mut editor, "q");
    assert!(!quits(&out));
    assert!(editor.pending_forms[&form].quit_after, "the quit waits");
    assert!(editor.buffers.contains(form));

    let _ = editor.handle_effect(Effect::FormSettled {
        buffer: form,
        outcome: FormOutcome::Done,
    });
    assert!(!editor.buffers.contains(form), "settling done closes it");
    assert_eq!(editor.active_pane_buffer_id(), origin);
    assert!(editor.pending_forms.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settling_kept_leaves_the_form_open_and_submittable() {
    let mut editor = boot();
    let (_, form) = compose_form(&mut editor);
    editor
        .pending_forms
        .insert(form, lattice_host::form::PendingForm::default());

    let _ = editor.handle_effect(Effect::FormSettled {
        buffer: form,
        outcome: FormOutcome::Kept,
    });

    assert!(editor.buffers.contains(form));
    assert!(editor.pending_forms.is_empty(), "a new submit is allowed");
}

/// A compose form shown in another pane closes there; the pane the user is
/// in keeps its buffer and its focus.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_form_settled_from_another_pane_closes_there_without_moving_focus() {
    let mut editor = boot();
    let (origin, form) = compose_form(&mut editor);
    editor
        .pending_forms
        .insert(form, lattice_host::form::PendingForm::default());
    // The split and the switch the peers would apply for `:vsplit` / `:b`.
    editor.do_split_pane(lattice_core::ui::pane::SplitOrientation::Vertical);
    assert!(editor.activate_document(origin));
    let here = editor.pane_tree.active_index();
    assert_eq!(editor.active_pane_buffer_id(), origin);
    assert!(
        editor
            .pane_tree
            .leaves()
            .iter()
            .any(|p| p.buffer_id == form),
        "the form is still shown in the other pane"
    );

    let _ = editor.handle_effect(Effect::FormSettled {
        buffer: form,
        outcome: FormOutcome::Done,
    });

    assert!(!editor.buffers.contains(form));
    assert_eq!(editor.pane_tree.active_index(), here, "focus did not move");
    assert_eq!(editor.active_pane_buffer_id(), origin);
}

// --- a view: oil ---------------------------------------------------------

fn oil_with_a_rename(dir: &std::path::Path) -> Editor {
    std::fs::write(dir.join("a.txt"), "").unwrap();
    let mut editor = boot();
    editor.do_open_oil(Some(dir.to_path_buf()));
    let first = Range::new(Position::new(0, 0), Position::new(0, 5));
    lattice_runtime::block_on(editor.document.apply_edit(Edit::replace(first, "c.txt"))).unwrap();
    editor.cursor = Position::new(0, 0);
    editor
}

#[test]
fn q_on_a_view_is_the_ordinary_quit() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = oil_with_a_rename(dir.path());

    let out = ex(&mut editor, "q");

    assert!(
        quits(&out),
        "a view's `:q` reaches the peer's quit, which closes the pane or \
         quits the editor under the ordinary dirty guard"
    );
    assert!(
        !echo(&editor).contains("form has unsubmitted changes"),
        "{}",
        echo(&editor)
    );
}

#[test]
fn qa_leaves_a_modified_view_to_the_ordinary_guard() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = oil_with_a_rename(dir.path());

    let out = ex(&mut editor, "qa");

    assert!(quits(&out), "the form check covers compose forms only");
}

#[test]
fn ctrl_c_ctrl_c_applies_a_view_and_leaves_it_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = oil_with_a_rename(dir.path());
    let listing = editor.active_pane_buffer_id();

    keys(&mut editor, "<C-c><C-c>");

    assert!(dir.path().join("c.txt").exists(), "{}", echo(&editor));
    assert!(editor.buffers.contains(listing), "a view stays open");
}

#[test]
fn a_view_q_bang_keeps_its_vim_meaning() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = oil_with_a_rename(dir.path());

    let out = ex(&mut editor, "q!");

    assert!(
        quits(&out),
        "a view's `:q!` is the ordinary quit, for the peer"
    );
    assert!(dir.path().join("a.txt").exists(), "nothing applied");
}

/// A compose form whose submit files its text into `target` and reports
/// `Done` after the write, the way org's capture does.
struct FilingForm;

const FILING_SUBMIT: &str = "test-filing-form-submit";

impl lattice_mode::Mode for FilingForm {
    type Guard = ();
    fn id(&self) -> lattice_mode::ModeId {
        lattice_mode::ModeId::new("test-filing-form-mode")
    }
    fn kind(&self) -> lattice_mode::ModeKind {
        lattice_mode::ModeKind::Minor
    }
    fn activation_policy(&self) -> lattice_mode::ActivationPolicy {
        lattice_mode::ActivationPolicy::Manual
    }
    fn form(&self) -> Option<lattice_mode::FormSpec> {
        Some(lattice_mode::FormSpec::compose(FILING_SUBMIT))
    }
    fn on_activate(
        &self,
        _ctx: lattice_mode::ModeContext,
    ) -> lattice_mode::LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// Register [`FilingForm`], with a submit writing into `target` and then,
/// with `return_to`, focusing that buffer before the form closes, as org's
/// capture returns to the buffer it was started from.
fn register_filing_form(
    editor: &mut Editor,
    target: std::path::PathBuf,
    return_to: Option<lattice_core::BufferId>,
) {
    let mut modes = (**editor.mode_registry.load()).clone();
    modes.register(FilingForm).unwrap();
    editor.mode_registry.store(std::sync::Arc::new(modes));
    let handle = editor
        .services
        .get::<lattice_grammar::CommandRegistryHandle>()
        .unwrap();
    let mut commands = (**handle.load()).clone();
    commands.register_action(
        FILING_SUBMIT,
        "file the form's text, then report done",
        lattice_grammar::registry::ActionSpec {
            apply: std::sync::Arc::new(move |_| {
                let focus = return_to.map(|b| Effect::FocusBuffer(b.0));
                Ok(Effect::Many(vec![
                    Effect::WriteToFile {
                        path: target.clone(),
                        anchor: lattice_grammar::FileAnchor::End,
                        text: "* Filed\n".to_string(),
                        cut: None,
                        create_parents: false,
                        // As org's capture does: the filed entry is on disk.
                        save: true,
                    },
                    focus.unwrap_or(Effect::None),
                    Effect::Form(FormOutcome::Done),
                ]))
            }),
            args_schema: vec![],
        },
    );
    handle.store(std::sync::Arc::new(commands));
}

/// Register [`FilingForm`], with a submit writing into `target`, and open
/// a form of it with no file of its own; returns (origin, form).
fn filing_form(
    editor: &mut Editor,
    target: std::path::PathBuf,
) -> (lattice_core::BufferId, lattice_core::BufferId) {
    register_filing_form(editor, target, None);
    let origin = editor.active_pane_buffer_id();
    editor.open_synthetic_buffer_seeded(
        "*filing-form*",
        "text-mode",
        None,
        None,
        Some("test-filing-form-mode"),
    );
    let form = editor.active_pane_buffer_id();
    assert_ne!(form, origin, "the form opened");
    assert!(editor.form_spec(form).is_some(), "the form is declared");
    (origin, form)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_submit_whose_write_lands_closes_the_form() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = boot();
    let (origin, form) = filing_form(&mut editor, dir.path().join("notes.org"));
    type_into_form(&mut editor, "a note");

    keys(&mut editor, "<C-c><C-c>");

    assert!(!editor.buffers.contains(form), "filed, so the form closes");
    assert_eq!(editor.active_pane_buffer_id(), origin);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_submit_whose_write_fails_keeps_the_form_and_its_text() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = boot();
    // A missing folder: the write is refused, and the batch stops there.
    let target = dir.path().join("missing").join("notes.org");
    let (_, form) = filing_form(&mut editor, target);
    type_into_form(&mut editor, "a note");

    let out = ex(&mut editor, "wq");

    assert!(
        editor.buffers.contains(form),
        "the `Done` after a failed write never landed, so the form stays"
    );
    assert_eq!(editor.active_pane_buffer_id(), form);
    assert!(
        editor.buffers.document_dirty(form),
        "its text is unsubmitted"
    );
    assert!(!quits(&out), "and the quit of `:wq` does not run");
}

/// A [`FilingForm`] that is a file of its own, `draft`, filing into
/// `target`, as an org capture is; returns (origin, form).
fn draft_form(
    editor: &mut Editor,
    draft: &std::path::Path,
    target: std::path::PathBuf,
) -> (lattice_core::BufferId, lattice_core::BufferId) {
    let origin = editor.active_pane_buffer_id();
    register_filing_form(editor, target, Some(origin));
    let _ = editor.open_buffer_at(
        Some(draft.to_path_buf()),
        lattice_protocol::position::Position::new(0, 0),
        false,
        Some("a note\n"),
        Some("test-filing-form-mode"),
    );
    let form = editor.active_pane_buffer_id();
    assert_ne!(form, origin, "the draft opened");
    assert!(editor.form_spec(form).is_some(), "the draft is a form");
    (origin, form)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn w_in_a_form_with_a_file_of_its_own_saves_it_and_submits_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (draft, target) = (dir.path().join("draft.org"), dir.path().join("notes.org"));
    let mut editor = boot();
    let (_, form) = draft_form(&mut editor, &draft, target.clone());

    ex(&mut editor, "w");

    assert_eq!(std::fs::read_to_string(&draft).unwrap(), "a note\n");
    assert!(!target.exists(), "`:w` saved the draft and filed nothing");
    assert!(editor.buffers.contains(form), "a saved draft stays open");
    assert!(!editor.buffers.document_dirty(form));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_ctrl_c_in_a_form_with_a_file_of_its_own_submits_it() {
    let dir = tempfile::tempdir().unwrap();
    let (draft, target) = (dir.path().join("draft.org"), dir.path().join("notes.org"));
    let mut editor = boot();
    let (origin, form) = draft_form(&mut editor, &draft, target.clone());

    keys(&mut editor, "<C-c><C-c>");

    assert_eq!(std::fs::read_to_string(&target).unwrap(), "* Filed\n");
    assert!(!editor.buffers.contains(form), "filed, so the form closes");
    assert_eq!(editor.active_pane_buffer_id(), origin);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn q_on_an_unsaved_form_with_a_file_of_its_own_names_both_ways_out() {
    let dir = tempfile::tempdir().unwrap();
    let (draft, target) = (dir.path().join("draft.org"), dir.path().join("notes.org"));
    let mut editor = boot();
    let (_, form) = draft_form(&mut editor, &draft, target);

    let out = ex(&mut editor, "q");

    assert!(editor.buffers.contains(form));
    assert!(!quits(&out));
    assert_eq!(
        echo(&editor),
        "form has unsaved changes (:w saves, C-c C-c submits, :q! or C-c C-k discards)"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wq_in_a_form_with_a_file_of_its_own_saves_and_closes_without_submitting() {
    let dir = tempfile::tempdir().unwrap();
    let (draft, target) = (dir.path().join("draft.org"), dir.path().join("notes.org"));
    let mut editor = boot();
    let (origin, form) = draft_form(&mut editor, &draft, target.clone());

    let out = ex(&mut editor, "wq");

    assert_eq!(std::fs::read_to_string(&draft).unwrap(), "a note\n");
    assert!(!target.exists(), "nothing was filed");
    assert!(!editor.buffers.contains(form), "the saved draft closed");
    assert_eq!(editor.active_pane_buffer_id(), origin);
    assert!(
        !quits(&out),
        "a compose form's quit never reaches the peers"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn submitting_from_insert_leaves_insert_where_the_form_was() {
    let dir = tempfile::tempdir().unwrap();
    let (draft, target) = (dir.path().join("draft.org"), dir.path().join("notes.org"));
    let mut editor = boot();
    // Mid-line, so a cursor-back-one in the wrong buffer would show.
    editor.cursor = lattice_protocol::position::Position::new(0, 3);
    let origin_cursor = editor.cursor;
    // This form's submit focuses the buffer it was opened from before the
    // form closes, so leaving Insert afterwards would land there.
    let (origin, form) = draft_form(&mut editor, &draft, target.clone());
    editor.enter_mode(lattice_grammar::ModalState::Insert);

    keys(&mut editor, "<C-c><C-c>");

    assert_eq!(std::fs::read_to_string(&target).unwrap(), "* Filed\n");
    assert!(!editor.buffers.contains(form));
    assert_eq!(editor.active_pane_buffer_id(), origin);
    assert_eq!(
        editor.modal,
        lattice_grammar::ModalState::Normal,
        "a closed form leaves no Insert behind to type into the next buffer"
    );
    assert_eq!(
        editor.cursor, origin_cursor,
        "leaving Insert happened in the form, not in the buffer returned to"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn discarding_from_insert_leaves_insert() {
    let mut editor = boot();
    let (origin, form) = compose_form(&mut editor);
    editor.enter_mode(lattice_grammar::ModalState::Insert);

    keys(&mut editor, "<C-c><C-k>");

    assert!(!editor.buffers.contains(form));
    assert_eq!(editor.active_pane_buffer_id(), origin);
    assert_eq!(editor.modal, lattice_grammar::ModalState::Normal);
}

// --- the hint row ---------------------------------------------------------

/// The text of the form's hint row, or `None` when it shows none.
fn hint_row(editor: &Editor, form: lattice_core::BufferId) -> Option<String> {
    let providers = editor.virtual_row_providers.snapshot(form);
    let row = providers
        .iter()
        .find(|p| p.id() == lattice_mode::form_mode::HINT_ROW_PROVIDER_ID)?
        .collect();
    let row = row.first()?;
    assert_eq!(row.kind, lattice_cells::VirtualRowKind::Sticky);
    Some(
        row.cells
            .iter()
            .filter_map(|c| char::from_u32(c.codepoint))
            .collect::<String>()
            .trim()
            .to_string(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compose_form_names_its_keys_at_the_top() {
    let mut editor = boot();
    let (_, form) = compose_form(&mut editor);
    assert_eq!(
        hint_row(&editor, form).as_deref(),
        Some("C-c C-c submit   C-c C-k discard")
    );
}

#[test]
fn a_view_says_its_submit_applies() {
    let dir = tempfile::tempdir().unwrap();
    let editor = oil_with_a_rename(dir.path());
    let view = editor.active_pane_buffer_id();
    assert_eq!(
        hint_row(&editor, view).as_deref(),
        Some("C-c C-c apply   C-c C-k discard")
    );
}

/// A form that is a file of its own saves with `:w`, so its row says so:
/// it is the one form where `:w` and `C-c C-c` part ways.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_form_with_a_file_of_its_own_says_w_saves() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = boot();
    let (_, form) = draft_form(
        &mut editor,
        &dir.path().join("draft.org"),
        dir.path().join("notes.org"),
    );
    assert_eq!(
        hint_row(&editor, form).as_deref(),
        Some(":w save   C-c C-c submit   C-c C-k discard")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn form_show_hints_off_hides_the_row_on_open_forms_too() {
    let mut editor = boot();
    let (_, form) = compose_form(&mut editor);
    assert!(hint_row(&editor, form).is_some());

    ex(&mut editor, "set noform.show-hints");

    assert_eq!(hint_row(&editor, form), None, "{}", echo(&editor));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_row_goes_with_the_form() {
    let mut editor = boot();
    let (_, form) = compose_form(&mut editor);
    keys(&mut editor, "<C-c><C-k>");
    assert!(!editor.buffers.contains(form), "discarded");
    assert!(
        editor
            .virtual_row_providers
            .snapshot(form)
            .iter()
            .all(|p| p.id() != lattice_mode::form_mode::HINT_ROW_PROVIDER_ID),
        "no row is left behind on a closed buffer"
    );
}
