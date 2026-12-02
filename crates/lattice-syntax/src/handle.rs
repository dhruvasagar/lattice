//! `SyntaxHandle` -- the async wrapper around per-document
//! [`Syntax`] that runs reparses off the UI thread.
//!
//! ## Why this exists
//!
//! The audit's C1 finding: `Syntax::parse` runs synchronously on
//! whatever thread calls it, and the App was calling it from
//! `App::apply` (every `Action`) and `App::refresh_highlights`
//! (per frame). On a multi-MB buffer that's a sub-millisecond
//! to multi-millisecond stall on the UI thread -- a direct
//! violation of paramount goal #1 ("UI thread does no … parsing").
//!
//! ## Architecture
//!
//! Mirrors the patterns we use for the document actor and the
//! LSP supervisor:
//!
//! - **Worker task.** Owns the `Syntax` instance + `Parser`.
//!   Receives `(from_version, text_version, buffer, edits)`
//!   reparse requests on an unbounded mpsc channel. Each request
//!   runs the parse on `tokio::task::spawn_blocking` so the
//!   long-running tree-sitter call doesn't tie up a worker
//!   thread for the whole runtime; on completion the worker
//!   stores a fresh [`SyntaxSnapshot`] in the handle's `ArcSwap`
//!   cell.
//! - **Buffer-not-text** (slice B.5). The request carries a
//!   `Buffer` (O(1) Arc-bump clone via ropey's internal sharing)
//!   instead of a pre-materialized `String`. The worker calls
//!   `buffer.as_string()` on its `spawn_blocking` thread, so the
//!   O(n) source materialization stays off the input thread per
//!   paramount goal #1.
//! - **Incremental reparse with intermediate publish** (slices
//!   B.2 + C.2). Non-empty `edits` route to
//!   `Syntax::try_apply_intermediate` first -- this applies
//!   `tree.edit()` per delta and updates the cached source +
//!   `text_version`, but does NOT yet run `Parser::parse`. The
//!   worker then publishes an intermediate `ArcSwap::store` of
//!   this byte-shifted-but-pre-parse-shape snapshot, so renderers
//!   immediately see byte-aligned spans for unchanged content
//!   (only the changed region's tree shape is briefly stale).
//!   THEN `reparse_with_cached_tree` runs `Parser::parse(_,
//!   Some(&old_tree))` which reuses unchanged subtrees, and
//!   the worker publishes the final snapshot. Empty edits or
//!   any guard violation in `try_apply_intermediate` falls
//!   through to full reparse with a single publish.
//! - **Coalescing.** When multiple requests are queued, the
//!   worker accumulates `edits` in arrival order, takes the
//!   latest `buffer` and `text_version`, keeps the earliest
//!   `from_version`. Preserves edit ordering across the burst;
//!   the burst maps to a single `Parser::parse`. Coalesced edit
//!   count is capped at `MAX_INCREMENTAL_EDITS_PER_REQUEST`
//!   (256) to bound worst-case `tree.edit()` overhead;
//!   pathological bursts fall through to full reparse.
//! - **Wait-free reads.** The App / renderer / fold provider
//!   reads the latest snapshot via `handle.snapshot()` (one
//!   `ArcSwap::load_full`). No mutex, no actor round-trip.
//!
//! ## Test path
//!
//! For sync tests that pre-build a parsed `Syntax` and want to
//! plug it into the handle directly, [`SyntaxHandle::seeded`]
//! constructs a handle whose snapshot starts populated and
//! whose worker task either runs (if a tokio runtime is
//! present) or is skipped (if not -- read-only handle).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use arc_swap::{ArcSwap, ArcSwapOption};
use tokio::sync::mpsc;

use lattice_core::Buffer;
use lattice_protocol::edit::EditDelta;

use crate::folds::{Superseded, TreeFolds, search_code_block_lines, search_folds};
use crate::lang::Lang;
use crate::registry::LangRegistry;
use crate::syntax::{Syntax, SyntaxError, SyntaxSnapshot};

/// Cap on the per-request edit count. Bounds worst-case
/// `tree.edit()` cost in the worker before parse: at ~500ns per
/// edit, 256 edits = ~128µs of pre-parse work, comparable to the
/// parse itself. Beyond that, the bookkeeping cost exceeds the
/// incremental win, so we drop the edits and force a full
/// reparse. Pathological case: a 100k-char paste delivered as
/// per-character edits (shouldn't happen via Action paths, but
/// belt-and-suspenders).
pub(crate) const MAX_INCREMENTAL_EDITS_PER_REQUEST: usize = 256;

/// Editor-facing handle. Cheap to clone; cloning gives a
/// reference to the same underlying snapshot cell + the same
/// reparse-request channel.
#[derive(Clone)]
pub struct SyntaxHandle {
    snapshot: Arc<ArcSwap<SyntaxSnapshot>>,
    /// The folds and code-block lines of a published parse, worked out
    /// after it ([`crate::folds`]).
    folds: Arc<ArcSwapOption<TreeFolds>>,
    search: Arc<FoldSearch>,
    cmd_tx: mpsc::UnboundedSender<Command>,
}

/// What the worker's fold search is told from outside it.
#[derive(Debug, Default)]
struct FoldSearch {
    /// Whether the buffer's folds come from the tree. Without it the worker
    /// works out only code-block lines.
    wanted: AtomicBool,
    /// The newest text version a reparse has been asked for. A search of
    /// older text gives up as soon as it sees one newer.
    newest: AtomicU64,
}

enum Command {
    Reparse(ReparseRequest),
    /// Work out the folds of the parse published now, if they are not.
    Search,
}

struct ReparseRequest {
    /// Version the worker's tree is expected to be at BEFORE
    /// applying `edits`. The worker compares this against its
    /// own `tree.text_version` and falls back to full reparse on
    /// mismatch (see [`Syntax::parse_at_with_edits`] guards).
    from_version: u64,
    /// Version the resulting snapshot should be stamped with
    /// AFTER the parse completes.
    text_version: u64,
    /// Buffer at `text_version`. Slice B.5: carries the rope
    /// (cloning is O(1) via ropey's internal Arc) instead of a
    /// pre-materialized `String`. The worker materializes the
    /// rope to bytes via `buffer.as_string()` on the worker
    /// thread immediately before parse, moving the O(n) alloc
    /// off the input thread per paramount goal #1 ("UI thread
    /// does no I/O, no parsing"). Input-thread cost goes from
    /// O(n) String alloc + memcpy down to O(1) Arc bump (~ns).
    buffer: Buffer,
    /// Edit deltas in apply-order, taking the buffer from
    /// `from_version` to `text_version`. Empty = "no deltas
    /// available, do full reparse" (file load, document replace).
    edits: Vec<EditDelta>,
}

impl SyntaxHandle {
    /// Build a handle for `lang` and start the worker task.
    /// Returns `Ok(None)` for `Lang::Plain` or any language not
    /// registered in the supplied registry -- the App treats
    /// `None` as "no syntax highlighting for this buffer".
    pub fn spawn(lang: Lang, registry: Arc<LangRegistry>) -> Result<Option<Self>, SyntaxError> {
        let Some(syntax) = Syntax::for_language_with_registry(lang, registry)? else {
            return Ok(None);
        };
        Ok(Some(Self::seeded(syntax)))
    }

    /// Wrap a pre-built `Syntax` (already parsed or not) in a
    /// handle. Used by tests that want to drive parses
    /// synchronously and then read the result, and by callers
    /// that already constructed a `Syntax` for other reasons
    /// (one-shot help-buffer markdown highlighting).
    ///
    /// **Production callers must use [`Self::seeded_with_runtime`]
    /// instead.** This method falls back to
    /// `Handle::try_current()` which silently fails when the
    /// caller hasn't entered a tokio context (notably: editor
    /// startup runs from a synchronous `main()`, before the
    /// runtime is set up). When that fails, the worker is never
    /// spawned and `request_reparse` calls go to a dropped
    /// channel -- the snapshot stays at the seeded state forever
    /// and no reparses ever run. LSP solved the same problem
    /// with an explicit runtime handle (see app.rs:96-100); this
    /// constructor remains for tests that already run inside a
    /// tokio context.
    pub fn seeded(syntax: Syntax) -> Self {
        let (handle, cmd_rx) = Self::unstarted(&syntax);
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(handle.worker(syntax, cmd_rx, None));
            }
            Err(_) => {
                // No worker will ever search this parse, and nothing can
                // change it, so it is searched once here.
                drop(cmd_rx);
                let parse = syntax.snapshot();
                if parse.tree().is_some() {
                    handle.folds.store(Some(Arc::new(TreeFolds {
                        text_version: parse.text_version(),
                        folds: crate::folds::compute_syntax_folds(parse).map(Arc::new),
                        code_block_lines: Arc::new(
                            crate::folds::compute_code_block_lines(parse).unwrap_or_default(),
                        ),
                    })));
                }
            }
        }
        handle
    }

    /// A handle for `syntax`, and the receiving end of its channel, with no
    /// worker yet.
    fn unstarted(syntax: &Syntax) -> (Self, mpsc::UnboundedReceiver<Command>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<Command>();
        let handle = Self {
            snapshot: Arc::new(ArcSwap::from_pointee(syntax.snapshot_owned())),
            folds: Arc::new(ArcSwapOption::empty()),
            search: Arc::new(FoldSearch::default()),
            cmd_tx,
        };
        (handle, cmd_rx)
    }

    /// The worker for this handle, owning `syntax`.
    fn worker(
        &self,
        syntax: Syntax,
        cmd_rx: mpsc::UnboundedReceiver<Command>,
        on_publish: Option<Arc<dyn Fn() + Send + Sync + 'static>>,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        worker_main(
            syntax,
            cmd_rx,
            Published {
                snapshot: self.snapshot.clone(),
                folds: self.folds.clone(),
                search: self.search.clone(),
                on_publish,
            },
        )
    }

    /// Wrap a pre-built `Syntax` and spawn the worker on the
    /// supplied tokio runtime handle. **This is the production
    /// constructor.** Mirrors what
    /// `lattice_lsp::supervisor::LspSupervisor::spawn` does: take
    /// an explicit handle so the worker actually starts even when
    /// the caller hasn't entered a tokio context yet (editor
    /// startup runs from synchronous `main()` and constructs the
    /// handle before the main loop enters tokio).
    ///
    /// Without this, `Handle::try_current()` in [`Self::seeded`]
    /// silently fails, the worker is never spawned, and Option B's
    /// entire incremental-reparse pipeline is dead -- `request_reparse`
    /// sends to a dropped channel, the snapshot stays at the seeded
    /// state, and no edit ever produces a fresh tree. The user-visible
    /// symptom is "syntax highlighting is stuck to byte positions and
    /// never tracks document edits" -- which was the bug originally
    /// reported against indent (`>>`) and backspace flows.
    /// `on_publish`, when `Some`, is called after every snapshot publish
    /// (both the intermediate edit-shift and the final reparse).
    /// Production passes a closure that fires the host's `async_landed`
    /// Notify (waking the actor) and publishes a `SyntaxReparsed` event
    /// on the event bus; the event subscriber then fires `cells_wake` so
    /// idle reparses repaint without a keystroke. Tests pass `None`.
    pub fn seeded_with_runtime(
        syntax: Syntax,
        runtime: &tokio::runtime::Handle,
        on_publish: Option<Arc<dyn Fn() + Send + Sync + 'static>>,
    ) -> Self {
        let (handle, cmd_rx) = Self::unstarted(&syntax);
        runtime.spawn(handle.worker(syntax, cmd_rx, on_publish));
        handle
    }

    /// Wait-free read of the latest parse snapshot. Hot path;
    /// renderer / fold provider / completion call this on every
    /// frame.
    pub fn snapshot(&self) -> Arc<SyntaxSnapshot> {
        self.snapshot.load_full()
    }

    /// Borrow the snapshot via `ArcSwap`'s short-lived guard.
    /// Cheaper than [`Self::snapshot`] when the caller only
    /// needs to read a single field (no `Arc::clone`).
    pub fn with_snapshot<R>(&self, f: impl FnOnce(&SyntaxSnapshot) -> R) -> R {
        let guard = self.snapshot.load();
        f(&guard)
    }

    /// Convenience: latest `Lang`. Wait-free.
    pub fn lang(&self) -> Lang {
        self.snapshot.load().lang()
    }

    /// The folds and code-block lines of the latest parse they have been
    /// worked out for, which can be older than [`Self::snapshot`]'s: they
    /// follow each parse, and a newer edit stops the search. Wait-free.
    pub fn tree_folds(&self) -> Option<Arc<TreeFolds>> {
        self.folds.load_full()
    }

    /// Say whether this buffer's folds come from its tree. While they do,
    /// the worker works them out after every parse, and turning it on asks
    /// for the current parse's straight away. While they do not, it works
    /// out only code-block lines. Cheap enough to call on every tick.
    pub fn want_folds(&self, wanted: bool) {
        let was = self.search.wanted.swap(wanted, Ordering::AcqRel);
        if wanted && !was {
            let _ = self.cmd_tx.send(Command::Search);
        }
    }

    /// Request that the worker reparse `buffer` and stamp the
    /// resulting snapshot with `text_version`. Fire-and-forget;
    /// the new snapshot is observable via [`Self::snapshot`]
    /// once the worker completes the parse.
    ///
    /// Slice B.5: takes `Buffer` (clones in O(1) via ropey's
    /// internal Arc) rather than `String`. The full source
    /// materialization moves to the worker, off the input
    /// thread.
    ///
    /// `from_version` is the version-baseline the worker's tree
    /// is expected to be at BEFORE applying `edits`. The worker
    /// uses it to detect mismatches (dropped requests, file
    /// load, document replace) and falls back to full reparse
    /// when the cached tree's version doesn't match.
    ///
    /// `edits` carries the tree-sitter-shaped deltas in apply
    /// order, taking the buffer from `from_version` to
    /// `text_version`. Empty `edits` = "do a full reparse"
    /// (file load / cold-start path).
    ///
    /// Coalesced: queued requests' edits are accumulated in
    /// order; the latest queued request's `buffer` and
    /// `text_version` win; the earliest queued request's
    /// `from_version` survives so the burst's baseline is
    /// preserved.
    pub fn request_reparse(
        &self,
        from_version: u64,
        text_version: u64,
        buffer: Buffer,
        edits: Vec<EditDelta>,
    ) {
        // Before the send, so a search of older text has stopped looking by
        // the time the worker could take this request.
        self.search.newest.fetch_max(text_version, Ordering::AcqRel);
        let _ = self.cmd_tx.send(Command::Reparse(ReparseRequest {
            from_version,
            text_version,
            buffer,
            edits,
        }));
    }
}

impl std::fmt::Debug for SyntaxHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let snap = self.snapshot.load();
        f.debug_struct("SyntaxHandle")
            .field("lang", &snap.lang())
            .field("text_version", &snap.text_version())
            .finish_non_exhaustive()
    }
}

// K.4.7 (2026-06-08): `ExcerptHighlighter` impl so `MultibufferDocumentHandle`
// can return `Arc<dyn ExcerptHighlighter>` without exposing `SyntaxHandle`
// to `lattice-runtime` (which would create a dep cycle).
impl lattice_cells::ExcerptHighlighter for SyntaxHandle {
    fn highlight_lines(&self, lo: u32, hi: u32) -> Option<Vec<Vec<lattice_cells::StyledSpan>>> {
        self.snapshot().highlight_lines(lo, hi).ok()
    }

    fn highlight_version(&self) -> u64 {
        // `render_version`, NOT `text_version`: one edit publishes twice
        // (byte-shifted intermediate, then completed reparse) and both carry
        // the same `text_version`, so a cache keyed on it never rebuilds with
        // colour. See `SyntaxSnapshot::render_version`.
        self.snapshot().render_version()
    }
}

/// Test-only: make the next parse inside the worker panic.
///
/// A tree-sitter panic cannot be induced on demand from outside, and the
/// property it guards — the worker SURVIVES one and keeps serving later
/// requests — is the difference between one stale frame and a buffer whose
/// highlighting is dead until it is reopened. That is worth a hook.
#[cfg(test)]
pub(crate) static PANIC_NEXT_PARSE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Test-only: make the next fold search panic.
#[cfg(test)]
pub(crate) static PANIC_NEXT_SEARCH: AtomicBool = AtomicBool::new(false);

/// Test-only: hold the next fold search before it starts, saying so on the
/// first channel, until the test sends on the second, so that the test can
/// ask for a newer edit while it runs.
#[cfg(test)]
pub(crate) static HOLD_NEXT_SEARCH: std::sync::Mutex<Option<SearchHold>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
pub(crate) type SearchHold = (
    tokio::sync::oneshot::Sender<()>,
    std::sync::mpsc::Receiver<()>,
);

/// Test-only: told each time a fold search ends, however it ends.
#[cfg(test)]
pub(crate) static SEARCH_ENDED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Where the worker publishes, and what it is told.
struct Published {
    snapshot: Arc<ArcSwap<SyntaxSnapshot>>,
    folds: Arc<ArcSwapOption<TreeFolds>>,
    search: Arc<FoldSearch>,
    on_publish: Option<Arc<dyn Fn() + Send + Sync + 'static>>,
}

impl Published {
    fn wake(&self) {
        if let Some(cb) = self.on_publish.as_ref() {
            cb();
        }
    }

    /// Work out the folds and code-block lines of the published parse, and
    /// publish them, unless they are worked out already, nothing wants
    /// them, or a newer edit has been asked for, whose parse will search
    /// instead. Runs after the parse is published, so highlighting never
    /// waits for it.
    async fn search_tree(&self) {
        let parse = self.snapshot.load_full();
        let version = parse.text_version();
        if parse.tree().is_none() || !parse.tree_reflects(version) {
            return;
        }
        let search = self.search.clone();
        let wanted = search.wanted.load(Ordering::Acquire);
        if let Some(done) = self.folds.load().as_ref()
            && done.text_version == version
            && (done.folds.is_some() || !wanted)
        {
            return;
        }
        if search.newest.load(Ordering::Acquire) > version {
            return;
        }
        let Some(query) = parse.registry().folds_query(parse.lang().name()) else {
            return;
        };
        if !wanted && query.capture_index_for_name("codeblock").is_none() {
            return;
        }
        let found = tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            hold_until_released();
            #[cfg(test)]
            #[allow(clippy::panic, reason = "the panic is what is being tested")]
            if PANIC_NEXT_SEARCH.swap(false, Ordering::SeqCst) {
                panic!("injected fold search panic");
            }
            let superseded = || search.newest.load(Ordering::Acquire) > version;
            let kinds = parse.registry().fold_kinds(parse.lang().name());
            let folds = if wanted {
                search_folds(&parse, kinds, &superseded)?.map(Arc::new)
            } else {
                None
            };
            let code_block_lines = search_code_block_lines(&parse, &superseded)?;
            // A search can end between two checks after a newer edit came in.
            if superseded() {
                return Err(Superseded);
            }
            Ok::<_, Superseded>(TreeFolds {
                text_version: version,
                folds,
                code_block_lines: Arc::new(code_block_lines.unwrap_or_default()),
            })
        })
        .await;
        #[cfg(test)]
        SEARCH_ENDED.notify_one();
        match found {
            Ok(Ok(found)) => {
                self.folds.store(Some(Arc::new(found)));
                tracing::debug!(
                    target: "lattice_host::syntax",
                    text_version = version,
                    "syntax_fold_search_published"
                );
                self.wake();
            }
            Ok(Err(Superseded)) => {
                tracing::debug!(
                    target: "lattice_host::syntax",
                    text_version = version,
                    "syntax_fold_search_superseded"
                );
            }
            // The folds already published stay, moved with the text by the
            // editor, and the next parse searches again.
            Err(join_err) => {
                tracing::error!(
                    target: "lattice_host::syntax",
                    error = %join_err,
                    text_version = version,
                    "syntax_fold_search_failed"
                );
            }
        }
    }
}

#[cfg(test)]
fn hold_until_released() {
    let held = HOLD_NEXT_SEARCH.lock().ok().and_then(|mut h| h.take());
    if let Some((holding, release)) = held {
        let _ = holding.send(());
        let _ = release.recv_timeout(std::time::Duration::from_secs(5));
    }
}

/// Worker loop. Owns the `Syntax` exclusively; processes
/// reparse requests in FIFO order, coalescing newer requests on
/// top of older ones before running each parse on a blocking
/// pool thread. Exits when every handle is dropped (sender
/// closes the channel).
///
/// Coalescing semantics (slice B.2): when multiple requests
/// arrive while the worker is busy, edits accumulate in arrival
/// order while `text` and `text_version` snap to the latest, and
/// `from_version` snaps to the earliest. Result: a single parse
/// applies the union of edits in order, taking the cached tree
/// from the burst's baseline to the burst's tip in one step.
/// Dropping older requests in favour of the latest (the pre-B.2
/// behaviour) would lose their edits and silently corrupt the
/// cached tree's byte ranges -- the new shape preserves them.
///
/// Edit count is capped at [`MAX_INCREMENTAL_EDITS_PER_REQUEST`].
/// Beyond that, the worker drops the edits and lets the syntax's
/// full-reparse fallback fire (still publishes a correct tree,
/// just at full-reparse cost).
async fn worker_main(
    mut syntax: Syntax,
    mut cmd_rx: mpsc::UnboundedReceiver<Command>,
    published: Published,
) {
    let snapshot = published.snapshot.clone();
    while let Some(cmd) = cmd_rx.recv().await {
        let mut req = match cmd {
            Command::Reparse(req) => req,
            Command::Search => {
                published.search_tree().await;
                continue;
            }
        };
        // Coalesce queued requests: accumulate edits in order,
        // take latest buffer/text_version, keep earliest
        // from_version. The mailbox is FIFO so this preserves
        // edit ordering across the burst. A search asked for meanwhile
        // runs after this parse anyway.
        let mut acc_edits = std::mem::take(&mut req.edits);
        while let Ok(next) = cmd_rx.try_recv() {
            let Command::Reparse(mut next) = next else {
                continue;
            };
            if next.text_version >= req.text_version {
                acc_edits.append(&mut next.edits);
                req.buffer = next.buffer;
                req.text_version = next.text_version;
            }
        }
        req.edits = acc_edits;

        // Pathological-burst guard: if the accumulated edit list
        // exceeds the cap, drop the edits and let the syntax's
        // empty-edits guard route us to a full reparse. Cheaper
        // than applying ~thousands of `tree.edit()` calls before
        // the parse.
        if req.edits.len() > MAX_INCREMENTAL_EDITS_PER_REQUEST {
            req.edits.clear();
        }

        // Run the parse on a blocking thread; tree-sitter
        // parses can take ~ms on large buffers and we don't
        // want to tie up a tokio worker thread. The closure
        // moves `syntax` in and back out so we keep ownership.
        let ReparseRequest {
            from_version,
            text_version,
            buffer,
            edits,
        } = req;
        let snapshot_for_intermediate = snapshot.clone();
        let parsed = tokio::task::spawn_blocking(move || {
            // The parse is wrapped so a panic inside tree-sitter cannot take
            // `syntax` with it: the closure hands ownership back either way and
            // the caller decides what to do. See the `Err` arm below for why
            // that matters more than it looks.
            let mut panicked = false;
            // Slice B.5: materialize the source bytes on the
            // worker thread, not the input thread. `as_string`
            // is O(n) for the rope but happens here on the
            // spawn_blocking pool.
            let text = buffer.as_string();
            // Slice C.2: two-stage parse with intermediate
            // publish.
            //
            // Stage 1 (fast, ~µs): try_apply_intermediate runs
            // tree.edit() per delta -- shifts every node's byte
            // range to track the edits -- and updates the
            // snapshot's source + text_version. The result is
            // byte-aligned (all node ranges match the new
            // source) but tree shape is pre-parse for the
            // changed regions.
            //
            // Publishing the intermediate now means the renderer
            // sees byte-aligned spans for the entire parse
            // window. Lines below a deleted line, lines after a
            // multi-byte insert, etc. all paint at correct
            // positions immediately -- no flicker for unchanged
            // content. Only the changed region's tree shape is
            // briefly stale (which usually doesn't affect
            // colour: shape-staleness within a string node, an
            // identifier node, etc. produces the same span as
            // the post-parse shape).
            //
            // Stage 2 (slow, ~50-300µs): reparse_with_cached_tree
            // runs Parser::parse with the (already edited) tree
            // as seed. tree-sitter reuses unchanged subtrees;
            // only the edited region gets re-parsed. The final
            // publish lands a moment later.
            //
            // On guard failure (no cached tree, version mismatch,
            // byte-length mismatch), Stage 1 returns Err, and we
            // fall through to a full reparse with a single
            // publish.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                #[cfg(test)]
                if PANIC_NEXT_PARSE.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    panic!("injected parse panic");
                }
                let intermediate_ok = !edits.is_empty()
                    && syntax
                        .try_apply_intermediate(&text, text_version, from_version, &edits)
                        .is_ok();
                if intermediate_ok {
                    snapshot_for_intermediate.store(Arc::new(syntax.snapshot_owned()));
                    syntax.reparse_with_cached_tree(from_version);
                } else {
                    syntax.parse_at(&text, text_version);
                }
            }));
            if outcome.is_err() {
                panicked = true;
            }
            (syntax, panicked)
        })
        .await;
        let (next, panicked) = match parsed {
            Ok(pair) => pair,
            Err(join_err) => {
                // The task could not be joined at all — cancelled, or the
                // runtime is shutting down. Nothing left to own, so the worker
                // does have to stop here; but it says so first, because the
                // symptom on screen (highlighting frozen forever, redraw does
                // not help, reopening the file fixes it) says nothing about
                // which layer died.
                tracing::error!(
                    target: "lattice_host::syntax",
                    error = %join_err,
                    text_version,
                    "syntax_reparse_worker_stopped"
                );
                return;
            }
        };
        if panicked {
            // A PANIC IN THE PARSE IS NO LONGER FATAL TO THE WORKER.
            //
            // It used to be: the panic destroyed `syntax`, the worker
            // `return`ed, and every later request went into a channel with no
            // receiver. The snapshot froze at the last good parse for the life
            // of that buffer — `<C-l>` cannot help, because a redraw rebuilds
            // from a snapshot that is never going to change again, and only
            // reopening the file (a NEW handle, a NEW worker) recovered.
            //
            // It also died SILENTLY, which is why the pair of
            // `syntax_reparse_requested` / `syntax_reparse_published` lines
            // pointed at the worker and then stopped: nothing recorded the
            // reason. Now the panic is caught inside the closure, `syntax`
            // comes back, and the worker keeps serving the next request — so a
            // parse that fails while a grammar is mid-rebuild costs one stale
            // frame instead of a permanently dead buffer.
            //
            // Skipping the publish is deliberate: the tree is in whatever state
            // the panic left it, and painting from it would be worse than
            // painting from the last known-good snapshot.
            tracing::error!(
                target: "lattice_host::syntax",
                from_version,
                text_version,
                "syntax_reparse_panicked"
            );
            syntax = next;
            continue;
        }
        snapshot.store(Arc::new(next.snapshot_owned()));
        syntax = next;
        // The far end of `syntax_reparse_requested`. A request logged with no
        // publish logged after it means the parse never completed — the
        // blocking task panicked and the `return` above took the worker down
        // with it, after which every later request sends into a channel with
        // no receiver and the snapshot is frozen for good. That is a
        // never-self-heals shape, and it is indistinguishable on screen from
        // a stale display matrix; these two lines together are what tell them
        // apart. One line per reparse, not per frame.
        tracing::debug!(
            target: "lattice_host::syntax",
            text_version = snapshot.load().text_version(),
            "syntax_reparse_published"
        );
        // 2026-06-03 (slice B.1): wake the host so the editor actor
        // re-publishes render state now that fresh syntax is
        // available — without this, an idle reparse (no keystroke in
        // flight) wouldn't repaint until the next key. Reached by both
        // the incremental and full-reparse paths (single fire point).
        // The intermediate publish above already advanced the snapshot
        // version, so one wake here suffices.
        published.wake();
        published.search_tree().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Lang;
    use crate::syntax::Syntax;
    use std::time::Duration;
    use tokio::sync::Notify;

    /// Three functions, so three folds, `n` times over.
    fn functions(n: usize) -> String {
        "fn a() {\n    b();\n}\n".repeat(n)
    }

    /// A handle on a parse of `text` at version 1, and the fold versions
    /// published as each wake fires, in order.
    fn watched(lang: Lang, text: &str) -> (SyntaxHandle, Arc<std::sync::Mutex<Vec<Option<u64>>>>) {
        let mut s = Syntax::for_language(lang)
            .expect("a grammar")
            .expect("a grammar");
        s.parse_at(text, 1);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let handle_slot: Arc<std::sync::OnceLock<SyntaxHandle>> = Arc::default();
        let (slot, record) = (handle_slot.clone(), seen.clone());
        let handle = SyntaxHandle::seeded_with_runtime(
            s,
            &tokio::runtime::Handle::current(),
            Some(Arc::new(move || {
                if let Some(h) = slot.get() {
                    record
                        .lock()
                        .expect("the record")
                        .push(h.tree_folds().map(|t| t.text_version));
                }
            })),
        );
        handle_slot.set(handle.clone()).ok();
        (handle, seen)
    }

    /// The fold search ends, however it ends.
    async fn search_ended() {
        tokio::time::timeout(Duration::from_secs(5), SEARCH_ENDED.notified())
            .await
            .expect("a fold search ran");
    }

    fn reparse(handle: &SyntaxHandle, from: u64, to: u64, text: &str) {
        handle.request_reparse(from, to, Buffer::from_text(text), Vec::<EditDelta>::new());
    }

    /// Once folds are wanted, the current parse is searched with no new
    /// edit, and so is each parse after it. Each result wakes the editor,
    /// after the parse's own wake, so highlighting never waits for folds.
    #[tokio::test]
    async fn folds_follow_each_parse_and_wake_the_editor() {
        let _serialised = WORKER_TESTS.lock().await;
        let (handle, seen) = watched(Lang::Rust, &functions(3));
        assert!(handle.tree_folds().is_none(), "not wanted yet");

        handle.want_folds(true);
        search_ended().await;
        let found = handle.tree_folds().expect("searched");
        assert_eq!(found.text_version, 1);
        assert_eq!(found.folds.as_ref().map(|f| f.len()), Some(3));

        reparse(&handle, 1, 2, &functions(5));
        search_ended().await;
        let found = handle.tree_folds().expect("searched");
        assert_eq!(found.text_version, 2);
        assert_eq!(found.folds.as_ref().map(|f| f.len()), Some(5));
        // The parse's wake saw the old folds; the search's, the new.
        assert_eq!(
            *seen.lock().expect("the record"),
            [Some(1), Some(1), Some(2)]
        );
    }

    /// A search that a newer edit overtakes stops, publishes nothing, and
    /// leaves the newer parse to search.
    #[tokio::test]
    async fn a_search_overtaken_by_an_edit_gives_way_to_the_next() {
        let _serialised = WORKER_TESTS.lock().await;
        let (handle, seen) = watched(Lang::Rust, &functions(3));
        handle.want_folds(true);
        search_ended().await;

        let (holding, held) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        *HOLD_NEXT_SEARCH.lock().expect("the hold") = Some((holding, released));
        reparse(&handle, 1, 2, &functions(50));
        // The search of version 2 is held; version 3 is asked for under it.
        tokio::time::timeout(Duration::from_secs(5), held)
            .await
            .expect("the search of version 2 started")
            .expect("the hold said so");
        reparse(&handle, 2, 3, &functions(4));
        release.send(()).expect("the search is held");
        search_ended().await;
        search_ended().await;
        let found = handle.tree_folds().expect("searched");
        assert_eq!(found.text_version, 3);
        assert_eq!(found.folds.as_ref().map(|f| f.len()), Some(4));
        assert!(
            !seen.lock().expect("the record").contains(&Some(2)),
            "the overtaken search published nothing: {:?}",
            seen.lock().expect("the record")
        );
    }

    /// A search that fails keeps the folds already published, and the
    /// worker searches the next parse as usual.
    #[tokio::test]
    async fn a_failed_search_keeps_the_folds_it_had() {
        let _serialised = WORKER_TESTS.lock().await;
        let (handle, _) = watched(Lang::Rust, &functions(3));
        handle.want_folds(true);
        search_ended().await;

        PANIC_NEXT_SEARCH.store(true, Ordering::SeqCst);
        reparse(&handle, 1, 2, &functions(5));
        search_ended().await;
        assert!(
            !PANIC_NEXT_SEARCH.load(Ordering::SeqCst),
            "the search failed"
        );
        let kept = handle.tree_folds().expect("kept");
        assert_eq!(kept.text_version, 1);
        assert_eq!(kept.folds.as_ref().map(|f| f.len()), Some(3));

        reparse(&handle, 2, 3, &functions(4));
        search_ended().await;
        assert_eq!(handle.tree_folds().map(|t| t.text_version), Some(3));
    }

    /// Code-block lines follow each parse whether folds are wanted or not,
    /// and folds are not searched for while they are not.
    #[tokio::test]
    async fn code_block_lines_follow_each_parse_without_folds() {
        let _serialised = WORKER_TESTS.lock().await;
        let (handle, _) = watched(Lang::Markdown, "# a\n");
        reparse(&handle, 1, 2, "# a\n\n```\ncode\n```\n");
        search_ended().await;
        let found = handle.tree_folds().expect("searched");
        assert_eq!(found.text_version, 2);
        assert!(found.folds.is_none(), "folds are not wanted");
        assert_eq!(*found.code_block_lines, [2, 3, 4]);
    }

    /// Serialise the worker tests: [`PANIC_NEXT_PARSE`] is PROCESS-GLOBAL.
    ///
    /// Run concurrently, one test's armed panic is consumed by the other's
    /// parse — the panic lands in the wrong worker and both fail, which is
    /// exactly what happened the first time this test was written. A global
    /// injection point needs a global lock; making the tests look independent
    /// when they share a static is how a suite earns a reputation for
    /// flakiness. `tokio::sync::Mutex` because the critical section spans
    /// `.await`.
    static WORKER_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Slice B.1 (2026-06-03): a reparse publish must fire the
    /// `on_publish` wake so the editor actor can re-publish render
    /// state on idle reparse completion. Without this, an idle reparse
    /// (no keystroke in flight) never repaints — the markdown
    /// "highlighting never comes back" symptom's idle half.

    /// A panicking parse must NOT kill the worker.
    ///
    /// It used to: the panic destroyed the `Syntax`, the worker returned, and
    /// every later request went into a channel with no receiver. The snapshot
    /// froze at the last good parse for the life of that buffer — `<C-l>` could
    /// not help, because a redraw rebuilds from a snapshot that will never
    /// change again, and only reopening the file recovered.
    ///
    /// It died silently too, which is why a debug log showed
    /// `syntax_reparse_requested` lines with no `syntax_reparse_published`
    /// after them and nothing saying why.
    ///
    /// The second request is the whole test: one bad parse costs a stale frame,
    /// not the buffer.
    #[tokio::test]
    async fn a_panicking_parse_does_not_kill_the_worker() {
        let _serialised = WORKER_TESTS.lock().await;
        let mut s = Syntax::for_language(Lang::Rust).unwrap().unwrap();
        s.parse_at("fn main() {}\n", 1);
        let wake = Arc::new(Notify::new());
        let wake_cb = wake.clone();
        let handle = SyntaxHandle::seeded_with_runtime(
            s,
            &tokio::runtime::Handle::current(),
            Some(Arc::new(move || wake_cb.notify_one())),
        );

        // Arm the panic, then ask for a reparse. It must publish nothing.
        PANIC_NEXT_PARSE.store(true, std::sync::atomic::Ordering::SeqCst);
        handle.request_reparse(
            1,
            2,
            Buffer::from_text("fn main() {}\n// two\n"),
            Vec::<EditDelta>::new(),
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(500), wake.notified())
                .await
                .is_err(),
            "a panicking parse must not publish a half-built tree"
        );

        // The worker is still alive: the NEXT request publishes normally.
        handle.request_reparse(
            1,
            3,
            Buffer::from_text("fn main() {}\n// three\n"),
            Vec::<EditDelta>::new(),
        );
        tokio::time::timeout(Duration::from_secs(2), wake.notified())
            .await
            .expect("the worker survived the panic and published the next parse");
        assert_eq!(
            handle.snapshot().text_version(),
            3,
            "and the snapshot advanced to the version that parsed cleanly"
        );
    }

    #[tokio::test]
    async fn reparse_publish_fires_on_publish_wake() {
        let _serialised = WORKER_TESTS.lock().await;
        let mut s = Syntax::for_language(Lang::Rust).unwrap().unwrap();
        s.parse_at("fn main() {}\n", 1);
        let wake = Arc::new(Notify::new());
        let wake_cb = wake.clone();
        let handle = SyntaxHandle::seeded_with_runtime(
            s,
            &tokio::runtime::Handle::current(),
            Some(Arc::new(move || wake_cb.notify_one())),
        );

        // Full reparse (empty edits) to version 2.
        handle.request_reparse(
            1,
            2,
            Buffer::from_text("fn main() {}\n// new\n"),
            Vec::<EditDelta>::new(),
        );

        // The worker must fire the wake after publishing.
        tokio::time::timeout(Duration::from_secs(2), wake.notified())
            .await
            .expect("on_publish wake must fire after a reparse publish");
        assert_eq!(
            handle.snapshot().text_version(),
            2,
            "snapshot must reflect the reparsed version once the wake fires"
        );
    }
}
