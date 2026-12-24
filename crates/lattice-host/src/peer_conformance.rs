//! Peer conformance: one set of scenarios, run by every renderer peer.
//!
//! A renderer peer wraps [`Editor`] with its own key entry and its own
//! dispatch entry, and the contract between the two is in
//! `docs/dev/architecture/gui-default.md` §2. The host's own tests cannot
//! check that contract: they drive `Editor` directly and so go around the
//! very code that keeps it. That is how the GUI peer ran for months without
//! `sync_keymap_overlays` — every host test passed, and every TUI test
//! passed, and nothing drove the GUI's dispatch entry with a completion
//! popup open.
//!
//! So the scenarios live here, beside the contract, and each peer runs all of
//! them through its real entry points by implementing [`PeerUnderTest`] and
//! writing one line:
//!
//! ```ignore
//! lattice_host::peer_conformance_tests!(MyPeer);
//! ```
//!
//! **Adding a scenario** is a function in this file plus its name in the
//! macro's list. Both peers pick it up without being touched, and a peer in
//! which it fails does not get to skip it.
//!
//! **What belongs here** is behaviour that must be identical in every peer:
//! the state of the editor after a sequence of keys, and how many times the
//! actor was crossed to get there. Paint does not belong here.
//!
//! The scenarios run inside each peer's own unit tests because that is where
//! a peer exposes an in-process editor (`cfg(test)`); there is no crate that
//! could host them for both. The module is behind the `peer-conformance`
//! feature, which the peers enable from `[dev-dependencies]` only.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::action::Action;
use crate::chord::KeyChord;
use crate::editor::Editor;

mod change_list;
pub use change_list::*;
mod jump_list;
pub use jump_list::*;
mod completion;
pub use completion::*;
mod diff;
pub use diff::*;
mod folds;
pub use folds::*;
mod lsp_requests;
pub use lsp_requests::*;
mod snippet;
pub use snippet::*;
mod inline_suggestion;
pub use inline_suggestion::*;
mod llm;
pub use llm::*;
mod goto_file;
pub use goto_file::*;
mod oil;
pub use oil::*;
mod report_issue;
pub use report_issue::*;

/// A renderer peer, as the scenarios see it.
///
/// Every method must go through the peer's REAL path. `press_chord` is the
/// one the peer's input loop takes from a normalised chord to a dispatched
/// action; `apply` is its dispatch entry. An implementation that reaches for
/// `Editor::dispatch` to make a scenario pass has stopped testing the peer.
pub trait PeerUnderTest {
    /// A peer over an in-memory document, with nothing loaded from the
    /// developer's machine.
    fn boot(text: &str) -> Self;

    /// One normalised chord through the peer's key path: translate against
    /// the peer's published state, then its dispatch entry.
    fn press_chord(&mut self, chord: KeyChord);

    /// One action through the peer's dispatch entry.
    fn apply(&mut self, action: Action);

    /// What the peer does when it is woken to repaint with no input pending.
    fn idle_wake(&mut self);

    /// Give the active pane this many rows, the way the peer's layout pass
    /// would.
    fn set_viewport_height(&mut self, rows: u32);

    /// The in-process editor.
    fn editor(&self) -> &Editor;

    /// The in-process editor, for seeding state a scenario cannot reach
    /// through keys. Follow with [`Self::republish`].
    fn editor_mut(&mut self) -> &mut Editor;

    /// Publish render state after seeding through [`Self::editor_mut`], so
    /// the peer's next published read sees it.
    fn republish(&mut self) {
        self.editor_mut().publish_render_state();
    }

    /// Crossings of the peer's actor seam so far, on this thread.
    fn actor_crossings(&self) -> u64;
}

fn boot<P: PeerUnderTest>(text: &str) -> P {
    // Before the boot spawns plugin discovery: a developer's installed
    // plugins (auto-pair, an `init.rs`) must not reach a scenario.
    crate::disable_autoload();
    let mut peer = P::boot(text);
    // Nor their snippet packs: a scenario that reloads snippets sees only
    // the directories it names.
    peer.editor_mut().snippet_dirs.clear();
    peer.editor_mut().snippet_pack_dirs.clear();
    // Nor may a scenario open anything on it: a link or a file handed to
    // the system's handler is refused unless the scenario records it.
    peer.editor_mut().external_opener = crate::external_opener::ExternalOpener::new(|_| false);
    // Nor run their `gh`: a `:report-issue` draft written in a scenario
    // would file a real issue. "Not installed" takes the browser path, which
    // the line above already refuses.
    if let Some(filer) = peer
        .editor()
        .services
        .get::<lattice_mode::modes::report_issue::filer::IssueFilerHandle>()
    {
        filer.replace(std::sync::Arc::new(
            |_: &str, _: &lattice_mode::modes::report_issue::draft::Draft| {
                lattice_mode::modes::report_issue::filer::FileOutcome::NotInstalled
            },
        ));
    }
    // Nor may their language servers. The builtin configs name whatever is
    // on `PATH`, so a scenario opening a `.rs` file started rust-analyzer on
    // a machine that has it: an async completion round the scenario did not
    // ask for, and a different code path than on a machine without it. A
    // scenario that wants a server attaches an in-process one.
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(peer.editor().lsp.set_configs(Vec::new()))
        .expect("the supervisor takes the empty set");
    peer
}

/// Press a vim-notation key sequence (`"ihello<Esc>"`, `":q<CR>"`).
pub fn press<P: PeerUnderTest>(peer: &mut P, keys: &str) {
    let chords = lattice_protocol::parse_chord_sequence(keys)
        .unwrap_or_else(|e| panic!("key sequence {keys:?} does not parse: {e:?}"));
    for chord in chords {
        peer.press_chord(chord);
    }
}

fn text<P: PeerUnderTest>(peer: &P) -> String {
    peer.editor().document.snapshot().buffer.as_string()
}

fn temp_path(tag: &str) -> std::path::PathBuf {
    // Thread id as well as pid: both peers' copies of a scenario can run in
    // one process, on different test threads.
    std::env::temp_dir().join(format!(
        "lattice-peer-conformance-{tag}-{}-{:?}.txt",
        std::process::id(),
        std::thread::current().id()
    ))
}

/// Keys reach the editor: an edit, an operator, an undo.
///
/// The floor under everything else. Also the partial-chord lifecycle — `dd`
/// and `gg` are two keys each, and a peer whose housekeeping between
/// keystrokes clears the pending chord breaks both.
pub fn keys_edit_the_buffer<P: PeerUnderTest>() {
    let mut peer = boot::<P>("one\ntwo\nthree\n");

    press(&mut peer, "ihello <Esc>");
    assert_eq!(text(&peer), "hello one\ntwo\nthree\n", "insert");

    press(&mut peer, "jdd");
    assert_eq!(text(&peer), "hello one\nthree\n", "a two-key operator");

    press(&mut peer, "u");
    assert_eq!(text(&peer), "hello one\ntwo\nthree\n", "undo");

    press(&mut peer, "Ggg");
    assert_eq!(peer.editor().cursor.line, 0, "a two-key motion");
}

/// What a half-typed command waits for is published before its next key, in
/// every mode, and nothing is once it has run or been cancelled.
///
/// A peer that knows both the key and the text it types reads this to choose
/// one.
pub fn what_a_half_typed_command_waits_for_is_published<P: PeerUnderTest>() {
    use crate::keymap_trie::CharArg;
    use lattice_grammar::ModalState;
    let (text, name) = (Some(CharArg::Text), Some(CharArg::Name));
    let mut peer = boot::<P>("one two\nthree\n");
    for (keys, expected) in [
        ("w", None),
        ("g", None),
        ("d", None),
        ("f", text),
        ("3f", text),
        ("df", text),
        ("d2t", text),
        ("r", text),
        ("m", name),
        ("\"", name),
        ("\"ad", None),
        ("\"adf", text),
        ("q", name),
        ("@", name),
        ("'", name),
        ("d`", name),
        ("vf", text),
        ("vr", text),
        ("v'", name),
        ("i", None),
        ("i<C-r>", name),
        ("i<C-r>a", None),
        ("R", None),
        // surround-mode: `ds{char}`, `cs{old}{new}`, `ys{motion}{char}`,
        // `yss{char}` and Visual `S{char}`. Normal's `S` is a whole command,
        // so `vS` also shows that Visual's own keymap is the one asked.
        ("ds", text),
        ("cs", text),
        ("cs\"", text),
        ("ys", None),
        ("ysiw", text),
        ("yss", text),
        ("vS", text),
        ("fo", None),
        ("ma", None),
    ] {
        press(&mut peer, keys);
        let rs = peer.editor().render_state.load_full();
        assert_eq!(rs.translator.awaited_char, expected, "after {keys:?}");
        // Twice: the first may only cancel the half-typed command.
        press(&mut peer, "<Esc><Esc>");
        let rs = peer.editor().render_state.load_full();
        assert_eq!(rs.translator.awaited_char, None, "{keys:?}, cancelled");
        assert_eq!(peer.editor().modal, ModalState::Normal, "after {keys:?}");
    }
}

/// A command runs with the character it is given. Text can be any character.
/// A mark's name is an ASCII letter or digit.
pub fn a_command_takes_the_character_it_waits_for<P: PeerUnderTest>() {
    let mut peer = boot::<P>("ab о\nthree\n");

    press(&mut peer, "f");
    peer.press_chord(KeyChord::char('о'));
    assert_eq!(peer.editor().cursor.byte, 3, "`f` found the character");

    press(&mut peer, "maj");
    assert_eq!(peer.editor().cursor.line, 1);
    press(&mut peer, "`a");
    let cursor = peer.editor().cursor;
    assert_eq!((cursor.line, cursor.byte), (0, 3), "back at the mark");

    press(&mut peer, "0r");
    peer.press_chord(KeyChord::char('о'));
    assert_eq!(text(&peer), "оb о\nthree\n", "`r` wrote the character");
}

/// A typed character is exactly one crossing of the actor seam.
///
/// `Editor::dispatch_fused` runs the dispatch and its whole tail in one
/// crossing. A second crossing here is a tail step that a peer added beside
/// the fused call instead of inside it; each is a blocking mailbox
/// round-trip (input-latency.md § I.7).
pub fn a_typed_character_is_one_actor_crossing<P: PeerUnderTest>() {
    let mut peer = boot::<P>("one\ntwo\n");
    press(&mut peer, "i");
    // Warm-up: the first key in a mode may pay one-time setup.
    press(&mut peer, "a");

    let before = peer.actor_crossings();
    press(&mut peer, "b");
    let crossings = peer.actor_crossings() - before;

    assert_eq!(text(&peer), "abone\ntwo\n", "the insert ran");
    assert_eq!(crossings, 1, "a typed character is one actor crossing");
}

/// A motion and an operator are one crossing each, like a typed character.
///
/// Their effects — a `CursorMove`, an `Edits`, a `Yank` — are finished by
/// the host, so nothing stands between the dispatch and its tail
/// (`effect_completeness`). Before GD.0b the fuse was declined for any
/// non-empty effect list, and these were several round-trips each in both
/// peers. Held-key `j` is the keystroke whose latency is felt most.
pub fn a_motion_and_an_operator_are_one_actor_crossing_each<P: PeerUnderTest>() {
    let mut peer = boot::<P>("one\ntwo\nthree\nfour\n");
    // Warm-up, and leaves the cursor on line 1.
    press(&mut peer, "j");

    let before = peer.actor_crossings();
    press(&mut peer, "j");
    let crossings = peer.actor_crossings() - before;
    assert_eq!(peer.editor().cursor.line, 2, "the motion ran");
    assert_eq!(crossings, 1, "a motion is one actor crossing");

    let before = peer.actor_crossings();
    press(&mut peer, "x");
    let crossings = peer.actor_crossings() - before;
    assert_eq!(text(&peer), "one\ntwo\nhree\nfour\n", "the operator ran");
    assert_eq!(crossings, 1, "a one-key operator is one actor crossing");
}

/// The cursor is kept in view by the dispatch tail.
///
/// No peer may rely on its paint path to do this: `ensure_cursor_visible` is
/// a tail step, and after the key that moves the cursor the published scroll
/// already shows it.
pub fn the_cursor_stays_in_view<P: PeerUnderTest>() {
    let lines: String = (0..200).map(|n| format!("line {n}\n")).collect();
    let mut peer = boot::<P>(&lines);
    peer.set_viewport_height(10);
    let in_view = |peer: &P| {
        let e = peer.editor();
        (e.scroll..e.scroll + e.viewport_height).contains(&e.cursor.line)
    };

    press(&mut peer, "G");
    assert!(peer.editor().cursor.line >= 199, "`G` went to the end");
    assert!(in_view(&peer), "the view followed the cursor to the end");

    press(&mut peer, "gg");
    assert_eq!(peer.editor().scroll, 0, "and back to the top");

    press(&mut peer, "50j");
    assert!(in_view(&peer), "and after a counted motion past the window");
}

/// The completion popup's keymap layer is active exactly while it is open.
///
/// `completion-popup-mode` carries the popup's keys. Only
/// `Editor::sync_keymap_overlays` — a tail step — activates it, so a peer
/// that skips the tail opens a popup none of whose keys work. Both
/// directions: a layer left on after the popup closed takes `<C-n>` from
/// everything else.
pub fn the_completion_popups_keymap_layer_follows_the_popup<P: PeerUnderTest>() {
    use lattice_completion::{CompletionTrigger, InsertCompletionState};
    use lattice_protocol::position::Position;

    let mut peer = boot::<P>("x\n");
    let buffer = peer.editor().document_buffer_id;
    let popup_mode = crate::keymap_insert::completion_popup_mode_id();
    assert!(
        !peer.editor().minor_mode_enabled_for(buffer, popup_mode),
        "precondition: no popup, no layer"
    );

    peer.editor_mut().insert_completion = Some(InsertCompletionState::open(
        CompletionTrigger::Manual,
        Position::new(0, 0),
        Position::new(0, 1),
        "x".to_string(),
    ));
    peer.republish();
    peer.apply(Action::None);
    assert!(
        peer.editor().minor_mode_enabled_for(buffer, popup_mode),
        "the tail activates the popup's mode once a popup is open"
    );

    peer.editor_mut().insert_completion = None;
    peer.republish();
    peer.apply(Action::None);
    assert!(
        !peer.editor().minor_mode_enabled_for(buffer, popup_mode),
        "and deactivates it when the popup is gone"
    );
}

/// A follow-up action runs after the effects of the action before it.
///
/// A macro replays as a list of follow-up actions. "Open a file, then type"
/// has to open before it types; a peer that dispatches the follow-ups bare
/// and applies their renderer-coupled effects afterwards types into the
/// buffer the macro was started from.
pub fn a_replayed_macro_types_into_the_buffer_it_opened<P: PeerUnderTest>() {
    let path = temp_path("macro-order");
    std::fs::write(&path, "target\n").expect("temp file writes");

    let mut peer = boot::<P>("origin\n");
    let origin = peer.editor().document_buffer_id;
    // `ggI`, not `i`: returning to a buffer puts the caret back where it
    // was left, so on replay a bare `i` would type wherever the recording
    // ended. This test is about ORDER, the buffer the keys land in, so
    // the insert goes to a place that does not depend on the caret.
    press(
        &mut peer,
        &format!("qa:e {}<CR>ggIhi <Esc>q", path.display()),
    );
    let target = peer.editor().document_buffer_id;
    assert_ne!(target, origin, "test premise: `:e` switched buffers");
    assert_eq!(text(&peer), "hi target\n", "test premise: recording typed");

    peer.editor_mut().activate_buffer(origin);
    peer.republish();
    press(&mut peer, "gg0@a");

    let _ = std::fs::remove_file(&path);
    assert_eq!(
        peer.editor().document_buffer_id,
        target,
        "the replay opened the file"
    );
    assert_eq!(
        text(&peer),
        "hi hi target\n",
        "and typed into it, not into the buffer it began in"
    );
}

/// A tutor exercise costs the same moves in this peer as through
/// `Editor::dispatch_chord`, where the lesson test measured its par.
///
/// The tutor scores by `Editor::moves`, and a peer that drains follow-up
/// actions differently, or counts its own housekeeping, would make par
/// unfair in that window. Two exercises: `Vjd`, whose `V` queues a
/// follow-up, and a macro, whose replay must not count. Both are played in
/// the lesson's section view, as a user plays them.
pub fn a_tutor_exercise_costs_its_par<P: PeerUnderTest>() {
    use crate::tutor::{Outcome, TutorSession};
    fn session<P: PeerUnderTest>(peer: &P) -> TutorSession {
        let editor = peer.editor();
        editor
            .tutor_buffer
            .and_then(|b| editor.buffer_locals.get(&b))
            .and_then(|l| l.get::<TutorSession>())
            .cloned()
            .expect("a lesson is open")
    }
    /// `<C-j>` until the current exercise's section is on screen, as a
    /// player does at each cleared section.
    fn enter<P: PeerUnderTest>(peer: &mut P) {
        for _ in 0..32 {
            let s = session(peer);
            let editor = peer.editor();
            let text = editor
                .tutor_buffer
                .and_then(|b| editor.buffers.document_handle(b))
                .map(|d| d.snapshot().buffer.as_string())
                .unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            let secs = s.sections(&lines);
            if s.exercise_section(s.current, &lines, &secs) == Some(s.section) {
                return;
            }
            press(peer, "<C-j>");
        }
        panic!("<C-j> never reached the current exercise");
    }
    fn play<P: PeerUnderTest>(peer: &mut P, id: &str) {
        enter(peer);
        let s = session(peer);
        let i = s.current;
        let ex = &s.exercises[i];
        assert_eq!(ex.id, id, "test premise: the tutor is on {id}");
        press(peer, &ex.solution);
        assert_eq!(
            session(peer).results[i],
            Some(Outcome::Done {
                moves: ex.par,
                par: ex.par
            }),
            "{id}: {:?} takes par",
            ex.solution
        );
    }

    let mut peer = boot::<P>("");
    let scores = temp_path("tutor-scores");
    peer.editor_mut().tutor_scores_path = Some(scores.clone());
    press(&mut peer, ":tutor 3<CR>");
    play(&mut peer, "3.1");
    while session(&peer).exercises[session(&peer).current].id != "3.10" {
        press(&mut peer, "<C-s>");
    }
    play(&mut peer, "3.10");
    let _ = std::fs::remove_file(&scores);
}

/// A renderer effect queued with no keystroke in flight is applied on the
/// peer's idle wake.
///
/// The async picker accept and its peers queue what they cannot apply off
/// the renderer. A peer that drains the queue only in a keystroke's tail
/// shows the result when the user next presses something. Tested the way it
/// fails: nothing is dispatched between the queueing and the assertion.
pub fn a_queued_renderer_effect_is_applied_on_an_idle_wake<P: PeerUnderTest>() {
    let mut peer = boot::<P>("origin\n");
    // A prompt: the peers still own opening one, where the opens of a
    // buffer are host-applied before anything is queued.
    peer.editor_mut()
        .pending_renderer_effects
        .push(lattice_grammar::Effect::OpenPrompt {
            prompt: "Decision: ".to_string(),
            initial: String::new(),
            on_submit_action: "queued-answer".to_string(),
            buffer_name: None,
            completion: None,
        });
    peer.republish();

    peer.idle_wake();

    assert_eq!(
        peer.editor().pending_prompt_submit_action.as_deref(),
        Some("queued-answer"),
        "the queued prompt opened, with no action dispatched"
    );
    assert_eq!(peer.editor().modal, lattice_grammar::ModalState::Prompt);
    assert!(
        peer.editor().pending_renderer_effects.is_empty(),
        "and the queue is drained"
    );
}

/// A typed command that opens a buffer opens it through the peer's keystroke
/// path. The opens are host-applied and both peers' arms for them are
/// no-ops, so this is the test that the open is not lost between the two.
pub fn a_typed_open_command_opens_its_buffer<P: PeerUnderTest>() {
    let path = temp_path("typed-open");
    std::fs::write(&path, "opened by :e\n").expect("temp file writes");

    let mut peer = boot::<P>("origin\n");
    press(&mut peer, &format!(":e {}<CR>", path.display()));
    let _ = std::fs::remove_file(&path);
    assert_eq!(text(&peer), "opened by :e\n", "`:e` opened the file");

    press(&mut peer, ":messages<CR>");
    let editor = peer.editor();
    let active = editor.pane_tree.active().buffer_id;
    assert_eq!(
        editor.buffers.name_of(active).as_deref(),
        Some(crate::messages::MESSAGES_BUFFER_NAME),
        "`:messages` opened `*messages*` in the pane"
    );
    assert_eq!(editor.pane_tree.leaves().len(), 1, "in the same pane, once");
}

/// `:q` on a clean buffer asks the peer to quit.
///
/// The request is published state (`lifecycle.should_quit`); what a peer
/// does with it is its own, but it has to arrive.
pub fn quitting_is_published<P: PeerUnderTest>() {
    let mut peer = boot::<P>("x\n");
    assert!(!peer.editor().should_quit, "precondition");

    press(&mut peer, ":q<CR>");

    assert!(peer.editor().should_quit, "`:q` on a clean buffer quits");
    assert!(
        peer.editor().render_state.load().lifecycle.should_quit,
        "and the request is published for the peer's loop to read"
    );
}

/// A chord whose binding DECLINES falls through to the layer below.
///
/// A mode can bind a key it only sometimes wants: `table-mode` binds
/// `<Tab>` in Insert and declines outside a table. The peer must then
/// re-resolve the chord without that mode's layer
/// ([`DeclinePeel`](crate::decline::DeclinePeel)), which here reaches the
/// builtin insert-tab. A peer without the walk makes every such key dead —
/// the GUI was one for a while, and lost `( [ { " '` and backspace to
/// auto-pair the same way.
///
/// The walk is in each peer's key path and not in the host's dispatch,
/// because only the peer still holds the chord when the decline is known.
pub fn a_declined_chord_falls_through_to_the_layer_below<P: PeerUnderTest>() {
    let mut peer = boot::<P>("x\n");
    let table_mode = lattice_mode::TableMode::mode_id();
    let buffer = peer.editor().document_buffer_id;
    let _ = peer.editor_mut().activate_mode_by_id(buffer, table_mode);
    peer.republish();
    assert!(
        peer.editor()
            .render_state
            .load()
            .translator
            .active_minor_modes
            .contains(&table_mode),
        "precondition: table-mode is an active layer, or nothing declines \
         and the scenario proves nothing"
    );

    press(&mut peer, "i<Tab>");

    assert!(
        text(&peer).contains('\t'),
        "`<Tab>` outside a table falls through to insert-tab; the buffer is {:?}",
        text(&peer)
    );
}

/// Instantiate every conformance scenario as a `#[test]` for one peer.
///
/// Call it inside a `#[cfg(test)]` module of the peer crate. The scenario
/// list is here, not at the call site, so a new scenario reaches every peer.
#[macro_export]
macro_rules! peer_conformance_tests {
    ($peer:ty) => {
        $crate::peer_conformance_tests!(@each $peer;
            keys_edit_the_buffer,
            what_a_half_typed_command_waits_for_is_published,
            a_command_takes_the_character_it_waits_for,
            a_typed_character_is_one_actor_crossing,
            a_motion_and_an_operator_are_one_actor_crossing_each,
            the_cursor_stays_in_view,
            the_completion_popups_keymap_layer_follows_the_popup,
            a_replayed_macro_types_into_the_buffer_it_opened,
            a_tutor_exercise_costs_its_par,
            a_queued_renderer_effect_is_applied_on_an_idle_wake,
            a_typed_open_command_opens_its_buffer,
            quitting_is_published,
            a_declined_chord_falls_through_to_the_layer_below,
            conflict_keys_walk_conflicts_only,
            a_tracked_file_keeps_its_own_folds,
            a_tracked_files_text_is_plain_until_asked,
            dq_ends_a_conflict_and_keeps_the_working_file,
            a_server_that_attaches_late_still_gives_its_folds,
            a_text_change_asks_the_server_for_folds_once,
            typing_ahead_of_the_server_keeps_its_folds,
            closed_syntax_folds_follow_their_text,
            closed_server_folds_follow_their_text,
            a_typed_block_folds_open_once_parsed,
            a_text_change_asks_for_each_lsp_feature_once,
            refreshes_while_waiting_ask_once_more,
            a_request_the_server_gave_up_on_is_asked_again,
            typing_ahead_of_the_server_keeps_its_code_lenses,
            scrolling_past_the_requested_hints_asks_for_more,
            a_redraw_keeps_the_semantic_tokens_until_the_new_ones_land,
            ctrl_space_completes_from_buffer_words,
            ctrl_space_completes_from_tree_sitter_symbols,
            ctrl_space_completes_paths_inside_a_string,
            ctrl_space_completes_from_snippets,
            ctrl_space_completes_from_a_background_source,
            ctrl_space_completes_from_a_language_server,
            a_slow_source_lands_after_an_empty_one_answered,
            typing_while_a_source_answers_keeps_its_rows,
            an_empty_round_says_no_completions,
            a_source_filter_survives_a_late_answer,
            every_source_keeps_its_priority,
            a_background_sources_rows_carry_its_own_id,
            a_source_registered_after_the_buffer_opened_completes_there,
            a_text_file_completes_from_its_plain_text_sources,
            typing_does_not_open_completion_by_default,
            auto_trigger_opens_once_the_word_is_long_enough,
            a_trigger_character_opens_the_sources_that_declared_it,
            a_language_can_turn_auto_trigger_on_alone,
            describe_buffer_lists_the_completion_sources,
            accepting_a_snippet_expands_it_and_selects_the_first_placeholder,
            ctrl_x_ctrl_s_expands_the_word_before_the_cursor,
            typing_over_a_placeholder_replaces_its_default,
            tab_and_shift_tab_walk_the_placeholders,
            esc_leaves_the_snippet,
            typing_in_a_placeholder_then_tab_lands_on_the_next,
            a_newline_in_a_placeholder_moves_the_later_ones_down,
            an_edit_above_the_snippet_moves_its_placeholders,
            overtyping_a_placeholder_drops_the_ones_nested_in_it,
            tab_onto_the_final_stop_types_there_and_ends_the_snippet,
            the_tab_after_the_final_stop_is_a_plain_tab,
            shift_tab_onto_a_one_character_default_selects_only_it,
            a_multibyte_default_is_overtyped_whole,
            without_a_final_stop_the_last_tab_goes_to_the_end,
            visual_delete_takes_a_whole_multibyte_character,
            leaving_insert_ends_the_snippet,
            moving_out_of_the_snippet_ends_it,
            moving_inside_the_snippet_keeps_it,
            expanding_inside_a_snippet_replaces_it,
            the_buffers_language_owns_a_shared_snippet_name,
            a_later_snippet_on_a_prefix_is_the_one_expanded,
            a_ruby_file_expands_ruby_snippets,
            a_multi_line_snippet_follows_the_lines_indentation,
            without_expandtab_a_snippet_indents_with_tabs,
            mirrors_show_the_placeholder_text,
            typing_in_a_placeholder_updates_its_mirrors,
            typing_in_a_later_copy_keeps_the_cursor_in_place,
            the_client_tells_servers_it_takes_snippets,
            a_server_snippet_expands_with_its_placeholders,
            a_server_snippet_replaces_its_own_range,
            an_import_above_keeps_the_snippets_placeholders,
            a_server_snippets_command_runs,
            an_as_is_server_snippet_keeps_its_whitespace,
            leaving_a_placeholder_rewrites_its_transformed_copy,
            an_unknown_variable_is_a_placeholder,
            a_bad_entry_skips_itself_not_its_pack,
            file_and_comment_variables_expand,
            the_clipboard_variable_reads_the_clipboard,
            the_snippet_dirs_option_adds_a_directory,
            a_projects_snippets_override_the_users,
            a_friendly_snippets_checkout_loads,
            the_users_snippet_overrides_a_packages,
            ctrl_n_and_ctrl_p_cycle_a_choice,
            ctrl_n_off_a_choice_changes_nothing,
            live_placeholders_are_tinted,
            gs_wraps_a_word_in_the_picked_snippet,
            gs_over_lines_keeps_the_block_indented,
            gs_in_visual_wraps_the_selection,
            a_chat_reply_lands_without_a_keypress,
            an_ask_writes_its_answer_below,
            an_accepted_rewrite_replaces_its_span,
            send_sends_the_buffer_up_to_the_cursor,
            a_completion_shows_as_ghost_text_and_tab_takes_it,
            llm_complete_from_normal_starts_insert,
            typing_on_cancels_a_completion,
            an_empty_completion_says_so,
            a_fim_provider_gets_the_text_either_side,
            auto_completion_asks_once_typing_pauses,
            auto_completion_is_off_by_default,
            auto_completion_waits_for_room_after_the_cursor,
            a_tool_question_is_answered_in_its_popup,
            gss_wraps_the_line,
            closing_the_gs_picker_changes_nothing,
            a_malformed_wrap_range_opens_no_picker,
            a_wrap_that_cannot_land_changes_nothing,
            gf_opens_the_file_named_under_the_cursor,
            gf_with_a_line_lands_on_it,
            gf_with_a_line_in_the_same_file_only_moves,
            ctrl_w_f_opens_the_file_in_a_split,
            gf_on_a_missing_name_opens_nothing,
            gf_hands_a_file_lattice_cannot_show_to_the_system,
            gx_opens_the_url_or_file_under_the_cursor_with_the_system,
            visual_gf_opens_the_selected_name,
            a_modes_own_gx_wins,
            oil_w_applies_the_listing_and_lists_the_directory_again,
            report_issue_opens_a_draft_with_the_text_and_the_version_page,
            gh_filing_closes_the_draft_and_says_the_url_without_a_keypress,
            a_filing_landing_elsewhere_leaves_the_user_where_they_are,
            without_gh_w_opens_the_prefilled_page_and_keeps_the_draft,
            gh_signed_out_opens_the_browser_and_names_gh_auth_login,
            a_gh_failure_or_timeout_keeps_the_draft_and_opens_nothing,
            wq_closes_the_draft_only_when_the_filing_succeeds,
            a_draft_discarded_while_filing_is_not_sent_anywhere,
            a_report_over_the_budget_goes_on_the_clipboard,
            a_page_nothing_can_open_is_said_and_the_draft_kept,
            an_empty_report_is_refused_and_kept,
            a_second_report_issue_shows_the_open_draft_and_says_so,
            report_issue_in_browser_outside_the_draft_is_an_error,
            ctrl_c_ctrl_c_in_a_drafts_table_realigns_it_and_elsewhere_submits,
            g_semicolon_walks_the_changes_and_takes_a_count,
            a_change_at_the_end_of_a_line_is_where_the_cursor_rests,
            ctrl_o_and_tab_walk_the_jumps_and_take_a_count,
            tab_in_a_table_moves_to_the_next_cell_not_the_jump_list,
            ctrl_o_from_help_returns_to_the_document,
            history_edits_lists_the_changes_and_enter_jumps,
            a_suggestion_lands_without_a_key_and_tab_takes_it,
            a_suggestion_follows_what_is_typed,
            a_suggestion_is_taken_by_the_word_or_dismissed,
            a_suggestion_ends_when_the_cursor_leaves_it,
            a_late_answer_is_refused,
            the_popup_hides_a_suggestion,
            a_live_snippet_keeps_tab_from_a_suggestion,
            the_lines_below_stay_put_while_a_suggestion_is_typed,
            a_typed_line_break_turns_a_suggested_row_into_a_line,
            taking_a_suggestion_counts_its_rows_once,
            a_typed_trigger_shows_its_snippet,
            a_trigger_in_prose_shows_nothing,
            the_popup_previews_its_snippet_row,
        );
    };
    (@each $peer:ty; $($scenario:ident),+ $(,)?) => {
        $(
            #[test]
            fn $scenario() {
                $crate::peer_conformance::$scenario::<$peer>();
            }
        )+
    };
}
