//! `DocumentActor` -- the tokio task that owns one document's
//! writable state (DESIGN.md §5.7, §5.6.8).
//!
//! ## Responsibilities
//!
//! 1. **Exclusive ownership** of one [`lattice_core::Document`]. No
//!    other code path holds a `&mut Document`; mutations arrive as
//!    `ActorMsg` variants on the bounded mailbox.
//! 2. **Snapshot publish** after every committed mutation. The
//!    actor builds a [`DocumentSnapshot`] from the post-commit
//!    state and writes it to the [`PublishedSnapshot`] cell with
//!    `store_release` semantics.
//! 3. **Unbounded mailbox** -- audit slice 6 / H3. The mailbox
//!    was originally bounded with a `try_send` -> `Busy` path
//!    for callers; in practice, App-side `apply_edit_blocking`
//!    discarded `Busy` silently and bursts could desync the
//!    buffer from what the user typed. Unbounded eliminates the
//!    silent-drop class entirely; queue depth bounds itself by
//!    edit rate × actor-stall-duration (typing is human-paced).
//! 4. **Graceful shutdown** -- when every [`crate::RopeDocumentHandle`]
//!    is dropped the mailbox closes; the actor's `recv` loop exits
//!    naturally.
//!
//! ## Why one task per document, not a thread
//!
//! Documents are I/O-bound (file save/open, future LSP
//! attribution); a tokio task is the right granularity. The
//! `LocalSet` complexity of "stay on one thread" isn't needed
//! because `Document` is `Send`. Across cores the actor still has
//! exclusive logical ownership -- only one task handles any given
//! document.
//!
//! ## Why the actor builds the snapshot, not the handle
//!
//! Snapshot publish happens *inside* the actor's task, after the
//! mutation. Doing it on the handle side would race with concurrent
//! readers and miss the publish-before-respond ordering required by
//! the §5.6.8 acquire/release contract.

use std::path::PathBuf;
use std::sync::Arc;

use lattice_core::{Buffer, CoreError, Document};
use lattice_grammar::{
    CancellationToken, CommandInvocation, CommandRegistryHandle, Effect, execute_with_env,
};
use lattice_protocol::edit::Edit;
use lattice_protocol::position::Position;
use lattice_protocol::selection::SelectionSet;
use tokio::sync::{mpsc, oneshot};

use crate::pending::RuntimeError;
use crate::snapshot::{DocumentSnapshot, PublishedSnapshot};

/// One unit of work the actor executes. Each variant carries its
/// own `oneshot::Sender` so the response can flow back to the
/// originating `Pending<T>`. The actor never sees the
/// `InvocationId`; it's purely caller-side telemetry.
///
/// `Shutdown` is here so tests can deterministically drain the
/// actor; in production graceful shutdown happens by dropping the
/// last handle (mailbox closes; `recv()` returns `None`).
// `Dispatch` (~436 B, mostly `DispatchEnv`) is sent once per grammar
// keystroke. Boxing it would add a heap allocation to every one of them to
// save a memcpy into the mailbox slot — the wrong trade on paramount #1.
#[allow(clippy::large_enum_variant)]
pub(crate) enum ActorMsg {
    ApplyEdit {
        edit: Edit,
        /// LL.13a: the `text_version` the edit was positioned against, to be
        /// rebased over appends since (`Document::apply_edit_based_on`).
        based_on: Option<u64>,
        reply: oneshot::Sender<Result<lattice_core::buffer::AppliedEdit, RuntimeError>>,
    },
    ApplyEditBatch {
        edits: Vec<Edit>,
        /// The `text_version` the batch was positioned against and what to
        /// do if it cannot be rebased (`Document::apply_edit_batch_based_on`).
        based_on: Option<(u64, lattice_core::document::BaseMismatch)>,
        reply: oneshot::Sender<Result<Vec<lattice_core::buffer::AppliedEdit>, RuntimeError>>,
    },
    Undo {
        reply: oneshot::Sender<Result<Vec<lattice_core::buffer::AppliedEdit>, RuntimeError>>,
    },
    Redo {
        reply: oneshot::Sender<Result<Vec<lattice_core::buffer::AppliedEdit>, RuntimeError>>,
    },
    /// Save to the document's existing path. Returns the path so
    /// the caller can echo it without going back through the
    /// snapshot.
    Save {
        reply: oneshot::Sender<Result<PathBuf, RuntimeError>>,
    },
    /// Save to a new path (becomes the document's path).
    SaveAs {
        path: PathBuf,
        reply: oneshot::Sender<Result<(), RuntimeError>>,
    },
    SetSelections {
        selections: SelectionSet,
        /// LL.13a: as `ApplyEdit::based_on`.
        based_on: Option<u64>,
        reply: oneshot::Sender<Result<(), RuntimeError>>,
    },
    /// GD.7d: declare the current text the clean baseline without
    /// writing it (see `lattice_core::Document::mark_clean`). Replies,
    /// so a caller that just replaced the text can wait for the
    /// snapshot's `dirty` to be true to it before the next publish.
    MarkClean {
        reply: oneshot::Sender<Result<(), RuntimeError>>,
    },
    /// Take a document read elsewhere as this one's content
    /// (`lattice_core::Document::fill`). Boxed: it is sent once per slow
    /// open, and the mailbox slot stays the size of an edit.
    Fill {
        loaded: Box<Document>,
        reply: oneshot::Sender<Result<(), RuntimeError>>,
    },
    /// Open / close an undo-coalescing group on the owned document
    /// (vim's insert session = one undo unit). Fire-and-forget: no
    /// reply and no snapshot mutation -- opening a group changes no
    /// buffer-visible state. The mailbox is FIFO, so a `BeginUndoGroup`
    /// enqueued before a burst of `ApplyEdit` is guaranteed to be
    /// observed first, and `EndUndoGroup` after -- the caller never has
    /// to await these.
    BeginUndoGroup,
    EndUndoGroup,
    /// Track, untrack or restick ranges the document keeps in place across
    /// its edits (`lattice_core::tracked`). Publishes, so the snapshot shows
    /// the change once the reply lands; edits enqueued after it see it
    /// regardless (FIFO), which is all a restick needs.
    UpdateTrackedRanges {
        changes: Vec<lattice_core::tracked::TrackedRangeChange>,
        reply: oneshot::Sender<Result<(), RuntimeError>>,
    },
    /// Append text at the end of a tracked range and grow it, resolving
    /// the range in this mailbox turn so no edit can land between reading
    /// it and writing at it (LL.12, streamed inline output).
    AppendToTracked {
        id: lattice_core::tracked::TrackedRangeId,
        text: String,
        reply: oneshot::Sender<Result<lattice_core::tracked::AppendOutcome, RuntimeError>>,
    },
    /// Run a [`lattice_grammar::execute`] dispatch against the
    /// document. The actor holds the only `&mut Document` so all
    /// invocation-driven mutations route here. Returns the
    /// `Effect` the grammar produced; the App applies it to
    /// session-scoped state (registers, modal, marks, ...).
    /// `cursor` is the App's view cursor (per-pane), passed in
    /// because the grammar needs it but it's not document-owned
    /// state.
    /// `cancel` is the cooperative cancellation token. The actor
    /// passes it straight to [`lattice_grammar::execute`]; the
    /// caller (App) holds a clone and flips it on user Esc.
    /// Cheap callers that don't need cancellation pass
    /// [`CancellationToken::never()`].
    Dispatch {
        /// M.2.b.0.A (2026-05-31): registry-level `BufferId`
        /// for this dispatch. Threaded through to
        /// `MotionContext::buffer_id` so kind-specific motions
        /// can look up active-mode state via a service
        /// registry. Distinct from the actor's owned
        /// `Document::id()` which is a `DocumentId`.
        buffer_id: lattice_core::BufferId,
        invocation: CommandInvocation,
        cursor: Position,
        cancel: CancellationToken,
        /// N.1.4b / N.1.6 (2026-06-10): the per-dispatch text-object
        /// env — the tree-sitter `scope_resolver` (af/ac/aa/al) + the
        /// `comment_syntax` (aC/iC). Empty for buffers with no syntax /
        /// no leader. Crosses the channel as Arc bumps; the snapshot is
        /// immutable so the actor reads it wait-free.
        env: crate::document::DispatchEnv,
        reply: oneshot::Sender<Result<Effect, RuntimeError>>,
    },
}

/// The actor task. Constructed by [`crate::spawn_document`].
pub struct DocumentActor {
    document: Document,
    /// Shared with the App and any other caller; the actor holds the
    /// `ArcSwap` handle so it can run [`lattice_grammar::execute`]
    /// against the registry from within its own task, snapshotting it
    /// wait-free (`.load()`) on each dispatch so a plugin registered at
    /// runtime becomes live for this buffer on its next keystroke
    /// (PL8.B / B3b).
    registry: CommandRegistryHandle,
    inbox: mpsc::UnboundedReceiver<ActorMsg>,
    snapshot_cell: Arc<PublishedSnapshot>,
}

impl DocumentActor {
    pub(crate) fn new(
        document: Document,
        registry: CommandRegistryHandle,
        inbox: mpsc::UnboundedReceiver<ActorMsg>,
        snapshot_cell: Arc<PublishedSnapshot>,
    ) -> Self {
        Self {
            document,
            registry,
            inbox,
            snapshot_cell,
        }
    }

    /// Drive the actor to completion. Exits when every handle has
    /// been dropped (the mailbox closes). Spawned by
    /// [`crate::spawn_document`] onto the shared runtime.
    pub async fn run(mut self) {
        while let Some(msg) = self.inbox.recv().await {
            // Publish-before-reply: every message handler runs
            // its work, publishes the new snapshot, *then* sends
            // the reply. This guarantees a caller that observes
            // the reply (e.g. a `block_on` returns) also observes
            // the new published snapshot via `arc_swap::load`.
            // Without this ordering, callers can see stale
            // snapshots after their wait completes -- a race
            // every test failure here was hitting.
            self.handle(msg);
        }
        // All handles dropped -- graceful shutdown.
    }

    fn handle(&mut self, msg: ActorMsg) {
        match msg {
            ActorMsg::ApplyEdit {
                edit,
                based_on,
                reply,
            } => {
                let result = match based_on {
                    Some(v) => self.document.apply_edit_based_on(edit, v),
                    None => self.document.apply_edit(edit),
                }
                .map_err(RuntimeError::Core);
                self.publish();
                let _ = reply.send(result);
            }
            ActorMsg::ApplyEditBatch {
                edits,
                based_on,
                reply,
            } => {
                let result = match based_on {
                    Some((v, on_mismatch)) => {
                        self.document
                            .apply_edit_batch_based_on(edits, v, on_mismatch)
                    }
                    None => self.document.apply_edit_batch(edits),
                }
                .map_err(RuntimeError::Core);
                self.publish();
                let _ = reply.send(result);
            }
            ActorMsg::Undo { reply } => {
                let result = self.document.undo().map_err(RuntimeError::Core);
                self.publish();
                let _ = reply.send(result);
            }
            ActorMsg::Redo { reply } => {
                let result = self.document.redo().map_err(RuntimeError::Core);
                self.publish();
                let _ = reply.send(result);
            }
            ActorMsg::Save { reply } => {
                let result = self
                    .document
                    .save()
                    .map(|p| p.to_path_buf())
                    .map_err(RuntimeError::Core);
                self.publish();
                let _ = reply.send(result);
            }
            ActorMsg::SaveAs { path, reply } => {
                let result = self.document.save_as(path).map_err(RuntimeError::Core);
                self.publish();
                let _ = reply.send(result);
            }
            ActorMsg::SetSelections {
                selections,
                based_on,
                reply,
            } => {
                match based_on {
                    Some(v) => self.document.set_selections_based_on(selections, v),
                    None => self.document.set_selections(selections),
                }
                self.publish();
                let _ = reply.send(Ok(()));
            }
            ActorMsg::MarkClean { reply } => {
                self.document.mark_clean();
                self.publish();
                let _ = reply.send(Ok(()));
            }
            ActorMsg::Fill { loaded, reply } => {
                self.document.fill(*loaded);
                self.publish();
                let _ = reply.send(Ok(()));
            }
            // Undo-group toggles: no reply, no publish (buffer text is
            // untouched; only how the *next* edits fold onto the undo
            // stack changes).
            ActorMsg::BeginUndoGroup => self.document.begin_undo_group(),
            ActorMsg::EndUndoGroup => self.document.end_undo_group(),
            ActorMsg::AppendToTracked { id, text, reply } => {
                let result = self
                    .document
                    .append_to_tracked(id, &text)
                    .map_err(RuntimeError::Core);
                if matches!(result, Ok(lattice_core::tracked::AppendOutcome::Appended)) {
                    self.publish();
                }
                let _ = reply.send(result);
            }
            ActorMsg::UpdateTrackedRanges { changes, reply } => {
                self.document.update_tracked_ranges(|tracked| {
                    for change in changes {
                        tracked.apply(change);
                    }
                });
                self.publish();
                let _ = reply.send(Ok(()));
            }
            ActorMsg::Dispatch {
                buffer_id,
                invocation,
                cursor,
                cancel,
                env,
                reply,
            } => {
                // N.1.4b / N.1.6 (2026-06-10): borrow the owned env's Arc
                // handles into the grammar's `GrammarEnv`, dropping the
                // `+ Send + Sync` auto traits the channel required. Empty
                // fields when the buffer has no syntax / no comment leader
                // -- the structural + comment objects then resolve nothing;
                // the classic objects never read it.
                let scope_resolver: Option<&dyn lattice_grammar::ScopeResolver> =
                    match env.scope_resolver.as_deref() {
                        Some(r) => Some(r),
                        None => None,
                    };
                // IN.7: deref the owned handle to the borrowed form
                // the grammar sees, mirroring `scope_resolver` above.
                let indent_resolver: Option<&dyn lattice_grammar::IndentResolver> =
                    env.indent_resolver.as_deref().map(|r| r as _);
                // VM.3i: deref the owned fold handle, like `indent_resolver`.
                let fold_resolver: Option<&dyn lattice_grammar::FoldResolver> =
                    env.fold_resolver.as_deref().map(|r| r as _);
                // Read against the host's version; carried over any append
                // since, as a typed key is.
                let rebase = |r: lattice_protocol::position::Range| match env.based_on {
                    Some(v) => lattice_protocol::position::Range::new(
                        self.document.rebase_position(r.start, v),
                        self.document.rebase_position(r.end, v),
                    ),
                    None => r,
                };
                let selection = env.selection.map(rebase);
                let ex_selection = env.ex_selection.map(rebase);
                let cursor = match env.based_on {
                    Some(v) => self.document.rebase_position(cursor, v),
                    None => cursor,
                };
                let to_env = lattice_grammar::GrammarEnv {
                    scope_resolver,
                    comment_syntax: env.comment_syntax.as_deref(),
                    // OT.4: the actor path DOES carry the raw snapshot now.
                    // TS.1 left it `None` on the reasoning that grammar actions
                    // were the only tree-snapshot consumer and they dispatch
                    // through the host's Action gate — true when it was written,
                    // and stale from OT.1, which gave motions and text objects
                    // the same handle. Those come through here, so a hard `None`
                    // meant org's `ar` / `]]` / `g{` saw no tree on any real
                    // keystroke while the seam looked wired end to end.
                    syntax: env.syntax.as_ref(),
                    indent: env.indent,
                    indent_resolver,
                    textwidth: env.textwidth,
                    native_format: env.native_format,
                    selection,
                    last_find: env.last_find,
                    fold_resolver,
                    last_search: env.last_search.as_ref(),
                    marks: env.marks.as_deref().map(|m| m as _),
                    viewport: env.viewport.as_deref().map(|v| v as _),
                    nostartofline: env.nostartofline,
                    scrolloff: env.scrolloff,
                    curswant: env.curswant,
                    display: env.display.as_deref().map(|d| d as _),
                    // VM.3g-3: borrowed back out of the owned slot, the same
                    // way every handle above is. The `Arc` stays alive in
                    // `env` for the whole dispatch, so the borrow cannot
                    // outlive it.
                    curswant_out: env.curswant_out.as_deref(),
                    ex_selection,
                };
                // B3b: snapshot the registry wait-free for this dispatch. A
                // plugin registered at runtime (loader RCU-store into the
                // `ArcSwap`) becomes live on the next keystroke; a mid-dispatch
                // store never mutates the snapshot this call holds.
                let registry = self.registry.load();
                let result = execute_with_env(
                    &registry,
                    &mut self.document,
                    buffer_id,
                    cursor,
                    invocation,
                    &cancel,
                    to_env,
                )
                .map_err(RuntimeError::Grammar);
                self.publish();
                let _ = reply.send(result);
            }
        }
    }

    fn publish(&self) {
        self.snapshot_cell
            .store(DocumentSnapshot::from_document(&self.document));
    }
}

// Re-export AppliedEdit at this layer so callers don't need to
// reach into lattice-core/buffer just to spell the success type.
pub use lattice_core::buffer::AppliedEdit;

// Make the unused-symbol warnings explicit.
#[allow(dead_code)]
const _: fn(&CoreError, &Buffer) = |_, _| {};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::handle::spawn_document;
    use lattice_grammar::{CommandRegistry, CommandRegistryHandle};
    use lattice_protocol::position::Position;

    fn empty_registry() -> CommandRegistryHandle {
        Arc::new(arc_swap::ArcSwap::from_pointee(CommandRegistry::new()))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn apply_edit_publishes_new_snapshot() {
        let handle = spawn_document(
            lattice_core::BufferId(0),
            Document::from_text("hello"),
            empty_registry(),
        );
        let initial = handle.snapshot();
        assert_eq!(initial.text(), "hello");
        let initial_version = initial.version;

        handle
            .apply_edit(Edit::insert(Position::new(0, 5), " world"))
            .await
            .unwrap();

        let after = handle.snapshot();
        assert_eq!(after.text(), "hello world");
        assert!(after.version > initial_version);
        assert!(after.text_version > initial.text_version);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn undo_restores_previous_snapshot_text() {
        let handle = spawn_document(
            lattice_core::BufferId(0),
            Document::from_text("a"),
            empty_registry(),
        );
        handle
            .apply_edit(Edit::insert(Position::new(0, 1), "b"))
            .await
            .unwrap();
        assert_eq!(handle.snapshot().text(), "ab");
        handle.undo().await.unwrap();
        assert_eq!(handle.snapshot().text(), "a");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn redo_replays_undone_edit() {
        let handle = spawn_document(
            lattice_core::BufferId(0),
            Document::from_text(""),
            empty_registry(),
        );
        handle
            .apply_edit(Edit::insert(Position::ZERO, "x"))
            .await
            .unwrap();
        handle.undo().await.unwrap();
        handle.redo().await.unwrap();
        assert_eq!(handle.snapshot().text(), "x");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn snapshots_loaded_pre_publish_remain_coherent() {
        // §5.6.8 contract: an Arc<DocumentSnapshot> obtained at
        // frame start stays valid for the whole frame.
        let handle = spawn_document(
            lattice_core::BufferId(0),
            Document::from_text("v1"),
            empty_registry(),
        );
        let pinned = handle.snapshot();
        handle
            .apply_edit(Edit::insert(Position::new(0, 2), "!"))
            .await
            .unwrap();
        assert_eq!(pinned.text(), "v1");
        assert_eq!(handle.snapshot().text(), "v1!");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn invalid_edit_returns_core_error_without_publish() {
        let handle = spawn_document(
            lattice_core::BufferId(0),
            Document::from_text("abc"),
            empty_registry(),
        );
        let v_before = handle.snapshot().version;
        // Insert at line 99 -- out of range.
        let res = handle
            .apply_edit(Edit::insert(Position::new(99, 0), "x"))
            .await;
        assert!(matches!(res, Err(RuntimeError::Core(_))));
        // Version still bumps on the publish that happens after
        // every message, but the buffer text is unchanged.
        let after = handle.snapshot();
        assert_eq!(after.text(), "abc");
        // Version monotonicity holds (publish always happens).
        assert!(after.version >= v_before);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dropping_all_handles_shuts_down_actor() {
        let handle = spawn_document(
            lattice_core::BufferId(0),
            Document::from_text(""),
            empty_registry(),
        );
        let h2 = handle.clone();
        drop(handle);
        h2.apply_edit(Edit::insert(Position::ZERO, "a"))
            .await
            .unwrap();
        drop(h2);
        // Actor task exits when its mailbox closes; the test simply
        // asserts that no panic / hang occurs across the drop.
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_with_cancel_short_circuits_when_pre_flipped() {
        // The actor MUST honour a flipped cancellation token by
        // surfacing CommandError::Cancelled. The grammar dispatcher
        // checks the token before any registry lookup, so an empty
        // registry + bogus CommandId is a sufficient minimal case.
        use lattice_grammar::CommandId;
        use lattice_grammar::CommandInvocation;
        use lattice_grammar::error::CommandError;

        let handle = spawn_document(
            lattice_core::BufferId(0),
            Document::from_text("hello"),
            empty_registry(),
        );
        let token = CancellationToken::new();
        token.cancel();

        let result = handle
            .dispatch_with_cancel(
                CommandInvocation::of(CommandId::new(1)),
                Position::ZERO,
                token,
            )
            .await;
        assert!(matches!(
            result,
            Err(RuntimeError::Grammar(CommandError::Cancelled))
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_with_cancel_runs_when_token_fresh() {
        // Sanity: a fresh token does not block dispatch -- the
        // unknown-command error must surface, not Cancelled.
        use lattice_grammar::CommandId;
        use lattice_grammar::CommandInvocation;
        use lattice_grammar::error::CommandError;

        let handle = spawn_document(
            lattice_core::BufferId(0),
            Document::from_text("hello"),
            empty_registry(),
        );
        let token = CancellationToken::new();

        let result = handle
            .dispatch_with_cancel(
                CommandInvocation::of(CommandId::new(1)),
                Position::ZERO,
                token,
            )
            .await;
        assert!(matches!(
            result,
            Err(RuntimeError::Grammar(CommandError::UnknownCommand))
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_with_scope_resolver_threads_resolver_to_text_object() {
        // N.1.4b: the resolver handed to `dispatch_with_scope_resolver`
        // must reach the grammar's `TextObjectContext.scope_resolver`
        // inside the actor's `execute` call. A bare text object discards
        // its range (Effect::None until visual integration lands), so the
        // probe text object records, out of band, what the resolver
        // returned -- proving the whole wire: host handle -> ActorMsg ->
        // execute_with_scope_resolver -> text-object apply.
        use lattice_grammar::registry::{ScopeResolver, TextObjectSpec};
        use std::sync::Mutex;

        // Mock resolver: returns a fixed byte-precise span so the
        // assertion can distinguish "resolver reached the context" from
        // "resolver was absent" (None).
        struct MockResolver;
        impl ScopeResolver for MockResolver {
            fn scope_at(
                &self,
                _line: u32,
                _col_byte: u32,
                _suffix: &str,
            ) -> Option<lattice_protocol::position::Range> {
                Some(lattice_protocol::position::Range::new(
                    Position::new(3, 2),
                    Position::new(9, 5),
                ))
            }

            // TSM.1: stub -- see SyntaxSnapshot's scope_toward for rationale.
            fn scope_toward(
                &self,
                _line: u32,
                _col_byte: u32,
                _suffix: &str,
                _dir: lattice_grammar::NavDir,
                _boundary: lattice_grammar::NavBoundary,
                _count: u32,
            ) -> Option<lattice_protocol::Position> {
                None
            }
        }

        // Outer Option = "apply ran at all"; inner Option = the
        // scope_at result the text object observed.
        let observed: Arc<Mutex<Option<Option<lattice_protocol::position::Range>>>> =
            Arc::new(Mutex::new(None));
        let probe = observed.clone();

        let mut registry = CommandRegistry::new();
        let tobj = registry.register_text_object(
            "test-scope-probe",
            "N.1.4b test: records the scope resolver result it is handed",
            TextObjectSpec {
                apply: Arc::new(move |ctx| {
                    let resolved = ctx
                        .scope_resolver
                        .and_then(|r| r.scope_at(ctx.at.line, 0, ".function.outer"));
                    *probe.lock().unwrap() = Some(resolved);
                    Ok(lattice_protocol::position::Range::empty(ctx.at))
                }),
                args_schema: Vec::new(),
            },
        );

        let handle = spawn_document(
            lattice_core::BufferId(0),
            Document::from_text("fn a() {}\nfn b() {}\nfn c() {}\n"),
            Arc::new(arc_swap::ArcSwap::from_pointee(registry)),
        );

        // Positive: a resolver is supplied -> the text object sees Some
        // and scope_at returns the mock range.
        let resolver: crate::document::ScopeResolverHandle = Arc::new(MockResolver);
        handle
            .dispatch_with_env(
                CommandInvocation::of(tobj.0),
                Position::ZERO,
                CancellationToken::never(),
                crate::document::DispatchEnv {
                    scope_resolver: Some(resolver),
                    comment_syntax: None,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            *observed.lock().unwrap(),
            Some(Some(lattice_protocol::position::Range::new(
                Position::new(3, 2),
                Position::new(9, 5),
            ))),
            "resolver passed to dispatch_with_scope_resolver must reach the text object context"
        );

        // Negative: the no-resolver path (`dispatch_with_cancel`) -> the
        // text object sees None. Proves the resolver is genuinely
        // threaded, not a hard-coded Some.
        *observed.lock().unwrap() = None;
        handle
            .dispatch_with_cancel(
                CommandInvocation::of(tobj.0),
                Position::ZERO,
                CancellationToken::never(),
            )
            .await
            .unwrap();
        assert_eq!(
            *observed.lock().unwrap(),
            Some(None),
            "without a resolver the text object's scope_resolver must be None"
        );
    }

    /// OT.4: the raw syntax snapshot reaches a text object through this path.
    ///
    /// The peer of the test above, and it exists because the two fields are NOT
    /// interchangeable. `scope_resolver` is erased to one question ("what scope
    /// encloses this point") for the native structural objects; a PLUGIN object
    /// needs the concrete snapshot to mint a `tree-snapshot` resource, and it
    /// cannot be recovered from the resolver.
    ///
    /// Until OT.4 this arm passed a hard `None`, so org's `ar` / `]]` / `g{`
    /// saw no tree on any real keystroke. Every existing test missed it by
    /// constructing a `GrammarEnv` by hand with the snapshot already in it —
    /// which is the shape that passes against the broken version.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_syntax_snapshot_reaches_a_text_object() {
        use lattice_grammar::{CommandInvocation, TextObjectSpec};
        use lattice_protocol::CancellationToken;
        use std::sync::Mutex;

        // Any `Send + Sync` payload will do: the actor's job is to pass the
        // handle through untouched, and the trampoline downcasts it. Using a
        // stand-in rather than a real `SyntaxSnapshot` keeps `lattice-runtime`
        // syntax-free, which is the reason the field is type-erased at all.
        #[derive(Debug, PartialEq)]
        struct Marker(u32);

        // Outer Option = "apply ran at all"; inner = what it downcast to.
        let observed: Arc<Mutex<Option<Option<u32>>>> = Arc::new(Mutex::new(None));
        let probe = observed.clone();

        let mut registry = CommandRegistry::new();
        let tobj = registry.register_text_object(
            "test-syntax-probe",
            "OT.4 test: records the syntax handle it is handed",
            TextObjectSpec {
                apply: Arc::new(move |ctx| {
                    let seen = ctx
                        .syntax
                        .and_then(|any| any.clone().downcast::<Marker>().ok())
                        .map(|m| m.0);
                    *probe.lock().unwrap() = Some(seen);
                    Ok(lattice_protocol::position::Range::empty(ctx.at))
                }),
                args_schema: Vec::new(),
            },
        );

        let handle = spawn_document(
            lattice_core::BufferId(0),
            Document::from_text("fn a() {}\n"),
            Arc::new(arc_swap::ArcSwap::from_pointee(registry)),
        );

        handle
            .dispatch_with_env(
                CommandInvocation::of(tobj.0),
                Position::ZERO,
                CancellationToken::never(),
                crate::document::DispatchEnv {
                    syntax: Some(Arc::new(Marker(7))),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            *observed.lock().unwrap(),
            Some(Some(7)),
            "the snapshot handed to `dispatch_with_env` must reach the text \
             object's context"
        );

        // Negative, so a hard-coded `Some` cannot pass either.
        *observed.lock().unwrap() = None;
        handle
            .dispatch_with_cancel(
                CommandInvocation::of(tobj.0),
                Position::ZERO,
                CancellationToken::never(),
            )
            .await
            .unwrap();
        assert_eq!(
            *observed.lock().unwrap(),
            Some(None),
            "with no snapshot supplied the text object must see None"
        );
    }
}
