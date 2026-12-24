//! What a `CommandInvocation` produced once executed.
//!
//! [`Effect`] is the **host boundary**: every evaluator, ex-command, mode
//! action handler and WASM plugin describes what it wants done as an
//! `Effect` value, and the host (`lattice-host`'s `handle_effect`, then the
//! renderer peers for the few renderer-coupled arms) applies it. Producers
//! never hold `&mut Editor`; that is what makes built-ins, modes and plugins
//! peers, and what lets macros, dot-repeat and the async inbound path replay
//! the same values.
//!
//! `Effect::None` is for read-only or selection-only commands. `Effect::Edits`
//! carries the `AppliedEdit`s that the dispatcher applied to the document
//! (suitable for `Event::DocumentChanged`). `Effect::SelectionChange` carries
//! the new selection set (suitable for `Event::SelectionsChanged`). Effects
//! compose; a single command can yield multiple via `Effect::Many`.
//!
//! # Coordinates
//!
//! Every [`Position`](lattice_protocol::position::Position) here is 0-based
//! `(line, byte)` -- a UTF-8 byte offset within the line, not a char or
//! UTF-16 column -- and every protocol `Range` is half-open. The one
//! exception is [`Utf16Pos`], which exists precisely to carry an
//! unconverted LSP column.
//!
//! # Which buffer
//!
//! Unless a variant names a buffer (`target`, `view`, a `BufferId`, a
//! path or a synthetic name), it acts on the **focused** buffer / active
//! pane *at apply time*. That is right for a chord-time effect and wrong
//! for an async one; see [`Effect::CursorMoveIn`] and
//! [`Effect::ApplyEdit`] for the addressed forms.
//!
//! # Where each variant is applied
//!
//! Most arms run host-side in `lattice_host::dispatch::handle_effect`,
//! synchronously and in order. A minority are *peer-applied* (the TUI's
//! `apply_effect_app_arms` and the GPUI peer): `QuitEditor`, `OpenBuffer`,
//! `OpenBufferAt`, `OpenInTarget`, `Global`, the picker / prompt /
//! transient / popup / file-tree / oil openers, most `Lsp*` commands. A
//! peer-applied effect runs *after* every host-applied effect of the same
//! batch, and is dropped on the off-keystroke inbound path (which applies
//! host-side only) -- which is why host-applied twins such as
//! [`Effect::OpenBufferAtColumn`] exist.
//!
//! Ex-command effects (`SaveBuffer`, `QuitEditor`, `OpenBuffer`, `SetOption`,
//! `ClearSearchHighlight`, `Echo`, `EchoRegisters`, `EchoMarks`, `Substitute`,
//! `Global`) carry the typed intent of an ex-command. The host applies them
//! using its own state (registers, marks, view options, document loader);
//! the closure inside the registry only needs to package args into the
//! correct effect, which is what makes plugin- and built-in ex-commands
//! peers (DESIGN.md §5.2.1, §5.2.4).

use std::path::PathBuf;

use lattice_core::buffer::AppliedEdit;
use lattice_protocol::selection::SelectionSet;

use crate::app_effect::AppEffect;
use crate::command::CommandInvocation;
use crate::modal::ModalState;
use crate::register::Register;

/// How a yank captured its content. Drives paste behavior:
/// charwise yanks land at the cursor, linewise yanks land on the next
/// line below, blockwise yanks paste each '\n'-separated row at the
/// same column on consecutive lines (vim's `Ctrl-V` selection then
/// `y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum YankKind {
    /// A span of characters; `p` inserts after the cursor, `P` at it.
    Charwise,
    /// Whole lines (content ends with a newline); `p` opens below the
    /// cursor line, `P` above.
    Linewise,
    /// A Visual-block rectangle: rows joined by `'\n'`, pasted one per
    /// line at the cursor's column.
    Blockwise,
}

/// Severity tier for `Effect::Echo`. The host's echo-area renderer maps
/// these to its own colour scheme.
///
/// **msg-mode.1 (tracing bridge):** the five variants mirror
/// `tracing::Level` exactly so `App::set_message` can route through
/// a single `tracing::event!` call without lossy conversion. `Trace` +
/// `Debug` are below the default `Info` filter so they don't show
/// in the echo area today — they exist for subsystems that want
/// verbose records in `*messages*` (e.g. `editor=trace`, `lsp=debug`)
/// to surface without inventing a parallel severity scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EchoLevel {
    /// `tracing::Level::TRACE`; recorded, never echoed by default.
    Trace,
    /// `tracing::Level::DEBUG`; recorded, never echoed by default.
    Debug,
    /// Ordinary feedback ("3 substitutions").
    Info,
    /// Something the user should notice but that did not fail.
    Warn,
    /// A failed command (vim's `E…` messages).
    Error,
}

impl From<EchoLevel> for tracing::Level {
    fn from(level: EchoLevel) -> Self {
        match level {
            EchoLevel::Trace => tracing::Level::TRACE,
            EchoLevel::Debug => tracing::Level::DEBUG,
            EchoLevel::Info => tracing::Level::INFO,
            EchoLevel::Warn => tracing::Level::WARN,
            EchoLevel::Error => tracing::Level::ERROR,
        }
    }
}

impl From<tracing::Level> for EchoLevel {
    fn from(level: tracing::Level) -> Self {
        // `tracing::Level` is a unit-struct wrapper; match via
        // associated consts because the inner repr is not pub.
        match level {
            tracing::Level::TRACE => EchoLevel::Trace,
            tracing::Level::DEBUG => EchoLevel::Debug,
            tracing::Level::INFO => EchoLevel::Info,
            tracing::Level::WARN => EchoLevel::Warn,
            tracing::Level::ERROR => EchoLevel::Error,
        }
    }
}

/// Scope for `Effect::Substitute`. Mirrors vim's `:s/.../.../` (current
/// line) vs. `:%s/.../.../` (whole buffer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SubstituteScope {
    /// `:s` -- the cursor's line only.
    CurrentLine,
    /// `:%s` -- every line of the buffer.
    Whole,
    /// `:5,10s`, `:'<,'>s`, `:.,$s` -- an inclusive run of lines, 0-based,
    /// already resolved from the range the `:` line gave.
    Lines {
        /// First line.
        first: u32,
        /// Last line, inclusive.
        last: u32,
    },
}

/// Scope for `Effect::QuitEditor`. Mirrors vim's `:q` (close the active
/// pane; quit only when it is the last one) vs. `:qa` (quit the editor
/// regardless of how many panes / tabs are open). `:q` and `:qa` stay
/// distinct *commands* (separate registrations + aliases); `QuitScope`
/// is the one axis on which they differ, so the shared shutdown + dirty
/// guard stays in a single `Editor::do_quit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum QuitScope {
    /// `:q[!]` -- close the active pane when more than one is open;
    /// run the dirty guard and shut the editor only on the last pane.
    Pane,
    /// `:qa[!]` -- ignore pane / tab count; run the dirty guard and
    /// shut the editor outright.
    All,
}

/// How a form's submit or discard went, as the body reports it with
/// [`Effect::Form`] and an async completion with [`Effect::FormSettled`].
///
/// `form-mode` reads the outcome, not the effects around it, to decide
/// what follows: whether the form closes, is marked clean, or stays open
/// with the user's text. See `docs/dev/architecture/form-mode.md` §3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FormOutcome {
    /// Finished. A compose form closes; a view is marked clean.
    Done,
    /// Nothing here ends the form, and the body has said why: a refusal,
    /// a hand-off elsewhere, a yes/no question. The form stays open and
    /// modified, and a `:wq` does not quit.
    Kept,
    /// Work started that always reports back with
    /// [`Effect::FormSettled`]. A question that can be declined is
    /// [`Self::Kept`], never this: a declined question reports nothing, and
    /// a form left pending would refuse every later submit.
    Pending,
}

/// BC.8c: a UTF-16 code-unit column on a given line. LSP's default
/// position encoding counts UTF-16 code units, not bytes; converting to
/// Lattice's byte offset (`lattice_protocol::Position.byte`) needs the
/// target line's text, which only exists after the file is open. So
/// [`Effect::OpenBufferAtColumn`] carries this *unconverted* column for
/// the host to resolve post-open. Plain `u32`s — no `lsp_types` leak.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Utf16Pos {
    /// 0-based line.
    pub line: u32,
    /// 0-based column in UTF-16 code units (LSP's default encoding), not
    /// bytes.
    pub col: u32,
}

/// L7 (lsp-architecture.md §16): which LSP **navigation** request a
/// mode-owned nav chord (`K` / `gd` / `gD` / `gy` / `gI` / `gr` / `gx`)
/// wants the host to fire. Pure data — no `lsp_types`, no `lattice-lsp`
/// dependency — so it can ride inside the host-owned [`Effect::Lsp`]
/// boundary. `lsp-mode`'s `action_handlers()` closure returns
/// `Effect::Lsp(LspRequest::X)`; the host's `editor.lsp_request`
/// dispatcher maps each arm onto the existing (unchanged) async request
/// substrate (`lsp_hover_request` / `lsp_nav_request` /
/// `lsp_references_request` / `do_lsp_follow_link_at_cursor`). The
/// handler carries no position — the substrate reads live `Editor`
/// cursor/scroll, so the popup/jump anchors to the symbol the chord
/// fired on.
// Not `Copy` / `Eq` since RF.3b: `CodeActions` carries a `CommandRef`,
// whose `Args` is neither.
#[derive(Debug, Clone, PartialEq)]
pub enum LspRequest {
    /// `K` -- `textDocument/hover`.
    Hover,
    /// `gd` -- `textDocument/definition`.
    Definition,
    /// `gD` -- `textDocument/declaration`.
    Declaration,
    /// `gy` -- `textDocument/typeDefinition`.
    TypeDefinition,
    /// `gI` -- `textDocument/implementation`.
    Implementation,
    /// `gr` -- `textDocument/references`.
    References,
    /// `gx` -- follow the `textDocument/documentLink` covering the cursor.
    FollowLink,
    /// LR.2 (2026-08-11): `:lsp-references` -- the same
    /// `textDocument/references` query as [`Self::References`], landing
    /// at the **editable multibuffer** terminus instead of the picker.
    ///
    /// A data arm rather than a new `Effect` variant, per §16's grain:
    /// a further LSP surface adds an arm here, not a host `Action`, not
    /// a renderer classifier entry. The request, cancellation token,
    /// anchor stash and wake are the unchanged substrate; only what the
    /// drain does with the result differs.
    ReferencesView,
    /// LR.3 (2026-08-11): `gr` **inside** a references view — re-run the
    /// query at the view's stored origin and rebuild it in place.
    ///
    /// Distinct from [`Self::ReferencesView`] because the position it
    /// queries is different: this one must NOT read the live cursor.
    /// By the time a refresh fires the cursor sits inside the
    /// multibuffer, so querying there would ask about whatever symbol
    /// happens to be under it — a different question with a
    /// plausible-looking answer. The substrate reads the origin the
    /// view recorded when it opened.
    ReferencesViewRefresh,
    /// EP.6 (2026-08-11): `:lsp-references-to-error-list` — the same
    /// query, landing in the **error list** instead of a surface.
    ///
    /// A third terminus rather than a cache snapshot: unlike
    /// diagnostics there is no standing "current references" state to
    /// pull from, so the command must run the query.
    ReferencesToErrorList,
    /// `:lsp-code-action` and its kind-filtered peers (the `refactor`
    /// plugin's `:lsp-refactor`, `:refactor-extract`, `:refactor-inline`,
    /// and `cre` / `cri`) -- `textDocument/codeAction`, the
    /// result opening as a picker.
    ///
    /// `only` narrows the request to one kind family; `None` is every
    /// action. `on_selection` says which range to ask about: `true` when
    /// the command ran as `:'<,'>…`, so the range is the Visual selection
    /// the `:` line left (vim leaves Visual on `:`, so by the time the
    /// command runs the live selection is gone); `false` is the live
    /// Visual selection if one is up, else the cursor.
    CodeActions {
        /// The kind family to ask for, or every action.
        only: Option<CodeActionKindFilter>,
        /// Ask about the last Visual selection (`:'<,'>…`).
        on_selection: bool,
        /// RF.3b: the text to ask about — an operator's range. Wins over
        /// `on_selection` when both are given; `None` is the cursor, or the
        /// live Visual selection.
        range: Option<lattice_protocol::position::Range>,
        /// RF.3b: run when the server has nothing to offer — no server, a
        /// server whose advertised kinds exclude `only`, or an empty list.
        /// Never on an error or a hang (refactor.md §9.1). Not run if the
        /// text changed while the server was asked.
        otherwise: Option<CommandRef>,
    },
}

/// A registered command, by NAME, and the arguments to run it with — what
/// [`Effect::InvokeCommand`] carries, as a value another request can hold
/// (RF.3b: a code-action request's `otherwise`). A name rather than a
/// command id because a plugin cannot hold a host id.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandRef {
    /// A command name, resolved as `CommandRegistry::resolve` does (an ex
    /// alias such as `w` included); an action is dispatched with `args`, any
    /// other command with `args` parsed as its arguments. A name that
    /// resolves to nothing runs as an ex line, for native callers only: a
    /// plugin's name must resolve, to a command open to plugins.
    pub id: String,
    /// The command's arguments.
    pub args: crate::Args,
}

/// The words an [`Effect::OpenPrompt`] completes from, on `<Tab>`.
///
/// A list the caller hands over with the prompt, rather than a named source,
/// because the words belong to the moment the prompt opens: a file's tag
/// vocabulary, the properties an entry already has. The host matches it
/// natively, as the `:` line matches a plugin's published value list, so
/// `<Tab>` never calls back into whoever opened the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptCompletion {
    /// The candidates, in the order to offer them.
    pub values: Vec<String>,
    /// Characters that end one word and start the next, so a prompt that
    /// takes several (`:work:health:`, `a b c`) completes the word at the
    /// cursor rather than the whole line. Empty: the whole text before the
    /// cursor is the word.
    pub separators: String,
}

/// The kind families a code-action request can be narrowed to
/// ([`LspRequest::CodeActions`]). Each maps to an LSP `CodeActionKind`
/// prefix: a server's `refactor.extract.function` is an
/// [`Self::Extract`], and a [`Self::Refactor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeActionKindFilter {
    /// `refactor` -- every refactoring.
    Refactor,
    /// `refactor.extract` -- extract function / variable / constant.
    Extract,
    /// `refactor.inline` -- inline function / variable.
    Inline,
}

impl CodeActionKindFilter {
    /// The LSP `CodeActionKind` value this filter asks for.
    ///
    /// ```
    /// use lattice_grammar::effect::CodeActionKindFilter;
    ///
    /// assert_eq!(CodeActionKindFilter::Extract.lsp_kind(), "refactor.extract");
    /// ```
    pub fn lsp_kind(self) -> &'static str {
        match self {
            Self::Refactor => "refactor",
            Self::Extract => "refactor.extract",
            Self::Inline => "refactor.inline",
        }
    }

    /// Does an action of LSP kind `kind` belong to this family? A kind
    /// belongs when it is the family or a dotted child of it, so
    /// `refactor.extract.function` is an `Extract` and `refactorx` is
    /// nothing.
    ///
    /// ```
    /// use lattice_grammar::effect::CodeActionKindFilter;
    ///
    /// assert!(CodeActionKindFilter::Refactor.admits("refactor.inline"));
    /// assert!(!CodeActionKindFilter::Extract.admits("refactor.inline"));
    /// assert!(!CodeActionKindFilter::Refactor.admits("refactorx"));
    /// ```
    pub fn admits(self, kind: &str) -> bool {
        let family = self.lsp_kind();
        kind == family
            || (kind.len() > family.len()
                && kind.starts_with(family)
                && kind.as_bytes()[family.len()] == b'.')
    }

    /// What the echo calls an empty result: "no refactorings here".
    pub fn noun(self) -> &'static str {
        match self {
            Self::Refactor => "refactorings",
            Self::Extract => "extractions",
            Self::Inline => "inlinings",
        }
    }
}

/// Where in a target file an [`Effect::WriteToFile`] lands.
///
/// # Examples
///
/// ```
/// use lattice_grammar::effect::FileAnchor;
///
/// // A 3-line file: append inserts before line 3 (one past the last).
/// assert_eq!(FileAnchor::End.resolve_line(3), 3);
/// assert_eq!(FileAnchor::Start.resolve_line(3), 0);
/// assert_eq!(FileAnchor::Line(1).resolve_line(3), 1);
/// // Past the end clamps to append instead of failing.
/// assert_eq!(FileAnchor::Line(9).resolve_line(3), 3);
/// ```
///
/// A **position**, not a range, and the asymmetry with [`Effect::ApplyEdit`]
/// is the answer rather than an inconsistency to tidy away
/// (`cross-file-writes.md` §4).
///
/// For its own buffer a producer holds a document handle: it can read lines,
/// count them, and compute a range that means something. For another file it
/// holds nothing — it has never seen the bytes, so a range it invented would
/// be a guess. These are the three positions namable without reading, and
/// they are exactly the three archive, refile and capture need.
///
/// Insert-only also bounds the blast radius: it cannot silently destroy
/// content in a file the user was not looking at, where a range-carrying
/// primitive could on an off-by-one and the user would find out later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAnchor {
    /// After the last line — the common case. Archive, refile and capture all
    /// append by default.
    End,
    /// Before the first line.
    Start,
    /// Before this 0-based line. Past the end clamps to [`FileAnchor::End`]
    /// rather than erroring: a producer computing a line from a file it has
    /// not read can legitimately be off, and refusing to file the text at all
    /// is worse than filing it at the end.
    Line(u32),
    /// OB.9: replace the target's entire text, as one edit (one undo step in
    /// the target). For a file the producer generates whole — babel's
    /// `:tangle`. An unopened target is opened unlisted.
    Whole,
}

impl FileAnchor {
    /// The 0-based line an insert should happen *before*, given the target's
    /// line count.
    ///
    /// `line_count` is the number of content lines. `End` yields
    /// `line_count`, i.e. one past the last — which is what "append" means to
    /// the caller building a `Position`.
    pub fn resolve_line(self, line_count: u32) -> u32 {
        match self {
            FileAnchor::Start => 0,
            FileAnchor::End => line_count,
            // Clamp, per the variant's doc. `>=` and not `>`: a `Line` equal
            // to the count already means "past the last line", which is End.
            FileAnchor::Line(n) => n.min(line_count),
            // Where the replacement starts; the applier replaces to the end.
            FileAnchor::Whole => 0,
        }
    }
}

/// What a command asks the host to do. See the [module docs](self) for
/// the coordinate convention, which buffer an un-addressed variant acts on,
/// and which variants are host- vs. peer-applied.
///
/// # Contract for producers
///
/// - An `Effect` is a *request*; it cannot report failure back
///   (`apply_effect_host` returns nothing to the producer). Put anything that
///   must happen only after a write lands *after* it in an
///   [`Effect::Many`] -- a [`Effect::WriteToFile`] that fails stops the
///   rest of its batch.
/// - An evaluator that fails returns `Err` instead of an effect; nothing is
///   committed (see [`crate::CommandError`]).
/// - Async producers address their buffer explicitly
///   ([`Effect::CursorMoveIn`], [`Effect::ApplyEdit`]) rather than
///   assuming the focused one.
///
/// # Examples
///
/// ```
/// use lattice_grammar::{Effect, EchoLevel, Register, YankKind};
///
/// // `yy` on "hello": yank the line, tell the user nothing.
/// let yank = Effect::Yank {
///     register: Register::Unnamed,
///     content: "hello\n".into(),
///     kind: YankKind::Linewise,
///     explicit_yank: true,
/// };
///
/// // Effects compose; the host applies `Many` children in order.
/// let e = Effect::Many(vec![
///     yank,
///     Effect::Echo { level: EchoLevel::Info, text: "1 line yanked".into() },
/// ]);
/// assert!(!e.is_none());
/// assert!(Effect::None.is_none());
/// ```
#[derive(Debug, Clone)]
pub enum Effect {
    /// Nothing to apply; the chord is consumed. Read-only commands and
    /// commands whose work already happened return this. Not forwarded to
    /// the renderer.
    None,
    /// AP.0.2: the action DECLINES this chord — it did nothing, and the
    /// dispatcher should re-resolve the chord as if this action's keymap layer
    /// weren't present, falling through to the next binding (a lower-priority
    /// minor, the builtin/user layer, or Insert-mode self-insert). The
    /// `with-eval-after-load` of keymaps: a plugin action (auto-pair's manual
    /// close key / backspace) declines when it has nothing to do, so the key
    /// still does whatever else is bound (completion nav, a normal backspace, a
    /// user remap). Distinct from `None` (a no-op that CONSUMES the chord).
    Declined,
    /// Edits the grammar dispatcher has **already applied** to the focused
    /// document (the operator ran against the document actor). The host
    /// only routes the side effects: `DocumentChanged` (LSP `didChange`,
    /// syntax reparse, highlight shift, dot-repeat recording). It also
    /// moves the cursor to the first edit's `original_range.start` -- a
    /// following [`Effect::CursorMove`] / [`Effect::SelectionChange`] in
    /// the same [`Effect::Many`] overrides that.
    ///
    /// Not for code outside the dispatcher: an edit that has not been
    /// applied yet goes through [`Effect::ApplyEdit`].
    Edits(Vec<AppliedEdit>),
    /// CR.0: a generic "apply this edit to this buffer" primitive.
    ///
    /// Mode-contributed action handlers (the snippet / lsp
    /// `action_handlers()` pattern) compute an edit against their own
    /// state — a diff hunk get/put, a conflict resolution — and hand it
    /// back through this effect. The host applies `edit` to `target`,
    /// routing through the active-document pipeline (LSP `didChange` +
    /// syntax reparse + highlight shift) when `target` is the focused
    /// buffer, or the peer-buffer registry handle otherwise; when
    /// `cursor` is `Some`, it then parks the active cursor at that
    /// **position** (line + byte) — column-precise, so a plugin action
    /// (auto-pair) can place the caret *between* an inserted pair, not
    /// only at a row start (AP.2). Native row-start callers pass
    /// `Position::new(row, 0)`.
    ///
    /// Distinct from [`Effect::Edits`], which carries `AppliedEdit`s the
    /// grammar dispatcher already applied to the active document (routed
    /// only for side effects). `ApplyEdit` carries a *pending* `Edit` the
    /// host has yet to apply, addressed at an explicit `target`.
    ///
    /// The Effect *vocabulary* is the host boundary by design
    /// (`feedback_effect_vocabulary_is_host_boundary`): this lets a mode
    /// drive an arbitrary document edit without the host growing a
    /// feature-specific `Action` variant + `do_<x>` method per feature.
    ///
    /// **Deferred:** the host translates it into an `Action::ApplyEdit`
    /// queued on the outcome's `next_actions`, so it lands after the
    /// current effect batch has been applied, not in sequence with it.
    ApplyEdit {
        /// The buffer to edit. Need not be focused.
        target: lattice_core::BufferId,
        /// The pending edit: a half-open `(line, byte)` range in `target`'s
        /// current (pre-edit) coordinates, plus what replaces it.
        edit: lattice_protocol::edit::Edit,
        /// Where to leave the **active** cursor afterwards, in post-edit
        /// coordinates; `None` leaves it alone.
        cursor: Option<lattice_protocol::position::Position>,
    },
    /// XF.1: move text into a file the editor has not necessarily opened.
    ///
    /// Design: [`cross-file-writes.md`](../../../docs/dev/architecture/cross-file-writes.md).
    /// The primitive `org-archive-subtree`, `org-refile` and `org-capture`
    /// were all blocked on — every one of them is "take text from here and
    /// put it in a different file", and nothing in the vocabulary could say
    /// the second half. [`Effect::ApplyEdit`] addresses a `BufferId`, which a
    /// producer cannot learn for a file that has never been opened.
    ///
    /// **Through the document pipeline, not to disk.** The host resolves
    /// `path` to a buffer, opening it in the background if needed and REUSING
    /// it if it is already open. So an open target sees the edit, `u` covers
    /// it, and the LSP hears about it — a direct write would leave the buffer
    /// and the disk disagreeing with nobody told.
    ///
    /// **The target is left modified, not saved.** Emacs's `org-refile` and
    /// `org-archive-subtree` both do; a plugin that silently writes files is a
    /// larger authority than one that edits buffers, and should be an explicit
    /// later decision if it is ever wanted.
    WriteToFile {
        /// Absolute, or relative to the editor's working directory.
        ///
        /// When this effect arrives from a plugin it has already been checked
        /// against that plugin's `fs:write` grant AT THE BOUNDARY, where the
        /// provenance is still known — the host's applier deliberately cannot
        /// tell a plugin's effect from a native mode's, so the gate cannot
        /// live there (XF.4).
        path: std::path::PathBuf,
        /// Where in the target the text lands.
        anchor: FileAnchor,
        /// Inserted verbatim. A trailing newline is the producer's business.
        text: String,
        /// When present, this range is removed from the buffer the action ran
        /// in — and ONLY after the insert has landed.
        ///
        /// Folding the pair into one effect is what makes the bad outcome
        /// unrepresentable: as two effects, "insert succeeded, delete failed"
        /// duplicates the text and "delete succeeded, insert failed" LOSES
        /// it. The second is data loss from a keystroke. An effect cannot
        /// report failure at all (pinned by XF.0), so two ordered effects
        /// could not be made to depend on each other without changing every
        /// effect's signature.
        cut: Option<lattice_protocol::position::Range>,
        /// OR.10: create missing parent directories rather than refusing.
        ///
        /// **Off by default, and that default is the rule rather than caution.**
        /// The host refuses a missing parent because creating directories is a
        /// larger authority than creating a file, and a typo'd path must not
        /// silently build a tree ([`crate::Effect::WriteToFile`]'s applier says
        /// so in as many words). That stays true for every producer that does
        /// not ask.
        ///
        /// A producer asks when the directory is part of the *layout it owns*
        /// rather than something the user typed. org-roam's
        /// `daily/YYYY-MM-DD.org` is the case that forced this: the folder is
        /// named by an option with a default, no user ever types it, and
        /// without this the very first `:org-roam-dailies-today` on a fresh
        /// corpus fails — the one use where the feature has to work.
        ///
        /// Still bounded: a plugin's path is checked against its `fs:write`
        /// grant at the boundary before this is read, so asking widens what is
        /// created inside the grant and never what is reachable.
        create_parents: bool,
        /// OC.9: persist the target to disk once the write has landed, instead
        /// of leaving the buffer modified.
        ///
        /// **Off by default, and the default is the rule.**
        /// `cross-file-writes.md` §7 leaves a target open, listed and MODIFIED
        /// — which is what emacs's `org-refile` and `org-archive-subtree` do,
        /// and the user writes it themselves after reviewing. Every producer
        /// that does not ask keeps exactly that.
        ///
        /// A producer asks when its whole operation *is* "commit this
        /// somewhere". org-capture is that case, and emacs agrees loudly:
        /// `org-capture-finalize` runs
        /// `(unless (org-capture-get :no-save) (save-buffer))`, so saving is
        /// the default there and `:no-save` is the opt-OUT. The asymmetry with
        /// refile is not an inconsistency — a refile moves text you are
        /// looking at, a capture files text you are finished with.
        ///
        /// It is also what decides whether readers of the FILE ever see the
        /// write. The org agenda scans from disk, so an unsaved capture cannot
        /// appear in a refresh however correct the buffer is.
        ///
        /// §7 recorded a `save: bool` as **rejected** ("the answer is uniformly
        /// no, which is an easier thing for a user to know"). That argument was
        /// sound for the producers that existed when it was written and wrong
        /// for capture, whose entire contract is durability; the flag keeps the
        /// uniform answer for everyone who does not opt in, and the design doc
        /// records the reversal rather than dropping the paragraph.
        ///
        /// **Only after a landed insert**, and after any `cut`. The ordering
        /// `cut` documents extends here: a write that failed saves nothing, so
        /// this can never persist a half-applied effect.
        save: bool,
    },
    /// Replace the focused buffer's selection set; motions return this with
    /// a collapsed primary (`anchor == head`). The host moves the cursor to
    /// the primary's head. In Visual / Select mode it keeps the selection
    /// alive: a collapsed primary *extends* from the running Visual anchor
    /// (a motion), a non-collapsed one is adopted whole (a text object
    /// such as `viw`). Outside Visual only the cursor moves.
    SelectionChange(SelectionSet),
    /// Move the focused buffer's cursor to this `(line, byte)`.
    /// The semantically-clean cursor-only jump — use this for navigation
    /// chords (`]]`/`[[`, `]c`/`[c`, `]f`/`[f`) rather than overloading SelectionChange
    /// with a collapsed cursor. The host writes `editor.cursor`; in Visual /
    /// Select mode it also extends the selection from the Visual anchor to
    /// the new position, exactly as a motion would.
    ///
    /// Chord-time only. An async producer must use
    /// [`Effect::CursorMoveIn`]: by the time its result lands the focused
    /// buffer may be a different one.
    CursorMove(lattice_protocol::position::Position),
    /// MG.18d: [`Effect::CursorMove`] addressed at a **specific buffer** —
    /// the host moves the cursor only while `target` is the focused
    /// buffer, and drops the effect otherwise.
    ///
    /// The peer of [`Effect::ApplyEdit`]'s `target` field, for the
    /// cursor half. A chord-time `CursorMove` needs no target because the
    /// buffer it fired in *is* the focused one; an **async** producer has
    /// no such guarantee. Between a magit stage and the refresh that
    /// finishes it lie two git calls, and a `q` or `C-^` in that window
    /// would otherwise land the jump in whatever buffer the user moved
    /// to — a caret teleporting in a file they were about to type in.
    ///
    /// Dropping (rather than stashing for the buffer's return) is
    /// deliberate: the position was computed against content that will
    /// have been rebuilt again by the time focus comes back, and a
    /// stale jump is worse than none. Producers that want position
    /// restored on return use marks / position history, which are
    /// per-buffer by construction.
    ///
    /// Unlike `CursorMove` it does not touch a Visual selection.
    CursorMoveIn {
        /// The buffer `position` was computed against.
        target: lattice_core::BufferId,
        /// 0-based `(line, byte)` in `target`.
        position: lattice_protocol::position::Position,
    },
    /// Show `target` in the active pane at `position`, restoring the view
    /// `anchor` the jump list recorded with it: the jump list's landing.
    ///
    /// The host resolves the buffer's kind itself (activating a document,
    /// a terminal, a file tree or a help buffer each takes its own steps),
    /// leaves a focused popup first when `target` is not a help buffer, clamps
    /// the cursor and opens the folds over it. A terminal scrolls back to
    /// `anchor` rows above the live edge; every other buffer ignores it.
    /// A `target` that is no longer in the registry is dropped.
    ///
    /// Not a plugin effect: a plugin walks the jump list with
    /// `AppEffect::JumpHistoryBack` / `Forward`.
    ShowJump {
        /// The buffer to show.
        target: lattice_core::BufferId,
        /// 0-based `(line, byte)` in `target`.
        position: lattice_protocol::position::Position,
        /// The view state to restore beyond the cursor (a terminal's
        /// scrollback offset); `0` for none.
        anchor: u32,
    },
    /// Step the focused view's own back history one step: today the help
    /// popup's trail of followed links. Does nothing when the view has
    /// none (`JumpViews::back_depth` says how many steps there are).
    ///
    /// Not a plugin effect, like [`Effect::ShowJump`].
    ViewBack,
    /// Write text into a register (and the host's yank ring). Every
    /// operator that captures text emits one: yank, delete, change, `x`.
    ///
    /// The host always updates the unnamed register too, stores into
    /// `register` when it names one, and ignores the whole effect for
    /// [`Register::BlackHole`]. It moves no cursor and edits nothing.
    Yank {
        /// Destination register; [`Register::Unnamed`] when none was
        /// named with `"<x>`.
        register: Register,
        /// The captured text, verbatim. Linewise content ends with `\n`.
        content: String,
        /// Shape of the capture; decides how a later put lays it out.
        kind: YankKind,
        /// `true` when this write came from an explicit **yank** (`y`,
        /// `yy`, Visual `y`); `false` for the register writes that
        /// delete / change / `x` also perform. Drives the *yank-only*
        /// system-clipboard mirror (`clipboard.md` §5): the host mirrors
        /// to the OS clipboard only when this is an explicit yank (under
        /// the `clipboard` option) or the target is the `+`/`*` register,
        /// so an incidental delete never clobbers the clipboard.
        explicit_yank: bool,
    },
    /// Transition the modal state machine. Used by operators that change
    /// modes after committing edits (vim's `c` -> Insert, future `s`,
    /// `gv` reselect Visual, etc.).
    EnterMode(ModalState),

    // --- Ex-command effects (DESIGN.md §5.2.1) ---
    /// `:wa` / `:wall` -- write every modified file buffer, open or
    /// hidden, the active one included. Read-only buffers and those with
    /// no file are skipped. WE.4.
    ///
    /// Native-only: it has no WIT mirror yet, and its `to_wit` refuses it
    /// (the `LspRequest::ReferencesView` shape).
    SaveAllBuffers,
    /// `:w [path]` -- write the current buffer (to the given path, or the
    /// document's known path).
    ///
    /// Host-applied (works on the off-keystroke inbound path too). In an oil
    /// buffer it applies the listing's edits to the filesystem instead.
    SaveBuffer {
        /// Write-as target. A user-typed path: `~` expands and a relative
        /// path joins the editor's `:cd` directory. `None` writes the
        /// buffer's own file (an error echo if it has none).
        path: Option<PathBuf>,
    },
    /// `:q[!]` (`scope = Pane`) / `:qa[!]` (`scope = All`) -- quit.
    /// `force = true` ignores dirty state. The two are distinct
    /// *commands* but one *effect*: quit is a single host operation
    /// parameterized by scope, exactly as `force` is a parameter.
    /// `Pane` closes the active pane when more than one is open and
    /// only shuts the editor on the last pane (vim's `:q`); `All`
    /// ignores pane/tab count and shuts the editor outright (vim's
    /// `:qa`). The dirty guard (unless forced) is identical for both
    /// and lives once in `Editor::do_quit`.
    ///
    /// Peer-applied.
    QuitEditor {
        /// `!` -- skip the dirty-buffer guard.
        force: bool,
        /// Pane (`:q`) or whole editor (`:qa`).
        scope: QuitScope,
    },
    /// `:e[!] [path]` -- swap the current document for the file at `path`.
    /// With `path = None` reload from the document's existing path.
    /// `force = true` discards unsaved changes.
    ///
    /// Peer-applied. A file already open in another buffer is activated,
    /// not reloaded; naming the focused buffer's own file reloads it (and
    /// needs `force` when dirty); a directory opens a directory view.
    OpenBuffer {
        /// User-typed path (`~` and `:cd`-relative resolved by the host);
        /// `None` reloads the focused document from its own path.
        path: Option<PathBuf>,
        /// `!` -- allow a reload that discards unsaved changes.
        force: bool,
    },
    /// M.10.3 bug fix (2026-06-03): atomic "open file + position
    /// cursor." Used by mode-contributed jump handlers (search
    /// `<CR>`, lsp-references `<CR>`, future project-diff `<CR>`)
    /// so the cursor lands at the matched (row, byte) inside
    /// the newly-opened buffer on the FIRST render.
    ///
    /// Necessary because `Effect::SelectionChange` runs
    /// synchronously in the host's `handle_effect` (writes to
    /// `editor.cursor` against whatever buffer is active at
    /// that moment), while `Effect::OpenBuffer` is renderer-
    /// coupled — applied LATER by the TUI/GPUI peers via
    /// `do_edit`. The two can't be ordered to land cursor on
    /// the new buffer without an atomic step. The peer
    /// renderer's arm for this variant calls `do_edit` THEN
    /// `set_selections_blocking` in a single atomic block.
    ///
    /// Pre-fix, `<CR>` on a search hit opened the file but
    /// landed at (0,0) because the host's SelectionChange ran
    /// first (against the still-active multibuffer) and the
    /// later `do_edit` reset cursor for the freshly-loaded
    /// document.
    OpenBufferAt {
        /// As [`Effect::OpenBuffer`]'s `path`.
        path: Option<PathBuf>,
        /// Where the cursor lands in the opened buffer, 0-based
        /// `(line, byte)`. Closed folds around it are opened.
        position: lattice_protocol::position::Position,
        /// As [`Effect::OpenBuffer`]'s `force`.
        force: bool,
        /// CD.2: text for the buffer **only when the file is not on disk**.
        /// Reopening a file that exists never has its text replaced — a
        /// saved draft reopened must keep what was typed into it. The seed
        /// is an ordinary edit, so the buffer is modified and `:q` guards it.
        content: Option<String>,
        /// CD.2: a minor mode to activate alongside the major the path
        /// resolves, before the buffer is shown, so its keymap is live on
        /// the first keystroke. OC.7a's reason: a plugin mode has no
        /// `on_activate`, so this is how a guest gives its buffer chords.
        activate_minor: Option<String>,
    },
    /// LM.0: open `path` at `position` in a target pane —
    /// split / vsplit / new tab. The peer-applied sibling of
    /// [`Effect::OpenBufferAt`] with a pane target: its peer arm runs
    /// `Editor::prepare_open_target_pane(target)` (the picker-accept
    /// split sequence) then `Editor::open_buffer_at(path, position, …)`.
    ///
    /// `<CR>` (current pane) still returns plain [`Effect::OpenBufferAt`];
    /// this is what the listing majors' `<C-s>`/`<C-v>`/`<C-t>` chords
    /// return so a file lands in a new split / vsplit / tab. `target =
    /// Default` is equivalent to `OpenBufferAt` and kept for uniformity.
    ///
    /// Host/peer-only for now: no WIT mirror (a plugin opening in a split
    /// is a deliberate future WIT addition, see `boundary_effect`).
    OpenInTarget {
        /// As [`Effect::OpenBuffer`]'s `path`.
        path: Option<PathBuf>,
        /// Where the cursor lands, 0-based `(line, byte)`.
        position: lattice_protocol::position::Position,
        /// Which pane: current, new split, new vsplit, or new tab.
        target: lattice_core::ui::pane::OpenTarget,
    },
    /// LM.2: re-list an existing oil buffer `view` to `dir` in place —
    /// the peer-applied sibling of the directory-navigation half of the
    /// old `do_oil_follow` / `do_oil_navigate_up`. The applier reloads
    /// the directory snapshot (fs I/O), rewrites the buffer's rope, and
    /// resets cursor/scroll. `focus` is the entry name to land the cursor
    /// on afterwards (the came-from directory for `-` parent-navigation);
    /// `None` lands at the top (a `<CR>` descent into a child).
    ///
    /// Names `view` explicitly so many oil buffers stay independent: the
    /// applier touches only that buffer's dir/snapshot/rope (design §3.2).
    /// Host/peer-only — no WIT mirror.
    OilNavigate {
        /// The oil buffer to re-list.
        view: lattice_core::BufferId,
        /// The directory it now lists.
        dir: PathBuf,
        /// Entry name to put the cursor on after the re-list; `None` =
        /// first row.
        focus: Option<String>,
    },
    /// LM.2: toggle the expansion of file-tree `view`'s directory entry
    /// at `entry_index` (the row under the cursor), re-rendering the
    /// tree's rope — the peer-applied sibling of the directory half of
    /// `do_file_tree_follow`. Names `view` so trees stay independent.
    /// Host/peer-only — no WIT mirror.
    FileTreeToggle {
        /// The file-tree buffer.
        view: lattice_core::BufferId,
        /// 0-based index into the tree's current entry list (the row under
        /// the cursor). Out of range is a silent no-op.
        entry_index: u32,
    },
    /// BC.8c: open `uri` via the OS handler (`open` / `xdg-open` /
    /// `explorer`). Emitted by the LSP `window/showDocument` handler for
    /// `external: true` requests; generic enough to reuse for any "open
    /// this URL externally" need (`gx`, markdown / help external links).
    /// A plain URL string — no `lsp_types` leak into the grammar.
    /// **Host-applied** in `Editor::handle_effect`: the spawn is a host
    /// side-effect, and the showDocument bus drains off-keystroke through
    /// the generic inbound tick-callback (where peer-applied effects are
    /// not forwarded), so the work must run host-side.
    OpenExternalUri {
        /// Any URI the OS handler accepts (`https:`, `file:`, `mailto:`).
        /// A spawn failure is logged, not echoed.
        uri: String,
    },
    /// BC.8c: **host-applied** atomic open + optional UTF-16-column
    /// cursor placement. Unlike [`Effect::OpenBufferAt`] (peer-applied,
    /// carrying a pre-converted byte offset), this runs entirely in
    /// `Editor::handle_effect` so it works on the off-keystroke async
    /// path: server-initiated `window/showDocument` drains through the
    /// generic inbound tick-callback, where peer-applied effects are
    /// discarded — the open must happen host-side (as the retired
    /// `drain_inbound_show_documents` did via `do_edit`).
    ///
    /// `column = None` opens only, leaving the cursor where `do_edit`
    /// puts it (the no-selection showDocument case). `Some` positions the
    /// cursor at the UTF-16 code-unit column, converted to a byte offset
    /// against the opened line — the conversion needs the line text, which
    /// only exists post-open, which is why the column travels unconverted.
    OpenBufferAtColumn {
        /// As [`Effect::OpenBuffer`]'s `path`.
        path: Option<PathBuf>,
        /// Cursor target as an unconverted LSP position; `None` = open only.
        column: Option<Utf16Pos>,
        /// As [`Effect::OpenBuffer`]'s `force`.
        force: bool,
    },
    /// I5.1 (Claude Code IDE peer): spawn a child process in a new
    /// `BufferKind::Terminal` buffer, optionally injecting extra environment
    /// and activating a minor mode on the new buffer. Host-applied (the open is
    /// irreducibly `&mut Editor`): the host calls `do_terminal_spawn` with
    /// `cmd_line` + `env`, then activates `activate_minor` (a minor mode, by its
    /// mode-id name) on the spawned buffer when set. `:terminal` reaches the
    /// same host path via the host-side `AppEffect::TerminalSpawn`; this grammar
    /// variant lets crate-owned ex-commands — the IDE peer's `:claude`, which
    /// must inject `CLAUDE_CODE_SSE_PORT` + `ENABLE_IDE_INTEGRATION` — request
    /// the spawn through the Effect vocabulary (the host boundary) instead of a
    /// bespoke channel.
    SpawnTerminal {
        /// Command line (`program [args...]`); `None` spawns `$SHELL`.
        cmd_line: Option<String>,
        /// PC.2: working directory to spawn in, overriding the active buffer's
        /// project root for this spawn only.
        ///
        /// `lattice_terminal::SpawnConfig` has carried a `cwd` since the
        /// terminal shipped ("`None` = inherit parent's cwd"); this is the
        /// boundary catching up, so a producer that knows WHICH project it
        /// means can say so. `None` keeps PR.3's behaviour exactly: spawn at
        /// the active buffer's project root.
        ///
        /// Binding at spawn is what lets several projects coexist —
        /// `Command::cwd` applies once, so a shell already running is the OS's
        /// business and nothing resolved later can move it.
        cwd: Option<std::path::PathBuf>,
        /// Extra environment injected on top of the inherited parent env.
        env: Vec<(String, String)>,
        /// Minor mode to activate on the spawned buffer, by mode-id name (e.g.
        /// `"claude-code-mode"`); `None` leaves the buffer mode-bare.
        activate_minor: Option<String>,
    },
    /// D-fix.4 (Claude Code IDE peer): write raw bytes to the focused
    /// terminal's PTY. Host-applied (`do_terminal_input`, irreducibly
    /// `&mut Editor` + the terminal registry). The IDE peer's
    /// `:claude-interrupt` emits `TerminalInput(vec![0x1b])` to forward an
    /// `<Esc>` to the running `claude` CLI — `<Esc>` can't be sent by typing
    /// because the terminal's modal layer consumes it for Insert→Normal, so
    /// an ex-command is the only interrupt path. Targets the active pane's
    /// terminal (the focused claude session); a no-op (logged) when the
    /// active buffer isn't a terminal.
    TerminalInput(Vec<u8>),
    /// `:set <option>` -- the host parses the option spec; the closure
    /// just hands the raw text through.
    SetOption {
        /// Everything after `:set ` (`name`, `noname`, `name=value`,
        /// `name?`, ...). Parsed and validated by the host's config
        /// registry; a parse error is echoed and nothing is written.
        spec: String,
    },
    /// `:setlocal <option>` -- like `SetOption` but writes to the
    /// buffer-local override layer for the active buffer only, without
    /// touching the global config registry.
    SetLocalOption {
        /// Same syntax as [`Effect::SetOption`]'s `spec`.
        spec: String,
    },
    /// `:setglobal <option>` -- like `SetOption` but only writes the
    /// global config registry without updating any buffer-local override
    /// layers. Reads back the global value on `:setglobal name?`.
    SetGlobalOption {
        /// Same syntax as [`Effect::SetOption`]'s `spec`.
        spec: String,
    },
    /// `:noh[lsearch]` -- clear the hlsearch overlay.
    ClearSearchHighlight,
    /// `:colorscheme <name>` (T.9.b) -- swap the active theme by name.
    /// The host looks `name` up in `lattice_theme::builtin_themes()`
    /// and calls `ThemeRegistry::set_theme` (palette + override swap),
    /// then emits `RendererSignal::ThemeChanged` so both renderers
    /// rebuild their caches. An unknown name echoes a host-side error.
    /// The closure only packages the name (it has no registry access).
    SetColorscheme(String),
    /// Display a one-line message in the echo area. Also appended to
    /// `*messages*` and published as a message event; `Trace` / `Debug`
    /// are recorded but not shown.
    Echo {
        /// Severity; decides colour and whether it is shown.
        level: EchoLevel,
        /// The message. Keep it to one line.
        text: String,
    },
    /// L4b (lsp-architecture.md §15): show a cursor-anchored popup with
    /// the pre-formatted diagnostic lines for the cursor's line. The
    /// owning mode (`lsp-diagnostics-mode`) formats `lines` in its
    /// `gl` handler; the host shows them as help content under the
    /// `diagnostics.line` placement source, which floats at the cursor
    /// by default. Empty `lines` → host echoes
    /// "no diagnostics on line" instead of an empty popup. Each line is
    /// `(text, severity_rank)` where rank is Error = 0 … Hint = 3
    /// (matching `lattice_lsp`'s severity_rank); the host colours each
    /// popup line by its severity via the matching `Style::Diagnostic*`
    /// highlight.
    ShowDiagnosticsPopup {
        /// `(text, severity_rank)` per popup line; rank 0 = Error, 1 =
        /// Warning, 2 = Information, 3 = Hint.
        lines: Vec<(String, u8)>,
    },
    /// L7 (lsp-architecture.md §16): fire a mode-owned LSP **navigation**
    /// request (`K` / `gd` / `gD` / `gy` / `gI` / `gr` / `gx`). The
    /// owning `lsp-mode` `action_handlers()` closure decides *which*
    /// request via [`LspRequest`]; the host's `editor.lsp_request`
    /// dispatcher runs the (unchanged) async request substrate
    /// host-side. Host-applied — both renderers treat it as a
    /// host-handled no-op in their effect classifiers, and it neither
    /// mutates nor yanks. `LspRequest::FollowLink` is the one variant
    /// that yields `RendererSignal`s synchronously (open buffer / OS
    /// handler); the apply arm extends `out.renderer_signals`.
    Lsp(LspRequest),
    /// `:reg[isters]` -- the host formats and displays its own register
    /// state.
    EchoRegisters,
    /// `:marks` -- the host formats and displays its own mark state.
    EchoMarks,
    /// `:[%]s/pat/repl/[g]` -- run substitute over the given scope, one
    /// edit per changed line. Echoes the count, or `E486` when nothing
    /// matched.
    Substitute {
        /// Which lines.
        scope: SubstituteScope,
        /// A `fancy_regex` pattern (Rust regex syntax plus look-around and
        /// backreferences) -- not vim's regex dialect. Empty is an error.
        pattern: String,
        /// Replacement template; `$1` / `${name}` expand capture groups.
        replacement: String,
        /// `g` flag -- every match on a line, not just the first.
        global: bool,
    },
    /// `:g/pat/body` (and `:v/pat/body` with `inverted = true`).
    /// `body` is a pre-parsed [`CommandInvocation`] -- the parser
    /// front-end (`lattice-host::excommand`) compiles it once at
    /// `:g` parse time so the host doesn't re-parse per matching
    /// line, and so body parse errors surface before `:g` fires.
    ///
    /// Peer-applied. The host collects the matching lines from a snapshot
    /// first, then walks them **bottom-up**, placing the cursor at column 0
    /// of each and dispatching `body` there, so edits never shift a line
    /// still to be visited. No WIT mirror (`CommandInvocation` has none).
    Global {
        /// Matched as a **literal substring** today, unlike
        /// [`Effect::Substitute`]'s regex. Empty is an error.
        pattern: String,
        /// `:v` / `:g!` -- run on the lines that do *not* match.
        inverted: bool,
        /// The command to run on each selected line.
        body: Box<CommandInvocation>,
        /// `:5,10g` -- only lines within this inclusive 0-based run are
        /// considered. `None` is the whole buffer, `:g`'s default.
        lines: Option<(u32, u32)>,
    },
    /// `:d` -- delete the current line including its trailing newline.
    /// Distinct from the standard `delete` operator with a `CurrentLine`
    /// range, which preserves the newline (vim's `dd` semantics differ
    /// from `:d` -- §5.2.1).
    DeleteCurrentLine,
    /// `:{range}!cmd` -- filter lines through a shell command: the lines are
    /// the command's stdin and its stdout replaces them. The host runs it
    /// off-thread and applies the result as one undo step. No WIT mirror:
    /// running a subprocess is a capability a plugin does not get by
    /// returning an effect.
    FilterLines {
        /// The inclusive 0-based lines, already resolved from the range.
        /// `None` is every line (`:%!cmd`).
        lines: Option<(u32, u32)>,
        /// The command line, handed to the platform shell as written.
        /// `None` is the last command lines were filtered through
        /// (`:{range}!!`), which only the host's filter history knows.
        command: Option<String>,
    },
    /// `:describe-command <name>` (DESIGN.md §5.11). The host queries
    /// its `CommandRegistry` for the named entry and renders the
    /// metadata into a help overlay. Carried as a sentinel because
    /// the closure has no registry access.
    ///
    /// `anchor` (optional) tells the host to scroll the help to a
    /// named anchor after rendering -- used by the cmdline's
    /// arg-aware `<C-h>` to land on `arg:<name>` directly.
    DescribeCommand {
        /// Canonical name (`ex:write`, `motion:word-forward`) or an
        /// ex-command alias.
        name: String,
        /// Help anchor to scroll to, e.g. `arg:<name>`; `None` = top.
        anchor: Option<String>,
    },
    /// `:describe-buffer`. The host renders a snapshot of the current
    /// buffer's view-relevant state (path, language, modal, cursor,
    /// dirty, line count, ...).
    DescribeBuffer,
    /// `:apropos <pattern>`. The host runs a substring search over
    /// every registered `CommandSpec` (name + doc) and renders the
    /// matches.
    Apropos {
        /// Case-insensitive substring matched against names and docs.
        pattern: String,
    },
    /// `:describe-key <chord>` (DESIGN.md §5.11). The host queries
    /// its keymap registry for every binding of `chord` (a chord may
    /// appear in multiple modes -- Normal / Visual / Help, etc.) and
    /// renders them.
    DescribeKey {
        /// Canonical chord notation (`<C-w>v`, `gg`), as produced by the
        /// cmdline's chord-capture slot.
        chord: String,
    },
    /// `:keymap`. The host renders the full default keymap grouped by
    /// mode.
    ListKeymap,
    /// `:bn[ext]` -- cycle to the next open document buffer.
    BufferNext,
    /// `:bp[rev]` -- cycle to the previous open document buffer.
    BufferPrev,
    /// CD.1: show the buffer with this id in the active pane.
    ///
    /// The peer of [`Effect::ApplyEdit`]'s `target`: a plugin can edit a
    /// buffer it knows only by id, and this is how it shows one. Opening by
    /// path or by name cannot serve a buffer known only as an id — which is
    /// how a capture knows the buffer it was fired from.
    ///
    /// **Host-applied**, so it works on the off-keystroke paths too. An id
    /// that no longer names a buffer is a no-op logged at `debug!`: a buffer
    /// closing between an action and its effect is an ordinary race, not a
    /// producer bug.
    FocusBuffer(u32),
    /// How the form submit or discard that returned this went. Read by
    /// `form-mode`'s lifecycle in the host, which decides from it whether
    /// the form closes, is marked clean, or keeps the user's text; applied
    /// as an effect it does nothing. A submit body that reports none counts
    /// as [`FormOutcome::Kept`], so a wiring bug never costs the text.
    Form(FormOutcome),
    /// A pending form's work finished, or a question it asked was answered
    /// yes and acted on. Names its buffer because by then the user may be
    /// anywhere.
    ///
    /// **Host-applied**, so it works off-keystroke from an inbound bus.
    /// [`FormOutcome::Done`] finishes the form as its entry point would
    /// have (a compose form closes, wherever it is shown, without moving
    /// focus; a view is marked clean); [`FormOutcome::Kept`] leaves it open.
    /// [`FormOutcome::Pending`] here is a producer bug, logged and ignored.
    FormSettled {
        /// The form buffer.
        buffer: lattice_core::BufferId,
        /// [`FormOutcome::Done`] or [`FormOutcome::Kept`].
        outcome: FormOutcome,
    },
    /// Submit the active form: run its declared submit body and act on the
    /// outcome it reports. `C-c C-c`'s effect. A bare `:w` reaches the same
    /// lifecycle, except in a compose form backed by a file of its own,
    /// where `:w` writes the file and only this submits. **Host-applied.**
    /// Outside a form it echoes that there is nothing to submit.
    FormSubmit,
    /// Discard the active form: run its declared discard body, then close
    /// it. `C-c C-k`'s effect; `:q!` in a compose form reaches the same
    /// lifecycle. **Host-applied.** Outside a form it echoes that there is
    /// nothing to discard.
    FormDiscard,
    /// CD.3d: run a registered command after the effects before this one.
    ///
    /// An action is dispatched with `args` typed; anything else runs as an ex
    /// line. The picker's `invoke-command` outcome, as an effect.
    ///
    /// **Why an effect and not a host call.** A plugin's host calls run while
    /// its action runs — before the host applies any effect the action
    /// returns. Work that must happen only *after* a returned effect landed
    /// (capture deletes its draft only once the entry is filed) cannot be a
    /// host call; it goes here, after the effect it depends on. A write that
    /// does not land stops the batch, so this does not run.
    InvokeCommand {
        /// A registered command name. If it names a `CommandKind::Action`
        /// it is dispatched with `args`; any other registered command runs
        /// with `args` parsed as its arguments — never as a line of its own,
        /// so the command that runs is the one named (OB.3a). A name that is
        /// not registered (an alias, `w`) runs as an ex line; only native
        /// callers reach that, since a plugin's name must be registered and
        /// open to plugins.
        id: String,
        /// Arguments for the command (rendered onto the ex line in the
        /// ex-line case).
        args: crate::args::Args,
    },
    /// RF.4d: keep `range` of `target`'s text in place across every edit,
    /// under `id`, tinted with `element` while tracked. The document owns
    /// the range ([`lattice_core::tracked`]), so it follows edits from every
    /// path; the host paints it through the range-highlight registry, so no
    /// producer code runs per frame. Tracking an `id` again replaces it.
    ///
    /// A plugin's ids are minted in its own space at the boundary
    /// (`lattice-plugin-host`'s `plugin_range_id`), so a plugin cannot name
    /// another's range or one the editor tracks for itself.
    TrackRange {
        /// The buffer the range is in. Need not be focused.
        target: lattice_core::BufferId,
        /// The range's id.
        id: lattice_core::tracked::TrackedRangeId,
        /// The text to track, in `target`'s current coordinates.
        range: lattice_protocol::position::Range,
        /// The theme element whose background tints it; `None` for none.
        element: Option<String>,
    },
    /// RF.4e: expand the snippet `body` (TextMate / LSP syntax) over `range`
    /// of the active document, verbatim — no line re-indented — in one edit,
    /// and start its session, so a linked name is typed once at every site.
    /// The peer of [`Self::ExpandSnippetOver`], which names a registered
    /// snippet rather than carrying one.
    InsertSnippet {
        /// Replaced by the expansion, in the active document's current
        /// coordinates.
        range: lattice_protocol::position::Range,
        /// The snippet body.
        body: String,
    },
    /// RF.4d: stop tracking `id` in `target`, and drop its tint.
    UntrackRange {
        /// The buffer the range is in.
        target: lattice_core::BufferId,
        /// The range's id.
        id: lattice_core::tracked::TrackedRangeId,
    },
    /// `:ls` / `:buffers` -- render every open document buffer in a
    /// help-style view.
    ListBuffers,
    /// `:cd [path]` -- change the editor's working directory (what relative
    /// paths in `:e` / `:w` resolve against). The path is user-typed: `~`
    /// expands, relative joins the current `:cd` directory. `None` changes
    /// to the user's home directory.
    ChangeDir(Option<String>),
    /// `:pwd` -- print the current working directory.
    PrintWorkingDir,
    /// PR.2: `:project-root` -- print the active buffer's project root
    /// and which marker decided it. The introspection affordance for
    /// project resolution: "why is my terminal opening here" is
    /// otherwise only answerable by reading the source.
    PrintProjectRoot,
    /// `:b` with no arg -- open the vertico-style buffer switcher
    /// (DESIGN.md §5.9.7). The user types to filter, `<CR>` to
    /// switch. Type-aware completion in the cmdline can pre-fill
    /// the picker via `:b <prefix>` once that wiring lands; for now
    /// the no-arg form is the entry point.
    OpenBufferPicker,
    /// `:picker <source> [args...]` -- canonical picker entry
    /// point. Dispatches by `source` against the host's
    /// `PickerRegistry`. Unknown source ids surface as a
    /// host-side error echo; per-source arg shape is opaque to
    /// the grammar (the host re-parses `args` against the
    /// resolved source's `args_schema`). Short per-source
    /// aliases like `:files`, `:recent` emit this same effect
    /// with the appropriate `source` set so the trait-driven
    /// dispatch + MRU pipeline runs uniformly.
    OpenPicker {
        /// Registered picker-source name (`files`, `recent`, `grep`, ...).
        source: String,
        /// Raw whitespace-split arguments; the source re-parses them.
        args: Vec<String>,
        /// PC.1: root this picker resolves against, overriding the active
        /// buffer's project for this open only.
        ///
        /// **Why the CONTEXT and not an argument.** A `live` source
        /// (`grep`) re-queries through `on_query_changed`, which receives the
        /// query and the context and NOT the open's args — and the source is a
        /// shared `&self` generator with no per-open state. A root passed as an
        /// argument would therefore apply to the first query and silently
        /// revert to the workspace root on the next keystroke, which is worse
        /// than not having it. In the context it survives every re-query, and
        /// every root-sensitive source gets it without a per-source convention.
        ///
        /// `None` is the ordinary case: resolve from the active buffer, exactly
        /// as before.
        root: Option<std::path::PathBuf>,
        /// PC.11: this picker is being opened **to answer a question**, and
        /// the answer goes to the named command as its first argument.
        ///
        /// The picker's `FillCaller` outcome already means "hand this value
        /// to whoever opened me"; what it lacked was a destination a *plugin*
        /// can own. A guest owns none of the surfaces
        /// `lattice_picker::FillTarget` could name — not the document, not
        /// the `:` line, not a prompt — but it does own an ex-command, so
        /// that becomes the destination. [`Effect::OpenPrompt`]'s
        /// `on_submit_action` is the same shape for the same reason, and the
        /// asymmetry between the two (a guest could be handed a prompt's
        /// answer but not a picker's) is what this closes.
        ///
        /// **Not a flag that overrides the source's accept.** The source
        /// decides what accepting one of ITS candidates means; `file-pick`
        /// and `dir-pick` exist as separate sources precisely so that "supply
        /// a value" is a source's own decision rather than a caller's
        /// override. This names where a `FillCaller` lands, which is a
        /// question `FillTarget` already owns.
        ///
        /// `None` leaves the existing behaviour untouched: the target is
        /// whatever surface was captured at open.
        fill_action: Option<String>,
        /// CD.6a: text the picker's query starts with. For a static source it
        /// narrows the rows from the first frame, as emacs's `completing-read`
        /// initial input does; org-roam's node insert seeds it from the active
        /// region. `None` is an empty prompt (or a live source's own seed).
        query: Option<String>,
    },
    /// `:bd[elete][!]` -- close the active document buffer.
    /// `force = true` discards unsaved changes.
    BufferDelete {
        /// `!` -- close even if modified.
        force: bool,
    },
    /// `:Tree [path]` -- open a file-tree buffer rooted at `path`.
    /// Absent = the document's parent directory.
    OpenFileTree {
        /// Directory to root the tree at.
        root: Option<PathBuf>,
    },
    /// `:TreeClose` -- dismiss the file-tree buffer.
    CloseFileTree,
    /// `:Oil [path]` -- open an oil buffer for `path` (flat editable listing).
    /// Absent = current document's parent directory / cwd.
    OpenOil {
        /// Directory to list.
        dir: Option<PathBuf>,
    },
    /// LS.4: open oil on `dir` as a registered listing source lists it —
    /// a directory at a git revision, say — landing on the entry `focus`.
    ///
    /// `source` is an id a registered `OilSourceProvider` resolves
    /// (`lattice_listing::oil::OilSourceRegistry`); an id nobody claims is
    /// echoed as an error rather than falling back to the filesystem,
    /// which would show the working tree under a label that says
    /// otherwise. Host-applied, so a `Many` can act on the listing after
    /// opening it. Host/peer-only — no WIT mirror.
    OpenOilSource {
        /// The source's id.
        source: String,
        /// Directory to list, absolute.
        dir: PathBuf,
        /// Entry to put the cursor on; `None` = first row.
        focus: Option<String>,
    },
    /// LS.4: apply `effect` in a new split, vsplit or tab — the pane
    /// `target` names is made and focused first.
    ///
    /// [`Effect::OpenInTarget`] does this for a path; this is the same
    /// for anything else that opens a buffer, so a listing whose entries
    /// are not files (a revision's tree opens a file *at the revision*,
    /// a synthetic buffer) still honours `<C-s>` / `<C-v>` / `<C-t>`.
    /// Host-applied. Host/peer-only — no WIT mirror.
    InTarget {
        /// Where.
        target: lattice_core::ui::pane::OpenTarget,
        /// What to do there.
        effect: Box<Effect>,
    },
    /// `:describe-option NAME` -- render the option's metadata in
    /// a help view.
    DescribeOption {
        /// Option name as used with `:set`.
        name: String,
    },
    /// `:describe-element NAME` / `:describe-face NAME` (T.9.d) --
    /// render a registered theme element's metadata in a help view:
    /// owner, doc, the authoring (reference-form) `StyleSpec` default
    /// (palette keys + inherit parent), and the concrete resolved
    /// `Style`. The introspection counterpart of `:describe-option` /
    /// `:describe-mode` for theme elements. The host reads the
    /// `ThemeRegistry::describe` snapshot; an unknown name echoes an
    /// error.
    DescribeElement {
        /// Theme element name (`modeline.mode`, `diagnostic.error`, ...).
        name: String,
    },
    /// `:options` -- list every registered option.
    ListOptions,
    /// `:describe-plugin-api [<seam>]` (PI.2) -- render the plugin-API
    /// catalog. With `seam` = an interface name (`host-services`,
    /// `picker-source`, ...), render that one interface's functions +
    /// direction + capability. Without, render the same as
    /// `:list-plugin-apis`. The catalog is derived from `wit/` at build
    /// time (`lattice-plugin-api`); the host holds no plugin runtime.
    DescribePluginApi {
        /// WIT interface name; `None` lists every interface.
        seam: Option<String>,
    },
    /// `:list-plugin-apis` (PI.2) -- list every plugin-API interface the
    /// `wit/` package exposes, one row per interface (name + direction +
    /// capability + function count).
    ListPluginApis,
    /// `:export-plugin-api [markdown|json]` (PI.2b) -- dump the whole
    /// plugin-API catalog into a savable synthetic buffer (`*plugin-api.md*`
    /// / `*plugin-api.json*`) the author saves with `:w <path>`. `format`
    /// defaults to markdown; `json` selects the machine-readable form. The
    /// host owns the dump + buffer open (the `OpenSyntheticBuffer` pattern).
    ExportPluginApi {
        /// `"markdown"` (the default when `None`) or `"json"`.
        format: Option<String>,
    },
    /// `:list-commands` (PI.3) -- enumerate every registered command grouped
    /// by source layer (built-in / user config / plugin / ...). The one
    /// introspection enumeration the help family was missing; a plugin group
    /// resolves the plugin id to its manifest name where the host knows it.
    ListCommands,
    /// `:describe-plugin <name>` (PI.4, Facet B) -- render one loaded plugin's
    /// own documentation + contributions. The doc comes from the plugin
    /// (embedded WIT world doc / manifest `doc`), resolved once at load. Unknown
    /// / no-plugin-loaded echoes an error. Loaded-plugin enumeration is
    /// Phase-8-gated; the surface + registry seam exist now.
    DescribePlugin {
        /// The plugin's manifest name.
        name: String,
    },
    /// `:list-plugins` (PI.4) -- list every loaded plugin (name + doc summary).
    /// Empty until the Phase-8 loader populates the registry.
    ListPlugins,
    /// `:hover [text]` -- open a hover popup at the cursor with
    /// `text` as the markdown body. A manual / testing entry point; LSP
    /// hover (`K`) goes through [`Effect::Lsp`] instead.
    OpenHover {
        /// Markdown body of the popup.
        markdown: String,
    },
    /// Dismiss the active popup, whatever its content. Content-agnostic
    /// (routes through `dismiss_popup`); produced today by `:HoverClose`.
    ///
    /// **This is the USER's verb — "close what I am looking at".** It is the
    /// right one for a key the user pressed (`:popup-dismiss`, magit's `q`,
    /// answering a permission prompt), because the popup they mean is the one
    /// on screen by definition. It is the WRONG one for a mode dismissing on
    /// its own schedule — see [`Effect::DismissPopupNamed`].
    DismissPopup,
    /// Dismiss the active popup **only if it is the named one** — a no-op
    /// otherwise.
    ///
    /// `name` is the popup buffer's synthetic name, the same string
    /// [`Effect::OpenPopup`] was given.
    ///
    /// **Why the pair exists.** There is one popup slot
    /// (`Editor::popup_buffer`), so [`Effect::DismissPopup`] means "close
    /// whatever is in it". For a keypress that is exactly right. For a
    /// BACKGROUND dismissal it is a bug waiting to be written: between the
    /// moment a mode decided to close its popup and the moment the effect is
    /// applied, the slot may hold someone else's — and the mode closes that
    /// instead, silently, with nothing in the type to warn it.
    ///
    /// Which-key wrote that bug. Its timer-driven dismissal fired on every
    /// resolved chord, so any two-key sequence typed faster than the popup
    /// delay (`zz`, `gg`, `dd`, `ci"`) tore down whatever hover or diagnostic
    /// popup happened to be showing. Naming the target makes the stale case a
    /// no-op instead of a wrong action.
    ///
    /// **Rule of thumb:** a dismissal the user asked for is
    /// [`Effect::DismissPopup`]; a dismissal a mode decided on is this.
    DismissPopupNamed {
        /// The popup buffer's synthetic name.
        name: String,
    },
    /// Show a popup overlay at `placement` with the given `focus`
    /// (popup-api.md §4.3). Content-agnostic and data-only: the host
    /// idempotently ensures a popup buffer named `name` under major mode
    /// `mode_id` (`Editor::open_popup_named`) and the owning mode's
    /// `on_activate` projects the content. Name-based, not id-based, because
    /// the emitters (the `:ai-permission` ex-command, the async tick callback)
    /// have no host access to register a buffer and supply a `BufferId` — a
    /// name keeps the effect vocabulary the host boundary, like
    /// `OpenSyntheticBuffer`.
    OpenPopup {
        /// Synthetic name of the popup buffer; reused if it exists. Also
        /// the key [`Effect::DismissPopupNamed`] matches on.
        name: String,
        /// Major mode for the buffer, by mode-id string; must be registered.
        mode_id: String,
        /// Where the popup floats (cursor-anchored, centred, ...).
        placement: lattice_core::ui::popup::PopupPlacement,
        /// Whether the popup takes keyboard focus.
        focus: lattice_core::ui::popup::PopupFocus,
    },
    /// `:help [topic]` -- open a free-form help topic. With no
    /// topic the host renders the index (`docs/user/README.md`
    /// equivalent); with a topic the host looks it up in its
    /// help-topic registry and surfaces the body in a help
    /// buffer. Unknown topics echo an error.
    OpenHelpTopic {
        /// Topic name; `None` opens the index.
        topic: Option<String>,
    },

    /// Follow the help link under the cursor: a topic, a command, a chord, an
    /// ex line or a file the help buffer (or the dashboard) links to.
    ///
    /// `help-mode`'s `<CR>`. It was an input-layer gate on the buffer KIND
    /// (`Help` / `Dashboard`) that ran before any keymap, so a popup whose
    /// major mode bound `<CR>` itself (`ai-permission-mode`'s option select)
    /// never received it. Owned by the mode, the chord is shadowed by a
    /// mode that binds it, like any other. The links live host-side, so the
    /// host applies it; host-only at the plugin boundary.
    FollowHelpLink,

    /// `:diagnostics` -- render every workspace diagnostic in a
    /// help-style buffer with clickable per-entry source links
    /// (Phase 4.1.d.iv). The host queries its
    /// `LspSupervisor::diagnostics()` layer and formats.
    ListDiagnostics,
    /// CM.8: `:clist` / `:cl` — open the error list in a fuzzy
    /// picker (the flat browse-and-jump surface, parallel to
    /// `:diagnostics`). Complements `:cnext` (step) and `:copen` (the
    /// `*problems*` multibuffer). Host builds it from `Editor::error_list`.
    ListErrors,
    /// `]d` / `:diag-next` -- move the cursor to the
    /// next diagnostic in the active buffer. Wraps to top.
    NextDiagnostic,
    /// `[d` / `:diag-prev` / `:cprev` -- move the cursor to the
    /// previous diagnostic in the active buffer. Wraps to
    /// bottom.
    PrevDiagnostic,

    /// `:lsp-log [server]` (Phase 4.1.g) -- open the subsystem
    /// log buffer (`*lsp*`) when `server_id` is None, or the
    /// per-server log (`*lsp:<server>*`) when set.
    OpenLspLog {
        /// Server id (as in `:lsp-status`); `None` = the subsystem log.
        server_id: Option<String>,
    },
    /// `:ai-log [provider]` (AI-1b) -- open the per-session AI log
    /// buffer (`*ai:<provider>:<index>*`). With no known session,
    /// echoes an info hint; with exactly one, opens it directly; with
    /// more (optionally narrowed by the `session` provider
    /// prefilter), raises a picker. Peer-applied via the host's
    /// `do_open_ai_log`, exactly like [`Effect::OpenLspLog`]. The
    /// `lattice-ai` crate owns the `:ai-log` binding + this
    /// emission; the host owns only the generic
    /// `ensure_named_synthetic_document` + `AiLogMode` open.
    OpenAiLog {
        /// Provider-prefix filter over known sessions; `None` = all.
        session: Option<String>,
    },
    /// Open (or focus) a named synthetic buffer under a given major mode --
    /// the generic primitive behind provider-owned buffer views (e.g. the
    /// `ai-conversation` `*ai:opencode*` buffer). The emitter (a mode's
    /// command handler) supplies the buffer name + the mode id; the host owns
    /// only the generic `ensure_named_synthetic_document` open, so no
    /// provider-specific host method is added. `mode_id` is the mode's string
    /// id (`ModeId::new(&mode_id)`); the mode must be registered at boot.
    ///
    /// OC.7a adds `content` / `cursor` / `activate_minor`. A native mode fills
    /// its own buffer from `on_activate`; the `modes` WIT seam is
    /// declaration-only, so a PLUGIN mode has no such hook and a guest emitting
    /// this got a buffer it could never put text in. `Effect::ApplyEdit` is not
    /// the way out either — it names a `target` buffer id this effect does not
    /// hand back. All three are `None` for every pre-OC.7a emitter.
    OpenSyntheticBuffer {
        /// Buffer name (`*ai:opencode*`); an existing buffer of that name is
        /// focused rather than recreated.
        name: String,
        /// Major mode id; must be registered at boot.
        mode_id: String,
        /// Seed text, applied BEFORE the buffer is shown so the first frame is
        /// the finished one. Ignored when the buffer already existed — a
        /// re-open must not overwrite what the user has typed, which is the
        /// difference between reopening a capture and losing one.
        content: Option<String>,
        /// Where to leave the caret in `content` (org capture's `%?`).
        /// Out-of-range is clamped, not refused: a template whose `%?` sits
        /// past its own text is a template bug that must not cost the capture.
        cursor: Option<lattice_protocol::position::Position>,
        /// A minor to activate alongside the major. Mirrors
        /// `Effect::SpawnTerminal`'s `activate_minor` and exists for the same
        /// reason — the interesting behaviour rides a general-purpose major.
        activate_minor: Option<String>,
    },
    /// Show a buffer **without moving focus to it**: emacs's
    /// `display-buffer`, where the opens are `switch-to-buffer`.
    ///
    /// For output that lands while the user works somewhere else: an LLM
    /// answer about the code under the caret, or an export finishing seconds
    /// after its chord. A window that moves under the keys loses them.
    ///
    /// It is a host-chosen open, so it is placed as every one is
    /// (`Editor::display`): a pane already showing the buffer, in any tab, is
    /// left as it is; else the first placement rule matching `source` and the
    /// buffer places it; else `placement`. A synthetic buffer placed in a new
    /// pane reuses a non-active pane of this tab whose major is its own, so a
    /// second answer replaces the first instead of adding a split per
    /// request.
    ///
    /// The buffer is opened through the ordinary open (modes, autoread and
    /// language servers as for any open), then focus returns to the pane and
    /// tab it was in, within one application, so nothing is drawn in between.
    /// A file that cannot be opened leaves the layout as it was. Host-applied:
    /// posts drain host-side, where peer arms never run.
    DisplayBuffer {
        /// What to show. Boxed: a synthetic buffer carries five fields, and
        /// inline it would make this the largest variant and every `Effect`
        /// the size of it.
        content: Box<lattice_core::ui::display::DisplayContent>,
        /// What kind of output it is, for placement rules to match on.
        source: lattice_core::ui::display::DisplaySource,
        /// Where, when no pane shows it and no rule places it.
        placement: lattice_core::ui::display::Placement,
    },
    /// Replace the current tab's panes, or open new tabs, with a layout, in
    /// one publish (`Editor::apply_layout`). A spec that does not validate is
    /// refused whole and echoed; a pane whose content cannot be shown gets an
    /// empty buffer and is reported, the rest applying regardless. Each
    /// `Command` pane's command runs in that pane after the layout is built.
    /// Host-applied, so a `Many` that applies and then acts runs in order.
    ApplyLayout {
        /// The layout. Boxed: a tree of panes is far larger than the other
        /// variants.
        spec: Box<lattice_core::ui::layout::LayoutSpec>,
        /// Where its tabs go.
        target: lattice_core::ui::layout::ApplyTarget,
        /// Apply only over the current tab as this version: set by a layout
        /// computed from a snapshot of it, so one that changed since is
        /// refused rather than losing the panes the snapshot did not see.
        if_unchanged: Option<lattice_core::ui::layout::TabVersion>,
    },
    /// Publish `publisher`'s placement rules for one tier, replacing the set
    /// it last published there (`PlacementRules::publish`); an empty list
    /// leaves it none in that tier. A set that does not compile is refused
    /// whole and echoed, the one before it staying in force. Host-applied:
    /// rules are matched on the host's open path, never by calling a plugin.
    SetPlacementRules {
        /// Whose set this is; for a plugin, its manifest id, set by the
        /// boundary rather than the guest. A set goes when its publisher
        /// unloads.
        publisher: String,
        /// Which tier it is consulted in.
        tier: lattice_core::ui::display::RuleTier,
        /// The rules, in the order they are tried.
        rules: Vec<lattice_core::ui::display::PlacementRule>,
    },
    /// Withdraw every rule set `publisher` published, in every tier but the
    /// host's. Host-only, with no WIT mirror: the plugin loader sends it
    /// when a plugin unloads, through the same ordered path as a plugin's
    /// posted effects, so a reloaded plugin's new rules always land after
    /// its old ones are gone.
    WithdrawPlacementRules {
        /// Whose sets go.
        publisher: String,
    },
    /// MG.50: [`Effect::OpenSyntheticBuffer`] + cursor placement, in one
    /// step.
    ///
    /// The synthetic peer of [`Effect::OpenBufferAt`], and it exists for
    /// exactly the same reason: the open is peer-applied while a cursor
    /// effect runs host-side against whatever buffer is active at that
    /// moment, so `Many([open, move])` cannot land the caret on a buffer
    /// that does not exist yet. Emitted by magit's `<CR>`, which opens a
    /// staged blob at the line the cursor was reading in the diff.
    OpenSyntheticBufferAt {
        /// As [`Effect::OpenSyntheticBuffer`]'s `name`.
        name: String,
        /// As [`Effect::OpenSyntheticBuffer`]'s `mode_id`.
        mode_id: String,
        /// Cursor target in the opened buffer, 0-based `(line, byte)`.
        position: lattice_protocol::position::Position,
    },
    /// `:reload-config` -- read the config files again and re-apply them,
    /// then reload `[plugins]` and `init.rs`, in boot's order. The host reads
    /// the files off the editor thread and applies what it derives from them
    /// when the reading lands; see `config-and-init.md` §6a.
    ReloadConfig,
    /// `:messages` -- open the `*messages*` buffer (the emacs
    /// `*Messages*` analogue). Renders a chronological view
    /// of every echo / minibuffer notification; live-tails as
    /// new entries arrive via the typed event bus.
    OpenMessages,
    /// `:dashboard` -- open (or re-compose + activate) the
    /// `*dashboard*` launch page. The applier reads config, composes
    /// the enabled sections via the crate-owned `DashboardRegistry`
    /// service, and seeds a read-only `BufferKind::Dashboard` buffer.
    /// See `docs/dev/architecture/dashboard.md` §9.
    OpenDashboard,
    /// `:lsp-trace <server>` -- pure toggle of JSON-RPC tracing
    /// for the server. The trace buffer is opened separately via
    /// `:lsp-trace-log <server>` so peeking mid-stream doesn't
    /// flip the toggle off.
    ToggleLspTrace {
        /// Server id (as in `:lsp-status`).
        server_id: String,
    },
    /// `:lsp-trace-log [server]` -- open the JSON-RPC trace ring
    /// (`*lsp:<server>:trace*`) in the active pane via the
    /// vertico picker (Phase 3). No arg = picker over every
    /// running instance; arg = pre-filter; single match short-
    /// circuits the picker. Independent of the trace toggle.
    OpenLspTraceLog {
        /// Server-id filter; `None` = pick among all running servers.
        server_id: Option<String>,
    },
    /// `:lsp-status` -- render every running server (id, root,
    /// pid, uptime, capability summary) in a help-style buffer.
    LspStatus,
    /// EP.4 (2026-08-10): `:lsp-diagnostics-to-error-list` -- pull the
    /// current published diagnostics into the error list's `Lsp` slice
    /// on demand.
    ///
    /// The manual peer of the live feed gated by
    /// `lsp.diagnostics-to-error-list`. Useful when that option is off,
    /// and as a forced refresh after a server restart when it is on.
    /// Echoes the entry count, because this surfaces what servers have
    /// *published* -- not a workspace scan -- and an empty result must
    /// not be misread as a clean tree.
    LspDiagnosticsToErrorList,
    /// `:lsp-server-log` -- picker-style listing of every running
    /// server actor with workspace root + buffer count +
    /// capability summary, each row carrying `exec:` links to
    /// the per-server log + trace buffers. Use vim search
    /// (`/query`) to filter rows; press `<CR>` on a link to
    /// open. A real fuzzy picker arrives with the bundled
    /// fuzzy-finder plugin (Phase 8b).
    LspServerLogListing,
    /// `:lsp-restart <server>` -- ask the LSP supervisor to restart the
    /// server. Runs asynchronously on the LSP runtime; the outcome is
    /// written to the LSP log.
    LspRestart {
        /// Server id (as in `:lsp-status`).
        server_id: String,
    },
    /// `:lsp-progress-cancel [server]` -- send
    /// `window/workDoneProgress/cancel` for every active,
    /// cancellable progress entry on the named server (or, with
    /// no arg, on every server currently attached to the active
    /// buffer). Non-cancellable entries are left alone — the
    /// host's cancel is best-effort regardless. 4.4.c.
    LspProgressCancel {
        /// Server id; `None` = every server attached to the active buffer.
        server_id: Option<String>,
    },
    /// 4.4.e: `:lsp-expand-region` -- structural smart-
    /// expansion. First invocation fires `textDocument/selectionRange`
    /// at the cursor; each subsequent invocation walks one
    /// `parent` step outward in the cached chain. Enters Visual
    /// mode with the resolved range as the selection.
    LspExpandRegion,
    /// 4.4.e: `:lsp-shrink-region` -- inverse walk through the
    /// cached selection-range chain. No-op when the chain is
    /// empty / at the innermost step.
    LspShrinkRegion,
    /// `:lsp-log-level [server] <level>` -- set the subsystem-
    /// wide default min level (when `server_id` is None) or a
    /// per-server override.
    SetLspLogLevel {
        /// Server id; `None` = the subsystem-wide default.
        server_id: Option<String>,
        /// `trace`, `debug`, `info`, `warn` / `warning` or `error`; anything
        /// else is echoed as an error.
        level: String,
    },
    /// `:lsp-log-clear [server]` -- drop the ring's records.
    /// `None` clears the subsystem-wide ring; a server id
    /// clears that ring.
    LspLogClear {
        /// Server id; `None` = the subsystem-wide ring.
        server_id: Option<String>,
    },
    /// `:lsp-symbols` -- open a picker over the active document's
    /// LSP symbol outline (`textDocument/documentSymbol`). Phase
    /// 4.2.e.
    LspDocumentSymbol,
    /// `:lsp-workspace-symbol [query]` -- open a picker over
    /// workspace-scoped symbols matching `query` (server-side
    /// substring filter). Phase 4.2.f.
    LspWorkspaceSymbol {
        /// Query sent to the server; empty asks for everything.
        query: String,
    },
    /// `:lsp-incoming-calls` -- 4.5.a. Prepares call-hierarchy
    /// items at the cursor, fans out `callHierarchy/incomingCalls`
    /// for the first item, opens the merged caller list as a
    /// vertico picker. "Who calls this function?"
    LspIncomingCalls,
    /// `:lsp-outgoing-calls` -- 4.5.a. Symmetric peer of
    /// `LspIncomingCalls`. "What does this function call?"
    LspOutgoingCalls,
    /// `:lsp-supertypes` -- 4.5.b. Same shape as
    /// `LspIncomingCalls` but for type relationships: prepares
    /// type-hierarchy items, fans out
    /// `typeHierarchy/supertypes`, opens the picker. "What
    /// does this type subtype?"
    LspSupertypes,
    /// `:lsp-subtypes` -- 4.5.b. Symmetric peer of
    /// `LspSupertypes`. "What subtypes this type?"
    LspSubtypes,
    /// `:lsp-moniker` -- 4.5.g. Fires `textDocument/moniker`
    /// at the cursor; echoes the resulting moniker list
    /// (scheme + identifier + unique level + optional kind).
    /// Useful for indexers (SCIP / LSIF) + cross-repo
    /// navigation; the result surfaces as a one-line
    /// summary, not a picker.
    LspMoniker,
    /// `:lsp-code-lens` -- 4.5.d. Open a picker over the
    /// cached `textDocument/codeLens` entries for the active
    /// buffer. Accept routes the chosen lens's `command`
    /// through `workspace/executeCommand` (after a lazy
    /// `codeLens/resolve` if the lens arrived without a
    /// command).
    LspCodeLens,
    /// `:lsp-color-presentation` -- 4.5.e. At the cursor,
    /// look up the color literal in the per-buffer
    /// `documentColor` cache and fire
    /// `textDocument/colorPresentation` to fetch alternative
    /// formats (named, rgb(), hex, etc.). Open a picker;
    /// accept splices the chosen alternative.
    LspColorPresentation,
    /// `:lsp-format` -- run `textDocument/formatting` on the highest-
    /// priority server with `documentFormattingProvider` and
    /// apply the returned edits as one undo unit. Phase 4.3.
    LspFormat,
    /// IN.8b: `:format` -- format the whole buffer through the
    /// availability cascade (LSP if a server advertises formatting,
    /// otherwise `formatprg` or the built-in per-language table).
    ///
    /// Distinct from `LspFormat`, which is LSP-only by name and stays
    /// that way. `:format` is the LSP-INDEPENDENT command, which is
    /// why its generic name satisfies the ex-command naming rule
    /// rather than violating it: that rule exists because a generic
    /// name implies "works regardless of LSP", and this one does.
    Format,
    /// `:lsp-format-range` -- run `textDocument/rangeFormatting`
    /// over the active Visual selection (when in Visual mode)
    /// or the supplied line range. Apply edits atomically.
    /// Phase 4.3.
    LspFormatRange,
    /// `:lsp-signature-help` (or trigger-character driven). Send
    /// `textDocument/signatureHelp` to attached servers; first
    /// non-empty response renders into the hover popup.
    LspSignatureHelp,
    /// `:lsp-complete` -- fire `textDocument/completion` at the
    /// cursor and open the merged item list as a vertico
    /// picker. Phase 4.2.g.
    LspComplete,
    /// `:lsp-rename <new-name>` -- run textDocument/prepareRename
    /// (when advertised) then textDocument/rename; apply the
    /// returned WorkspaceEdit as one undo unit across every
    /// affected buffer. Phase 4.3.
    LspRename {
        /// The new identifier.
        new_name: String,
    },
    /// SN.3c.1: direct snippet expansion over a known trigger
    /// range. The mode-owned `<C-x><C-s>` handler
    /// (`snippet-mode`'s `action_handlers()`) does the word-prefix
    /// scan and emits this with `replace_range = token-start..cursor`;
    /// the **host** owns resolution + expansion (language detection,
    /// registry lookup, variable render, buffer splice + session
    /// install) via `Editor::expand_snippet_from_range`. A deliberate
    /// first-party effect: the typed `Effect` enum stays a host-owned
    /// vocabulary (`feedback_effect_vocabulary_is_host_boundary`) —
    /// the mode owns the *trigger*, the host owns the *expansion
    /// mechanics*. No-op (quiet info echo) when no snippet matches the
    /// prefix.
    ExpandSnippet {
        /// The trigger text to replace, half-open `(line, byte)` range on a
        /// single line of the focused buffer; its text is the prefix looked
        /// up (active language first, then `*`).
        replace_range: lattice_protocol::position::Range,
    },
    /// Expand the snippet `snippet` over `range` of the focused buffer, the
    /// range's text becoming its `$TM_SELECTED_TEXT` (snippet-integrity
    /// SI.10). What `gS{motion}` ends in, once a snippet is picked; any
    /// caller that knows which snippet and where emits it too. Unlike
    /// [`Self::ExpandSnippet`], nothing is looked up from the text: the
    /// snippet is named. No-op with an echo when no such snippet exists
    /// for the buffer's language, or the range is no longer in the buffer.
    ExpandSnippetOver {
        /// The snippet's identity as `lattice_snippet::snippet_key` forms
        /// it (language, then name) — what the snippet picker's rows carry.
        snippet: String,
        /// The text to wrap, half-open `(line, byte)`; may span lines.
        range: lattice_protocol::position::Range,
    },
    /// `:reload-snippets` -- re-read every snippet file from
    /// disk and rebuild the per-language registry (Phase
    /// 4.2.g.4). Useful after editing a `.code-snippets` /
    /// `.json` file in the project's snippet directory.
    ReloadSnippets,

    /// `:describe-events` -- render a help buffer listing every
    /// registered event (M.5.3.c). Walks
    /// `lattice_protocol::event_registry::EVENT_DESCRIPTORS` and
    /// formats each as `name :: source-crate :: doc`.
    DescribeEvents,
    /// `:describe-diff` -- render a help buffer listing every
    /// active diff session (D.2.d). Walks the host's
    /// `DiffSubsystem::describe_sessions` and formats each row
    /// as `BufferId | Algorithm | Rev | Hunks | Watches`.
    DescribeDiff,
    /// `:diff` (no args) -- open an inline diff session for
    /// the active document against its on-disk content.
    /// D.3.a.1.
    DiffOpen,
    /// `:diffoff[!]` -- take the active buffer out of its
    /// [`Self::Diffthis`] group, where the others stay diffed while
    /// there are two of them. In any other diff, end it: its shape
    /// is fixed, so it cannot lose a side. The comparison against
    /// `HEAD` behind a tracked file's gutter is not a diff to end.
    /// The panes stay; [`Self::DiffClose`] closes them too.
    DiffOff {
        /// `!`: end every diff the buffer is in, a whole `:diffthis`
        /// group included.
        force: bool,
    },
    /// `:diffthis` -- add the active buffer to the one `:diffthis`
    /// group, or take it out if it is already there. One file waits
    /// for another; two or three are diffed against each other, with
    /// their panes linked and lined up. A fourth is refused, and so
    /// is a buffer that is already in another diff.
    Diffthis,
    /// `:diffsplit <file> [<remote>]` -- open `<file>` (and
    /// optionally `<remote>`) in new vertical splits and
    /// register a diff session between the current pane and
    /// the new pane(s).
    ///
    /// - **One arg** (`:diffsplit base`): two-way diff
    ///   between the current pane (current side) and a new
    ///   pane loading `base` (baseline side). D.4.d.3.b.
    /// - **Two args** (`:diffsplit base remote`): three-way
    ///   merge with the current pane as "local", a new pane
    ///   loading `base` as the common ancestor, and a third
    ///   new pane loading `remote` as the other side. D.6.c.
    ///
    /// Composes vsplit + `:edit <path>` in each new pane +
    /// the appropriate registration helper
    /// (`register_two_pane_diff` for one arg,
    /// `register_three_pane_diff` for two). Empty first arg
    /// errors at parse time. Cursor lands in the *first*
    /// new pane (vim parity).
    Diffsplit {
        /// The baseline (two-way) or common-ancestor (three-way) file.
        path: std::path::PathBuf,
        /// The "other side" for a three-way merge; `None` = two-way.
        remote: Option<std::path::PathBuf>,
    },
    /// `dq` / `:diff-close[!]` -- end the active pane's diff and keep only
    /// its main file: the diff's other panes close, and read-only copies
    /// generated for it are deleted. [`Self::DiffOff`] ends the diff and
    /// leaves the layout alone.
    DiffClose {
        /// `!`: discard changes made to a generated copy, which otherwise
        /// refuse the close.
        force: bool,
    },
    /// Open a git conflict for resolution: ours | working | theirs.
    ///
    /// The working file sits between git's read-only copies of the two
    /// sides and is diffed against both as a `Resolve` session, so
    /// `d2o` / `d3o` / `dB` take from a copy into the working file. Unlike
    /// [`Self::Diffsplit`] the copies are buffers, not files: `ours` and
    /// `theirs` name buffers the emitter has already opened. The cursor
    /// lands in the working file.
    DiffResolve {
        /// The buffer holding our side (git's stage 2).
        ours: String,
        /// The conflicted file, markers and all.
        working: std::path::PathBuf,
        /// The buffer holding their side (git's stage 3).
        theirs: String,
    },
    /// `:diffget [<bufnr>]` -- pull the hunk under the cursor
    /// from the named (or auto-resolved) buffer side. D.6.d.
    /// `target` is the optional buffer number passed by the
    /// user; `None` means "the peer side" (two-way: unique;
    /// three-way: ambiguous — dispatch emits "target required").
    /// The chord-driven `do` operator stays unit-variant
    /// `Action::DiffGet`; this ex-command variant is a parallel
    /// entry point for explicit-target invocations.
    DiffGetCmd {
        /// Buffer number to pull from; `None` = the unique peer side.
        target: Option<u32>,
    },
    /// `:diffput [<bufnr>]` -- push the hunk under the cursor
    /// into the named (or auto-resolved) buffer side. D.6.d.
    /// Mirror of [`Self::DiffGetCmd`] but for the put direction.
    DiffPutCmd {
        /// Buffer number to push into; `None` = the unique peer side.
        target: Option<u32>,
    },
    /// `:diff-accept` -- resolve a review awaiting a verdict with
    /// `lattice_diff::DiffOutcome::Accept`, whichever pane is focused:
    /// the user is often in the terminal of the agent that asked. With
    /// several waiting, a picker asks which. The buffer's current
    /// content (whatever the user applied via `do`/`dp` or left alone)
    /// is the accepted resolution, for whoever asked to commit.
    ///
    /// With none waiting, end the active pane's diff, all of it, even
    /// for a `:diffthis` group.
    DiffAccept,
    /// `:diff-reject` -- [`Self::DiffAccept`] with
    /// `lattice_diff::DiffOutcome::Reject`; whoever asked should revert
    /// any pre-session state. With none waiting, end every diff the
    /// active buffer is in.
    DiffReject,
    /// `:diff-accept-all` — resolve EVERY pending review (each session with a
    /// bound completion) with `lattice_diff::DiffOutcome::Accept`. The bulk counterpart to
    /// `:diff-accept` for when several agent reviews are open at once.
    DiffAcceptAll,
    /// `:diff-reject-all` — resolve EVERY pending review with
    /// `lattice_diff::DiffOutcome::Reject`. Bulk counterpart to `:diff-reject`.
    DiffRejectAll,
    /// D-fix.6: an IDE-peer connection's `close_tab` — tear down (as a
    /// Reject) every *programmatic* diff session that THIS connection
    /// (`origin_session`) opened, regardless of how/where it is
    /// displayed. Host-applied: it fires each matching session's bound
    /// completion oneshot with `lattice_diff::DiffOutcome::Reject` and closes its
    /// panes (the `:diff-reject` teardown, but targeted by
    /// `origin_session` rather than the active pane). If the connection
    /// opened no diff, the host falls back to closing the active buffer
    /// when `tab_name` matches its path (the legacy I3 file-close — the
    /// only remaining `tab_name` use, orthogonal to the diff teardown).
    CloseSessionDiffs {
        /// The originating connection id; only diffs tagged with it are
        /// torn down (`0` = none — a non-IDE producer's diff is never
        /// matched). Cross-session isolation: connection A's close can
        /// never affect connection B's diffs.
        origin_session: u64,
        /// The agent's close-tab label, used ONLY for the legacy
        /// active-buffer file-close fallback when no diff matched.
        tab_name: String,
    },
    /// D-fix.6: an IDE-peer connection's `closeAllDiffTabs` — tear down
    /// (as a Reject) every programmatic diff session `origin_session`
    /// opened. Same scoping as [`Self::CloseSessionDiffs`] but with no
    /// file-close fallback (it is unambiguously a diff-only bulk close).
    CloseAllSessionDiffs {
        /// The originating connection id; scopes the bulk teardown.
        origin_session: u64,
    },
    /// `]c` / `:hunk-next` -- jump cursor to the start of the
    /// next diff hunk on the current side (`ranges[1]`).
    /// Wraps to top. D.3.c.
    NextHunk,
    /// `[c` / `:hunk-prev` -- jump cursor to the start of the
    /// previous diff hunk on the current side. Wraps to
    /// bottom. D.3.c.
    PrevHunk,
    /// `:describe-event <name>` -- render the descriptor for a
    /// single registered event (M.5.3.c). The introspection
    /// counterpart of `:describe-command` for events.
    DescribeEvent {
        /// Event name as listed by `:describe-events`.
        name: String,
    },

    /// `:list-modes` -- render every registered mode in a help
    /// buffer (M.8). Groups by kind (Major / Minor); each row
    /// shows the mode's id and current activation state on the
    /// active buffer. The mode counterpart of `:options`.
    ListModes,
    /// `:describe-mode <name>` -- render one mode's metadata
    /// (M.8): id, kind, contributed option overrides,
    /// required capabilities, and current activation state on
    /// the active buffer. The introspection counterpart of
    /// `:describe-command` / `:describe-option` /
    /// `:describe-event` for modes.
    DescribeMode {
        /// Mode id (`rust-mode`, `magit-core-mode`).
        name: String,
    },
    /// `:describe-active-modes` (`<C-h>m`) -- render the mode
    /// stack live on the *active* buffer: the major plus every
    /// minor, each with the chords it contributes.
    ///
    /// Distinct from [`Effect::DescribeMode`], which describes
    /// one *named* mode whether or not it is active, and from
    /// [`Effect::ListModes`], which lists every *registered*
    /// mode. This one answers "what is this buffer, and what
    /// can I press in it".
    ///
    /// Major-only would under-report by construction: the
    /// minor-mode convention deliberately pushes chords shared
    /// across majors out into a minor (magit's `gr` / `q` /
    /// `]]` live on `magit-core-mode`, not on each magit
    /// major), so the view is major + minors.
    ///
    /// An additive variant rather than widening
    /// `DescribeMode`'s `name` to `Option<String>` — the WIT
    /// declaration is `describe-mode(string)` and widening it
    /// would break a published plugin API.
    DescribeActiveModes,
    /// `:describe-bindings` (`<C-h>K`) -- the chords that can
    /// actually fire on the *active* buffer: builtin entries live in
    /// the current binding-mode, plus every active mode's
    /// contributions.
    ///
    /// Distinct from [`Effect::ListKeymap`] (`:keymap`), which
    /// renders the whole static catalog regardless of what is
    /// active. `:keymap` stays the exhaustive reference; this one
    /// answers "what can I press *here*".
    DescribeActiveBindings,
    /// `:describe-option-resolution <name>` -- show which
    /// resolver layer (modal / buffer-local / mode
    /// contribution / typed-option / default) provides the
    /// resolved value for `<name>` on the active buffer
    /// (M.8). Helps debug surprising values when a mode's
    /// contribution shadows a `:set` write or vice versa.
    DescribeOptionResolution {
        /// Option name as used with `:set`.
        name: String,
    },

    /// Open a customize view, as `:customize [name]` does: a group or a
    /// mode's options as a `lattice.toml` buffer, or with no name the picker
    /// over views. `customize-mode` owns what it opens; this is how a plugin
    /// asks for it.
    Customize {
        /// Group or `*-mode` name; `None` = the picker.
        name: Option<String>,
    },
    /// `:tutor [N]` -- open the interactive tutor at lesson `N`,
    /// afresh, in an editable buffer, or with no `N` where the
    /// tutor was left. The lesson content is embedded in the
    /// binary and copied to a file of its own, so the user can
    /// practise motions / operators on the file itself
    /// (vim-tutor pattern). Lessons are the
    /// `docs/user/tutor/lesson-N.md` files embedded by the host.
    Tutor {
        /// 1-based lesson number; `None` resumes where the tutor was
        /// left, or lesson 1 the first time.
        lesson: Option<u32>,
    },
    /// `:<mode-name>` -- toggle a registered mode on the active
    /// buffer (M.5.1; mode-architecture §9.6.1). For minors:
    /// activate if inactive, deactivate if active. For majors:
    /// activate if not currently the major; reload (deactivate
    /// then re-activate) if it's already the active major. Mode
    /// resolution is by name, not id object, because the grammar
    /// crate stays renderer-agnostic and doesn't depend on
    /// `lattice-mode`.
    ToggleMode {
        /// Mode id string, e.g. `"auto-pair-mode"`.
        mode_name: String,
    },

    /// Free-form App-side effect produced by a `CommandKind::Action`
    /// dispatch. Carries an [`AppEffect`] -- the typed App-side
    /// counterpart to the dispatcher-native variants above. The
    /// host's `apply_effect` matches the inner `AppEffect` to drive
    /// chord-bound work that has no grammar concept attached
    /// (`<Esc>` exits Visual, `<C-w>v` splits a pane, `o` opens a
    /// line below). Slice 8.i wires this surface; see
    /// `docs/dev/notes/8i-approach.md`.
    AppAction(AppEffect),

    /// M.10.3 (2026-06-03): record the editor's CURRENT cursor +
    /// active buffer onto the position-history ring as an
    /// `AutoJump` entry — vim's jump-list semantics for "big
    /// motions" (gg, G, /, *, mark jumps, ...). Used by
    /// mode-contributed jump actions (search `<CR>`,
    /// lsp-references `<CR>`, future project-diff `<CR>`) so
    /// `<C-o>` walks the user back to where they were before
    /// the jump. Must be the FIRST sub-effect inside an
    /// `Effect::Many` that also opens a new buffer — the host
    /// reads the cursor/active-buffer state at apply time, so
    /// after `OpenBuffer` lands the recorded entry would be the
    /// new doc's start, not the pre-jump location.
    RecordJump,

    /// Open a yes/no confirmation dialog. The host shows a transient
    /// picker with `prompt` as the title; `y` dispatches `yes_action`
    /// with `args`, `n` / `q` / Esc dismisses.
    ///
    /// **IX.1: `args` is what makes the confirmed thing and the executed
    /// thing the same thing.** Without it a yes-half has to re-derive
    /// its target when it fires, and the context it derives from is not
    /// stable across the wait — a background refresh can rebuild the
    /// buffer and move the cursor while the dialog is up, so the action
    /// lands on a different target than the prompt named. Carrying the
    /// target closes that window by construction.
    ///
    /// Carry the **payload, not a pointer to it**: a path, a SHA, a
    /// synthesized patch — not a cursor row or a row span, which a
    /// rebuild invalidates. For patch-shaped payloads this also makes
    /// `git apply`'s context check refuse a stale one loudly instead of
    /// applying it somewhere plausible.
    ///
    /// `Args::None` keeps the pre-IX.1 behaviour (the yes-half
    /// re-derives), so existing confirms are unaffected until migrated.
    ///
    /// **Why a name + `Args` rather than a `CommandInvocation`,** which
    /// is otherwise the canonical "thing to execute" (design §5.2.1):
    /// this effect has to cross the plugin seam, and `CommandInvocation`
    /// has no WIT mirror — it is exactly why [`Effect::Global`] fails at
    /// the boundary. `Args` is mirrored and a name is a string, so this
    /// payload crosses. A name is also the plugin-native form: plugins
    /// register actions by name and cannot hold a host `CommandId`.
    Confirm {
        /// The question shown as the dialog title.
        prompt: String,
        /// Registered action name dispatched on `y`.
        yes_action: String,
        /// Registered action name dispatched on `n`, for a question whose
        /// no is itself an answer ("export with the results already in the
        /// file"). `None`: `n` dismisses, as `q` and Esc always do.
        no_action: Option<String>,
        /// Arguments passed to `yes_action`, and to `no_action` — each
        /// positional against its own declared schema (see above).
        args: crate::Args,
    },

    /// Return the active pane to the buffer it was displaying before a
    /// full-pane synthetic buffer took it over, and drop that buffer's
    /// hold on the pane ("bury", in vim's sense — the buffer stays in
    /// the registry, it just stops being shown).
    ///
    /// Distinct from [`Effect::DismissPopup`] on purpose. A popup
    /// *floats over* the pane: the underlying document is never
    /// swapped out, so dismissing one only has to drop the overlay.
    /// A synthetic buffer opened full-pane (magit's views, oil, the
    /// plugin manager) genuinely replaced the pane's buffer AND the
    /// editor's active-document handle, so returning has to swap both
    /// back. magit's `q` used `DismissPopup` for this and left the
    /// active document pointing at magit while the pane pointed at the
    /// file — the pane said one thing and the screen painted another.
    ///
    /// A no-op when nothing was buried (no origin to return to), so a
    /// mode can bind it unconditionally.
    BuryBuffer,

    /// [`Effect::BuryBuffer`], then delete the buffer that was buried:
    /// the pane returns to where it came from and the buffer is gone.
    ///
    /// For a buffer whose life ends at a verb — a compose buffer on
    /// finish or cancel (magit's commit, note and rebase-todo buffers;
    /// with-editor's `C-c C-c` / `C-c C-k`). Bury alone keeps the buffer,
    /// and a synthetic buffer reopened by name is reused WITHOUT being
    /// re-seeded, so the next commit came back holding the previous
    /// message.
    ///
    /// No dirty check: the emitting mode has decided the buffer is done.
    /// With no origin to return to it behaves as `:bd!`.
    KillBuffer,

    /// Open a named transient picker menu. `source` is a name
    /// registered into a `TransientSourceRegistry` (`lattice-picker`)
    /// by the owning mode crate at boot — mirrors `OpenPicker`'s
    /// named-source shape. The registry, not this enum, holds the
    /// actual `TransientSpec` builder, since `TransientSpec` lives in
    /// a crate downstream of `lattice-grammar`.
    /// TR.3a: `args` are the arguments this open was requested with;
    /// they reach the builder as `TransientContext::args`.
    ///
    /// Without them a menu cannot drill down — a row that opens a second
    /// menu has no way to say what it opened it FOR. Org's capture menu
    /// has a row per template and the fields menu it opens must know
    /// which template it is collecting for; the only alternative is guest
    /// memory, which `<Esc>` never clears, so the next open would inherit
    /// the last one's subject.
    ///
    /// `Args::None` is a plain open, which is every native menu today.
    OpenTransient {
        /// Registered transient-source name.
        source: String,
        /// Context for the menu builder (see above).
        args: crate::args::Args,
    },

    /// Open a one-line minibuffer text prompt. `prompt` is shown as
    /// an info-level echo label; `initial` pre-seeds the input
    /// buffer's content; `on_submit_action` names a registered
    /// `action:*` handler fired on `<CR>` with the typed text
    /// available as `ActionContext::prompt_value` (never a closure —
    /// same name-based-lookup convention as `Confirm`'s `yes_action`
    /// and `OpenTransient`'s `source`, so the variant stays a plain,
    /// serializable value with no crate carrying a callback type
    /// downstream of `lattice-grammar`). `buffer_name`, when set,
    /// becomes the synthetic prompt buffer's name — callers use this
    /// to stash context for the submit handler to read back (mirrors
    /// how magit's blame/rebase/revision modes encode their target in
    /// the buffer name); `None` uses a default unnamed prompt buffer.
    /// `<Esc>` cancels without firing anything. `completion`, when set, is
    /// what `<Tab>` completes the word at the cursor from.
    OpenPrompt {
        /// Label shown for the prompt.
        prompt: String,
        /// Initial input text; may be empty.
        initial: String,
        /// Registered `action:*` name run on `<CR>`.
        on_submit_action: String,
        /// Name for the prompt buffer (context for the submit handler);
        /// `None` = default.
        buffer_name: Option<String>,
        /// The words `<Tab>` completes from; `None` for a free-text prompt.
        /// Boxed so the variant does not grow every `Effect`: most prompts
        /// carry none.
        completion: Option<Box<PromptCompletion>>,
    },

    /// Several effects, applied **in order** (the host flattens nested
    /// `Many`). Host-applied children all run before any peer-applied
    /// child. A [`Effect::WriteToFile`] that fails stops the remainder;
    /// nothing else does. Order matters: [`Effect::RecordJump`] must precede
    /// the open it records, and a cursor effect must follow the edit it
    /// positions after.
    Many(Vec<Effect>),
}

impl Effect {
    /// `true` only for [`Effect::None`]. An empty [`Effect::Many`] is not
    /// `None`, nor is [`Effect::Declined`].
    pub fn is_none(&self) -> bool {
        matches!(self, Effect::None)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    // ── XF.1: the anchor resolver ──────────────────────────────────────
    //
    // The whole of `FileAnchor`'s logic, and the reason it is a position
    // rather than a range: a producer addressing a file it has never read can
    // name these three and nothing else (`cross-file-writes.md` §4).

    #[test]
    fn end_resolves_one_past_the_last_line() {
        // "Append" means insert *before* line `line_count` — one past the
        // last — which is what a caller building a `Position` needs.
        assert_eq!(FileAnchor::End.resolve_line(3), 3);
    }

    /// An empty target is the capture case: the file is created by this very
    /// write, so every anchor has to agree on line 0 rather than one of them
    /// producing an out-of-range insert into a document with no lines.
    #[test]
    fn every_anchor_agrees_on_an_empty_file() {
        assert_eq!(FileAnchor::End.resolve_line(0), 0);
        assert_eq!(FileAnchor::Start.resolve_line(0), 0);
        assert_eq!(FileAnchor::Line(0).resolve_line(0), 0);
        assert_eq!(FileAnchor::Line(7).resolve_line(0), 0);
    }

    #[test]
    fn start_is_always_the_first_line() {
        assert_eq!(FileAnchor::Start.resolve_line(0), 0);
        assert_eq!(FileAnchor::Start.resolve_line(100), 0);
    }

    #[test]
    fn a_line_in_range_resolves_to_itself() {
        assert_eq!(FileAnchor::Line(0).resolve_line(5), 0);
        assert_eq!(FileAnchor::Line(3).resolve_line(5), 3);
    }

    /// Past the end CLAMPS rather than erroring. A producer computing a line
    /// from a file it has not read can legitimately be off, and refusing to
    /// file the text at all is worse than filing it at the end — this is the
    /// difference between "your archive entry went somewhere" and "your
    /// archive entry is gone".
    #[test]
    fn a_line_past_the_end_clamps_to_append() {
        assert_eq!(FileAnchor::Line(9).resolve_line(5), 5);
        assert_eq!(FileAnchor::Line(u32::MAX).resolve_line(5), 5);
        assert_eq!(
            FileAnchor::Line(9).resolve_line(5),
            FileAnchor::End.resolve_line(5),
            "clamping means exactly End, not almost-End"
        );
    }

    /// `Line(n)` where n == the count is already "past the last line", so it
    /// is End rather than an off-by-one that inserts inside the last line.
    #[test]
    fn a_line_equal_to_the_count_is_append_not_the_last_line() {
        assert_eq!(
            FileAnchor::Line(5).resolve_line(5),
            FileAnchor::End.resolve_line(5)
        );
    }

    /// `WriteToFile` is a mutation for dot-repeat and for Visual auto-exit.
    /// Pinned here because both classifiers live in other crates and a new
    /// effect silently defaulting to "not a mutation" is the kind of gap
    /// nothing surfaces until `.` mysteriously replays the wrong thing.
    #[test]
    fn write_to_file_is_constructible_with_and_without_a_cut() {
        let base = Effect::WriteToFile {
            path: std::path::PathBuf::from("/tmp/archive.org"),
            anchor: FileAnchor::End,
            text: "* Done\n".to_string(),
            cut: None,
            create_parents: false,
            save: false,
        };
        assert!(matches!(base, Effect::WriteToFile { cut: None, .. }));

        let moving = Effect::WriteToFile {
            path: std::path::PathBuf::from("/tmp/archive.org"),
            anchor: FileAnchor::End,
            text: "* Done\n".to_string(),
            cut: Some(lattice_protocol::position::Range::new(
                lattice_protocol::position::Position::new(2, 0),
                lattice_protocol::position::Position::new(5, 0),
            )),
            create_parents: false,
            save: false,
        };
        assert!(matches!(moving, Effect::WriteToFile { cut: Some(_), .. }));
    }

    /// OC.9: `save` is a per-call decision, not a property of the effect —
    /// capture asks for it and refile / archive do not, from the same
    /// constructor. Pinned because the whole point of the flag over a blanket
    /// host-side save is that two producers can disagree.
    #[test]
    fn write_to_file_carries_the_callers_save_choice() {
        let committing = Effect::WriteToFile {
            path: std::path::PathBuf::from("/tmp/inbox.org"),
            anchor: FileAnchor::End,
            text: "* TODO Captured\n".to_string(),
            cut: None,
            create_parents: false,
            save: true,
        };
        assert!(matches!(committing, Effect::WriteToFile { save: true, .. }));
    }

    #[test]
    fn none_is_none() {
        assert!(Effect::None.is_none());
    }

    #[test]
    fn yank_carries_register_and_content() {
        let e = Effect::Yank {
            register: Register::Unnamed,
            content: "hello".into(),
            kind: YankKind::Charwise,
            explicit_yank: true,
        };
        match e {
            Effect::Yank {
                register,
                content,
                kind,
                explicit_yank,
            } => {
                assert_eq!(register, Register::Unnamed);
                assert_eq!(content, "hello");
                assert_eq!(kind, YankKind::Charwise);
                assert!(explicit_yank);
            }
            _ => panic!("expected Yank"),
        }
    }

    #[test]
    fn yank_kind_serializes() {
        let charwise = serde_json::to_string(&YankKind::Charwise).unwrap();
        let linewise = serde_json::to_string(&YankKind::Linewise).unwrap();
        assert!(charwise.contains("Charwise"));
        assert!(linewise.contains("Linewise"));
    }
}
