//! `<Tab>` on a prompt completes the word at the cursor from the list the
//! prompt was opened with.
//!
//! The words belong to the moment the prompt opens — a file's tag vocabulary,
//! an entry's properties — so they travel on `Effect::OpenPrompt` rather than
//! from a named source, and the host matches them natively. The keys behave as
//! on the `:` line: `<Tab>` extends the word to what the candidates share and
//! shows them, `<Tab>` / `<S-Tab>` move the selection, `<CR>` takes it, `<Esc>`
//! puts back what was typed. Every test drives the real keymap, so the
//! `prompt-line-mode` bindings are under test too.
//!
//! Design: `docs/dev/architecture/rich-minibuffer.md` §6.1.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use lattice_core::Document as CoreDocument;
use lattice_grammar::PromptCompletion;
use lattice_host::editor::Editor;

const SUBMIT: &str = "prompt-completion-test-submit";

fn press(editor: &mut Editor, keys: &str) {
    let chords = lattice_protocol::parse_chord_sequence(keys)
        .unwrap_or_else(|e| panic!("key sequence {keys:?} does not parse: {e:?}"));
    let mut partial = Vec::new();
    for chord in chords {
        let _ = editor.dispatch_chord(chord, &mut partial);
    }
}

/// An action that records the text it was submitted with.
fn on_submit(editor: &Editor) -> Arc<Mutex<Option<lattice_grammar::Args>>> {
    let seen = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&seen);
    let mut registry = (**editor.registry.load()).clone();
    registry.register_action(
        SUBMIT,
        "records what was submitted (test)",
        lattice_grammar::registry::ActionSpec {
            args_schema: Vec::new(),
            apply: Arc::new(move |ctx: &lattice_grammar::registry::ActionContext| {
                *sink.lock().unwrap() = Some(ctx.args.clone());
                Ok(lattice_grammar::Effect::None)
            }),
        },
    );
    editor.registry.store(Arc::new(registry));
    seen
}

fn open(editor: &mut Editor, initial: &str, values: &[&str], separators: &str) {
    let _ = editor.open_prompt_line(
        "Tags: ".to_string(),
        initial.to_string(),
        SUBMIT.to_string(),
        None,
        Some(PromptCompletion {
            values: values.iter().map(|v| v.to_string()).collect(),
            separators: separators.to_string(),
        }),
    );
}

fn shown(editor: &Editor) -> Vec<String> {
    editor
        .completion_state
        .as_ref()
        .map(|s| s.candidates.iter().map(|c| c.raw.text.clone()).collect())
        .unwrap_or_default()
}

fn selected(editor: &Editor) -> Option<String> {
    let state = editor.completion_state.as_ref()?;
    state
        .candidates
        .get(state.selected)
        .map(|c| c.raw.text.clone())
}

/// Several candidates sharing more than was typed: the word extends to the
/// shared part and they are shown. `<Esc>` puts back what was typed and keeps
/// the prompt; a second `<Esc>` cancels it.
#[test]
fn tab_extends_to_the_shared_part_and_esc_puts_it_back() {
    let mut editor = Editor::boot(CoreDocument::from_text("x\n"));
    open(&mut editor, ":he", &["health", "healing", "work"], ": ");

    press(&mut editor, "<Tab>");
    assert_eq!(editor.prompt_line_text(), ":heal");
    let mut shown = shown(&editor);
    shown.sort();
    assert_eq!(shown, vec!["healing", "health"]);

    press(&mut editor, "<Esc>");
    assert_eq!(
        editor.prompt_line_text(),
        ":he",
        "what was typed comes back"
    );
    assert!(editor.completion_state.is_none());
    assert!(
        matches!(editor.modal, lattice_grammar::ModalState::Prompt),
        "the first <Esc> closes the candidates, not the prompt"
    );
    press(&mut editor, "<Esc>");
    assert!(!matches!(editor.modal, lattice_grammar::ModalState::Prompt));
}

/// One candidate is inserted outright; only the word at the cursor changes,
/// and text after the cursor stays where it was.
#[test]
fn a_single_match_replaces_only_the_word_at_the_cursor() {
    let mut editor = Editor::boot(CoreDocument::from_text("x\n"));
    open(&mut editor, ":wo:health:", &["work", "health"], ":");
    editor.cursor.byte = 3;

    press(&mut editor, "<Tab>");
    assert_eq!(editor.prompt_line_text(), ":work:health:");
    assert_eq!(editor.cursor.byte, 5, "the cursor ends after the word");
    assert!(editor.completion_state.is_none(), "nothing left to choose");
}

/// `<Tab>` and `<S-Tab>` move the selection; `<CR>` takes it without
/// submitting, and the next `<CR>` submits the completed text.
#[test]
fn enter_takes_the_selection_then_submits() {
    let mut editor = Editor::boot(CoreDocument::from_text("x\n"));
    let seen = on_submit(&editor);
    open(&mut editor, "", &["seed", "draft", "evergreen"], "");

    press(&mut editor, "<Tab>");
    let first = selected(&editor).expect("candidates are shown");
    press(&mut editor, "<Tab>");
    let second = selected(&editor).unwrap();
    assert_ne!(first, second);
    press(&mut editor, "<S-Tab>");
    assert_eq!(selected(&editor).unwrap(), first);
    press(&mut editor, "<Tab>");

    press(&mut editor, "<CR>");
    assert_eq!(editor.prompt_line_text(), second);
    assert!(
        seen.lock().unwrap().is_none(),
        "taking a candidate is not a submit"
    );
    press(&mut editor, "<CR>");
    assert_eq!(
        *seen.lock().unwrap(),
        Some(lattice_grammar::Args::String(second)),
    );
}

/// Typing with candidates showing narrows them to the word as it now stands.
#[test]
fn typing_narrows_the_candidates() {
    let mut editor = Editor::boot(CoreDocument::from_text("x\n"));
    open(&mut editor, "", &["health", "help", "work"], ": ");

    press(&mut editor, "<Tab>");
    assert_eq!(shown(&editor).len(), 3);
    press(&mut editor, "w");
    assert_eq!(shown(&editor), vec!["work"]);
}

/// A prompt opened with no list is a free-text prompt: `<Tab>` changes
/// nothing and shows nothing.
#[test]
fn a_free_text_prompt_ignores_tab() {
    let mut editor = Editor::boot(CoreDocument::from_text("x\n"));
    let _ = editor.open_prompt_line(
        "Name: ".to_string(),
        "ab".to_string(),
        SUBMIT.to_string(),
        None,
        None,
    );
    press(&mut editor, "<Tab>");
    assert_eq!(editor.prompt_line_text(), "ab");
    assert!(editor.completion_state.is_none());
    assert!(
        editor
            .last_message
            .as_ref()
            .is_none_or(|m| m.text == "Name: ")
    );
}

/// The candidates reach the renderers the way the `:` line's do: in the
/// published completion state both peers draw from.
#[test]
fn the_candidates_are_published_for_the_renderers() {
    let mut editor = Editor::boot(CoreDocument::from_text("x\n"));
    open(&mut editor, "", &["health", "help"], ": ");
    press(&mut editor, "<Tab>");
    let _ = editor.publish_render_state();
    let published = editor.render_state.load();
    let state = published.completion.state.as_deref().expect("published");
    assert_eq!(state.candidates.len(), 2);
}

/// A prompt opened over another, as a flow that asks twice does, starts
/// with its own list rather than inheriting the first one's.
#[test]
fn each_prompt_has_its_own_list() {
    let mut editor = Editor::boot(CoreDocument::from_text("x\n"));
    open(&mut editor, "", &["health", "healing"], "");
    press(&mut editor, "<Tab>");
    assert!(editor.completion_state.is_some());
    let _ = editor.open_prompt_line(
        "Name: ".to_string(),
        "h".to_string(),
        SUBMIT.to_string(),
        None,
        None,
    );
    assert!(
        editor.completion_state.is_none(),
        "the first prompt's candidates went with it"
    );
    press(&mut editor, "<Tab>");
    assert_eq!(editor.prompt_line_text(), "h");
}

/// Matching is fuzzy, so `the-end` matches `he` too. It is shown, but it must
/// not stop the word extending to what the values that START with `he` share:
/// one such value would drag the shared part back to nothing, and `<Tab>`
/// would visibly do nothing.
#[test]
fn a_value_that_merely_contains_the_letters_does_not_stop_the_extension() {
    let mut editor = Editor::boot(CoreDocument::from_text("x\n"));
    open(&mut editor, "he", &["health", "healing", "the-end"], "");

    press(&mut editor, "<Tab>");
    assert!(
        shown(&editor).contains(&"the-end".to_string()),
        "a fuzzy match is still offered: {:?}",
        shown(&editor)
    );
    assert_eq!(editor.prompt_line_text(), "heal");
}
