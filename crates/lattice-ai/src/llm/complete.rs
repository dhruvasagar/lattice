//! `:llm-complete`, and `<C-x><C-a>` in Insert: the model's suggestion for
//! the text at the cursor, shown as ghost text.
//!
//! Design: `docs/dev/architecture/inline-suggestion.md` §7.
//!
//! One exchange: the text around the cursor goes out, what comes back is
//! offered to `inline-suggestion-mode`'s slot, which draws it and owns the
//! keys that take it. Nothing enters the buffer until it is taken. The slot's
//! ticket ends with the next edit or cursor move, and the request is cancelled
//! with it.
//!
//! Only the current buffer's text is sent, at most `llm.complete.context_bytes`
//! of it, with the file's name and language: no chat, no context, no tools, no
//! system prompt of the user's. A provider with a `fim_url` gets the two halves
//! as a fill-in-the-middle request and nothing else; the others get one chat
//! message with the cursor marked. `llm.exclude` refuses the file. The request is
//! an ordinary one in the registry, so `:llm-requests`, `:llm-stop` and
//! `:llm-inspect` know it.

use std::sync::{Arc, Mutex};

use lattice_config::ConfigRegistry;
use lattice_core::{Buffer, BufferId};
use lattice_grammar::ModalState;
use lattice_grammar::command::LatencyClass;
use lattice_grammar::effect::{EchoLevel, Effect};
use lattice_grammar::registry::{ActionSpec, CommandRegistry, ExCommandSpec, SurfaceForm};
use lattice_mode::modes::inline_suggestion::{
    InlineSuggestion, InlineSuggestionsHandle, InlineTicket,
};
use lattice_mode::{ActionHandler, BufferStoreHandle, SubsystemBoot};
use lattice_protocol::position::{Position, Range};

use super::chat::LlmChatsHandle;
use super::config::{ChosenModel, resolve_key};
use super::operators::{echo, refusal};
use super::options::{
    DEFAULT_COMPLETE_CONTEXT, LlmCompleteAuto, LlmCompleteContextBytes, LlmCompleteDelay,
    LlmCompleteModel,
};
use super::rewrite::unwrap_fence;
use super::sink::LlmInlineHandle;
use super::{
    ApiKey, LlmRequest, Message, Params, Provider, RequestState, RequestTarget, Sink, SinkFlow,
    StopReason, StreamEvent,
};

/// `<C-x><C-a>` in Insert.
pub const ACTION_COMPLETE: &str = "action:llm-complete";

/// A suggestion is read before it is taken, so it is kept to what can be.
const MAX_TOKENS: u32 = 512;

/// Stands for the cursor in what is sent.
const CURSOR: &str = "<|cursor|>";

const SYSTEM: &str = "You complete text at the cursor in an editor. The user sends part of a file \
    with <|cursor|> where the cursor is. Reply with only the text to insert there, exactly as it \
    should appear, indentation included. Do not repeat anything that is already before or after \
    the cursor, do not explain, and do not use a code fence. Keep it short: the rest of the line, \
    or of the block being written. If nothing fits, reply with nothing.";

/// Asks for completions and offers the answers.
pub struct LlmComplete {
    chats: LlmChatsHandle,
    slot: InlineSuggestionsHandle,
    store: BufferStoreHandle,
    /// Carries an echo from the request's task to the editor, with a wake.
    notices: LlmInlineHandle,
    config: Option<Arc<ConfigRegistry>>,
    /// The last provider's key, so that a key command does not run for every
    /// completion. Dropped when a request fails, since it may be why.
    key: Mutex<Option<(String, ApiKey)>>,
}

pub type LlmCompleteHandle = Arc<LlmComplete>;

/// What is sent of the buffer: the text on either side of the cursor.
#[derive(Debug, PartialEq, Eq)]
struct Around {
    before: String,
    after: String,
}

impl Around {
    /// At most `budget` bytes of `text` around `at`: a quarter of it after
    /// the cursor, the rest before, and whatever one side does not need to
    /// the other. `None` when `at` is not in the text.
    fn of(text: &Buffer, at: Position, budget: usize) -> Option<Self> {
        let cursor = text.position_to_byte(at).ok()?;
        let len = text.byte_len() as usize;
        let after = (len - cursor).min((budget / 4).max(budget.saturating_sub(cursor)));
        let before = cursor.min(budget.saturating_sub(after));
        let slice = |from: usize, to: usize| {
            let range = Range::new(
                text.byte_to_position(from).ok()?,
                text.byte_to_position(to).ok()?,
            );
            text.slice(range).ok()
        };
        Some(Self {
            before: slice(cursor - before, cursor)?,
            after: slice(cursor, cursor + after)?,
        })
    }

    fn prompt(&self, name: &str, language: &str) -> String {
        let mut out = format!("File: {name}\n");
        if !language.is_empty() {
            out.push_str(&format!("Language: {language}\n"));
        }
        out.push_str(&format!("\n{}{CURSOR}{}", self.before, self.after));
        out
    }
}

/// The reply as text to insert between `around`'s two sides. Models fence
/// code, start the line over and write out the closing bracket that is
/// already there, however they are asked not to.
fn tidy(reply: &str, around: &Around) -> String {
    let reply = reply.replace("\r\n", "\n").replace(CURSOR, "");
    let mut text = unwrap_fence(&reply).trim_end();
    let line = around
        .before
        .rsplit_once('\n')
        .map_or(around.before.as_str(), |(_, line)| line);
    // Short enough to be a coincidence is left alone.
    if line.trim().len() >= 3
        && let Some(rest) = text.trim_start().strip_prefix(line.trim_start())
    {
        text = rest;
    }
    if line.ends_with(' ') {
        text = text.trim_start_matches(' ');
    }
    without_overlap(text, &around.after).trim_end().to_string()
}

/// `text` without the part at its end that `after` already begins with.
///
/// A closing bracket both end with may be two brackets: in `if x {\n}` before
/// a `}` the reply's own closes what it opened. So an overlap is kept when
/// `text` is balanced with it and would not be without it.
fn without_overlap<'a>(text: &'a str, after: &str) -> &'a str {
    let balanced = balance(text) == 0;
    text.char_indices()
        .filter(|(at, _)| after.starts_with(&text[*at..]))
        .map(|(at, _)| &text[..at])
        .find(|kept| !(balanced && balance(kept) != 0))
        .unwrap_or(text)
}

/// Opening brackets less closing ones.
fn balance(text: &str) -> i32 {
    text.chars()
        .map(|c| match c {
            '(' | '[' | '{' => 1,
            ')' | ']' | '}' => -1,
            _ => 0,
        })
        .sum()
}

/// Collects the reply and hands it over once it is complete. Dropped without
/// having done so when the request fails or is cancelled.
struct Collect {
    text: String,
    done: Option<tokio::sync::oneshot::Sender<(String, StopReason)>>,
}

impl Sink for Collect {
    fn event(&mut self, ev: StreamEvent) -> SinkFlow {
        match ev {
            StreamEvent::Text(t) => self.text.push_str(&t),
            StreamEvent::Done(reason) => {
                if let Some(done) = self.done.take() {
                    let _ = done.send((std::mem::take(&mut self.text), reason));
                }
            }
            _ => {}
        }
        SinkFlow::Continue
    }
}

impl LlmComplete {
    pub fn new(
        chats: LlmChatsHandle,
        slot: InlineSuggestionsHandle,
        store: BufferStoreHandle,
        notices: LlmInlineHandle,
        config: Option<Arc<ConfigRegistry>>,
    ) -> Self {
        Self {
            chats,
            slot,
            store,
            notices,
            config,
            key: Mutex::new(None),
        }
    }

    /// `llm.complete.model`, else the model the buffer's requests use.
    fn model(&self, buffer: BufferId) -> Result<ChosenModel, String> {
        let own = self
            .config
            .as_ref()
            .and_then(|c| c.get_typed::<LlmCompleteModel>())
            .map(|m| (*m).clone())
            .filter(|m| !m.trim().is_empty());
        let model = match own {
            Some(model) => Some(model),
            None => {
                let resolved = self.chats.resolve_for(buffer).map_err(|e| e.to_string())?;
                resolved.values.model
            }
        };
        self.chats.choose_model(model.as_deref())
    }

    fn context_bytes(&self) -> usize {
        self.config
            .as_ref()
            .and_then(|c| c.get_typed::<LlmCompleteContextBytes>())
            .map_or(DEFAULT_COMPLETE_CONTEXT, |v| *v)
            .max(0) as usize
    }

    /// Ask for a completion at `at` in `buffer`. Returns at once: the answer
    /// shows when it comes. `Err` says why nothing was sent.
    pub fn ask(self: &Arc<Self>, buffer: BufferId, at: Position) -> Result<(), Effect> {
        self.ask_with(buffer, at, false)
    }

    /// [`Self::ask`]; an `auto` request, which nobody asked for, says nothing
    /// when it fails or finds nothing and is labelled so in `:llm-requests`.
    fn ask_with(
        self: &Arc<Self>,
        buffer: BufferId,
        at: Position,
        auto: bool,
    ) -> Result<(), Effect> {
        if let Some(refused) = refusal(&self.chats, Some(&self.store), buffer) {
            return Err(refused);
        }
        let fail = |why: String| echo(EchoLevel::Error, format!("llm: {why}"));
        if self.chats.is_read_only(buffer) {
            return Err(fail("the buffer is read-only; nothing was sent".into()));
        }
        let text = self
            .store
            .handle_for(buffer)
            .map(|document| document.snapshot().buffer.clone())
            .ok_or_else(|| fail("no such buffer".into()))?;
        let chosen = self.model(buffer).map_err(fail)?;
        let around = Around::of(&text, at, self.context_bytes())
            .ok_or_else(|| fail("the cursor is outside the buffer".into()))?;
        if around.before.trim().is_empty() && around.after.trim().is_empty() {
            return Err(echo(
                EchoLevel::Info,
                "llm: nothing to complete from yet".to_string(),
            ));
        }
        let path = self.store.path_for(buffer);
        let name = path
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or_else(|| self.store.name_for(buffer))
            .unwrap_or_else(|| "untitled".into());
        let language = lattice_core::language::language_id_for_path(path.as_deref());
        let params = Params {
            max_tokens: Some(MAX_TOKENS),
            temperature: None,
        };
        // The provider's fill-in-the-middle endpoint when it has one: the
        // model was trained on the two halves, so it needs no instructions.
        let fim = chosen
            .provider
            .build_fim(around.before.clone(), around.after.clone());
        let request = match fim {
            Some(_) => LlmRequest {
                model: chosen.model.clone(),
                system: None,
                messages: Vec::new(),
                tools: Vec::new(),
                params,
            },
            None => LlmRequest {
                model: chosen.model.clone(),
                system: Some(SYSTEM.to_string()),
                messages: vec![Message::User(around.prompt(&name, &language))],
                tools: Vec::new(),
                params,
            },
        };
        let ticket = self.slot.begin(buffer, at, &text);
        let this = self.clone();
        self.chats.runtime().spawn(async move {
            let Some(outcome) = this.run(buffer, chosen, fim, request, &ticket, auto).await else {
                return;
            };
            let notice = match outcome {
                Ok((reply, stop)) => {
                    let text = tidy(&reply, &around);
                    if !text.is_empty() {
                        ticket.offer(InlineSuggestion::insert(text));
                        return;
                    }
                    let why = if stop == StopReason::MaxTokens {
                        "no suggestion: the model spent its reply on reasoning; \
                         set llm.complete.model to one that does not"
                    } else {
                        "no suggestion"
                    };
                    echo(EchoLevel::Info, format!("llm: {why}"))
                }
                Err(why) => echo(EchoLevel::Error, format!("llm: no suggestion: {why}")),
            };
            if auto {
                tracing::debug!(?notice, "llm: an automatic completion found nothing");
                return;
            }
            this.notices.send(vec![notice]);
        });
        Ok(())
    }

    /// Run `request`, through `fim` when the provider has one. `None` once
    /// the answer is no longer wanted.
    async fn run(
        &self,
        buffer: BufferId,
        chosen: ChosenModel,
        fim: Option<Arc<dyn Provider>>,
        request: LlmRequest,
        ticket: &InlineTicket,
        auto: bool,
    ) -> Option<Result<(String, StopReason), String>> {
        let provider = chosen.provider;
        let cached = self
            .key()
            .clone()
            .filter(|(name, _)| *name == provider.name)
            .map(|(_, key)| key);
        let key = match cached {
            Some(key) => key,
            None => match resolve_key(&provider).await {
                Ok(key) => {
                    *self.key() = Some((provider.name.clone(), key.clone()));
                    key
                }
                Err(why) => return Some(Err(why)),
            },
        };
        if ticket.cancel.is_cancelled() {
            return None;
        }
        let (done, answer) = tokio::sync::oneshot::channel();
        let requests = self.chats.requests();
        let id = requests.start_with_key(
            RequestTarget {
                buffer,
                label: if auto { "complete (auto)" } else { "complete" }.into(),
            },
            request,
            fim.unwrap_or_else(|| provider.build()),
            key,
            Box::new(Collect {
                text: String::new(),
                done: Some(done),
            }),
        );
        let answer = tokio::select! {
            answer = answer => answer,
            () = ticket.cancelled() => {
                requests.cancel(id);
                return None;
            }
        };
        if let Ok(answer) = answer {
            return Some(Ok(answer));
        }
        // The registry settles the request's state before it lets go of the
        // sink, so why it ended is there to read.
        let state = requests
            .snapshot()
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.state.clone());
        match state {
            Some(RequestState::Cancelled) => None,
            Some(RequestState::Failed(why)) => {
                *self.key() = None;
                Some(Err(why))
            }
            _ => Some(Err("the reply ended early".into())),
        }
    }

    fn key(&self) -> std::sync::MutexGuard<'_, Option<(String, ApiKey)>> {
        self.key.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// `llm.complete.delay`, while `llm.complete.auto` is on.
fn auto_delay(config: Option<&ConfigRegistry>) -> Option<std::time::Duration> {
    let config = config?;
    if !*config.get_typed::<LlmCompleteAuto>()? {
        return None;
    }
    let ms = config
        .get_typed::<LlmCompleteDelay>()
        .map_or(super::options::DEFAULT_COMPLETE_DELAY, |ms| *ms);
    Some(std::time::Duration::from_millis(ms.max(0) as u64))
}

/// Whether `rest`, the line after the cursor, leaves room for a completion:
/// closing brackets and quotes, as auto-pairs leave them, then at most one
/// `:`, `{`, `;` or `,` to end the line (`fn f(|) {`, `if (|):`). Any other
/// text means a line is being edited rather than written.
fn only_closers(rest: &str) -> bool {
    let tail = rest.trim().trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, ')' | ']' | '}' | '>' | '"' | '\'' | '`')
    });
    matches!(tail, "" | ":" | "{" | ";" | ",")
}

impl LlmComplete {
    /// The idle gate's body: typing paused. Asks once, if the slot has a spot
    /// and its file's line has room; a request that is refused or fails is
    /// only logged.
    fn ask_after_pause(self: &Arc<Self>) {
        if auto_delay(self.config.as_deref()).is_none() {
            return;
        }
        let Some((buffer, at)) = self.slot.idle_spot() else {
            return;
        };
        // A file: not the command line, a chat's prompt or a scratch buffer,
        // whose text is not code you meant to send.
        if self.store.path_for(buffer).is_none() {
            return;
        }
        let Some(document) = self.store.handle_for(buffer) else {
            return;
        };
        let line = document.snapshot().buffer.line(at.line).unwrap_or_default();
        if !only_closers(line.get(at.byte as usize..).unwrap_or("")) {
            return;
        }
        if let Err(why) = self.ask_with(buffer, at, true) {
            tracing::debug!(?why, "llm: an automatic completion was not sent");
        }
    }
}

/// `llm.complete.auto`: an idle gate that asks once typing pauses, armed by
/// the slot each time typing leaves nothing showing. The gate lives as long
/// as the slot, which holds the listener that arms it.
pub fn install_auto(boot: &mut impl SubsystemBoot, complete: &LlmCompleteHandle) {
    let gate = boot.idle_gate(
        "llm-complete-auto",
        Box::new({
            let complete = complete.clone();
            move || {
                complete.ask_after_pause();
                Vec::new()
            }
        }),
    );
    let config = complete.config.clone();
    complete
        .slot
        .on_typing(Arc::new(move || match auto_delay(config.as_deref()) {
            Some(delay) => gate.arm(tokio::time::Instant::now() + delay),
            None => gate.disarm(),
        }));
}

/// `<C-x><C-a>`: complete at the cursor, which is in Insert already.
pub fn complete_handler(complete: LlmCompleteHandle) -> ActionHandler {
    Arc::new(move |ctx| {
        let buffer = BufferId(ctx.buffer_id.raw() as u32);
        Some(
            complete
                .ask(buffer, ctx.cursor)
                .err()
                .unwrap_or(Effect::None),
        )
    })
}

/// Declare `:llm-complete` and the Insert key's action.
pub fn register(registry: &mut CommandRegistry, complete: LlmCompleteHandle) {
    registry.register_action(
        ACTION_COMPLETE,
        "Ask the model for the text at the cursor, shown as ghost text.",
        ActionSpec {
            apply: Arc::new(|_| Ok(Effect::None)),
            args_schema: vec![],
        },
    );
    registry.register_ex_command(
        "llm-complete",
        "Ask the model for the text after the cursor and show it as ghost text: `<Tab>` takes \
         it, `<C-Right>` its next word, `<C-e>` drops it. From Normal mode it starts Insert \
         after the cursor, as `a` does; in Insert, `<C-x><C-a>` asks. Only the text around the \
         cursor in this buffer is sent. Set `llm.complete.model` to a fast model.",
        ExCommandSpec {
            latency_class: LatencyClass::Reflex,
            accepts_bang: false,
            accepts_range: false,
            parse_args: Arc::new(lattice_agent::parse_no_args),
            apply: Arc::new(move |ctx| {
                let line = ctx.buffer.line(ctx.cursor.line).unwrap_or_default();
                let at = Position::new(ctx.cursor.line, after_char(&line, ctx.cursor.byte));
                Ok(match complete.ask(ctx.buffer_id, at) {
                    Ok(()) => Effect::Many(vec![
                        Effect::EnterMode(ModalState::Insert),
                        Effect::CursorMove(at),
                    ]),
                    Err(why) => why,
                })
            }),
            args_schema: vec![],
            surface_form: SurfaceForm::Keyword,
        },
    );
}

/// Where `a` would put the cursor: past the character at `byte` of `line`.
fn after_char(line: &str, byte: u32) -> u32 {
    let width = line
        .get(byte as usize..)
        .and_then(|rest| rest.chars().next())
        .map_or(0, char::len_utf8);
    byte + width as u32
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn around(before: &str, after: &str) -> Around {
        Around {
            before: before.into(),
            after: after.into(),
        }
    }

    #[test]
    fn the_budget_favours_the_text_before_the_cursor() {
        let text = Buffer::from_text(&"0123456789".repeat(100));
        let sent = Around::of(&text, Position::new(0, 500), 100).unwrap();
        assert_eq!((sent.before.len(), sent.after.len()), (75, 25));
        assert!(sent.before.ends_with('9') && sent.after.starts_with('0'));

        let near_start = Around::of(&text, Position::new(0, 10), 100).unwrap();
        assert_eq!((near_start.before.len(), near_start.after.len()), (10, 90));
        let near_end = Around::of(&text, Position::new(0, 990), 100).unwrap();
        assert_eq!((near_end.before.len(), near_end.after.len()), (90, 10));
    }

    #[test]
    fn a_small_file_is_sent_whole_and_characters_are_not_split() {
        let text = Buffer::from_text("héllo\nwörld\n");
        let sent = Around::of(&text, Position::new(1, 3), 8192).unwrap();
        assert_eq!(sent, around("héllo\nwö", "rld\n"));
        for budget in 0..12 {
            let sent = Around::of(&text, Position::new(1, 3), budget).unwrap();
            assert!("héllo\nwö".ends_with(&sent.before), "{budget}");
        }
        assert!(Around::of(&text, Position::new(9, 0), 8).is_none());
    }

    #[test]
    fn the_prompt_marks_the_cursor() {
        let sent = around("let x = ", ";\n").prompt("a.rs", "rust");
        assert_eq!(sent, "File: a.rs\nLanguage: rust\n\nlet x = <|cursor|>;\n");
    }

    #[test]
    fn a_fence_is_taken_off() {
        assert_eq!(tidy("```rust\n5 + 1\n```", &around("x = ", "\n")), "5 + 1");
        assert_eq!(tidy("5 + 1\n\n", &around("x = ", "\n")), "5 + 1");
    }

    #[test]
    fn a_line_started_over_is_not_repeated() {
        let at = around("fn f() {\n    let total = ", "\n}\n");
        assert_eq!(tidy("let total = sum(xs);", &at), "sum(xs);");
        assert_eq!(tidy("    let total = sum(xs);", &at), "sum(xs);");
        assert_eq!(tidy(" sum(xs);", &at), "sum(xs);", "one blank, not two");
    }

    #[test]
    fn what_already_follows_is_not_repeated() {
        assert_eq!(tidy("a, b)", &around("f(", ")\n")), "a, b");
        assert_eq!(tidy("a, b);", &around("f(", ");\n")), "a, b");
        assert_eq!(tidy("5;", &around("x = ", ";")), "5");
        assert_eq!(tidy(");", &around("f(", ");\n")), "", "nothing is left");
    }

    /// The reply's own closing bracket is not the one after the cursor.
    #[test]
    fn a_bracket_the_reply_opened_is_kept() {
        let at = around("fn f() {\n    ", "\n}\n");
        assert_eq!(tidy("if x {\n    y();\n}", &at), "if x {\n    y();\n}");
        assert_eq!(tidy("y();\n}", &at), "y();");
    }

    #[test]
    fn line_breaks_within_are_kept() {
        let at = around("fn f() {", "");
        assert_eq!(tidy("\n    y();\n}\n", &at), "\n    y();\n}");
    }

    #[test]
    fn only_closing_text_after_the_cursor_leaves_room() {
        assert!(only_closers(""));
        assert!(only_closers(");\n"));
        assert!(only_closers("\"}]  ,"));
        assert!(only_closers(") {"));
        assert!(only_closers("):"));
        assert!(!only_closers("x)"));
        assert!(!only_closers(" + 1"));
        assert!(!only_closers(";;"));
        assert!(!only_closers(", b)"));
        assert!(!only_closers("{ x }"));
    }

    #[test]
    fn the_command_starts_where_append_does() {
        assert_eq!(after_char("abc", 1), 2);
        assert_eq!(after_char("é", 0), 2);
        assert_eq!(after_char("", 0), 0);
    }
}
