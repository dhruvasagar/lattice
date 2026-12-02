//! Insert completion, end to end (IC.1,
//! `docs/dev/operations/slice-plans/insert-completion-integrity.md`).
//!
//! Every source reaches the popup a real `<C-Space>` opens, in every peer.
//! Before these, each source's tests called `do_completion_trigger()`
//! directly — around the key path — and none ran in the GUI peer at all. The
//! merge defects that plan fixes went unseen for exactly that reason.
//!
//! Each scenario asserts on two things: the source's rows are in
//! `state.raw` (it contributed), and its candidate is a RENDERED row (the
//! user can see it). Where two sources produce the same text, the popup
//! keeps one row, so the scenario narrows to the source with its filter
//! chord — pressed, like everything else.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{PeerUnderTest, boot, press};

/// `(text, source id)` of every rendered popup row; empty with no popup.
fn rendered<P: PeerUnderTest>(peer: &P) -> Vec<(String, String)> {
    peer.editor()
        .insert_completion
        .as_ref()
        .map(|s| {
            s.rendered
                .iter()
                .map(|r| {
                    let source = r.raw.source.as_ref().map(|s| s.as_str()).unwrap_or("");
                    (r.raw.text.clone(), source.to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The texts `source` contributed to the open popup's raw set.
fn raw_from<P: PeerUnderTest>(peer: &P, source: &str) -> Vec<String> {
    peer.editor()
        .insert_completion
        .as_ref()
        .map(|s| {
            s.raw
                .iter()
                .filter(|c| c.source.as_ref().map(|s| s.as_str()) == Some(source))
                .map(|c| c.text.clone())
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn shows<P: PeerUnderTest>(peer: &P, text: &str, source: &str) -> bool {
    rendered(peer).iter().any(|(t, s)| t == text && s == source)
}

/// Wait, the way a running peer does, for background work to land: what
/// the editor actor does on its `async_landed` wake (`run_tick_pending`,
/// then publish), followed by the peer's own idle repaint. Polls until
/// `done` holds, for up to five seconds.
pub(super) fn settle<P: PeerUnderTest>(peer: &mut P, done: impl Fn(&P) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if done(peer) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        let _ = peer.editor_mut().run_tick_pending();
        peer.republish();
        peer.idle_wake();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// [`settle`] for a result that must arrive with no key pressed: it ticks
/// only once the editor has been woken, as the editor actor does. `settle`
/// ticks on a timer, so it passes whether or not anything woke the editor.
pub(super) fn settle_woken<P: PeerUnderTest>(peer: &mut P, done: impl Fn(&P) -> bool) -> bool {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a runtime to wait in");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if done(peer) {
            return true;
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let woken = std::sync::Arc::clone(&peer.editor().async_landed);
        // `timeout` needs the runtime's timer from the moment it is made.
        let wait = async { tokio::time::timeout(left, woken.notified()).await };
        if runtime.block_on(wait).is_err() {
            return done(peer);
        }
        let _ = peer.editor_mut().run_tick_pending();
        peer.republish();
        peer.idle_wake();
    }
}

/// A fresh directory for one scenario, unique per process and test thread
/// (both peers' copies of a scenario can run in one process).
pub(super) fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lattice-peer-conformance-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// Open `path` with `:e`, and wait for its syntax tree — tree-sitter and
/// path completion both read it.
pub(super) fn open<P: PeerUnderTest>(peer: &mut P, path: &Path) {
    press(peer, &format!(":e {}<CR>", path.display()));
    assert!(
        settle(peer, |p| p.editor().syntax.is_some()),
        "precondition: {} has a syntax tree",
        path.display()
    );
}

/// Buffer words: a word elsewhere in the buffer completes.
pub fn ctrl_space_completes_from_buffer_words<P: PeerUnderTest>() {
    let mut peer = boot::<P>("alphabet bravo\n");
    press(&mut peer, "Goalp<C-Space>");
    assert!(
        shows(&peer, "alphabet", lattice_completion::BufferWordsSource::ID),
        "buffer words: {:?}",
        rendered(&peer)
    );
}

/// Tree-sitter symbols: a definition in a `.rs` file completes. Buffer
/// words offer the same name and win the shared row, so `<C-t>` narrows the
/// popup to tree-sitter — the user's way of asking for it.
pub fn ctrl_space_completes_from_tree_sitter_symbols<P: PeerUnderTest>() {
    let dir = temp_dir("ts-symbols");
    let path = dir.join("lib.rs");
    std::fs::write(&path, "fn compute_total() {}\n").expect("write");
    let mut peer = boot::<P>("\n");
    open(&mut peer, &path);

    press(&mut peer, "Gocomp<C-Space>");
    let ts = lattice_completion::TREE_SITTER_SYMBOL_SOURCE_ID;
    assert!(
        raw_from(&peer, ts).contains(&"compute_total".to_string()),
        "tree-sitter contributed nothing: {:?}",
        raw_from(&peer, ts)
    );
    press(&mut peer, "<C-t>");
    assert!(
        shows(&peer, "compute_total", ts),
        "filtered to tree-sitter: {:?}",
        rendered(&peer)
    );
}

/// Paths: inside a string literal, the files beside the buffer complete.
pub fn ctrl_space_completes_paths_inside_a_string<P: PeerUnderTest>() {
    let dir = temp_dir("paths");
    std::fs::write(dir.join("alpha.txt"), "").expect("write");
    std::fs::write(dir.join("beta.txt"), "").expect("write");
    let path = dir.join("main.rs");
    std::fs::write(&path, "let p = \"\";\n").expect("write");
    let mut peer = boot::<P>("\n");
    open(&mut peer, &path);

    // Onto the opening quote, then append: the cursor is inside the string.
    press(&mut peer, "gg0f\"a<C-Space>");
    let id = lattice_completion::PATH_SOURCE_ID;
    assert!(
        shows(&peer, "alpha.txt", id) && shows(&peer, "beta.txt", id),
        "paths: {:?}",
        rendered(&peer)
    );
}

/// Snippets: a snippet's prefix completes.
pub fn ctrl_space_completes_from_snippets<P: PeerUnderTest>() {
    let mut peer = boot::<P>("\n");
    {
        let editor = peer.editor_mut();
        let mut next = (**editor.snippet_registry.load()).clone();
        next.insert(
            "*",
            lattice_snippet::Snippet {
                name: "conformance-loop".into(),
                prefixes: vec!["zzloop".into()],
                body: lattice_snippet::parse::parse("loop { $0 }").expect("snippet parses"),
                description: None,
                scope: String::new(),
            },
        );
        editor.snippet_registry.store(Arc::new(next));
    }
    peer.republish();

    press(&mut peer, "izzl<C-Space>");
    assert!(
        shows(&peer, "zzloop", lattice_completion::SNIPPET_SOURCE_ID),
        "snippets: {:?}",
        rendered(&peer)
    );
}

/// A background source answering a fixed list — a plugin's
/// `completion-source`, as the host sees one.
#[derive(Debug)]
struct ListSource {
    id: &'static str,
    items: Vec<&'static str>,
    /// The priority the source declares (`CompletionSourceContribution::
    /// default_priority`), as a plugin's spec does.
    priority: u32,
    /// The source id the rows themselves carry, as a guest writes it:
    /// `Some(id)` names the source, `None` leaves it unset (the WIT does not
    /// require it), anything else names a different source.
    rows_name: Option<&'static str>,
}

impl lattice_completion::AsyncCompletionSource for ListSource {
    fn produce_async(
        &self,
        _ctx: lattice_completion::InsertContextSnapshot,
        sink: Arc<dyn lattice_completion::CandidateSink>,
        _token: lattice_protocol::CancellationToken,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        let name = self.rows_name.map(lattice_completion::SourceId::new);
        let items = self.items.clone();
        Box::pin(async move {
            for text in items {
                let row = lattice_completion::RawCandidate::plain(
                    text.to_string(),
                    lattice_completion::CandidateKind::Plain,
                );
                sink.push(match &name {
                    Some(name) => row.with_source(name.clone()),
                    None => row,
                });
            }
        })
    }
}

/// A minor mode contributing one background source, as a plugin's carrier
/// mode does.
struct ListSourceMode(Arc<ListSource>);

impl lattice_mode::Mode for ListSourceMode {
    type Guard = ();
    fn id(&self) -> lattice_mode::ModeId {
        lattice_mode::ModeId::new("conformance-list-source-mode")
    }
    fn kind(&self) -> lattice_mode::ModeKind {
        lattice_mode::ModeKind::Minor
    }
    fn completion_sources(&self) -> Vec<lattice_completion::CompletionSourceContribution> {
        vec![lattice_completion::CompletionSourceContribution {
            accepts_non_word_query: false,
            id: lattice_completion::SourceId::new(self.0.id),
            default_priority: self.0.priority,
            auto_trigger: false,
            trigger_chars: Vec::new(),
            popup_filter_chord: None,
            kind: lattice_completion::CompletionSourceKind::Async(self.0.clone()),
        }]
    }
    fn on_activate(
        &self,
        _ctx: lattice_mode::ModeContext,
    ) -> lattice_mode::LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// Register `mode` and turn it on for the active buffer.
fn activate<P: PeerUnderTest, M: lattice_mode::Mode + 'static>(peer: &mut P, mode: M) {
    let editor = peer.editor_mut();
    let id = {
        let mut registry = (**editor.mode_registry.load()).clone();
        let id = registry.register(mode).expect("register the mode");
        editor.mode_registry.store(Arc::new(registry));
        id
    };
    let buffer = editor.document_buffer_id;
    let _ = editor.activate_mode_by_id(buffer, id);
    peer.republish();
}

/// A background (non-LSP) source: its rows land after the popup opened.
pub fn ctrl_space_completes_from_a_background_source<P: PeerUnderTest>() {
    let mut peer = boot::<P>("\n");
    activate(
        &mut peer,
        ListSourceMode(Arc::new(ListSource {
            id: "gen:conformance-list",
            items: vec!["asyncword"],
            priority: 100,
            rows_name: Some("gen:conformance-list"),
        })),
    );

    press(&mut peer, "iasy<C-Space>");
    assert!(
        settle(&mut peer, |p| shows(p, "asyncword", "gen:conformance-list")),
        "background source: {:?}",
        rendered(&peer)
    );
}

/// An in-process language server answering `textDocument/completion` with
/// `items` after `delay`, over a pipe — nothing is spawned. Its runtime is
/// returned so it outlives the scenario's keys.
fn attach_mock_lsp<P: PeerUnderTest>(
    peer: &mut P,
    path: &Path,
    items: &[&str],
    delay: Duration,
) -> tokio::runtime::Runtime {
    let items = items
        .iter()
        .map(|label| serde_json::json!({ "label": label }))
        .collect();
    attach_mock_lsp_with(peer, path, items, delay, serde_json::json!({})).0
}

/// Every message a mock server received: `(method, params)`, requests and
/// notifications alike, in arrival order.
pub type MockLspLog = Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>;

/// [`attach_mock_lsp`] with whole completion items (`insertTextFormat`,
/// `textEdit`, `additionalTextEdits`, `command` …) and `extra_capabilities`
/// merged into the server's `initialize` reply. Returns the log of what the
/// server received, so a scenario can assert on the client's capabilities
/// or on a request an accept should send.
pub(super) fn attach_mock_lsp_with<P: PeerUnderTest>(
    peer: &mut P,
    path: &Path,
    items: Vec<serde_json::Value>,
    delay: Duration,
    extra_capabilities: serde_json::Value,
) -> (tokio::runtime::Runtime, MockLspLog) {
    let items = serde_json::json!({ "isIncomplete": false, "items": items });
    let attached = attach_mock_lsp_serving(
        peer,
        path,
        extra_capabilities,
        Arc::new(move |method, _params| match method {
            "textDocument/completion" => (Ok(items.clone()), delay),
            _ => (Ok(serde_json::Value::Null), Duration::ZERO),
        }),
    );
    let editor = peer.editor_mut();
    let buffer = editor.document_buffer_id;
    let _ = editor.activate_mode_by_id(
        buffer,
        lattice_lsp::completion::LspCompletionMode::mode_id(),
    );
    peer.republish();
    attached
}

/// A mock server's refusal: the error code it answers with.
pub struct MockLspError(pub i64);

/// What a mock server answers a request with, and how long it takes.
pub type MockLspAnswer = (Result<serde_json::Value, MockLspError>, Duration);

/// How a mock server answers a request, from its `(method, params)`.
/// `initialize` is the mock's own.
pub type MockLspServe = Arc<dyn Fn(&str, &serde_json::Value) -> MockLspAnswer + Send + Sync>;

/// An in-process language server over a pipe, attached to the buffer at
/// `path`, answering each request with `serve`. `extra_capabilities` merge
/// into its `initialize` reply. Returns its runtime, which must outlive the
/// scenario, and the log of everything it received.
///
/// It activates no mode: a scenario turns on the `lsp-*` mode its feature
/// needs (the completion helpers above do). Call it from synchronous code:
/// it runs the handshake on a runtime of its own, which a caller inside a
/// tokio runtime does through `tokio::task::block_in_place`.
pub fn attach_mock_lsp_serving<P: PeerUnderTest>(
    peer: &mut P,
    path: &Path,
    extra_capabilities: serde_json::Value,
    serve: MockLspServe,
) -> (tokio::runtime::Runtime, MockLspLog) {
    use lattice_lsp::{LspReader, LspWriter, Message, Response};

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("runtime");
    let log: MockLspLog = Arc::default();
    let server_log = Arc::clone(&log);
    let mut capabilities = serde_json::json!({
        "positionEncoding": "utf-8",
        "textDocumentSync": 2,
        "completionProvider": {}
    });
    if let (Some(caps), Some(extra)) =
        (capabilities.as_object_mut(), extra_capabilities.as_object())
    {
        caps.extend(extra.clone());
    }
    let root = path.parent().expect("a parent").to_path_buf();
    let handle = rt.block_on({
        let root = root.clone();
        async move {
            let (actor_side, mock_side) = tokio::io::duplex(64 * 1024);
            let (actor_read, actor_write) = tokio::io::split(actor_side);
            let (mock_read, mock_write) = tokio::io::split(mock_side);
            tokio::spawn(async move {
                let mut reader = LspReader::new(mock_read);
                let mut writer = LspWriter::new(mock_write);
                while let Ok(Some(message)) = reader.read_message().await {
                    let req = match message {
                        Message::Request(req) => req,
                        Message::Notification(n) => {
                            server_log
                                .lock()
                                .expect("log")
                                .push((n.method.clone(), n.params.clone().unwrap_or_default()));
                            continue;
                        }
                        _ => continue,
                    };
                    server_log
                        .lock()
                        .expect("log")
                        .push((req.method.clone(), req.params.clone().unwrap_or_default()));
                    let result = match req.method.as_str() {
                        "initialize" => Ok(serde_json::json!({
                            "capabilities": capabilities,
                            "serverInfo": { "name": "conformance-mock" }
                        })),
                        method => {
                            let (result, delay) =
                                serve(method, &req.params.clone().unwrap_or_default());
                            tokio::time::sleep(delay).await;
                            result
                        }
                    };
                    let reply = Message::Response(match result {
                        Ok(result) => Response::ok(req.id.clone(), result),
                        Err(MockLspError(code)) => Response::err(
                            req.id.clone(),
                            lattice_protocol::jsonrpc::ResponseError {
                                code,
                                message: "refused by the mock server".to_string(),
                                data: None,
                            },
                        ),
                    });
                    if writer.write_message(&reply).await.is_err() {
                        return;
                    }
                }
            });
            lattice_lsp::spawn_with_io(
                lattice_lsp::ServerConfig::new(
                    "conformance-mock",
                    PathBuf::from("conformance-mock"),
                    "rust",
                ),
                root,
                LspReader::new(actor_read),
                LspWriter::new(actor_write),
                None,
                None,
                lattice_lsp::LspLogger::new(lattice_lsp::LogLevel::Warn, 64),
                None,
                None,
                None,
                None,
                None,
            )
            .await
            .expect("the mock server handshakes")
        }
    });

    let uri = lattice_lsp::actor::uri_from_path(path);
    // What the buffer holds, which is what the server is told is open: the
    // file need not exist on disk.
    let text = peer.editor().document.snapshot().buffer.as_string();
    rt.block_on(peer.editor().lsp.attach_handle(
        uri.clone(),
        root,
        "conformance-mock".into(),
        "rust".into(),
        text,
        handle,
    ))
    .expect("attach");
    let editor = peer.editor_mut();
    let buffer = editor.document_buffer_id;
    editor.buffer_uris.insert(buffer, uri);
    peer.republish();
    (rt, log)
}

/// LSP: a language server's items reach the popup.
pub fn ctrl_space_completes_from_a_language_server<P: PeerUnderTest>() {
    let dir = temp_dir("lsp");
    let path = dir.join("main.rs");
    std::fs::write(&path, "fn main() {}\n").expect("write");
    let mut peer = boot::<P>("\n");
    open(&mut peer, &path);
    let _server = attach_mock_lsp(&mut peer, &path, &["lsp_only_item"], Duration::ZERO);

    press(&mut peer, "Golsp<C-Space>");
    let id = lattice_completion::LSP_COMPLETION_SOURCE_ID;
    assert!(
        settle(&mut peer, |p| shows(p, "lsp_only_item", id)),
        "language server: {:?}",
        rendered(&peer)
    );
}

/// A file with a language server, for the round scenarios: nothing in it
/// matches `qz`, so the popup's rows can only come from the server.
fn open_with_slow_server<P: PeerUnderTest>(
    tag: &str,
    items: &[&str],
) -> (P, tokio::runtime::Runtime) {
    let dir = temp_dir(tag);
    let path = dir.join("main.rs");
    std::fs::write(&path, "fn main() {}\n").expect("write");
    let mut peer = boot::<P>("\n");
    open(&mut peer, &path);
    let server = attach_mock_lsp(&mut peer, &path, items, Duration::from_millis(300));
    (peer, server)
}

/// IC.2: a slow source's rows land after a fast one answered empty.
///
/// The round used to end at the FIRST answer. An empty source answering at
/// once — org's carrier does, in every non-org buffer — left an empty popup
/// that the drain closed, and the language server's rows were then dropped.
pub fn a_slow_source_lands_after_an_empty_one_answered<P: PeerUnderTest>() {
    let (mut peer, _server) = open_with_slow_server::<P>("slow-after-empty", &["qz_lsp_item"]);
    activate(
        &mut peer,
        ListSourceMode(Arc::new(ListSource {
            id: "gen:conformance-list",
            items: Vec::new(),
            priority: 100,
            rows_name: Some("gen:conformance-list"),
        })),
    );

    press(&mut peer, "Goqz<C-Space>");
    let lsp = lattice_completion::LSP_COMPLETION_SOURCE_ID;
    assert!(
        settle(&mut peer, |p| shows(p, "qz_lsp_item", lsp)),
        "the server's rows were dropped: {:?}",
        rendered(&peer)
    );
}

/// IC.2: typing while a source is still answering keeps its rows.
///
/// The after-typing refresh closed an empty popup whether or not a source
/// was pending, so typing during a slow server's reply lost the reply.
pub fn typing_while_a_source_answers_keeps_its_rows<P: PeerUnderTest>() {
    let (mut peer, _server) = open_with_slow_server::<P>("typing-while-pending", &["qzx_lsp_item"]);

    press(&mut peer, "Goqz<C-Space>x");
    let lsp = lattice_completion::LSP_COMPLETION_SOURCE_ID;
    assert!(
        settle(&mut peer, |p| shows(p, "qzx_lsp_item", lsp)),
        "the server's rows were dropped: {:?}",
        rendered(&peer)
    );
}

/// IC.2: when every source answers empty, the popup closes and says so —
/// as it does when nothing was pending at open. It used to vanish without
/// a word.
pub fn an_empty_round_says_no_completions<P: PeerUnderTest>() {
    let mut peer = boot::<P>("\n");
    activate(
        &mut peer,
        ListSourceMode(Arc::new(ListSource {
            id: "gen:conformance-list",
            items: Vec::new(),
            priority: 100,
            rows_name: Some("gen:conformance-list"),
        })),
    );

    press(&mut peer, "iqz<C-Space>");
    assert!(
        settle(&mut peer, |p| p.editor().insert_completion.is_none()),
        "the popup closes once every source answered empty"
    );
    let message = peer.editor().last_message.as_ref().map(|m| m.text.clone());
    assert_eq!(message.as_deref(), Some("no completions"));
}

/// IC.3: a source filter survives a late answer.
///
/// `<C-b>` narrows the popup to buffer words. The drain re-ranked without the
/// filter, so a server answering afterwards put its rows back under a footer
/// still reading "buffer-words".
pub fn a_source_filter_survives_a_late_answer<P: PeerUnderTest>() {
    let dir = temp_dir("filter-late");
    let path = dir.join("main.rs");
    std::fs::write(&path, "fn main() { let qzalpha = 1; }\n").expect("write");
    let mut peer = boot::<P>("\n");
    open(&mut peer, &path);
    let _server = attach_mock_lsp(
        &mut peer,
        &path,
        &["qz_lsp_item"],
        Duration::from_millis(300),
    );

    press(&mut peer, "Goqz<C-Space><C-b>");
    assert!(
        settle(&mut peer, |p| p
            .editor()
            .pending_insert_completion_async_remaining
            == 0),
        "the round finishes"
    );
    let words = lattice_completion::BufferWordsSource::ID;
    let rows = rendered(&peer);
    assert!(
        !rows.is_empty() && rows.iter().all(|(_, s)| s == words),
        "filtered to buffer words, the server's rows must stay out: {rows:?}"
    );
}

/// IC.3: every source keeps its priority, at open, when a late answer lands,
/// and after typing.
///
/// Three copies of the ranking knew different priorities: open knew five
/// builtins, the drain and the after-typing refresh knew three, and none
/// read a source's own declared priority — so a plugin source ranked 0, and
/// tree-sitter dropped to 0 once anything landed or anyone typed.
pub fn every_source_keeps_its_priority<P: PeerUnderTest>() {
    let dir = temp_dir("priorities");
    let path = dir.join("main.rs");
    std::fs::write(&path, "fn qzts_def() {}\n").expect("write");
    let mut peer = boot::<P>("\n");
    open(&mut peer, &path);
    // Just the two sources under test, so both rows are visible: buffer
    // words would otherwise take `qzts_def`'s row.
    peer.editor_mut().per_language_completion.insert(
        "rust".to_string(),
        lattice_completion::PerLanguageOverrides {
            sources: Some(vec![
                lattice_completion::SourceId::new(lattice_completion::TREE_SITTER_SYMBOL_SOURCE_ID),
                lattice_completion::SourceId::new("gen:conformance-list"),
            ]),
            ..Default::default()
        },
    );
    // Declares 100, above tree-sitter's 80; and sorts after it by text, so
    // a tie would put it second.
    activate(
        &mut peer,
        ListSourceMode(Arc::new(ListSource {
            id: "gen:conformance-list",
            items: vec!["qzzz_list"],
            priority: 100,
            rows_name: Some("gen:conformance-list"),
        })),
    );
    let order = |p: &P| rendered(p).into_iter().map(|(t, _)| t).collect::<Vec<_>>();
    let expected = vec!["qzzz_list".to_string(), "qzts_def".to_string()];

    press(&mut peer, "Goq<C-Space>");
    assert!(
        settle(&mut peer, |p| shows(p, "qzzz_list", "gen:conformance-list")),
        "precondition: the source answered: {:?}",
        rendered(&peer)
    );
    assert_eq!(order(&peer), expected, "after the answer landed");

    // Both rows still match `qz`, so this is the after-typing refresh
    // re-ranking the same two.
    press(&mut peer, "z");
    assert_eq!(order(&peer), expected, "after typing");
}

/// IC.4: a background source's rows carry the source's own id, whatever the
/// source wrote on them.
///
/// The drain replaces a source's rows by that id. Rows left unnamed — the
/// WIT does not require a name — were never replaced and piled up a copy per
/// round; rows naming another source would have replaced THAT source's.
pub fn a_background_sources_rows_carry_its_own_id<P: PeerUnderTest>() {
    let mut peer = boot::<P>("\n");
    activate(
        &mut peer,
        ListSourceMode(Arc::new(ListSource {
            id: "gen:conformance-list",
            items: vec!["qz_unnamed", "qz_spoofed"],
            priority: 100,
            rows_name: None,
        })),
    );
    activate(
        &mut peer,
        SecondListSourceMode(Arc::new(ListSource {
            id: "gen:conformance-second",
            items: vec!["qz_claims_lsp"],
            priority: 100,
            rows_name: Some(lattice_completion::LSP_COMPLETION_SOURCE_ID),
        })),
    );

    press(&mut peer, "iqz<C-Space>");
    assert!(
        settle(&mut peer, |p| rendered(p).len() == 3),
        "precondition: three rows: {:?}",
        rendered(&peer)
    );
    let mut rows = rendered(&peer);
    rows.sort();
    assert_eq!(
        rows,
        vec![
            (
                "qz_claims_lsp".to_string(),
                "gen:conformance-second".to_string()
            ),
            ("qz_spoofed".to_string(), "gen:conformance-list".to_string()),
            ("qz_unnamed".to_string(), "gen:conformance-list".to_string()),
        ]
    );
}

/// A second carrier, so one scenario can run two background sources.
struct SecondListSourceMode(Arc<ListSource>);

impl lattice_mode::Mode for SecondListSourceMode {
    type Guard = ();
    fn id(&self) -> lattice_mode::ModeId {
        lattice_mode::ModeId::new("conformance-second-list-source-mode")
    }
    fn kind(&self) -> lattice_mode::ModeKind {
        lattice_mode::ModeKind::Minor
    }
    fn completion_sources(&self) -> Vec<lattice_completion::CompletionSourceContribution> {
        ListSourceMode(self.0.clone()).completion_sources()
    }
    fn on_activate(
        &self,
        _ctx: lattice_mode::ModeContext,
    ) -> lattice_mode::LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// A plugin's completion carrier as the loader registers one: universal,
/// and registered — not activated — once the plugin has loaded.
struct LateCarrierMode(Arc<ListSource>);

impl lattice_mode::Mode for LateCarrierMode {
    type Guard = ();
    fn id(&self) -> lattice_mode::ModeId {
        lattice_mode::ModeId::new("conformance-late-carrier-mode")
    }
    fn kind(&self) -> lattice_mode::ModeKind {
        lattice_mode::ModeKind::Minor
    }
    fn activation_policy(&self) -> lattice_mode::ActivationPolicy {
        lattice_mode::ActivationPolicy::Universal
    }
    fn completion_sources(&self) -> Vec<lattice_completion::CompletionSourceContribution> {
        ListSourceMode(self.0.clone()).completion_sources()
    }
    fn on_activate(
        &self,
        _ctx: lattice_mode::ModeContext,
    ) -> lattice_mode::LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// IC.4: a source registered after the buffer opened still completes there.
///
/// Policy minors activated on `MajorEntered` only, so a plugin that finished
/// loading after a file was open — argv's files always are — never reached
/// it: its completion source was simply absent from that buffer.
pub fn a_source_registered_after_the_buffer_opened_completes_there<P: PeerUnderTest>() {
    let mut peer = boot::<P>("\n");
    {
        let editor = peer.editor_mut();
        let mut registry = (**editor.mode_registry.load()).clone();
        registry
            .register(LateCarrierMode(Arc::new(ListSource {
                id: "gen:conformance-late",
                items: vec!["qz_late_item"],
                priority: 100,
                rows_name: Some("gen:conformance-late"),
            })))
            .expect("register the carrier");
        editor.mode_registry.store(Arc::new(registry));
    }
    // A tick, as the plugin's load wakes the editor.
    let _ = peer.editor_mut().run_tick_pending();
    peer.republish();

    press(&mut peer, "iqz<C-Space>");
    assert!(
        settle(&mut peer, |p| shows(
            p,
            "qz_late_item",
            "gen:conformance-late"
        )),
        "the late source never reached the open buffer: {:?}",
        rendered(&peer)
    );
}

/// IC.5: a `.txt` file completes from its plain-text sources only —
/// snippets and buffer words, as `per_language_defaults` says for `text`.
///
/// The defaults are keyed `text` and a `.txt` file's language came back as
/// `txt`, so they never applied: every source contributed, a plugin's
/// included.
pub fn a_text_file_completes_from_its_plain_text_sources<P: PeerUnderTest>() {
    let dir = temp_dir("plain-text");
    let path = dir.join("notes.txt");
    std::fs::write(&path, "alphabet\n").expect("write");
    let mut peer = boot::<P>("\n");
    // No syntax tree to wait for: plain text has no grammar.
    press(&mut peer, &format!(":e {}<CR>", path.display()));
    activate(
        &mut peer,
        ListSourceMode(Arc::new(ListSource {
            id: "gen:conformance-list",
            items: vec!["alpha_list"],
            priority: 100,
            rows_name: Some("gen:conformance-list"),
        })),
    );

    press(&mut peer, "Goalp<C-Space>");
    assert!(
        settle(&mut peer, |p| p
            .editor()
            .pending_insert_completion_async_remaining
            == 0),
        "the round finishes"
    );
    let rows = rendered(&peer);
    assert!(
        rows.iter().any(|(t, _)| t == "alphabet"),
        "buffer words complete: {rows:?}"
    );
    assert!(
        !rows.iter().any(|(_, s)| s == "gen:conformance-list"),
        "a source outside the plain-text set stays out: {rows:?}"
    );
}

// ── IC.6: automatic opening, opt-in (insert-completion.md §4.2) ─────────────

fn popup_open<P: PeerUnderTest>(peer: &P) -> bool {
    peer.editor().insert_completion.is_some()
}

fn line<P: PeerUnderTest>(peer: &P, n: usize) -> String {
    super::text(peer)
        .lines()
        .nth(n)
        .unwrap_or_default()
        .to_string()
}

/// IC.6: completion opens only when asked, out of the box.
pub fn typing_does_not_open_completion_by_default<P: PeerUnderTest>() {
    let mut peer = boot::<P>("alphabet\n");
    press(&mut peer, "Goalph");
    assert!(!popup_open(&peer), "manual is the default");
}

/// IC.6: with `completion.auto_trigger` on, the popup opens once the word
/// reaches `completion.min_chars` (2) — and the typed character is in the
/// buffer first.
pub fn auto_trigger_opens_once_the_word_is_long_enough<P: PeerUnderTest>() {
    let mut peer = boot::<P>("alphabet\n");
    press(&mut peer, ":set completion.auto_trigger<CR>");

    press(&mut peer, "Goa");
    assert!(!popup_open(&peer), "one character is below the threshold");
    press(&mut peer, "l");
    assert_eq!(line(&peer, 1), "al", "the typed characters landed");
    assert!(
        shows(&peer, "alphabet", lattice_completion::BufferWordsSource::ID),
        "two characters open it: {:?}",
        rendered(&peer)
    );
}

/// A background source that declares a trigger character.
#[derive(Debug)]
struct TriggerSource;

impl lattice_completion::AsyncCompletionSource for TriggerSource {
    fn produce_async(
        &self,
        _ctx: lattice_completion::InsertContextSnapshot,
        sink: Arc<dyn lattice_completion::CandidateSink>,
        _token: lattice_protocol::CancellationToken,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async move {
            sink.push(lattice_completion::RawCandidate::plain(
                "after_dot".to_string(),
                lattice_completion::CandidateKind::Plain,
            ));
        })
    }
}

struct TriggerSourceMode;

impl lattice_mode::Mode for TriggerSourceMode {
    type Guard = ();
    fn id(&self) -> lattice_mode::ModeId {
        lattice_mode::ModeId::new("conformance-trigger-source-mode")
    }
    fn kind(&self) -> lattice_mode::ModeKind {
        lattice_mode::ModeKind::Minor
    }
    fn completion_sources(&self) -> Vec<lattice_completion::CompletionSourceContribution> {
        vec![lattice_completion::CompletionSourceContribution {
            accepts_non_word_query: false,
            id: lattice_completion::SourceId::new("gen:conformance-trigger"),
            default_priority: 100,
            auto_trigger: true,
            trigger_chars: vec!['.'],
            popup_filter_chord: None,
            kind: lattice_completion::CompletionSourceKind::Async(Arc::new(TriggerSource)),
        }]
    }
    fn on_activate(
        &self,
        _ctx: lattice_mode::ModeContext,
    ) -> lattice_mode::LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// IC.6: a trigger character opens the popup with the sources that
/// declared it — not every buffer word, which an empty query would list.
pub fn a_trigger_character_opens_the_sources_that_declared_it<P: PeerUnderTest>() {
    let mut peer = boot::<P>("alphabet\n");
    activate(&mut peer, TriggerSourceMode);
    press(&mut peer, ":set completion.auto_trigger<CR>");

    press(&mut peer, "Gox.");
    assert_eq!(line(&peer, 1), "x.", "the trigger character landed");
    assert!(
        settle(&mut peer, |p| shows(
            p,
            "after_dot",
            "gen:conformance-trigger"
        )),
        "the declaring source answers: {:?}",
        rendered(&peer)
    );
    assert!(
        !rendered(&peer)
            .iter()
            .any(|(_, s)| s == lattice_completion::BufferWordsSource::ID),
        "buffer words did not declare `.`: {:?}",
        rendered(&peer)
    );
}

/// IC.6: a language can turn automatic opening on by itself — the global
/// option stays off, and other buffers stay manual.
pub fn a_language_can_turn_auto_trigger_on_alone<P: PeerUnderTest>() {
    let dir = temp_dir("auto-per-language");
    let path = dir.join("main.rs");
    std::fs::write(&path, "fn compute_total() {}\n").expect("write");
    let mut peer = boot::<P>("compute\n");
    peer.editor_mut().per_language_completion.insert(
        "rust".to_string(),
        lattice_completion::PerLanguageOverrides {
            auto_trigger: Some(true),
            ..Default::default()
        },
    );

    press(&mut peer, "Goco");
    assert!(!popup_open(&peer), "a buffer with no language stays manual");
    press(&mut peer, "<Esc>");

    open(&mut peer, &path);
    press(&mut peer, "Goco");
    assert!(
        popup_open(&peer),
        "Rust, which turned it on, opens automatically"
    );
}

// ── IC.7: which sources a buffer has ────────────────────────────────────────

/// IC.7: `:describe-buffer` lists the buffer's completion sources — each
/// with its priority — and says when one is off for the buffer's language.
pub fn describe_buffer_lists_the_completion_sources<P: PeerUnderTest>() {
    let dir = temp_dir("describe-sources");
    let path = dir.join("notes.md");
    std::fs::write(&path, "# notes\n").expect("write");
    let mut peer = boot::<P>("\n");
    open(&mut peer, &path);

    let text = peer
        .editor()
        .build_describe_buffer_content()
        .buffer
        .content
        .as_string();
    let section = text
        .split("## Completion sources")
        .nth(1)
        .unwrap_or_else(|| panic!("no completion section:\n{text}"));
    assert!(
        section.contains("Opens: on `<C-Space>`"),
        "manual by default:\n{section}"
    );
    assert!(
        section.contains("- buffer-words — `gen:buffer-words`, priority 100"),
        "buffer words with its priority:\n{section}"
    );
    assert!(
        section.contains("- path — `gen:path`, priority 90 — off for `markdown`"),
        "Markdown narrows its sources to snippets and buffer words:\n{section}"
    );
}
