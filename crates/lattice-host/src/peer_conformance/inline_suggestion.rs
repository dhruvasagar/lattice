//! Ghost text at the cursor, through each peer's real key path
//! (`docs/dev/architecture/inline-suggestion.md`): it lands with no key
//! pressed, follows what is typed, and its keys exist only while it shows.

use std::sync::Arc;

use lattice_mode::modes::inline_suggestion::{
    InlineSuggestion, InlineSuggestionMode, InlineTicket,
};

use super::{PeerUnderTest, boot, press, text};

/// Ask for a suggestion where the cursor is.
fn ask<P: PeerUnderTest>(peer: &P) -> InlineTicket {
    let editor = peer.editor();
    editor.inline_suggestions.begin(
        editor.document_buffer_id,
        editor.cursor,
        &editor.document.snapshot().buffer,
    )
}

/// What the actor does when something lands with no key pressed.
fn land<P: PeerUnderTest>(peer: &mut P) {
    peer.editor_mut().run_tick_pending();
    peer.republish();
}

fn suggest<P: PeerUnderTest>(peer: &mut P, suggestion: &str) {
    ask(peer).offer(InlineSuggestion::insert(suggestion));
    land(peer);
}

/// The published ghost, checked to be at the cursor and to agree with
/// whether the mode, and so its keys, is on.
fn ghost<P: PeerUnderTest>(peer: &P) -> Option<String> {
    let editor = peer.editor();
    let rs = editor.render_state.load_full();
    let on = rs
        .translator
        .active_minor_modes
        .contains(&InlineSuggestionMode::mode_id());
    let ghost = rs.completion.ghost.clone();
    assert_eq!(on, ghost.is_some(), "the mode is on while a ghost shows");
    let ghost = ghost?;
    assert_eq!(
        (ghost.line, ghost.byte),
        (editor.cursor.line, editor.cursor.byte),
        "the ghost is at the cursor"
    );
    Some(ghost.first.to_string())
}

/// An answer shows as soon as it lands, and `<Tab>` takes it.
pub fn a_suggestion_lands_without_a_key_and_tab_takes_it<P: PeerUnderTest>() {
    let mut peer = boot::<P>("\n");
    press(&mut peer, "ifoo");
    assert_eq!(ghost(&peer), None);

    let painted = peer.editor().render_state.load().paint_revision;
    suggest(&mut peer, "bar()");
    assert_eq!(ghost(&peer).as_deref(), Some("bar()"));
    assert_ne!(
        peer.editor().render_state.load().paint_revision,
        painted,
        "the landing asks for a repaint"
    );
    assert_eq!(text(&peer), "foo\n", "nothing is in the buffer yet");

    press(&mut peer, "<Tab>");
    assert_eq!(text(&peer), "foobar()\n");
    assert_eq!(peer.editor().cursor.byte, 8, "the cursor is after it");
    assert_eq!(ghost(&peer), None);

    press(&mut peer, "<Tab>x");
    assert_ne!(text(&peer), "foobar()x\n", "`<Tab>` is itself again");
}

/// Typing the suggestion shortens it, deleting grows it back, and anything
/// else ends it.
pub fn a_suggestion_follows_what_is_typed<P: PeerUnderTest>() {
    let mut peer = boot::<P>("\n");
    press(&mut peer, "ifoo");
    suggest(&mut peer, "bar()");

    press(&mut peer, "b");
    assert_eq!(ghost(&peer).as_deref(), Some("ar()"));
    press(&mut peer, "a");
    assert_eq!(ghost(&peer).as_deref(), Some("r()"));
    press(&mut peer, "<BS><BS>");
    assert_eq!(ghost(&peer).as_deref(), Some("bar()"));
    press(&mut peer, "b<C-y>");
    assert_eq!(text(&peer), "foobar()\n", "only the rest is inserted");

    suggest(&mut peer, ".baz");
    press(&mut peer, "x");
    assert_eq!(ghost(&peer), None, "other text ends it");
    press(&mut peer, "<BS>");
    assert_eq!(ghost(&peer), None, "for good");
}

/// `<C-Right>` takes a word and leaves the rest showing; `<C-e>` drops it.
pub fn a_suggestion_is_taken_by_the_word_or_dismissed<P: PeerUnderTest>() {
    let mut peer = boot::<P>("\n");
    press(&mut peer, "ilet");
    suggest(&mut peer, " total = sum(xs)");

    press(&mut peer, "<C-Right>");
    assert_eq!(text(&peer), "let total\n");
    assert_eq!(ghost(&peer).as_deref(), Some(" = sum(xs)"));
    press(&mut peer, "<C-Right>");
    assert_eq!(text(&peer), "let total =\n");

    press(&mut peer, "<C-e>");
    assert_eq!(ghost(&peer), None);
    assert_eq!(text(&peer), "let total =\n");
}

/// Leaving Insert and moving the cursor end a suggestion.
pub fn a_suggestion_ends_when_the_cursor_leaves_it<P: PeerUnderTest>() {
    let mut peer = boot::<P>("one\ntwo\n");
    for away in ["<Esc>", "<Left>", "<Home>"] {
        press(&mut peer, "ggA");
        suggest(&mut peer, "bar");
        assert_eq!(ghost(&peer).as_deref(), Some("bar"), "before {away}");
        press(&mut peer, away);
        assert_eq!(ghost(&peer), None, "after {away}");
        press(&mut peer, "<Esc>");
    }
    assert_eq!(text(&peer), "one\ntwo\n");
}

/// An answer to a question the user typed past is refused.
pub fn a_late_answer_is_refused<P: PeerUnderTest>() {
    let mut peer = boot::<P>("\n");
    press(&mut peer, "ifoo");
    let ticket = ask(&peer);
    land(&mut peer);
    assert!(!ticket.cancel.is_cancelled(), "still wanted");

    press(&mut peer, "x");
    assert!(ticket.cancel.is_cancelled(), "typing cancels the request");
    ticket.offer(InlineSuggestion::insert("bar"));
    land(&mut peer);
    assert_eq!(ghost(&peer), None);

    // One already on its way when the key was pressed is refused too.
    let ticket = ask(&peer);
    ticket.offer(InlineSuggestion::insert("bar"));
    press(&mut peer, "y");
    assert_eq!(ghost(&peer), None);
    assert_eq!(text(&peer), "fooxy\n");
}

/// The completion popup has the spot while it is open.
pub fn the_popup_hides_a_suggestion<P: PeerUnderTest>() {
    let mut peer = boot::<P>("foobar\n");
    press(&mut peer, "ofoo");
    suggest(&mut peer, "ter");
    assert_eq!(ghost(&peer).as_deref(), Some("ter"));

    press(&mut peer, "<C-Space>");
    assert!(
        peer.editor().insert_completion.is_some(),
        "the popup opened"
    );
    assert_eq!(ghost(&peer), None, "hidden");

    press(&mut peer, "<C-e>");
    assert!(
        peer.editor().insert_completion.is_none(),
        "the popup closed"
    );
    assert_eq!(ghost(&peer).as_deref(), Some("ter"), "kept meanwhile");
}

/// `<Tab>` steps a live snippet's placeholders, though the suggestion came
/// after it; `<C-y>` takes the suggestion.
pub fn a_live_snippet_keeps_tab_from_a_suggestion<P: PeerUnderTest>() {
    let mut peer = boot::<P>("\n");
    let editor = peer.editor_mut();
    let mut registry = (**editor.snippet_registry.load()).clone();
    registry.insert(
        "*",
        lattice_snippet::Snippet {
            name: "conformance-pair".into(),
            prefixes: vec!["zzpair".into()],
            body: lattice_snippet::parse::parse("($1, $2)$0").expect("snippet parses"),
            description: None,
            scope: String::new(),
        },
    );
    editor.snippet_registry.store(Arc::new(registry));
    peer.republish();

    press(&mut peer, "izzpair<C-x><C-s>a");
    assert_eq!(text(&peer), "(a, )\n");
    suggest(&mut peer, "bc");
    assert_eq!(ghost(&peer).as_deref(), Some("bc"));
    press(&mut peer, "<Tab>d");
    assert_eq!(text(&peer), "(a, d)\n", "the next placeholder");

    suggest(&mut peer, "ef");
    press(&mut peer, "<C-y>");
    assert_eq!(text(&peer), "(a, def)\n");
}
