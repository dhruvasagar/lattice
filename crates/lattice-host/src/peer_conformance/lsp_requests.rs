//! Scenarios for what the tick asks a language server: one request per text
//! for each feature, however often the editor wakes while it waits.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::completion::{
    MockLspError, MockLspLog, attach_mock_lsp_serving, open, settle, settle_woken, temp_dir,
};
use super::{PeerUnderTest, boot, press};
use crate::editor::Editor;
use crate::per_buffer_cache::PerBufferCacheExt;
use lattice_protocol::jsonrpc::error_codes;

const SERVER: &str = "conformance-mock";
const FULL_TOKENS: &str = "textDocument/semanticTokens/full";
const DELTA_TOKENS: &str = "textDocument/semanticTokens/full/delta";
const HINTS: &str = "textDocument/inlayHint";
const DIAGNOSTICS: &str = "textDocument/diagnostic";
const LENSES: &str = "textDocument/codeLens";

/// A feature the tick asks for, and how to tell it has an answer.
struct Feature {
    /// Every request that counts as asking for it.
    methods: &'static [&'static str],
    /// The text version of the answer held for the buffer, if any.
    answered: fn(&Editor) -> Option<u64>,
    /// The server asks for it again.
    refresh: fn(&Editor),
}

const FEATURES: [Feature; 4] = [
    Feature {
        methods: &[FULL_TOKENS, DELTA_TOKENS],
        answered: |e| {
            let cache = e.lsp_semantic_tokens_cache.get_for(e.document_buffer_id)?;
            (!cache.tokens.is_empty()).then_some(cache.document_version)
        },
        refresh: |e| {
            e.event_bus
                .publish_typed(lattice_lsp::LspSemanticTokensRefresh {
                    server_id: SERVER.into(),
                });
        },
    },
    Feature {
        methods: &[HINTS],
        answered: |e| {
            let cache = e.lsp_inlay_hints_cache.get_for(e.document_buffer_id)?;
            (!cache.hints.is_empty()).then_some(cache.document_version)
        },
        refresh: |e| {
            e.event_bus.publish_typed(lattice_lsp::LspInlayHintRefresh {
                server_id: SERVER.into(),
            });
        },
    },
    Feature {
        methods: &[DIAGNOSTICS],
        answered: |e| {
            let cache = e.lsp_pull_diagnostics_cache.get_for(e.document_buffer_id)?;
            // A request that failed is recorded without one.
            cache.result_id.as_ref()?;
            Some(cache.document_version)
        },
        refresh: |e| {
            e.event_bus
                .publish_typed(lattice_lsp::LspDiagnosticRefresh {
                    server_id: SERVER.into(),
                });
        },
    },
    Feature {
        methods: &[LENSES],
        answered: |e| {
            let cache = e.lsp_code_lens_cache.get_for(e.document_buffer_id)?;
            (!cache.lenses.is_empty()).then_some(cache.document_version)
        },
        refresh: |e| {
            e.event_bus.publish_typed(lattice_lsp::LspCodeLensRefresh {
                server_id: SERVER.into(),
            });
        },
    },
];

/// A server for every one of [`FEATURES`]. It answers at once until
/// [`Self::slow_down`], and gives up on requests as [`Self::give_up_on`]
/// says.
struct Server {
    _runtime: tokio::runtime::Runtime,
    log: MockLspLog,
    delay_ms: Arc<AtomicU64>,
    /// The next requests to fail: each one's method and error.
    failures: Arc<Mutex<Vec<(&'static str, i64)>>>,
}

impl Server {
    fn slow_down(&self, delay: Duration) {
        let ms = u64::try_from(delay.as_millis()).expect("a short delay");
        self.delay_ms.store(ms, Ordering::SeqCst);
    }

    /// Fail the next request for each of `methods` with `code`.
    fn give_up_on(&self, methods: &[&'static str], code: i64) {
        self.failures
            .lock()
            .expect("failures")
            .extend(methods.iter().map(|m| (*m, code)));
    }

    /// The parameters of each request for one of `methods`.
    fn requests(&self, methods: &[&str]) -> Vec<serde_json::Value> {
        self.log
            .lock()
            .expect("log")
            .iter()
            .filter(|(method, _)| methods.contains(&method.as_str()))
            .map(|(_, params)| params.clone())
            .collect()
    }

    /// How many times each feature has been asked for.
    fn asked(&self) -> [usize; FEATURES.len()] {
        FEATURES.map(|f| self.requests(f.methods).len())
    }
}

/// How many more times each feature was asked for after `before`.
fn asked_since(server: &Server, before: [usize; FEATURES.len()]) -> [usize; FEATURES.len()] {
    let now = server.asked();
    std::array::from_fn(|i| now[i] - before[i])
}

fn answer(method: &str) -> serde_json::Value {
    let range = serde_json::json!({
        "start": { "line": 0, "character": 0 },
        "end": { "line": 0, "character": 2 },
    });
    match method {
        FULL_TOKENS => serde_json::json!({ "resultId": "1", "data": [0, 0, 2, 0, 0] }),
        DELTA_TOKENS => serde_json::json!({ "resultId": "1", "edits": [] }),
        HINTS => serde_json::json!([{ "position": range["start"], "label": "hint" }]),
        DIAGNOSTICS => serde_json::json!({ "kind": "full", "resultId": "1", "items": [] }),
        LENSES => serde_json::json!([{ "range": range }]),
        _ => serde_json::Value::Null,
    }
}

/// A peer on a Rust file holding `text`, with a [`Server`] that has
/// answered for every feature.
fn serve_every_feature<P: PeerUnderTest>(tag: &str, text: &str) -> (P, Server) {
    let path = temp_dir(tag).join("main.rs");
    std::fs::write(&path, text).expect("write");
    let mut peer = boot::<P>("\n");
    open(&mut peer, &path);
    turn_on_the_modes(&mut peer);
    let server = attach(&mut peer, &path);
    // Code lenses were asked for, with no server to answer, before it
    // attached, and are not asked for again until the text changes.
    press(&mut peer, "A;<Esc>");
    assert!(
        settle(&mut peer, |p| all_answered(p.editor())),
        "precondition: every feature has an answer for text {}: {:?}; asked {:?}",
        peer.editor().document.text_version(),
        FEATURES.map(|f| (f.answered)(peer.editor())),
        server.asked(),
    );
    (peer, server)
}

/// Comes before attaching a server, as in the editor: `lsp-mode` opens the
/// buffer with the configured servers, which here are none, and would drop
/// one attached before it.
fn turn_on_the_modes<P: PeerUnderTest>(peer: &mut P) {
    let editor = peer.editor_mut();
    let buffer = editor.document_buffer_id;
    for mode in [
        lattice_lsp::modes::LspMode::mode_id(),
        lattice_lsp::modes::LspSemanticTokensMode::mode_id(),
        lattice_lsp::modes::LspInlayHintMode::mode_id(),
        lattice_lsp::modes::LspDiagnosticsMode::mode_id(),
    ] {
        let _ = editor.activate_mode_by_id(buffer, mode);
    }
    peer.republish();
    assert!(
        settle(peer, |p| {
            let e = p.editor();
            e.lsp_semantic_tokens_mode_enabled_for(buffer)
                && e.lsp_inlay_hint_mode_enabled_for(buffer)
                && e.lsp_diagnostics_mode_enabled_for(buffer)
        }),
        "precondition: the features are on"
    );
}

fn attach<P: PeerUnderTest>(peer: &mut P, path: &Path) -> Server {
    let delay_ms = Arc::new(AtomicU64::new(0));
    let failures = Arc::new(Mutex::new(Vec::<(&'static str, i64)>::new()));
    let (delay, fail) = (Arc::clone(&delay_ms), Arc::clone(&failures));
    let (runtime, log) = attach_mock_lsp_serving(
        peer,
        path,
        serde_json::json!({
            "semanticTokensProvider": {
                "legend": { "tokenTypes": ["variable"], "tokenModifiers": [] },
                "full": { "delta": true },
            },
            "inlayHintProvider": true,
            "diagnosticProvider": {
                "interFileDependencies": false,
                "workspaceDiagnostics": false,
            },
            "codeLensProvider": {},
        }),
        Arc::new(move |method, _params| {
            let mut failures = fail.lock().expect("failures");
            let failure = failures
                .iter()
                .position(|(m, _)| *m == method)
                .map(|at| failures.remove(at).1);
            let result = failure.map_or_else(|| Ok(answer(method)), |code| Err(MockLspError(code)));
            let served = FEATURES.iter().any(|f| f.methods.contains(&method));
            let ms = if served {
                delay.load(Ordering::SeqCst)
            } else {
                0
            };
            (result, Duration::from_millis(ms))
        }),
    );
    Server {
        _runtime: runtime,
        log,
        delay_ms,
        failures,
    }
}

/// Every feature has an answer for the text the buffer holds now, nothing
/// left to ask about, and no request on its way.
///
/// The last is what makes a count of requests taken now exact. A refetch
/// clears its feature's mark when it is sent, not when it is answered, so
/// without it the editor can look settled while the server has a request
/// still to read, which it then counts against whatever comes next. A
/// request ends only once its answer has been handled, so the server has
/// read every request that has ended.
fn all_answered(editor: &Editor) -> bool {
    let buffer = editor.document_buffer_id;
    let text_version = editor.document.text_version();
    FEATURES
        .iter()
        .all(|f| (f.answered)(editor) == Some(text_version))
        && ![
            &editor.semantic_tokens_refresh_pending,
            &editor.inlay_refresh_pending,
            &editor.diagnostics_refresh_pending,
            &editor.code_lens_refresh_pending,
        ]
        .iter()
        .any(|pending| pending.contains(&buffer))
        && [
            editor.pending_semantic_tokens.as_ref(),
            editor.pending_inlay_hints.as_ref().map(|p| &p.request),
            editor.pending_pull_diagnostics.as_ref(),
            editor.pending_code_lens.as_ref(),
        ]
        .into_iter()
        .flatten()
        .all(crate::lsp_request::PendingLspRequest::has_ended)
}

/// Wake the editor several times, as answers and parses do.
fn wake<P: PeerUnderTest>(peer: &mut P) {
    for _ in 0..5 {
        let _ = peer.editor_mut().run_tick_pending();
        peer.idle_wake();
    }
}

/// Each feature is asked for once per change to the text, however many
/// times the editor wakes while it waits.
pub fn a_text_change_asks_for_each_lsp_feature_once<P: PeerUnderTest>() {
    let (mut peer, server) = serve_every_feature::<P>("lsp-asked-once", "fn main() {}\n");
    server.slow_down(Duration::from_millis(50));

    let before = server.asked();
    press(&mut peer, "x");
    wake(&mut peer);
    assert!(
        settle(&mut peer, |p| all_answered(p.editor())),
        "the server got to answer"
    );
    wake(&mut peer);
    assert_eq!(
        asked_since(&server, before),
        [1; FEATURES.len()],
        "one change, one request each"
    );
}

/// An answer on its way may predate a server's `refresh`. It is let
/// through, and each feature is asked for once more after it, however many
/// refreshes came.
pub fn refreshes_while_waiting_ask_once_more<P: PeerUnderTest>() {
    let (mut peer, server) = serve_every_feature::<P>("lsp-refresh", "fn main() {}\n");
    // Every refresh must come while the first answers are still on their
    // way, so the delay is far longer than the refresh rounds take even on
    // a slow runner; a refresh after an answer lands rightly asks again.
    let delay = Duration::from_millis(500);
    server.slow_down(delay);

    let before = server.asked();
    let sent = std::time::Instant::now();
    press(&mut peer, "x");
    for _ in 0..3 {
        for feature in &FEATURES {
            (feature.refresh)(peer.editor());
        }
        wake(&mut peer);
    }
    let refreshing = sent.elapsed();
    assert!(
        settle_woken(&mut peer, |p| all_answered(p.editor())
            && asked_since(&server, before) == [2; FEATURES.len()]),
        "each is asked for again after the answer on its way; asked {:?} \
         (the refreshes took {refreshing:?} of the {delay:?} the answers took)",
        asked_since(&server, before)
    );
    wake(&mut peer);
    assert_eq!(asked_since(&server, before), [2; FEATURES.len()]);
}

/// A server gives up on a request when its copy of something changes, which
/// can be another file. With nothing typed since, no later request would
/// make up for it, so it is asked again.
pub fn a_request_the_server_gave_up_on_is_asked_again<P: PeerUnderTest>() {
    let (mut peer, server) = serve_every_feature::<P>("lsp-gave-up", "fn main() {}\n");
    server.give_up_on(
        &[DELTA_TOKENS, HINTS, LENSES],
        error_codes::CONTENT_MODIFIED,
    );
    server.give_up_on(&[DIAGNOSTICS], error_codes::SERVER_CANCELLED);

    let before = server.asked();
    press(&mut peer, "x");
    assert!(
        settle_woken(&mut peer, |p| all_answered(p.editor())),
        "every feature got its answer in the end; asked {:?}",
        asked_since(&server, before)
    );
    assert_eq!(asked_since(&server, before), [2; FEATURES.len()]);
}

/// A request replaced because the text moved on says nothing about the
/// file, so it must not read as "there are none".
pub fn typing_ahead_of_the_server_keeps_its_code_lenses<P: PeerUnderTest>() {
    let (mut peer, server) = serve_every_feature::<P>("lsp-typed-ahead", "fn main() {}\n");
    server.slow_down(Duration::from_millis(50));

    press(&mut peer, "iabc");
    let lost = std::cell::Cell::new(false);
    assert!(
        settle(&mut peer, |p| {
            let e = p.editor();
            let lenses = e.lsp_code_lens_cache.get_for(e.document_buffer_id);
            lost.set(lost.get() || lenses.is_none_or(|c| c.lenses.is_empty()));
            all_answered(e)
        }),
        "the server caught up"
    );
    assert!(!lost.get(), "the lenses stayed throughout");
}

/// Hints are asked for around the lines in view. A request on its way
/// stands while it covers them, and is replaced when they move past it.
pub fn scrolling_past_the_requested_hints_asks_for_more<P: PeerUnderTest>() {
    let text = "fn f() {}\n".repeat(1_000);
    let (mut peer, server) = serve_every_feature::<P>("lsp-hints-scroll", &text);
    server.slow_down(Duration::from_millis(50));

    let before = server.requests(&[HINTS]).len();
    press(&mut peer, "x");
    press(&mut peer, "j");
    wake(&mut peer);
    press(&mut peer, "G");
    // The request for the top is replaced, not waited for: its answer is
    // never shown.
    let shown_the_top = std::cell::Cell::new(false);
    assert!(
        settle(&mut peer, |p| {
            let e = p.editor();
            let hints = e.lsp_inlay_hints_cache.get_for(e.document_buffer_id);
            shown_the_top.set(
                shown_the_top.get()
                    || hints.is_some_and(|c| {
                        c.document_version == e.document.text_version()
                            && c.requested_first_line == 0
                    }),
            );
            all_answered(e) && server.requests(&[HINTS]).len() - before == 2
        }),
        "one request for each end of the file; sent {}",
        server.requests(&[HINTS]).len() - before
    );
    assert!(!shown_the_top.get(), "the answer for the top was shown");
    wake(&mut peer);
    let asked = server.requests(&[HINTS]);
    assert_eq!(asked.len() - before, 2);
    let first_line = asked
        .last()
        .and_then(|params| params["range"]["start"]["line"].as_u64());
    assert!(
        first_line.is_some_and(|line| line > 500),
        "the last one asks about the end; started at {first_line:?}"
    );
}

/// `<C-l>` fetches the tokens in full. A delta already on its way no longer
/// has its base, so letting it land would clear every colour until the full
/// answer came.
pub fn a_redraw_keeps_the_semantic_tokens_until_the_new_ones_land<P: PeerUnderTest>() {
    let (mut peer, server) = serve_every_feature::<P>("lsp-redraw", "fn main() {}\n");
    server.slow_down(Duration::from_millis(50));

    let full = server.requests(&[FULL_TOKENS]).len();
    press(&mut peer, "x");
    wake(&mut peer);
    press(&mut peer, "<C-l>");
    let lost = std::cell::Cell::new(false);
    assert!(
        settle(&mut peer, |p| {
            let e = p.editor();
            let tokens = e.lsp_semantic_tokens_cache.get_for(e.document_buffer_id);
            lost.set(lost.get() || tokens.is_none_or(|c| c.tokens.is_empty()));
            all_answered(e)
        }),
        "the redraw's answer landed"
    );
    assert!(!lost.get(), "the colours stayed throughout");
    assert_eq!(server.requests(&[FULL_TOKENS]).len() - full, 1);
}
