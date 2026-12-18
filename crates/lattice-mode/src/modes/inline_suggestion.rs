//! `inline-suggestion-mode`: ghost text at the cursor in Insert mode.
//!
//! Design: `docs/dev/architecture/inline-suggestion.md`.
//!
//! One suggestion is held at a time, for the active buffer, by
//! [`InlineSuggestions`]. Sources feed it: a *local* source
//! ([`register_local_source`]) answers on the editor actor after an edit, and a
//! *requested* suggestion comes later, against a ticket
//! ([`InlineSuggestions::begin`]). The mode is on exactly while a suggestion
//! shows, so its keys exist only then.
//!
//! [`InlineSuggestions::reconcile`] is the whole lifecycle. The host calls it
//! (as this mode's session predicate) after every dispatch and after every
//! asynchronous landing, before it publishes, so the ghost and the typed
//! character change in one frame.

use std::sync::{Arc, Mutex, OnceLock};

use lattice_cells::{
    AnchorPosition, Cell, ProviderId, VirtualRow, VirtualRowKind, VirtualRowProvider, cell_flags,
};
use lattice_core::{Buffer, BufferId};
use lattice_grammar::effect::Effect;
use lattice_grammar::{ActionSpec, CommandRegistry, ModalState};
use lattice_protocol::CancellationToken;
use lattice_protocol::edit::Edit;
use lattice_protocol::position::{Position, Range};
use lattice_theme::{ElementName, ThemeRegistryHandle};
use tokio::sync::Notify;

use crate::action_handler_registry::{ActionContext, ActionHandlerContribution};
use crate::activator::VirtualRowRegistrar;
use crate::context::ModeContext;
use crate::contributions::Keymap;
use crate::inbound::InboundBus;
use crate::mode::{KeymapRank, LifecycleFuture, Mode, ModeId, ModeKind};
use crate::session_probe::{BufferFacts, SessionPredicate, SessionProbe};
use crate::{KeymapEntry, keymap_entry};

/// `<Tab>` and `<C-y>`: take the suggestion.
pub const ACCEPT_ACTION: &str = "action:inline-suggestion-accept";
/// `<C-Right>`: take its next word.
pub const ACCEPT_WORD_ACTION: &str = "action:inline-suggestion-accept-word";
/// `<C-e>`: drop it.
pub const DISMISS_ACTION: &str = "action:inline-suggestion-dismiss";

/// Text proposed at the cursor.
#[derive(Debug, Clone)]
pub struct InlineSuggestion {
    /// The proposed text, drawn from the cursor on. May span lines.
    pub text: String,
    /// What accepting does.
    pub accept: InlineAccept,
}

/// What accepting a suggestion does.
#[derive(Debug, Clone)]
pub enum InlineAccept {
    /// Insert the text as shown. Typing it by hand shortens the suggestion,
    /// and it can be taken a word at a time.
    Insert,
    /// Apply this effect instead: the text only says what will happen (a
    /// snippet expands over its trigger). Taken whole, and gone on any edit.
    Run(Effect),
}

impl InlineSuggestion {
    /// A suggestion that inserts `text`.
    pub fn insert(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            accept: InlineAccept::Insert,
        }
    }
}

/// What a local source is asked: the cursor's line, split at the cursor.
pub struct InlineQuery<'a> {
    /// The active buffer.
    pub buffer: BufferId,
    /// The cursor.
    pub cursor: Position,
    /// The cursor's line up to the cursor.
    pub before: &'a str,
    /// The cursor's line from the cursor on, without its line ending.
    pub after: &'a str,
    /// What else there is to know about the buffer.
    pub facts: &'a dyn BufferFacts,
}

/// A source that answers at once, on the editor actor, after an edit in
/// Insert mode that left nothing showing. Must be cheap.
pub type LocalInlineSource =
    Arc<dyn Fn(&InlineQuery<'_>) -> Option<InlineSuggestion> + Send + Sync>;

/// A cursor and the line it is on: what a suggestion was made for.
#[derive(Debug, Clone)]
struct Spot {
    buffer: BufferId,
    at: Position,
    before: String,
    after: String,
}

impl Spot {
    fn new(buffer: BufferId, at: Position, text: &Buffer) -> Self {
        let line = text.line(at.line).unwrap_or_default();
        let line = line.trim_end_matches(['\n', '\r']);
        let (before, after) = line
            .split_at_checked(at.byte as usize)
            .unwrap_or((line, ""));
        Self {
            buffer,
            at,
            before: before.to_string(),
            after: after.to_string(),
        }
    }

    /// The text between this spot and `cursor`, when that is all that has
    /// changed around it. `expected` bounds how far down `cursor` may be.
    fn typed_since(
        &self,
        buffer: BufferId,
        cursor: Position,
        text: &Buffer,
        expected: &str,
    ) -> Option<String> {
        let lines = cursor.line.checked_sub(self.at.line)?;
        if buffer != self.buffer
            || (lines == 0 && cursor.byte < self.at.byte)
            || lines as usize > expected.matches('\n').count()
        {
            return None;
        }
        let first = text.line(self.at.line)?;
        if first.get(..self.at.byte as usize)? != self.before {
            return None;
        }
        let last = text.line(cursor.line)?;
        let rest = last.get(cursor.byte as usize..)?;
        if rest.trim_end_matches(['\n', '\r']) != self.after {
            return None;
        }
        text.slice(Range::new(self.at, cursor)).ok()
    }
}

struct Live {
    spot: Spot,
    suggestion: InlineSuggestion,
    /// How many bytes of the text are in the buffer already.
    typed: usize,
}

impl Live {
    fn rest(&self) -> &str {
        self.suggestion.text.get(self.typed..).unwrap_or("")
    }

    /// Follow the buffer to `cursor`. `false` ends the suggestion.
    fn follow(&mut self, buffer: BufferId, cursor: Position, text: &Buffer) -> bool {
        let Some(typed) = self
            .spot
            .typed_since(buffer, cursor, text, &self.suggestion.text)
        else {
            return false;
        };
        if !typed.is_empty() && matches!(self.suggestion.accept, InlineAccept::Run(_)) {
            return false;
        }
        match self.suggestion.text.strip_prefix(typed.as_str()) {
            Some(rest) if !rest.is_empty() => {
                self.typed = typed.len();
                true
            }
            _ => false,
        }
    }
}

struct Pending {
    ticket: u64,
    spot: Spot,
    cancel: CancellationToken,
    cancelled: Arc<Notify>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen {
    buffer: BufferId,
    text_version: u64,
    cursor: Position,
}

#[derive(Default)]
struct Inner {
    sources: Vec<(BufferId, ModeId, LocalInlineSource)>,
    live: Option<Live>,
    pending: Option<Pending>,
    /// The buffer as the last reconcile left it; `None` outside Insert.
    seen: Option<Seen>,
    /// An offer landed or a ticket was taken: check the slot even if the
    /// buffer looks unchanged.
    recheck: bool,
    /// The next edit is an accepted suggestion, not typing: it asks for none.
    accepted: bool,
    /// The completion popup was open at the last reconcile.
    hidden: bool,
    next_ticket: u64,
    /// Moves whenever what [`InlineSuggestions::showing`] answers may have.
    version: u64,
    /// The buffer's tab width, and the display column of the cursor, when a
    /// suggestion last showed: what its tabs are drawn by.
    tabstop: u32,
    column: u32,
}

/// What to draw of the suggestion: the part not typed yet, tabs expanded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Showing {
    /// Where it starts: the cursor.
    pub at: Position,
    /// Its first line, drawn at the cursor.
    pub first: String,
    /// Its further lines, drawn as rows below.
    pub further: Vec<String>,
}

impl Inner {
    fn cancel_pending(&mut self) {
        if let Some(p) = self.pending.take() {
            p.cancel.cancel();
            p.cancelled.notify_waiters();
        }
    }

    fn clear(&mut self) {
        if self.live.take().is_some() {
            self.version += 1;
        }
        self.cancel_pending();
    }

    fn ask_local(&mut self, probe: &SessionProbe<'_>, text: &Buffer) {
        if !self.sources.iter().any(|(b, ..)| *b == probe.buffer) {
            return;
        }
        let spot = Spot::new(probe.buffer, probe.cursor, text);
        let query = InlineQuery {
            buffer: probe.buffer,
            cursor: probe.cursor,
            before: &spot.before,
            after: &spot.after,
            facts: probe.facts,
        };
        let answer = self
            .sources
            .iter()
            .filter(|(b, ..)| *b == probe.buffer)
            .find_map(|(.., source)| source(&query))
            .filter(|s| !s.text.is_empty());
        if let Some(suggestion) = answer {
            self.live = Some(Live {
                spot,
                suggestion,
                typed: 0,
            });
            self.version += 1;
        }
    }
}

/// An answer on its way from a requested source to the slot.
struct Offer {
    ticket: u64,
    suggestion: InlineSuggestion,
}

/// Told that typing left nothing to show. See
/// [`InlineSuggestions::on_typing`].
pub type TypingListener = Arc<dyn Fn() + Send + Sync>;

/// The one suggestion slot and its sources.
#[derive(Default)]
pub struct InlineSuggestions {
    inner: Mutex<Inner>,
    offers: OnceLock<InboundBus<Offer>>,
    /// Apart from `inner`: a listener runs with the slot unlocked.
    typing: Mutex<Vec<TypingListener>>,
}

impl std::fmt::Debug for InlineSuggestions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InlineSuggestions").finish_non_exhaustive()
    }
}

/// The service a source looks up
/// (`ctx.service::<InlineSuggestionsHandle>()`).
pub type InlineSuggestionsHandle = Arc<InlineSuggestions>;

/// Leave to answer later, for the spot it was taken at. Any edit or cursor
/// move there cancels it.
#[derive(Clone)]
pub struct InlineTicket {
    id: u64,
    /// Cancelled once the answer is no longer wanted.
    pub cancel: CancellationToken,
    cancelled: Arc<Notify>,
    offers: Option<InboundBus<Offer>>,
}

impl InlineTicket {
    /// Wait until the answer is no longer wanted.
    pub async fn cancelled(&self) {
        // Made before the flag is read: a cancel between the two wakes it.
        let notified = self.cancelled.notified();
        if !self.cancel.is_cancelled() {
            notified.await;
        }
    }

    /// Offer the answer, from any thread. It shows without a keypress, unless
    /// the ticket has been cancelled meanwhile.
    pub fn offer(&self, suggestion: InlineSuggestion) {
        if self.cancel.is_cancelled() {
            return;
        }
        if let Some(bus) = &self.offers {
            // A closed bus means the editor is shutting down.
            let _ = bus.send(Offer {
                ticket: self.id,
                suggestion,
            });
        }
    }
}

impl InlineSuggestions {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // Poisoning means a source panicked mid-call; the slot is still whole.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ask for a suggestion at `at` in `buffer`, whose text is `text`. The
    /// ticket replaces, and cancels, any earlier one still unanswered.
    pub fn begin(&self, buffer: BufferId, at: Position, text: &Buffer) -> InlineTicket {
        let mut inner = self.lock();
        inner.cancel_pending();
        inner.next_ticket += 1;
        let ticket = InlineTicket {
            id: inner.next_ticket,
            cancel: CancellationToken::new(),
            cancelled: Arc::new(Notify::new()),
            offers: self.offers.get().cloned(),
        };
        inner.pending = Some(Pending {
            ticket: ticket.id,
            spot: Spot::new(buffer, at, text),
            cancel: ticket.cancel.clone(),
            cancelled: ticket.cancelled.clone(),
        });
        // The caller may be about to move the cursor here (a command run from
        // Normal), so the next reconcile checks rather than compares.
        inner.recheck = true;
        ticket
    }

    /// Put the answer to a ticket in the slot. `false` when the ticket is no
    /// longer the one waited for.
    fn land(&self, offer: Offer) -> bool {
        let mut inner = self.lock();
        let Some(pending) = inner.pending.take_if(|p| p.ticket == offer.ticket) else {
            return false;
        };
        if offer.suggestion.text.is_empty() {
            return false;
        }
        inner.live = Some(Live {
            spot: pending.spot,
            suggestion: offer.suggestion,
            typed: 0,
        });
        inner.recheck = true;
        inner.version += 1;
        true
    }

    /// Call `listener` on the actor after each edit typed in Insert mode
    /// that leaves nothing showing and nothing asked for: the moment a source
    /// that asks after a pause in typing starts its clock. It must return at
    /// once. Listeners last as long as the slot.
    pub fn on_typing(&self, listener: TypingListener) {
        self.typing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(listener);
    }

    /// Where a suggestion could be asked for now: the active buffer and its
    /// cursor, while in Insert mode with nothing showing, nothing asked for
    /// and the completion popup closed.
    pub fn idle_spot(&self) -> Option<(BufferId, Position)> {
        let inner = self.lock();
        let seen = inner.seen?;
        (inner.live.is_none() && inner.pending.is_none() && !inner.hidden)
            .then_some((seen.buffer, seen.cursor))
    }

    /// Bring the slot in line with the buffer: shorten what was typed
    /// through, end what no longer fits, and ask the local sources when an
    /// edit left nothing showing. Answers whether a suggestion shows now.
    pub fn reconcile(&self, probe: &SessionProbe<'_>) -> bool {
        let (showing, typed) = self.reconcile_locked(probe);
        if typed {
            let listeners = self
                .typing
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            for listener in listeners {
                listener();
            }
        }
        showing
    }

    /// [`Self::reconcile`] under the lock. Also answers whether typing left
    /// nothing showing and nothing asked for.
    fn reconcile_locked(&self, probe: &SessionProbe<'_>) -> (bool, bool) {
        let mut inner = self.lock();
        let mut typed = false;
        if probe.modal != ModalState::Insert {
            inner.seen = None;
            inner.accepted = false;
            inner.clear();
            return (false, false);
        }
        let snapshot = probe.document.snapshot();
        let now = Seen {
            buffer: probe.buffer,
            text_version: snapshot.text_version,
            cursor: probe.cursor,
        };
        let before = inner.seen.replace(now);
        let recheck = std::mem::take(&mut inner.recheck);
        if before != Some(now) || recheck {
            let text = &snapshot.buffer;
            if let Some(live) = inner.live.as_mut() {
                if !live.follow(probe.buffer, probe.cursor, text) {
                    inner.live = None;
                }
                inner.version += 1;
            }
            let wanted = inner.pending.as_ref().is_some_and(|p| {
                p.spot
                    .typed_since(probe.buffer, probe.cursor, text, "")
                    .is_some_and(|typed| typed.is_empty())
            });
            if !wanted {
                inner.cancel_pending();
            }
            let edited = before
                .is_some_and(|b| b.buffer == now.buffer && b.text_version != now.text_version);
            let typing = edited && !std::mem::take(&mut inner.accepted);
            if typing && inner.live.is_none() && !probe.completion_popup {
                inner.ask_local(probe, text);
                typed = inner.live.is_none() && inner.pending.is_none();
            }
        }
        if inner.live.is_some() && (before != Some(now) || recheck) {
            inner.tabstop = u32::from(probe.facts.indent_unit().tab_width());
            let line = snapshot.buffer.line(probe.cursor.line).unwrap_or_default();
            let before = line.get(..probe.cursor.byte as usize).unwrap_or("");
            inner.column = expand_tabs(before, 0, inner.tabstop).chars().count() as u32;
        }
        if inner.hidden != probe.completion_popup {
            inner.hidden = probe.completion_popup;
            inner.version += 1;
        }
        (inner.live.is_some() && !inner.hidden, typed)
    }

    /// What to draw in `buffer`; `None` when nothing shows there.
    pub fn showing(&self, buffer: BufferId) -> Option<Showing> {
        let inner = self.lock();
        if inner.hidden {
            return None;
        }
        let live = inner.live.as_ref()?;
        let seen = inner.seen?;
        if live.spot.buffer != buffer || seen.buffer != buffer {
            return None;
        }
        let mut lines = live.rest().split('\n').map(|l| l.trim_end_matches('\r'));
        let first = lines.next().unwrap_or_default();
        Some(Showing {
            at: seen.cursor,
            first: expand_tabs(first, inner.column, inner.tabstop),
            further: lines.map(|l| expand_tabs(l, 0, inner.tabstop)).collect(),
        })
    }

    /// Moves whenever what shows may have changed.
    pub fn version(&self) -> u64 {
        self.lock().version
    }

    /// Take the suggestion showing at the cursor, or its next word.
    fn take(&self, ctx: &ActionContext<'_>, word: bool) -> Option<Effect> {
        let buffer = BufferId(ctx.buffer_id.raw() as u32);
        let mut inner = self.lock();
        let shows = !inner.hidden
            && inner
                .seen
                .is_some_and(|s| s.buffer == buffer && s.cursor == ctx.cursor);
        let Some(live) = inner.live.as_ref().filter(|_| shows) else {
            return Some(Effect::Declined);
        };
        let rest = live.rest();
        let (effect, whole) = match &live.suggestion.accept {
            InlineAccept::Run(_) if word => return Some(Effect::Declined),
            InlineAccept::Run(effect) => (effect.clone(), true),
            InlineAccept::Insert => {
                let part = if word { next_word(rest) } else { rest };
                let edit = Effect::ApplyEdit {
                    target: buffer,
                    edit: Edit::insert(ctx.cursor, part),
                    cursor: Some(end_of(ctx.cursor, part)),
                };
                (edit, part.len() == rest.len())
            }
        };
        if whole {
            inner.clear();
            inner.accepted = true;
        }
        Some(effect)
    }

    /// Drop the suggestion. The next edit may bring another.
    fn dismiss(&self) -> Option<Effect> {
        let mut inner = self.lock();
        if inner.live.is_none() {
            return Some(Effect::Declined);
        }
        inner.clear();
        Some(Effect::None)
    }
}

/// The next word of `text`: the blanks before it, then a run of word
/// characters, or of anything else that is not blank.
fn next_word(text: &str) -> &str {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let blanks = text.len() - text.trim_start().len();
    let body = &text[blanks..];
    let Some(first) = body.chars().next() else {
        return text;
    };
    let end = body
        .find(|c: char| c.is_whitespace() || word(c) != word(first))
        .unwrap_or(body.len());
    &text[..blanks + end]
}

/// `text`, starting at display column `column`, with its tabs as blanks.
fn expand_tabs(text: &str, column: u32, tabstop: u32) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = column;
    for c in text.chars() {
        let width = if c == '\t' { tabstop - at % tabstop } else { 1 };
        match c {
            '\t' => out.extend(std::iter::repeat_n(' ', width as usize)),
            _ => out.push(c),
        }
        at += width;
    }
    out
}

/// Where `text` inserted at `at` ends.
fn end_of(at: Position, text: &str) -> Position {
    match text.rsplit_once('\n') {
        Some((head, last)) => Position::new(
            at.line + head.matches('\n').count() as u32 + 1,
            last.len() as u32,
        ),
        None => Position::new(at.line, at.byte + text.len() as u32),
    }
}

/// Withdraws a local source when dropped. A mode keeps it in its guard.
pub struct LocalSourceRegistration {
    slot: InlineSuggestionsHandle,
    buffer: BufferId,
    owner: ModeId,
}

impl Drop for LocalSourceRegistration {
    fn drop(&mut self) {
        let (buffer, owner) = (self.buffer, self.owner);
        self.slot
            .lock()
            .sources
            .retain(|(b, o, _)| (*b, *o) != (buffer, owner));
    }
}

/// Register `source` for the buffer `ctx` activates on, owned by `owner`,
/// which has at most one there. `None` in a harness without the service.
pub fn register_local_source(
    ctx: &ModeContext,
    owner: ModeId,
    source: LocalInlineSource,
) -> Option<LocalSourceRegistration> {
    let slot = ctx
        .service::<InlineSuggestionsHandle>()
        .map(|outer| (*outer).clone())?;
    let buffer = BufferId(ctx.buffer_id().raw() as u32);
    {
        let mut inner = slot.lock();
        inner
            .sources
            .retain(|(b, o, _)| (*b, *o) != (buffer, owner));
        inner.sources.push((buffer, owner, source));
    }
    Some(LocalSourceRegistration {
        slot,
        buffer,
        owner,
    })
}

/// The [`VirtualRowProvider`] id of a suggestion's further lines.
pub const GHOST_ROWS_PROVIDER_ID: ProviderId = 0x6768_6f73_7472_6f77; // "ghostrow"

/// The further lines of the suggestion, as rows below the cursor's line.
struct GhostRows {
    slot: InlineSuggestionsHandle,
    buffer: BufferId,
    theme: Option<ThemeRegistryHandle>,
}

impl std::fmt::Debug for GhostRows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GhostRows")
            .field("buffer", &self.buffer)
            .finish_non_exhaustive()
    }
}

impl GhostRows {
    fn fg(&self) -> u32 {
        const FALLBACK: u32 = 0x6c_70_86;
        self.theme
            .as_ref()
            .and_then(|theme| {
                let id = theme.id(&ElementName::from_static("ghost.text"))?;
                theme.resolved().get(id).fg
            })
            .map_or(FALLBACK, |fg| fg.to_rgb_u32(FALLBACK))
    }
}

impl VirtualRowProvider for GhostRows {
    fn id(&self) -> ProviderId {
        GHOST_ROWS_PROVIDER_ID
    }

    /// A hash of the rows themselves, so typing along the first line, which
    /// leaves them as they are, rebuilds nothing.
    fn version(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let Some(shown) = self.slot.showing(self.buffer) else {
            return 0;
        };
        if shown.further.is_empty() {
            return 0;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (shown.at.line, shown.further).hash(&mut hasher);
        self.theme
            .as_ref()
            .map(|theme| theme.resolved().version())
            .hash(&mut hasher);
        hasher.finish()
    }

    fn collect(&self) -> Vec<VirtualRow> {
        let Some(shown) = self.slot.showing(self.buffer) else {
            return Vec::new();
        };
        let fg = self.fg();
        shown
            .further
            .iter()
            .map(|line| VirtualRow {
                media: None,
                anchor_line: shown.at.line,
                position: AnchorPosition::Below,
                cells: line
                    .chars()
                    .map(|c| Cell::new(c as u32, fg, 0, cell_flags::ITALIC))
                    .collect(),
                height: 1,
                kind: VirtualRowKind::Annotation,
                bg: None,
                scales: None,
                gutter_line: None,
                gutter_fg: None,
            })
            .collect()
    }

    /// A suggested line has to go in the frame the real one appears.
    fn immediate(&self) -> bool {
        true
    }
}

/// Withdraws the rows when the mode goes off.
pub struct GhostRowsRegistration {
    registrar: Arc<dyn VirtualRowRegistrar>,
    buffer: BufferId,
}

impl Drop for GhostRowsRegistration {
    fn drop(&mut self) {
        self.registrar
            .unregister(self.buffer, GHOST_ROWS_PROVIDER_ID);
    }
}

/// `None` in a harness without the services.
fn register_rows(ctx: &ModeContext) -> Option<GhostRowsRegistration> {
    let registrar = ctx
        .service::<Arc<dyn VirtualRowRegistrar>>()
        .map(|outer| (*outer).clone())?;
    let slot = ctx
        .service::<InlineSuggestionsHandle>()
        .map(|outer| (*outer).clone())?;
    let theme = ctx
        .service::<ThemeRegistryHandle>()
        .map(|outer| (*outer).clone());
    let buffer = BufferId(ctx.buffer_id().raw() as u32);
    // `register` refuses to replace: an earlier activation's guard can be
    // dropped after this one starts.
    registrar.unregister(buffer, GHOST_ROWS_PROVIDER_ID);
    registrar.register(
        buffer,
        Arc::new(GhostRows {
            slot,
            buffer,
            theme,
        }),
    );
    Some(GhostRowsRegistration { registrar, buffer })
}

/// See the module docs.
pub struct InlineSuggestionMode;

impl InlineSuggestionMode {
    /// The canonical id, `"inline-suggestion-mode"`.
    pub fn mode_id() -> ModeId {
        ModeId::new("inline-suggestion-mode")
    }
}

fn keymap_entries() -> &'static [KeymapEntry] {
    static ENTRIES: OnceLock<Vec<KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![
            keymap_entry!(
                mode: Insert,
                chord: "<Tab>",
                doc: "Accept the suggestion shown at the cursor.",
                cmd: "action:inline-suggestion-accept"
            ),
            keymap_entry!(
                mode: Insert,
                chord: "<C-y>",
                doc: "Accept the suggestion shown at the cursor.",
                cmd: "action:inline-suggestion-accept"
            ),
            keymap_entry!(
                mode: Insert,
                chord: "<C-Right>",
                doc: "Accept the next word of the suggestion.",
                cmd: "action:inline-suggestion-accept-word"
            ),
            keymap_entry!(
                mode: Insert,
                chord: "<C-e>",
                doc: "Dismiss the suggestion.",
                cmd: "action:inline-suggestion-dismiss"
            ),
        ]
    })
}

fn slot(ctx: &ActionContext<'_>) -> Option<InlineSuggestionsHandle> {
    ctx.services
        .get::<InlineSuggestionsHandle>()
        .map(|outer| (*outer).clone())
}

impl Mode for InlineSuggestionMode {
    type Guard = Option<GhostRowsRegistration>;

    fn id(&self) -> ModeId {
        Self::mode_id()
    }

    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }

    /// A suggestion is an offer; a live snippet or a table the cursor is in
    /// is what the user is doing. Those keep the key.
    fn keymap_rank(&self) -> KeymapRank {
        KeymapRank::BelowMinors
    }

    fn keymap(&self) -> Keymap {
        Keymap::from_entries(keymap_entries())
    }

    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        vec![
            ActionHandlerContribution {
                action_name: ACCEPT_ACTION,
                handler: Arc::new(|ctx| slot(ctx)?.take(ctx, false)),
            },
            ActionHandlerContribution {
                action_name: ACCEPT_WORD_ACTION,
                handler: Arc::new(|ctx| slot(ctx)?.take(ctx, true)),
            },
            ActionHandlerContribution {
                action_name: DISMISS_ACTION,
                handler: Arc::new(|ctx| slot(ctx)?.dismiss()),
            },
        ]
    }

    fn on_activate(&self, ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
        Box::pin(async move { Ok(register_rows(&ctx)) })
    }
}

/// When `inline-suggestion-mode` is on: while `slot` shows something.
pub fn active_predicate(slot: InlineSuggestionsHandle) -> SessionPredicate {
    Arc::new(move |probe| slot.reconcile(probe))
}

fn register_commands(registry: &mut CommandRegistry) {
    for (name, doc) in [
        (ACCEPT_ACTION, "Accept the suggestion shown at the cursor."),
        (
            ACCEPT_WORD_ACTION,
            "Accept the next word of the suggestion.",
        ),
        (DISMISS_ACTION, "Dismiss the suggestion."),
    ] {
        registry.register_action(
            name,
            doc,
            ActionSpec {
                apply: Arc::new(|_| Ok(Effect::None)),
                args_schema: vec![],
            },
        );
    }
}

/// Register the slot's service, `inline-suggestion-mode` and its actions.
pub fn install(boot: &mut impl crate::subsystem_boot::SubsystemBoot) {
    let slot: InlineSuggestionsHandle = Arc::default();
    let landing = slot.clone();
    let bus = boot.inbound(move |offer: Offer| {
        landing.land(offer);
        Vec::new()
    });
    // `slot` was made above, so its bus is unset.
    let _ = slot.offers.set(bus);
    boot.register_service(slot);
    boot.modes_mut()
        .register(InlineSuggestionMode)
        .expect("inline-suggestion-mode registers without conflict");
    register_commands(boot.commands_mut());
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const B: BufferId = BufferId(1);

    fn live(text: &str, at: Position, buffer: &str, accept: InlineAccept) -> Live {
        Live {
            spot: Spot::new(B, at, &Buffer::from_text(buffer)),
            suggestion: InlineSuggestion {
                text: text.into(),
                accept,
            },
            typed: 0,
        }
    }

    /// Follow `buffer` to `at`; the rest of the suggestion, or `None` if ended.
    fn follow(l: &mut Live, buffer: &str, at: (u32, u32)) -> Option<String> {
        l.follow(B, Position::new(at.0, at.1), &Buffer::from_text(buffer))
            .then(|| l.rest().to_string())
    }

    #[test]
    fn typing_the_suggestion_shortens_it_and_deleting_grows_it_back() {
        let mut l = live("bar()", Position::new(0, 3), "foo", InlineAccept::Insert);
        assert_eq!(follow(&mut l, "foob", (0, 4)).as_deref(), Some("ar()"));
        assert_eq!(follow(&mut l, "fooba", (0, 5)).as_deref(), Some("r()"));
        assert_eq!(follow(&mut l, "foo", (0, 3)).as_deref(), Some("bar()"));
    }

    #[test]
    fn a_line_break_typed_through_moves_to_the_next_line() {
        let mut l = live(
            " {\n    x\n}",
            Position::new(0, 4),
            "fn a\ntail",
            InlineAccept::Insert,
        );
        assert_eq!(
            follow(&mut l, "fn a {\n    \ntail", (1, 4)).as_deref(),
            Some("x\n}")
        );
    }

    #[test]
    fn anything_else_ends_it() {
        let make = || live("bar", Position::new(0, 3), "foo;", InlineAccept::Insert);
        assert_eq!(follow(&mut make(), "fooq;", (0, 4)), None, "other text");
        assert_eq!(follow(&mut make(), "foo;", (0, 2)), None, "moved back");
        assert_eq!(follow(&mut make(), "foo;", (0, 4)), None, "moved on");
        assert_eq!(follow(&mut make(), "Foob;", (0, 4)), None, "edit before");
        assert_eq!(follow(&mut make(), "foob", (0, 4)), None, "edit after");
        assert_eq!(follow(&mut make(), "foobar;", (0, 6)), None, "all typed");
        assert_eq!(follow(&mut make(), "foo;\nx", (1, 1)), None, "another line");
    }

    #[test]
    fn a_suggestion_that_runs_something_is_not_typed_through() {
        let mut l = live(
            "bar",
            Position::new(0, 3),
            "foo",
            InlineAccept::Run(Effect::None),
        );
        assert!(follow(&mut l, "foo", (0, 3)).is_some());
        assert_eq!(follow(&mut l, "foob", (0, 4)), None);
    }

    #[test]
    fn a_cursor_inside_a_character_is_not_a_panic() {
        let mut l = live("x", Position::new(0, 2), "é", InlineAccept::Insert);
        assert_eq!(follow(&mut l, "é", (0, 1)), None);
    }

    #[test]
    fn words_are_taken_with_the_blanks_before_them() {
        assert_eq!(next_word("foo_1(x)"), "foo_1");
        assert_eq!(next_word("(x)"), "(");
        assert_eq!(next_word("  => y"), "  =>");
        assert_eq!(next_word("\n    y z"), "\n    y");
        assert_eq!(next_word("  "), "  ");
        assert_eq!(next_word("héllo wörld"), "héllo");
    }

    #[test]
    fn tabs_are_drawn_to_the_next_stop() {
        assert_eq!(expand_tabs("\tx", 0, 4), "    x");
        assert_eq!(expand_tabs("\tx", 3, 4), " x");
        assert_eq!(expand_tabs("a\tb", 0, 4), "a   b");
    }

    #[test]
    fn the_end_of_inserted_text_counts_its_lines() {
        let at = Position::new(3, 5);
        assert_eq!(end_of(at, "ab"), Position::new(3, 7));
        assert_eq!(end_of(at, "ab\ncde"), Position::new(4, 3));
        assert_eq!(end_of(at, "a\n\n"), Position::new(5, 0));
    }

    #[test]
    fn only_the_ticket_waited_for_lands() {
        let slot = InlineSuggestions::default();
        let text = Buffer::from_text("foo");
        let at = Position::new(0, 3);
        let first = slot.begin(B, at, &text);
        let second = slot.begin(B, at, &text);
        assert!(first.cancel.is_cancelled());
        let offer = |ticket: &InlineTicket| Offer {
            ticket: ticket.id,
            suggestion: InlineSuggestion::insert("x"),
        };
        assert!(!slot.land(offer(&first)));
        assert!(slot.land(offer(&second)));
        assert!(!slot.land(offer(&second)), "answered once");
    }

    #[test]
    fn the_keys_rank_below_every_other_minor() {
        assert_eq!(InlineSuggestionMode.keymap_rank(), KeymapRank::BelowMinors);
    }
}
