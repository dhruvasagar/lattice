//! Fold scenarios: folds follow the text while it is edited, whichever
//! source they come from.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::completion::{MockLspLog, attach_mock_lsp_serving, open, settle, temp_dir};
use super::{PeerUnderTest, boot, press};
use crate::per_buffer_cache::PerBufferCacheExt;

/// Three functions of five lines each, one blank line apart.
const THREE_FNS: &str = "\
fn alpha() {
    let a = 1;
    let b = 2;
    let c = 3;
}

fn beta() {
    let a = 1;
    let b = 2;
    let c = 3;
}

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

/// A server that answers `foldingRange` with [`SERVER_REGION`]: at once,
/// until [`Self::slow_down`]. The runtime it runs on lives as long as this.
struct FoldServer {
    _runtime: tokio::runtime::Runtime,
    log: MockLspLog,
    delay_ms: Arc<AtomicU64>,
}

impl FoldServer {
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
    let (start, end) = SERVER_REGION;
    let (runtime, log) = attach_mock_lsp_serving(
        peer,
        path,
        serde_json::json!({ "foldingRangeProvider": true }),
        Arc::new(move |method, _params| match method {
            "textDocument/foldingRange" => (
                serde_json::json!([{ "startLine": start, "endLine": end }]),
                Duration::from_millis(delay.load(Ordering::SeqCst)),
            ),
            _ => (serde_json::Value::Null, Duration::ZERO),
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
