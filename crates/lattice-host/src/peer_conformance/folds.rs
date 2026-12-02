//! Fold scenarios: folds follow the text while it is edited, whichever
//! source they come from.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::completion::{
    MockLspLog, attach_mock_lsp_serving, open, settle, settle_woken, temp_dir,
};
use super::{PeerUnderTest, boot, press};
use crate::folds::FoldInput;
use crate::per_buffer_cache::PerBufferCacheExt;
use lattice_protocol::position::Position;

/// Three functions of five lines each, one comment line apart.
const THREE_FNS: &str = "\
fn alpha() {
    let a = 1;
    let b = 2;
    let c = 3;
}
// next
fn beta() {
    let a = 1;
    let b = 2;
    let c = 3;
}
// next
fn gamma() {
    let a = 1;
    let b = 2;
    let c = 3;
}
";

/// A peer on a Rust file holding `text`.
fn open_rust<P: PeerUnderTest>(tag: &str, text: &str) -> (P, PathBuf) {
    let path = temp_dir(tag).join("main.rs");
    std::fs::write(&path, text).expect("write");
    let mut peer = boot::<P>("\n");
    open(&mut peer, &path);
    (peer, path)
}

/// What the server answers `foldingRange` with: one region the syntax tree
/// has no node for, so a fold's range says which source it came from.
const SERVER_REGION: (u32, u32) = (1, 8);

/// A server that answers `foldingRange` with [`SERVER_REGION`], until
/// [`Self::answer_with`], and at once, until [`Self::slow_down`]. The runtime it runs on lives as long as this.
struct FoldServer {
    _runtime: tokio::runtime::Runtime,
    log: MockLspLog,
    delay_ms: Arc<AtomicU64>,
    regions: Arc<Mutex<Vec<(u32, u32)>>>,
}

impl FoldServer {
    /// Answer with these regions from here on.
    fn answer_with(&self, regions: &[(u32, u32)]) {
        *self.regions.lock().expect("regions") = regions.to_vec();
    }

    /// Take this long over each answer from here on.
    fn slow_down(&self, delay: Duration) {
        let ms = u64::try_from(delay.as_millis()).expect("a short delay");
        self.delay_ms.store(ms, Ordering::SeqCst);
    }

    fn fold_requests(&self) -> usize {
        self.log
            .lock()
            .expect("log")
            .iter()
            .filter(|(method, _)| method == "textDocument/foldingRange")
            .count()
    }
}

/// Turn on folding by server. Comes before attaching one, as in the editor:
/// `lsp-mode` opens the buffer with the configured servers, which here are
/// none, and would drop one attached before it.
fn turn_on_server_folding<P: PeerUnderTest>(peer: &mut P) {
    let editor = peer.editor_mut();
    let buffer = editor.document_buffer_id;
    for mode in [
        lattice_lsp::modes::LspMode::mode_id(),
        lattice_lsp::modes::LspFoldingMode::mode_id(),
    ] {
        let _ = editor.activate_mode_by_id(buffer, mode);
    }
    peer.republish();
    assert!(
        settle(peer, |p| p.editor().lsp_folding_mode_enabled_for(buffer)
            && p.editor().foldmethod() == lattice_core::FoldMethod::Lsp),
        "precondition: the buffer folds by server"
    );
}

/// Attach a [`FoldServer`] and wait for its folds.
fn attach_fold_server<P: PeerUnderTest>(peer: &mut P, path: &std::path::Path) -> FoldServer {
    let delay_ms = Arc::new(AtomicU64::new(0));
    let delay = Arc::clone(&delay_ms);
    let regions = Arc::new(Mutex::new(vec![SERVER_REGION]));
    let answer = Arc::clone(&regions);
    let (runtime, log) = attach_mock_lsp_serving(
        peer,
        path,
        serde_json::json!({ "foldingRangeProvider": true }),
        Arc::new(move |method, _params| match method {
            "textDocument/foldingRange" => (
                Ok(answer
                    .lock()
                    .expect("regions")
                    .iter()
                    .map(|(start, end)| serde_json::json!({ "startLine": start, "endLine": end }))
                    .collect()),
                Duration::from_millis(delay.load(Ordering::SeqCst)),
            ),
            _ => (Ok(serde_json::Value::Null), Duration::ZERO),
        }),
    );
    assert!(
        settle(peer, |p| server_folds_are_current(p)
            && has_fold(p, SERVER_REGION)),
        "the server's folds show once it attaches, with no edit; got {:?}",
        peer.editor().folds
    );
    FoldServer {
        _runtime: runtime,
        log,
        delay_ms,
        regions,
    }
}

/// The server has answered for the text the buffer holds now.
fn server_folds_are_current<P: PeerUnderTest>(peer: &P) -> bool {
    let editor = peer.editor();
    editor
        .lsp_folds_cache
        .get_for(editor.document_buffer_id)
        .is_some_and(|c| c.document_version == editor.document.text_version())
}

fn has_fold<P: PeerUnderTest>(peer: &P, (start, end): (u32, u32)) -> bool {
    peer.editor()
        .folds
        .iter()
        .any(|f| (f.start_line, f.end_line) == (start, end))
}

/// Turn on folding by server, with one attached and its folds showing.
fn fold_by_server<P: PeerUnderTest>(peer: &mut P, path: &std::path::Path) -> FoldServer {
    turn_on_server_folding(peer);
    attach_fold_server(peer, path)
}

/// A file is known by its URI from the moment it opens, and its server can
/// take a while to start. Waking in between, with no server to ask, must
/// not be taken as an answer: the server's folds would then wait for an
/// edit.
pub fn a_server_that_attaches_late_still_gives_its_folds<P: PeerUnderTest>() {
    let (mut peer, path) = open_rust::<P>("folds-late-server", THREE_FNS);
    turn_on_server_folding(&mut peer);
    let editor = peer.editor_mut();
    let buffer = editor.document_buffer_id;
    editor
        .buffer_uris
        .insert(buffer, lattice_lsp::actor::uri_from_path(&path));
    for _ in 0..3 {
        let _ = peer.editor_mut().run_tick_pending();
        peer.idle_wake();
    }
    assert!(
        peer.editor().lsp_folds_cache.get_for(buffer).is_none(),
        "no server has answered"
    );
    attach_fold_server(&mut peer, &path);
}

/// The server is asked for folds once per change to the text, however many
/// times the editor wakes while it waits. Giving up and asking again on each
/// wake would leave a server slower than the wakes answering none of them.
pub fn a_text_change_asks_the_server_for_folds_once<P: PeerUnderTest>() {
    let (mut peer, path) = open_rust::<P>("folds-asked-once", THREE_FNS);
    let server = fold_by_server(&mut peer, &path);
    server.slow_down(Duration::from_millis(300));

    let before = server.fold_requests();
    press(&mut peer, "x");
    assert!(
        settle(&mut peer, |p| server_folds_are_current(p)),
        "the editor woke many times, and the server still got to answer"
    );
    assert_eq!(
        server.fold_requests() - before,
        1,
        "one change, one request"
    );
}

/// A request given up because the text moved on says nothing about the
/// folds. Typing faster than the server answers keeps the server's folds;
/// it must not read as "this file has none" and switch the buffer to
/// another source until the server catches up.
pub fn typing_ahead_of_the_server_keeps_its_folds<P: PeerUnderTest>() {
    let (mut peer, path) = open_rust::<P>("folds-typed-ahead", THREE_FNS);
    let server = fold_by_server(&mut peer, &path);
    server.slow_down(Duration::from_millis(300));

    // Within a line, so the region stays where the server put it.
    press(&mut peer, "iabc");
    let emptied = std::cell::Cell::new(false);
    let lost = std::cell::Cell::new(false);
    assert!(
        settle(&mut peer, |p| {
            let buffer = p.editor().document_buffer_id;
            let cached = p.editor().lsp_folds_cache.get_for(buffer);
            emptied.set(emptied.get() || cached.is_none_or(|c| c.folds.is_empty()));
            lost.set(lost.get() || !has_fold(p, SERVER_REGION));
            server_folds_are_current(p)
        }),
        "the server caught up"
    );
    assert!(
        !emptied.get(),
        "a request given up was recorded as \"no folds\""
    );
    assert!(
        !lost.get(),
        "the server's folds stayed on screen throughout"
    );
}

/// Where the functions of [`THREE_FNS`] are.
const THREE_FOLDS: [(u32, u32); 3] = [(0, 4), (6, 10), (12, 16)];

/// Fold by parse, and wait for it.
fn fold_by_syntax<P: PeerUnderTest>(peer: &mut P) {
    press(peer, ":setlocal foldmethod=syntax<CR>");
    assert!(
        settle(peer, |p| folds_are_from(p, FoldInput::Tree)),
        "precondition: the folds come from the parse; now {:?}",
        peer.editor().folds_from
    );
}

/// The folds were worked out from `input` for the text the buffer holds now.
fn folds_are_from<P: PeerUnderTest>(peer: &P, input: FoldInput) -> bool {
    let editor = peer.editor();
    editor.folds_from.is_some_and(|from| {
        (from.buffer_id, from.text_version, from.input)
            == (
                editor.document_buffer_id,
                editor.document.text_version(),
                input,
            )
    })
}

/// Every fold's lines, and whether it is closed.
fn folds<P: PeerUnderTest>(peer: &P) -> Vec<(u32, u32, bool)> {
    peer.editor()
        .folds
        .iter()
        .map(|f| (f.start_line, f.end_line, f.closed))
        .collect()
}

fn all_closed(lines: &[(u32, u32)]) -> Vec<(u32, u32, bool)> {
    lines.iter().map(|&(s, e)| (s, e, true)).collect()
}

/// The line the cursor starts on, the keys, and where the folds end up.
type EditBetweenFolds = (u32, &'static str, &'static [(u32, u32)]);

/// Edits made with every fold of [`THREE_FNS`] closed: the line the cursor
/// starts on, the keys, and where the folds are after them. Line 5 is the
/// comment between the first two functions.
const EDITS_BETWEEN_FOLDS: &[EditBetweenFolds] = &[
    // A line opened above the first line: the first function's own line
    // moves, not only what is below it.
    (0, "O<Esc>", &[(1, 5), (7, 11), (13, 17)]),
    (0, "Ox<CR>y<Esc>", &[(2, 6), (8, 12), (14, 18)]),
    (5, "o<Esc>", &[(0, 4), (7, 11), (13, 17)]),
    (5, "i<CR><Esc>", &[(0, 4), (7, 11), (13, 17)]),
    (5, "\"ayy\"ap", &[(0, 4), (7, 11), (13, 17)]),
    (5, "\"ayy3\"aP", &[(0, 4), (9, 13), (15, 19)]),
    (5, "dd", &[(0, 4), (5, 9), (11, 15)]),
    // Across a whole fold: it goes, and the one below takes its place.
    (5, ":6,11d<CR>", &[(0, 4), (6, 10)]),
    // Undone, and redone.
    (0, "O<Esc>u", &THREE_FOLDS),
    (5, "ddu", &THREE_FOLDS),
    (5, "ddu<C-r>", &[(0, 4), (5, 9), (11, 15)]),
];

/// An edit moves closed folds with their text, and they stay closed: on the
/// edit itself, and when the parse for it lands, which takes no key.
pub fn closed_syntax_folds_follow_their_text<P: PeerUnderTest>() {
    for (line, keys, expected) in EDITS_BETWEEN_FOLDS {
        let (mut peer, _) = open_rust::<P>("folds-follow-parse", THREE_FNS);
        fold_by_syntax(&mut peer);
        press(&mut peer, "zM");
        assert_eq!(folds(&peer), all_closed(&THREE_FOLDS), "precondition");

        peer.editor_mut().cursor = Position::new(*line, 0);
        press(&mut peer, keys);
        assert_eq!(
            folds(&peer),
            all_closed(expected),
            "{keys:?} on line {line}, at once; the text is {:?}",
            peer.editor().document.snapshot().buffer.as_string()
        );
        assert!(
            settle_woken(&mut peer, |p| folds_are_from(p, FoldInput::Tree)),
            "{keys:?} on line {line}: the parse reached the folds with no key"
        );
        assert_eq!(
            folds(&peer),
            all_closed(expected),
            "{keys:?} on line {line}, once parsed"
        );
    }
}

/// The same for the server's folds, while it takes its time and after it
/// answers.
pub fn closed_server_folds_follow_their_text<P: PeerUnderTest>() {
    for (line, keys, expected) in EDITS_BETWEEN_FOLDS {
        let (mut peer, path) = open_rust::<P>("folds-follow-server", THREE_FNS);
        let server = fold_by_server(&mut peer, &path);
        // Any edit asks again. Undone, so the text is as it was.
        server.answer_with(&THREE_FOLDS);
        press(&mut peer, "xu");
        assert!(
            settle(&mut peer, |p| server_folds_are_current(p)
                && folds_are_from(p, FoldInput::Server)),
            "precondition: the folds come from the server; now {:?}",
            peer.editor().folds_from
        );
        press(&mut peer, "zM");
        assert_eq!(folds(&peer), all_closed(&THREE_FOLDS), "precondition");

        server.slow_down(Duration::from_millis(100));
        server.answer_with(expected);
        peer.editor_mut().cursor = Position::new(*line, 0);
        press(&mut peer, keys);
        assert_eq!(
            folds(&peer),
            all_closed(expected),
            "{keys:?} on line {line}, at once; the text is {:?}",
            peer.editor().document.snapshot().buffer.as_string()
        );
        let moved_away = std::cell::Cell::new(false);
        assert!(
            settle_woken(&mut peer, |p| {
                moved_away.set(moved_away.get() || folds(p) != all_closed(expected));
                folds_are_from(p, FoldInput::Server)
            }),
            "{keys:?} on line {line}: the answer reached the folds with no key"
        );
        assert!(
            !moved_away.get(),
            "{keys:?} on line {line}: the folds stayed put until the answer"
        );
        assert_eq!(
            folds(&peer),
            all_closed(expected),
            "{keys:?} on line {line}, once answered"
        );
    }
}

/// A block the user types folds once it is parsed, with no further key. It
/// is open even at `foldlevel=0`, which closes folds they have not seen:
/// they are typing in this one, and its parse arriving later does not
/// change that.
pub fn a_typed_block_folds_open_once_parsed<P: PeerUnderTest>() {
    let text = format!("{THREE_FNS}// end\n");
    let (mut peer, _) = open_rust::<P>("folds-typed-block", &text);
    fold_by_syntax(&mut peer);
    press(&mut peer, ":set foldlevel=0<CR>");
    assert_eq!(folds(&peer), all_closed(&THREE_FOLDS), "precondition");

    peer.editor_mut().cursor = Position::new(17, 0);
    press(&mut peer, "ofn delta() {<CR>}");
    assert!(
        settle_woken(&mut peer, |p| folds_are_from(p, FoldInput::Tree)),
        "the parse reached the folds with no key"
    );
    let mut expected = all_closed(&THREE_FOLDS);
    expected.push((18, 19, false));
    assert_eq!(folds(&peer), expected);
}
