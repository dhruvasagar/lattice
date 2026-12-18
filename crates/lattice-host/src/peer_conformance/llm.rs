//! The llm layer, through each peer's real key path: a chat reply, an
//! answer written into the buffer, and a tool question answered in its
//! popup.
//!
//! The llm tests in the TUI drive its `App`; none ran in the GUI peer, whose
//! dispatch entry and idle wake are its own. Each of these needs a reply to
//! land with no key pressed, which is exactly what a peer gets wrong when it
//! skips a tail step or the off-keystroke drain.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use lattice_ai::llm::chat::LlmChatsHandle;
use lattice_ai::llm::config::LlmConfig;
use serde_json::{Value, json};

use super::completion::{settle, settle_woken, temp_dir};
use super::{PeerUnderTest, boot, press, text};

/// Every request body the mock model received, in order.
type Log = Arc<Mutex<Vec<Value>>>;

fn body_of(s: &mut std::net::TcpStream) -> Option<Value> {
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 65536];
    loop {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        let head = String::from_utf8_lossy(&buf).to_string();
        if let Some(end) = head.find("\r\n\r\n") {
            let len = head[..end]
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                })
                .unwrap_or(0);
            if buf.len() >= end + 4 + len {
                return serde_json::from_slice(&buf[end + 4..end + 4 + len]).ok();
            }
        }
    }
}

fn sse(events: &[Value]) -> String {
    let mut out = String::from(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
    );
    for e in events {
        out.push_str(&format!("data: {e}\n\n"));
    }
    out.push_str("data: [DONE]\n\n");
    out
}

/// An OpenAI-compatible model on 127.0.0.1. Its first reply makes `calls`
/// (lattice tool name, arguments) when there are any; every other reply
/// says "done".
fn serve(calls: Vec<(&'static str, Value)>) -> (std::net::SocketAddr, Log) {
    serve_saying(calls, "done")
}

/// [`serve`], with `said` for "done". An empty one ends without a word.
fn serve_saying(
    calls: Vec<(&'static str, Value)>,
    said: &'static str,
) -> (std::net::SocketAddr, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let log: Log = Arc::default();
    let seen = log.clone();
    let calls: Vec<Value> = calls
        .into_iter()
        .enumerate()
        .map(|(i, (name, args))| {
            json!({"index": i, "id": format!("call_{i}"), "type": "function",
                   "function": {"name": format!("lattice__{name}"), "arguments": args.to_string()}})
        })
        .collect();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { continue };
            let (seen, calls) = (seen.clone(), calls.clone());
            std::thread::spawn(move || {
                let n = {
                    let mut g = seen.lock().unwrap();
                    g.push(body_of(&mut s).unwrap_or_default());
                    g.len()
                };
                let reply = if n == 1 && !calls.is_empty() {
                    sse(&[
                        json!({"choices":[{"index":0,"delta":{"tool_calls":calls}}]}),
                        json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}),
                    ])
                } else {
                    sse(&[
                        json!({"choices":[{"index":0,"delta":{"content":said}}]}),
                        json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
                    ])
                };
                let _ = s.write_all(reply.as_bytes());
            });
        }
    });
    (addr, log)
}

fn chats<P: PeerUnderTest>(peer: &P) -> LlmChatsHandle {
    (*peer
        .editor()
        .services
        .get::<LlmChatsHandle>()
        .expect("the llm chats"))
    .clone()
}

/// A running peer's ambient runtime: the chat mode activates, and requests
/// run, on tasks spawned there. Entered for as long as this is held.
pub(super) struct Runtime {
    _guard: tokio::runtime::EnterGuard<'static>,
}

pub(super) fn runtime() -> Runtime {
    // Leaked: one small runtime per scenario, alive for the test process,
    // so the guard can borrow it for `'static`.
    let rt: &'static tokio::runtime::Runtime = Box::leak(Box::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime"),
    ));
    Runtime { _guard: rt.enter() }
}

/// A peer over `text` whose model is the mock, with `tools` enabled.
fn with_model<P: PeerUnderTest>(
    text: &str,
    calls: Vec<(&'static str, Value)>,
    tools: &str,
) -> (P, Log, Runtime) {
    let rt = runtime();
    let (addr, log) = serve(calls);
    let peer = boot::<P>(text);
    use_model(&peer, addr, tools);
    (peer, log, rt)
}

fn use_model<P: PeerUnderTest>(peer: &P, addr: std::net::SocketAddr, tools: &str) {
    let toml = format!(
        "[llm]\ntools = \"{tools}\"\n[llm.providers.mock]\nkind = \"openai-compatible\"\nbase_url = \"http://{addr}/v1\"\nmodel = \"mock-model\"\n"
    );
    chats(peer).set_config(LlmConfig::from_table(
        &toml.parse::<toml::Table>().expect("toml"),
    ));
}

fn buffer_text<P: PeerUnderTest>(peer: &P, id: lattice_core::BufferId) -> String {
    peer.editor()
        .buffers
        .document_handle(id)
        .map(|d| d.snapshot().buffer.as_string())
        .unwrap_or_default()
}

/// `:llm`, and wait for the chat to be the active buffer with its session.
fn open_chat<P: PeerUnderTest>(peer: &mut P) -> lattice_core::BufferId {
    press(peer, ":llm<CR>");
    let opened = settle(peer, |p| {
        let id = p.editor().active_pane_buffer_id();
        chats(p).for_buffer(id).is_some()
    });
    let id = peer.editor().active_pane_buffer_id();
    assert!(
        opened,
        "no chat is active: {:?} ({})",
        peer.editor().buffers.name_of(id),
        peer.editor()
            .last_message
            .as_ref()
            .map(|m| m.text.clone())
            .unwrap_or_default()
    );
    id
}

/// `:llm`, a prompt typed and sent with `<CR>`: the reply streams into the
/// transcript with no further key, through the peer's off-keystroke wake.
pub fn a_chat_reply_lands_without_a_keypress<P: PeerUnderTest>() {
    let (mut peer, log, _rt) = with_model::<P>("scratch\n", Vec::new(), "");
    let chat = open_chat(&mut peer);

    press(&mut peer, "isay hi<CR>");
    assert!(
        settle(&mut peer, |p| buffer_text(p, chat).contains("done")),
        "the reply never showed: {:?}",
        buffer_text(&peer, chat)
    );
    let sent = log.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "one request");
    assert!(
        sent[0].to_string().contains("say hi"),
        "the prompt was sent"
    );
}

/// `<leader>aaj`, a question with `destination=below`: the answer is
/// written under the two lines it was asked about.
pub fn an_ask_writes_its_answer_below<P: PeerUnderTest>() {
    let (mut peer, _log, _rt) =
        with_model::<P>("alpha beta\ngamma delta\nepsilon zeta\n", Vec::new(), "");
    chords_bound(&mut peer);
    press(&mut peer, "<Space>aaj");
    press(&mut peer, "destination=below explain<CR>");
    assert!(
        settle(&mut peer, |p| text(p).contains("done")),
        "the answer never showed: {:?}",
        text(&peer)
    );
    assert_eq!(text(&peer), "alpha beta\ngamma delta\ndone\nepsilon zeta\n");
}

/// Bind the llm chords before the first key. The GUI peer's constructor
/// leaves `llm-mode`'s activation to the actor's first `async_landed` wake,
/// which `settle` is.
fn chords_bound<P: PeerUnderTest>(peer: &mut P) {
    let keys = (*peer
        .editor()
        .services
        .get::<lattice_ai::llm::modes::llm_mode::LlmKeysHandle>()
        .expect("the llm keys"))
    .clone();
    assert!(
        settle(peer, |_| keys.bound().is_some()),
        "the llm chords were never bound"
    );
}

/// `<leader>arj`, an instruction, then `:diff-accept`: the model's answer
/// replaces the two lines, and focus is back in the source. The review opens
/// on its own once the answer lands, through the peer's off-keystroke wake.
pub fn an_accepted_rewrite_replaces_its_span<P: PeerUnderTest>() {
    let (mut peer, _log, _rt) =
        with_model::<P>("alpha beta\ngamma delta\nepsilon zeta\n", Vec::new(), "");
    chords_bound(&mut peer);
    let source = peer.editor().active_pane_buffer_id();
    press(&mut peer, "<Space>arj");
    press(&mut peer, "shorten it<CR>");
    assert!(
        settle(&mut peer, |p| p
            .editor()
            .programmatic_diff_accept_paths
            .len()
            == 1),
        "the review never opened: {:?}",
        peer.editor().last_message.as_ref().map(|m| m.text.clone())
    );
    press(&mut peer, ":diff-accept<CR>");
    assert!(
        settle(&mut peer, |p| buffer_text(p, source).starts_with("done")),
        "not applied: {:?}",
        buffer_text(&peer, source)
    );
    assert_eq!(buffer_text(&peer, source), "done\nepsilon zeta\n");
    assert_eq!(
        peer.editor().active_pane_buffer_id(),
        source,
        "back in the source"
    );
}

/// `j<leader>as`: the buffer up to the cursor's line is sent as the
/// question, with nothing typed first.
pub fn send_sends_the_buffer_up_to_the_cursor<P: PeerUnderTest>() {
    let (mut peer, log, _rt) = with_model::<P>("first\nsecond\nthird\n", Vec::new(), "");
    chords_bound(&mut peer);
    press(&mut peer, "j<Space>as");
    assert!(
        settle(&mut peer, |_| log.lock().unwrap().len() == 1),
        "nothing was sent: {:?}",
        peer.editor().last_message.as_ref().map(|m| m.text.clone())
    );
    let sent = log.lock().unwrap()[0].to_string();
    assert!(sent.contains("first\\nsecond"), "{sent}");
    assert!(!sent.contains("third"), "below the cursor stays: {sent}");
}

/// A command the model wants to run asks first: the question opens in its
/// popup on its own, and picking "allow once" with the cursor and `<CR>`
/// runs it and sends the model its output.
pub fn a_tool_question_is_answered_in_its_popup<P: PeerUnderTest>() {
    let dir = temp_dir("llm-exec");
    let (mut peer, log, _rt) = with_model::<P>(
        "scratch\n",
        vec![("run_command", json!({"command": "echo peer-ok"}))],
        "lattice.exec",
    );
    chats(&peer).set_project_root(dir.clone());
    open_chat(&mut peer);
    press(&mut peer, "irun it<CR>");

    let popup = |p: &P| {
        p.editor()
            .popup_buffer
            .map(|b| buffer_text(p, b))
            .unwrap_or_default()
    };
    assert!(
        settle(&mut peer, |p| popup(p).contains("Allow")),
        "the question never opened: {:?}",
        popup(&peer)
    );
    assert!(popup(&peer).contains("$ echo peer-ok"), "{}", popup(&peer));

    // The first option is "allow once".
    press(&mut peer, "jj<CR>");
    assert!(
        settle(&mut peer, |_| log.lock().unwrap().len() >= 2),
        "the result was never sent: {:?}",
        popup(&peer)
    );
    let second = log.lock().unwrap()[1].to_string();
    assert!(
        second.contains("peer-ok"),
        "the model got the output: {second}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A peer over `text` whose model completes with `said`, its llm keys bound.
fn completing<P: PeerUnderTest>(text: &str, said: &'static str) -> (P, Log, Runtime) {
    let rt = runtime();
    let (addr, log) = serve_saying(Vec::new(), said);
    let mut peer = boot::<P>(text);
    use_model(&peer, addr, "");
    chords_bound(&mut peer);
    (peer, log, rt)
}

/// The echo area's text.
fn said<P: PeerUnderTest>(peer: &P) -> String {
    let message = peer.editor().last_message.as_ref();
    message.map(|m| m.text.clone()).unwrap_or_default()
}

fn ghost<P: PeerUnderTest>(peer: &P) -> Option<String> {
    let rs = peer.editor().render_state.load_full();
    rs.completion.ghost.as_ref().map(|g| g.first.to_string())
}

/// `<C-x><C-a>` in Insert: the model's answer shows at the cursor with no
/// key pressed, and `<Tab>` puts it in the buffer.
pub fn a_completion_shows_as_ghost_text_and_tab_takes_it<P: PeerUnderTest>() {
    let (mut peer, log, _rt) =
        completing::<P>("let xs = [1, 2];\nlet total = ;\n", "```\nxs.sum();\n```");
    press(&mut peer, "jf;i<C-x><C-a>");
    assert!(
        settle_woken(&mut peer, |p| ghost(p).is_some()),
        "the suggestion never showed: {}",
        said(&peer)
    );
    assert_eq!(
        ghost(&peer).as_deref(),
        Some("xs.sum()"),
        "no fence, and not the `;` that is there"
    );
    assert_eq!(text(&peer), "let xs = [1, 2];\nlet total = ;\n");

    press(&mut peer, "<Tab>");
    assert_eq!(text(&peer), "let xs = [1, 2];\nlet total = xs.sum();\n");

    let sent = log.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "one request");
    let sent = sent[0].to_string();
    assert!(
        sent.contains("let total = <|cursor|>;"),
        "the cursor is marked: {sent}"
    );
    assert!(!sent.contains("\"tools\""), "no tools are offered: {sent}");
}

/// `:llm-complete` from Normal starts Insert after the cursor, as `a` does.
pub fn llm_complete_from_normal_starts_insert<P: PeerUnderTest>() {
    let (mut peer, _log, _rt) = completing::<P>("total\n", " + 1");
    press(&mut peer, "$:llm-complete<CR>");
    assert!(
        settle_woken(&mut peer, |p| ghost(p).is_some()),
        "the suggestion never showed"
    );
    let editor = peer.editor();
    assert_eq!(editor.modal, lattice_grammar::ModalState::Insert);
    assert_eq!(editor.cursor.byte, 5);
    press(&mut peer, "<C-y>");
    assert_eq!(text(&peer), "total + 1\n");
}

/// Typing on cancels the request, and its answer never shows.
pub fn typing_on_cancels_a_completion<P: PeerUnderTest>() {
    let (mut peer, _log, _rt) = completing::<P>("total\n", " + 1");
    press(&mut peer, "A<C-x><C-a>x");
    let requests = chats(&peer).requests().clone();
    assert!(
        settle(&mut peer, |_| requests
            .snapshot()
            .iter()
            .all(|r| r.state.is_terminal())),
        "nothing is left running"
    );
    assert_eq!(ghost(&peer), None);
    assert_eq!(text(&peer), "totalx\n");
}

/// An answer with nothing in it says so, rather than leave the user waiting.
pub fn an_empty_completion_says_so<P: PeerUnderTest>() {
    let (mut peer, _log, _rt) = completing::<P>("total\n", "");
    press(&mut peer, "A<C-x><C-a>");
    assert!(
        settle_woken(&mut peer, |p| said(p).contains("no suggestion")),
        "nothing was said"
    );
    assert_eq!(ghost(&peer), None);
}

/// A provider with a `fim_url` gets the text either side of the cursor as
/// `prompt` and `suffix`, with no messages and no instructions.
pub fn a_fim_provider_gets_the_text_either_side<P: PeerUnderTest>() {
    let _rt = runtime();
    let (addr, log) = serve_saying(Vec::new(), "xs.sum()");
    let mut peer = boot::<P>("let total = ;\n");
    let toml = format!(
        "[llm.providers.mock]\nkind = \"openai-compatible\"\nbase_url = \"http://{addr}/v1\"\nfim_url = \"http://{addr}/v1/fim/completions\"\nmodel = \"mock-model\"\n"
    );
    chats(&peer).set_config(LlmConfig::from_table(
        &toml.parse::<toml::Table>().expect("toml"),
    ));
    chords_bound(&mut peer);
    press(&mut peer, "f;i<C-x><C-a>");
    assert!(
        settle_woken(&mut peer, |p| ghost(p).is_some()),
        "the suggestion never showed: {}",
        said(&peer)
    );
    assert_eq!(ghost(&peer).as_deref(), Some("xs.sum()"));
    let sent = log.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "one request");
    assert_eq!(sent[0]["prompt"], "let total = ");
    assert_eq!(sent[0]["suffix"], ";\n");
    assert!(sent[0].get("messages").is_none(), "{}", sent[0]);
}

/// A peer editing a scratch Rust file holding `text`, whose model completes
/// with `said`; `llm.complete.auto` on when `auto`, with a short pause.
fn typing_in_a_file<P: PeerUnderTest>(
    text: &str,
    said: &'static str,
    auto: bool,
) -> (P, Log, Runtime) {
    let (mut peer, log, rt) = completing::<P>("", said);
    let path = temp_dir("llm-auto").join("auto.rs");
    std::fs::write(&path, text).expect("write the file");
    press(&mut peer, &format!(":e {}<CR>", path.display()));
    let mut set = |option: &str| {
        peer.editor_mut().do_set(option);
        peer.republish();
    };
    set("llm.complete.delay=50");
    if auto {
        set("llm.complete.auto");
    }
    (peer, log, rt)
}

/// Let typing pause past `llm.complete.delay`, and run what is due then, as
/// the actor's timer would.
fn pause<P: PeerUnderTest>(peer: &mut P) {
    std::thread::sleep(std::time::Duration::from_millis(80));
    let _ = peer.editor_mut().fire_idle_gates();
    peer.republish();
}

/// What the model was sent, once anything sent has had time to arrive.
fn sent_after_a_while(log: &Log) -> usize {
    std::thread::sleep(std::time::Duration::from_millis(200));
    log.lock().unwrap().len()
}

/// With `llm.complete.auto` on, a pause in typing asks once, and the answer
/// shows with no key pressed.
pub fn auto_completion_asks_once_typing_pauses<P: PeerUnderTest>() {
    let (mut peer, log, _rt) = typing_in_a_file::<P>("let total = \n", "s.sum();", true);
    press(&mut peer, "Ax");
    assert!(log.lock().unwrap().is_empty(), "nothing before the pause");
    pause(&mut peer);
    assert!(
        settle_woken(&mut peer, |p| ghost(p).is_some()),
        "the suggestion never showed: {}",
        said(&peer)
    );
    assert_eq!(ghost(&peer).as_deref(), Some("s.sum();"));
    // Another pause with the suggestion showing asks nothing more.
    pause(&mut peer);
    assert_eq!(sent_after_a_while(&log), 1, "one request per pause");
    press(&mut peer, "<Tab>");
    assert_eq!(text(&peer), "let total = xs.sum();\n");
}

/// `llm.complete.auto` is off unless set: typing and pausing sends nothing.
pub fn auto_completion_is_off_by_default<P: PeerUnderTest>() {
    let (mut peer, log, _rt) = typing_in_a_file::<P>("let total = \n", "s.sum();", false);
    press(&mut peer, "Ax");
    pause(&mut peer);
    assert_eq!(sent_after_a_while(&log), 0);
    assert_eq!(ghost(&peer), None);
}

/// Text after the cursor other than closing brackets and quotes (and one
/// final `:`, `{`, `;` or `,`) means the line is being edited, not written: a
/// pause there asks nothing.
pub fn auto_completion_waits_for_room_after_the_cursor<P: PeerUnderTest>() {
    let (mut peer, log, _rt) = typing_in_a_file::<P>("total + 1\nf()\n", "y", true);
    press(&mut peer, "ix");
    pause(&mut peer);
    assert_eq!(sent_after_a_while(&log), 0, "text follows the cursor");

    press(&mut peer, "<Esc>j$ix");
    pause(&mut peer);
    assert!(
        settle_woken(&mut peer, |p| ghost(p).is_some()),
        "only `)` follows: {}",
        said(&peer)
    );
    assert_eq!(log.lock().unwrap().len(), 1);
}
