//! The diff minor modes + the host-side bridge that toggles them on
//! participating buffers as `DiffSession`s open and close.
//!
//! ## The invariant
//!
//! A buffer participates in any [`DiffSession`] ⟺ `diff-gutter-mode`
//! (its hunk signs and `]c` / `[c`) is active on it. A buffer
//! participates in a diff session — one the user opened, not the
//! gutter's comparison against HEAD ([`SessionRole`]) — ⟺ `diff-mode` is
//! active on it. A tracked file that is not being diffed therefore never
//! has `diff-mode`, and never its `foldmethod=diff`.
//!
//! `diff-highlight-mode`, which colours the text itself, is not part of
//! the invariant. `diff-mode` turns it on with itself, and from then on
//! it is the user's to toggle, in a diff or on a tracked file.
//!
//! The toggle for the other two lives inside the
//! [`DiffSubsystem`] (`register_with_sources` /
//! `drop_session`) so every present and future `:diff*`
//! ex-command (`:diff <buf>`, `:diffthis`, `:diffsplit`,
//! future `:Gdiff` D.7, future `:diff-accept` / `:diff-reject`
//! D.6) and the doc-close auto-drop
//! (`note_buffer_closed → drop_session`) inherit the toggle
//! without each call site repeating the activation logic.
//! See `docs/dev/architecture/diff-system.md` §3.4.7.
//!
//! ## Why a bridge instead of a direct call
//!
//! The subsystem holds an `Arc<DiffSubsystem>` and may be
//! invoked from a tokio worker (the bus-subscription drainer
//! that translates `DocumentClosed` events into
//! `drop_session`). The mode-activation API
//! (`ModeRegistry::activate_minor` / `deactivate_minor`)
//! needs `&mut ActiveModes` per buffer plus references to
//! mode-guards, config, event bus, and services — all of which
//! live on `Editor` and aren't shareable across threads.
//!
//! The bridge resolves this by queueing mode changes from any
//! thread into a `Mutex<Vec<DiffModeChange>>` and exposing a
//! `drain_pending` call the editor invokes from the dispatch
//! tail (`publish_render_state`). The dispatch tail applies
//! each change using the existing `mode_registry` pattern.
//!
//! ## Why ref-counted per buffer
//!
//! v1's `:diff*` flows don't intentionally put the same
//! buffer in two sessions, but `lookup_session_for` indexes
//! only the primary side. A baseline-side buffer can therefore
//! be staged into a second session without the existing
//! rejection check catching it; D.6 three-way will plausibly
//! see a `MergeBase` participant also diffed against working
//! tree. Naive "session opens → mode on / session closes →
//! mode off" would flip diff-mode off prematurely when the
//! first of two sessions sharing a buffer closes.
//!
//! The bridge therefore keeps a per-buffer refcount keyed by
//! the participating session keys. Activation appends the
//! session key to the buffer's bucket; deactivation removes
//! it; the bridge enqueues a `Deactivate` change only when
//! the bucket empties.

use lattice_core::{BufferId, FoldOverlayServiceHandle, ProviderId};
use lattice_grammar::Effect;
use lattice_mode::registry::ModeRegistry;
use lattice_mode::{
    ActionContext, ActionHandler, ActionHandlerContribution, DecorationCtx, ElementContent,
    ElementId, GutterDecoration, GutterDiffKind, Keymap, KeymapEntry, LifecycleFuture, Mode,
    ModeContext, ModeId, ModeKind, ModelineElement, ModelineRole, ModelineService, Scope, Zone,
    keymap_entry,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::fold::{HunkFoldSource, UnchangedFoldSource};
use crate::subsystem::DiffSubsystemHandle;

// ──────────────────────────────────────────────────────────────
// DiffMode — the minor mode itself
// ──────────────────────────────────────────────────────────────

/// Render-time snapshot for `DiffMode::gutter_decorations`. Carries
/// the active buffer's diff sign map; injected by the renderer only for
/// the active-document buffer (sign_map is active-doc only).
pub struct DiffDecorationData {
    pub sign_map: std::sync::Arc<crate::overlay::DiffSignMap>,
}

// ──────────────────────────────────────────────────────────────
// Modeline element (ML.3): the `+N ~M` diff-stats segment
// ──────────────────────────────────────────────────────────────

/// Modeline element id for the diff add/change summary. Owned by the
/// diff subsystem (`feedback_mode_owns_its_surface`).
pub const DIFF_ELEMENT: &str = "diff";

/// Register the `diff` modeline descriptor (ML.3). `Scope::Global`: the
/// active document's session sign-map is a single shared value, so the
/// summary renders on the **active** pane's modeline (the renderer gates
/// Global elements to the active pane, modeline.md §7) — there is no
/// distinct per-side count to show. Content is computed host-side on the
/// actor (where the sign map already lives, `sync_diff_modeline_element`)
/// rather than counted on the render thread (paramount #1). Left zone,
/// after `core.path`.
pub fn register_diff_modeline_element(svc: &ModelineService) {
    svc.register(
        ModelineElement::new(ElementId::new(DIFF_ELEMENT), Zone::Left, 20)
            .with_scope(Scope::Global),
    );
}

/// Format a diff sign-map into the `+N ~M` modeline content (ML.3). The
/// formatter the diff subsystem owns — moved here from the retired
/// `DiffMode::status_line_items`. Empty content (no adds/changes) ⇒
/// hidden this frame (the caller's `apply` clears the slot).
pub fn diff_content(sign_map: &crate::overlay::DiffSignMap) -> ElementContent {
    use crate::overlay::DiffSignKind;
    let mut added = 0u32;
    let mut changed = 0u32;
    for (_line, kind) in sign_map.entries() {
        match kind {
            DiffSignKind::Add => added += 1,
            DiffSignKind::Change | DiffSignKind::Conflict | DiffSignKind::Remove => {
                changed += 1;
            }
            // A mark beside deleted lines, on a line that did not change.
            DiffSignKind::RemovedBelow | DiffSignKind::RemovedAbove => {}
        }
    }
    if added == 0 && changed == 0 {
        return ElementContent::default();
    }
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(format!("+{added}"));
    }
    if changed > 0 {
        parts.push(format!("~{changed}"));
    }
    ElementContent::text(
        parts.join(" "),
        ModelineRole::new(lattice_mode::modeline::ROLE_MODE_ITEM),
    )
}

/// `diff-gutter-mode` minor: what any buffer with hunks has, whether it
/// is in a diff or only compared against HEAD for its gutter. The hunk
/// signs, and `]c` / `[c` between hunks. The `+N ~M` modeline count reads
/// the same session (`sync_diff_modeline_element`), so it shows wherever
/// this mode does.
///
/// Split from `diff-mode` so that a tracked file, which is not being
/// diffed, gets these and nothing else. `diff-mode` carries what only a
/// diff has: `do` / `dp`, the diff's folds and `foldmethod=diff`.
pub struct DiffGutterMode;

impl DiffGutterMode {
    pub fn mode_id() -> ModeId {
        ModeId::new("diff-gutter-mode")
    }
}

impl Mode for DiffGutterMode {
    type Guard = ();
    fn id(&self) -> ModeId {
        Self::mode_id()
    }
    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }
    fn keymap(&self) -> Keymap {
        Keymap::from_entries(diff_gutter_mode_keymap_entries())
    }
    /// `]c` / `[c`. Bound globally at boot by the host's
    /// `register_mode_action_handlers` walk, as `diff-mode`'s are: the
    /// mode is active on many buffers at once, and a per-buffer
    /// registration would let one buffer's deactivation evict the handler
    /// for the rest. The resolvers return a generic
    /// `Effect::SelectionChange`; the host owns the cursor write.
    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        let next_hunk: ActionHandler = Arc::new(|ctx: &ActionContext<'_>| -> Option<Effect> {
            let sub = ctx.services.get::<DiffSubsystemHandle>()?;
            let active = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            sub.diff_next_hunk_effect(active, ctx.cursor.line)
        });
        let prev_hunk: ActionHandler = Arc::new(|ctx: &ActionContext<'_>| -> Option<Effect> {
            let sub = ctx.services.get::<DiffSubsystemHandle>()?;
            let active = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            sub.diff_prev_hunk_effect(active, ctx.cursor.line)
        });
        vec![
            ActionHandlerContribution {
                action_name: "action:hunk-next",
                handler: next_hunk,
            },
            ActionHandlerContribution {
                action_name: "action:hunk-prev",
                handler: prev_hunk,
            },
        ]
    }
    /// The hunk signs, in the `diff` sign column.
    fn gutter_decorations(&self, ctx: &DecorationCtx<'_>) -> Vec<GutterDecoration> {
        use crate::overlay::DiffSignKind;
        let Some(data) = ctx.service::<DiffDecorationData>() else {
            return Vec::new();
        };
        // SG.4b: a hunk mark is a sign in the `diff` column now — same
        // registry, same theme resolution, same priority rule as any other.
        let Some(ids) = ctx.service::<lattice_mode::BuiltinSignIds>() else {
            return Vec::new();
        };
        data.sign_map
            .entries()
            .iter()
            .map(|(line, kind)| {
                let sign = match kind {
                    DiffSignKind::Add => ids.for_diff(GutterDiffKind::Add),
                    DiffSignKind::Remove => ids.for_diff(GutterDiffKind::Remove),
                    DiffSignKind::Change => ids.for_diff(GutterDiffKind::Change),
                    DiffSignKind::Conflict => ids.for_diff(GutterDiffKind::Conflict),
                    DiffSignKind::RemovedBelow => ids.diff_remove_below,
                    DiffSignKind::RemovedAbove => ids.diff_remove_above,
                };
                GutterDecoration::Sign { line: *line, sign }
            })
            .collect()
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// `diff-highlight-mode` minor: colours a buffer's text by its hunks, the
/// changed rows and the changed words within them.
///
/// Apart from [`DiffGutterMode`] because the two differ in what they cost
/// the reader. Signs sit beside the text and can stay on all day; a
/// background behind the code competes with its syntax colours, so it is
/// for reading a diff. [`DiffMode`] implies it, and on any other file with
/// hunks it is off until `:diff-highlight-mode`.
///
/// The mode is the option it contributes. The host reads
/// [`UiDiffHighlight`](crate::options::UiDiffHighlight) when it publishes,
/// so neither renderer knows about the mode.
pub struct DiffHighlightMode;

impl DiffHighlightMode {
    pub fn mode_id() -> ModeId {
        ModeId::new("diff-highlight-mode")
    }
}

impl Mode for DiffHighlightMode {
    type Guard = ();
    fn id(&self) -> ModeId {
        Self::mode_id()
    }
    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }
    fn options(&self) -> lattice_config::OptionOverrideSet {
        lattice_config::overrides! {
            crate::options::UiDiffHighlight = true,
        }
    }
    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// `diff-mode` minor: a buffer in a diff session the user opened. Carries
/// `do` / `dp`, the diff's folds, and `foldmethod=diff` while it lasts.
/// The hunk signs and `]c` / `[c` are [`DiffGutterMode`]'s, which every
/// diffed buffer also has. Its colours are [`DiffHighlightMode`]'s, which
/// comes on with this mode and can be turned off on its own.
pub struct DiffMode;

impl DiffMode {
    pub fn mode_id() -> ModeId {
        ModeId::new("diff-mode")
    }
}

/// DX.3-C7 (2026-06-24): deregisters the buffer's [`HunkFoldSource`] when
/// `diff-mode` deactivates (the diff session closed, or the buffer's mode
/// set changed). `Drop` fires from the mode guard store when
/// `deactivate_minor` runs — the same Drop-based lifecycle multibuffer's
/// `MultibufferModeGuard` uses for its excerpt/file-boundary fold sources.
/// Empty when the fold service / diff subsystem weren't registered (some
/// test harnesses) — Drop is then a no-op.
pub struct DiffModeGuard {
    fold_registrations: Vec<(FoldOverlayServiceHandle, ProviderId)>,
}

impl Drop for DiffModeGuard {
    fn drop(&mut self) {
        for (svc, id) in self.fold_registrations.drain(..) {
            svc.remove_source(id);
        }
    }
}

impl Mode for DiffMode {
    type Guard = DiffModeGuard;
    fn id(&self) -> ModeId {
        Self::mode_id()
    }
    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }
    /// A diff opens highlighted, as vimdiff does, and the highlight goes
    /// when the diff ends. Implied, not queued by the bridge beside
    /// `diff-mode`, so the two change in one step, and turning the
    /// highlight off leaves the diff alone.
    fn implies(&self) -> &[ModeId] {
        static IMPLIED: OnceLock<Vec<ModeId>> = OnceLock::new();
        IMPLIED.get_or_init(|| vec![DiffHighlightMode::mode_id()])
    }
    /// While a buffer is diffed, its folds are the diff's and nothing
    /// else's, as vim's `:diffthis` sets `foldmethod=diff`.
    ///
    /// The diff's folds are overlays, and the buffer's own primary
    /// (an org file's headings, a source file's syntax) would otherwise
    /// run beside them. Two problems with that. The primary can hide
    /// the change being diffed: org opens with every heading closed, so
    /// a conflict sat inside a collapsed heading. And the two sets
    /// overlap without nesting. `foldmethod=diff` has no primary, so
    /// only this mode's folds run.
    ///
    /// `foldlevel=99` so a level a major set for its own folds (org's
    /// `0`) does not close the hunks. The diff's sources decide what
    /// starts closed: the unchanged stretches do, the changes do not.
    ///
    /// `High`, because other minors contribute a `foldmethod` too
    /// (`lsp-folding-mode`, when a server attaches) and minors resolve
    /// by activation order. A server attaching after the diff opened
    /// would otherwise put its folds back. `High` beats every mode
    /// contribution in any layer and still loses to the user's
    /// `:setlocal`, which is vim's arrangement: the diff sets the
    /// method, the user can still change it in that window.
    ///
    /// Layers, not writes: `:diffoff` deactivates the mode, the layer
    /// goes with it, and the buffer's own `foldmethod` and `foldlevel`
    /// come back.
    fn options(&self) -> lattice_config::OptionOverrideSet {
        lattice_config::overrides! {
            #[priority(High)]
            lattice_config::FoldMethodOption = lattice_core::FoldMethod::Diff,
            #[priority(High)]
            lattice_config::core_options::FoldLevel = 99,
        }
    }
    /// MO.x (2026-06-24): contribute the `do`/`dp` chords through the
    /// standard `Mode::keymap()` seam (the multibuffer `]e`/`[e` pattern).
    /// The host's K.2.4 translation pass resolves each entry's `cmd` name
    /// against the `CommandRegistry` and pushes the layer under
    /// `MinorMode(diff-mode)`, gated to diff-active buffers by K.1.c —
    /// retiring the host's bespoke explicit `push_layer` (the emacs-keys
    /// host-push that DX.5/DX.7 left as this follow-up). The binding choice
    /// now lives wholly with the mode; the host pushes nothing diff-specific.
    fn keymap(&self) -> Keymap {
        Keymap::from_entries(diff_mode_keymap_entries())
    }
    /// CR.1 (2026-06-24): the `do`/`dp` chord handler bodies, now
    /// mode-owned (they were `Editor::do_diff_get`/`do_diff_put` +
    /// `Action::DiffGet`/`DiffPut` host-side). Bound globally
    /// (buffer-agnostic) at boot by the host's `register_mode_action_handlers`
    /// walk: `diff-mode` is active on many buffers at once and the
    /// `ActionHandlerRegistry` is keyed by `CommandId` alone, so a
    /// per-`on_activate` registration would let one buffer's deactivation
    /// evict the handler for the others — the snippet `action:snippet-expand`
    /// precedent. Each handler reads the active buffer + cursor from the
    /// `ActionContext` and the diff session from the `DiffSubsystemHandle`
    /// service, resolves the hunk via `DiffSubsystem::diff_*_effect`, and
    /// hands the host an `Effect::ApplyEdit` (CR.0): the mode owns the
    /// resolution, the host owns the apply. `do`/`dp` pass `None` as the
    /// target (auto-resolve the peer in 2-way; "target required" in 3-way);
    /// the `:diffget`/`:diffput` optional `<bufnr>` is a separate host call
    /// into the same `diff_*_effect` resolver.
    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        let get: ActionHandler = Arc::new(|ctx: &ActionContext<'_>| -> Option<Effect> {
            let sub = ctx.services.get::<DiffSubsystemHandle>()?;
            let active = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            sub.diff_get_effect(active, ctx.cursor.line, None)
        });
        let put: ActionHandler = Arc::new(|ctx: &ActionContext<'_>| -> Option<Effect> {
            let sub = ctx.services.get::<DiffSubsystemHandle>()?;
            let active = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            sub.diff_put_effect(active, ctx.cursor.line, None)
        });
        vec![
            ActionHandlerContribution {
                action_name: "action:diff-get",
                handler: get,
            },
            ActionHandlerContribution {
                action_name: "action:diff-put",
                handler: put,
            },
            // Which file to keep is the session's; closing panes is the
            // host's, behind the effect `:diff-close` also emits.
            ActionHandlerContribution {
                action_name: "action:diff-close",
                handler: Arc::new(|_: &ActionContext<'_>| Some(Effect::DiffClose { force: false })),
            },
        ]
    }
    /// DX.3-C7 (2026-06-24) / D-fix.5 (2026-06-26): register the buffer's
    /// diff fold sources.
    ///
    /// Mirrors `MultibufferMode::on_activate`: pull the
    /// `FoldOverlayService` + the data handle (`DiffSubsystemHandle`) +
    /// the `ConfigRegistry` from the service registry, resolve the diff
    /// session and the buffer's `ranges` slot, and register TWO sources
    /// over them:
    /// - [`HunkFoldSource`] — folds the hunks (open by default);
    /// - [`UnchangedFoldSource`] (D-fix.5) — folds their complement, the
    ///   unchanged gaps (closed by default; vimdiff `foldmethod=diff`).
    ///
    /// D-fix.5 resolves via `lookup_session_for` (not the primary-only
    /// `lookup`) + `participant_slot`, so EVERY participant — including
    /// the baseline-side *secondary* buffer — registers sources folding
    /// its OWN side. Both panes fold in lockstep; under scroll-bind,
    /// folding only one side would desync the side-by-side view.
    ///
    /// The returned [`DiffModeGuard`]'s `Drop` removes both sources when
    /// the mode deactivates. Missing service / no session / no slot just
    /// skips (empty guard) — folds inactive, never a panic.
    fn on_activate(&self, ctx: ModeContext) -> LifecycleFuture<'_, DiffModeGuard> {
        Box::pin(async move {
            // lattice-host maps lattice_core::BufferId →
            // lattice_protocol::ids::BufferId via `new(id.0 as u64)`;
            // invert here to key into the diff subsystem.
            let core_buffer_id = lattice_core::BufferId(ctx.buffer_id().0 as u32);

            // Both handle types are `Arc<dyn Trait>` / `Arc<T>` aliases;
            // `ctx.service::<T>()` returns `Option<Arc<T>>`, so clone
            // through the outer Arc to obtain the inner handle.
            let fold_service = ctx
                .service::<FoldOverlayServiceHandle>()
                .map(|outer| (*outer).clone());
            let diff_subsystem = ctx
                .service::<DiffSubsystemHandle>()
                .map(|outer| (*outer).clone());
            // D-fix.5: the `ui.diff.*` reader for the unchanged-fold
            // source. `ConfigRegistry` is registered as `Arc<ConfigRegistry>`
            // (the multibuffer precedent), so `ctx.service` yields an
            // `Arc<Arc<…>>` — unwrap one layer. `None` in test harnesses
            // without a config service ⇒ the source's defaults apply.
            let config = ctx
                .service::<Arc<lattice_config::ConfigRegistry>>()
                .map(|outer| (*outer).clone());

            let mut fold_registrations = Vec::new();

            match (fold_service, diff_subsystem) {
                (Some(svc), Some(sub)) => {
                    // D-fix.5: resolve from EITHER side (`lookup_session_for`,
                    // not the primary-only `lookup`) so the baseline pane —
                    // a session *secondary* — also registers its fold
                    // sources. Both panes then fold in lockstep; with
                    // scroll-bind on, folding only one side would desync the
                    // side-by-side view.
                    //
                    // `participant_slot` is `None` for a sources-less
                    // session (`DiffSubsystem::register`, no descriptor —
                    // some test + inline paths). Default to slot 1 (current
                    // side) there: the pre-D-fix.5 `HunkFoldSource`
                    // hard-coded `ranges[1]`, so this preserves that
                    // behaviour for the descriptor-free case.
                    match sub.lookup_session_for(core_buffer_id) {
                        Some(session) => {
                            let slot = sub.participant_slot(core_buffer_id).unwrap_or(1);
                            // Hunk folds (open-by-default; `za` collapses a
                            // change) on this buffer's OWN side.
                            let hunk_src = Arc::new(HunkFoldSource::new(
                                Arc::clone(&session),
                                core_buffer_id,
                                slot,
                            ));
                            let hunk_id = svc.add_source(hunk_src, core_buffer_id);
                            fold_registrations.push((svc.clone(), hunk_id));
                            // Unchanged folds (closed-by-default; the
                            // complement) on the same side — vimdiff
                            // `foldmethod=diff`. Reads `ui.diff.*` live.
                            let unchanged_src = Arc::new(UnchangedFoldSource::new(
                                session,
                                core_buffer_id,
                                slot,
                                config,
                            ));
                            let unchanged_id = svc.add_source(unchanged_src, core_buffer_id);
                            fold_registrations.push((svc, unchanged_id));
                        }
                        _ => {
                            tracing::debug!(
                                "DiffMode::on_activate: no diff session / slot for buffer {:?}; \
                                 diff folds inactive",
                                core_buffer_id
                            );
                        }
                    }
                }
                _ => {
                    tracing::debug!(
                        "DiffMode::on_activate: fold service or diff subsystem not \
                         registered; diff folds inactive (expected in some tests)"
                    );
                }
            }

            Ok(DiffModeGuard { fold_registrations })
        })
    }
}

// ──────────────────────────────────────────────────────────────
// DiffConflictMode (DX.8) — smerge-style conflict-resolution surface
// ──────────────────────────────────────────────────────────────

/// `diff-conflict-mode` (smerge-style) minor — DX.8 shell (2026-06-24).
///
/// Separates conflict *resolution* from the 2-way `diff-mode` surface
/// (design `diff-extraction.md` §4): it should activate **only** on
/// buffers whose diff session carries conflict regions
/// ([`crate::overlay::DiffSignKind::Conflict`]), and will contribute the
/// conflict-resolution chords (keep-ours / keep-theirs / keep-both).
///
/// DX.8 landed this as a marker shell; CR.3 filled it in. The chords
/// are REAL — `d2o` / `d3o` / `d2p` / `d3p` / `dB`, with handler
/// bodies below calling the matching `DiffSubsystem::diff_*_effect`
/// resolver. (This comment claimed otherwise long after they shipped,
/// as did the user page, which is a worse bug than a missing feature:
/// it tells the user not to try.)
///
/// Still outstanding: next-conflict / prev-conflict navigation and a
/// dedicated conflict gutter. `Guard = ()` — the mode allocates no
/// per-buffer resources.
pub struct DiffConflictMode;

impl DiffConflictMode {
    pub fn mode_id() -> ModeId {
        ModeId::new("diff-conflict-mode")
    }
}

impl Mode for DiffConflictMode {
    type Guard = ();
    fn id(&self) -> ModeId {
        Self::mode_id()
    }
    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }
    /// CR.3 (2026-06-24): the conflict-resolution chords, contributed
    /// through the standard `Mode::keymap()` seam (the `diff-mode`
    /// `do`/`dp` pattern). Vim-fugitive 3-way family — `d2o`/`d3o`
    /// (keep-ours / keep-theirs), `d2p`/`d3p` (put-ours / put-theirs),
    /// `dB` (keep-both). The host's K.2.4 translate pass resolves each
    /// `cmd` name and pushes the layer under
    /// `MinorMode(diff-conflict-mode)`, gated by K.1.c to
    /// conflict-mode-active buffers.
    fn keymap(&self) -> Keymap {
        Keymap::from_entries(diff_conflict_mode_keymap_entries())
    }
    /// CR.3: the conflict-chord handler bodies, mode-owned. Bound globally
    /// at boot by `register_mode_action_handlers` (same rationale as
    /// [`DiffMode::action_handlers`]). Each reads the active buffer +
    /// cursor from the `ActionContext` and the `DiffSubsystemHandle`
    /// service and calls the matching `DiffSubsystem::diff_*_effect`
    /// resolver, which resolves "theirs" from the session and returns
    /// `Effect::ApplyEdit` — or, for the degenerate keep-ours / put-ours
    /// self-targets, an informative `Echo` (Dhruva 2026-06-24).
    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        macro_rules! conflict_handler {
            ($method:ident) => {{
                let h: ActionHandler = Arc::new(|ctx: &ActionContext<'_>| -> Option<Effect> {
                    let sub = ctx.services.get::<DiffSubsystemHandle>()?;
                    let active = lattice_core::BufferId(ctx.buffer_id.0 as u32);
                    sub.$method(active, ctx.cursor.line)
                });
                h
            }};
        }
        vec![
            ActionHandlerContribution {
                action_name: "action:diff-keep-ours",
                handler: conflict_handler!(diff_keep_ours_effect),
            },
            ActionHandlerContribution {
                action_name: "action:diff-keep-theirs",
                handler: conflict_handler!(diff_keep_theirs_effect),
            },
            ActionHandlerContribution {
                action_name: "action:diff-put-ours",
                handler: conflict_handler!(diff_put_ours_effect),
            },
            ActionHandlerContribution {
                action_name: "action:diff-put-theirs",
                handler: conflict_handler!(diff_put_theirs_effect),
            },
            ActionHandlerContribution {
                action_name: "action:diff-keep-both",
                handler: conflict_handler!(diff_keep_both_effect),
            },
            ActionHandlerContribution {
                action_name: "action:conflict-next",
                handler: conflict_handler!(diff_next_conflict_effect),
            },
            ActionHandlerContribution {
                action_name: "action:conflict-prev",
                handler: conflict_handler!(diff_prev_conflict_effect),
            },
        ]
    }
    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// Whether a diff has a conflict to resolve, which is when its files get
/// `diff-conflict-mode`.
///
/// Asked of the hunks, not of one file's signs. A side that deleted its
/// lines has none to sign, and the conflict still needs resolving.
pub fn has_conflicts(hunks: &crate::HunkIndex) -> bool {
    hunks
        .hunks
        .iter()
        .any(|h| h.kind == crate::HunkKind::Conflict)
}

/// Register the diff modes against `registry`. Called from
/// [`crate::install::install`] (the Phase-B install list) alongside the
/// other feature-crate `register_*_modes` helpers. `diff-mode` implies
/// `diff-highlight-mode`, so it cannot be registered without it.
pub fn register_diff_modes(registry: &mut ModeRegistry) {
    registry
        .register(DiffGutterMode)
        .expect("diff-gutter-mode must register without conflict");
    registry
        .register(DiffHighlightMode)
        .expect("diff-highlight-mode must register without conflict");
    registry
        .register(DiffMode)
        .expect("diff-mode must register without conflict");
    registry
        .register(DiffConflictMode)
        .expect("diff-conflict-mode must register without conflict");
}

/// MO.x (2026-06-24): the `diff-mode` keymap entries, contributed through
/// `DiffMode::keymap()`. Each entry carries a canonical `action:diff-*`
/// **name**; the host's K.2.4 translate pass (`translate_mode_keymaps`)
/// resolves it against the `CommandRegistry` and pushes the layer under
/// `MinorMode(diff-mode)` — the multibuffer `multibuffer_keymap_entries`
/// pattern. This replaces the former `diff_mode_layer_bindings` host-push
/// builder (DX.5): the binding choice now lives wholly with the mode and the
/// host pushes nothing diff-specific. An unregistered name is dropped by the
/// translate pass with a `warn!` — never a boot panic (graceful degradation).
///
/// - `do` → `action:diff-get` (D.5.b): rewrite the current side's hunk to
///   match the baseline.
/// - `dp` → `action:diff-put` (D.5.c): push the current side's hunk into the
///   peer buffer.
/// - `dq` → `action:diff-close`: end the diff and keep its main file
///   (vim-fugitive's key).
///
/// K.1.c's per-keystroke filter gates the chords so they only fire on
/// buffers where `diff-mode` is in `ActiveModes.minors()`; buffers without
/// diff-mode active fall through to the normal `d`-operator resolution.
fn diff_mode_keymap_entries() -> &'static [KeymapEntry] {
    static ENTRIES: OnceLock<Vec<KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![
            keymap_entry! {
                mode: Normal, chord: "do",
                doc: "diff-get: rewrite the current side's hunk to match the baseline",
                cmd: "action:diff-get"
            },
            keymap_entry! {
                mode: Normal, chord: "dp",
                doc: "diff-put: push the current side's hunk into the peer buffer",
                cmd: "action:diff-put"
            },
            keymap_entry! {
                mode: Normal, chord: "dq",
                doc: "diff: end the diff, close its other panes and keep the main file",
                cmd: "action:diff-close"
            },
        ]
    })
}

/// The `diff-gutter-mode` keymap entries: hunk navigation, for any buffer
/// with hunks, diffed or tracked against HEAD.
fn diff_gutter_mode_keymap_entries() -> &'static [KeymapEntry] {
    static ENTRIES: OnceLock<Vec<KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![
            keymap_entry! {
                mode: Normal, chord: "]c",
                doc: "diff: jump the cursor to the next hunk start (wraps)",
                cmd: "action:hunk-next"
            },
            keymap_entry! {
                mode: Normal, chord: "[c",
                doc: "diff: jump the cursor to the previous hunk start (wraps)",
                cmd: "action:hunk-prev"
            },
        ]
    })
}

/// CR.3 (2026-06-24): the `diff-conflict-mode` keymap entries — the
/// vim-fugitive 3-way conflict-resolution family, contributed through
/// `DiffConflictMode::keymap()` and pushed under
/// `MinorMode(diff-conflict-mode)` by the host's K.2.4 translate pass.
/// K.1.c gates them to buffers where `diff-conflict-mode` is active (i.e.
/// the session carries a `Conflict` region), so on a clean / 2-way buffer
/// `d2o` etc. fall through to the normal `d`-operator resolution.
///
/// - `d2o` → keep-ours, `d3o` → keep-theirs (diffget from local/remote);
/// - `d2p` → put-ours, `d3p` → put-theirs (diffput to local/remote);
/// - `dB` → keep-both (ours⌢theirs).
///
/// In the marker-free 3-way model the cursor sits on `local` (= ours), so
/// `d2o`/`d2p` are degenerate self-targets that emit an informative echo
/// (see the `diff_*_effect` resolvers).
fn diff_conflict_mode_keymap_entries() -> &'static [KeymapEntry] {
    static ENTRIES: OnceLock<Vec<KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![
            keymap_entry! {
                mode: Normal, chord: "d2o",
                doc: "conflict keep-ours: keep the local side for the conflict under the cursor",
                cmd: "action:diff-keep-ours"
            },
            keymap_entry! {
                mode: Normal, chord: "d3o",
                doc: "conflict keep-theirs: take the remote side into local",
                cmd: "action:diff-keep-theirs"
            },
            keymap_entry! {
                mode: Normal, chord: "d2p",
                doc: "conflict put-ours: push local into the ours side",
                cmd: "action:diff-put-ours"
            },
            keymap_entry! {
                mode: Normal, chord: "d3p",
                doc: "conflict put-theirs: push local into the remote side",
                cmd: "action:diff-put-theirs"
            },
            keymap_entry! {
                mode: Normal, chord: "dB",
                doc: "conflict keep-both: splice ours then theirs into local",
                cmd: "action:diff-keep-both"
            },
            keymap_entry! {
                mode: Normal, chord: "]n",
                doc: "conflict: jump to the next conflict, passing clean merges (wraps)",
                cmd: "action:conflict-next"
            },
            keymap_entry! {
                mode: Normal, chord: "[n",
                doc: "conflict: jump to the previous conflict, passing clean merges (wraps)",
                cmd: "action:conflict-prev"
            },
        ]
    })
}

// ──────────────────────────────────────────────────────────────
// DiffModeBridge — refcount + cross-thread queue
// ──────────────────────────────────────────────────────────────

/// Direction of a pending [`DiffModeChange`]. `Activate` adds
/// `diff-mode` to the buffer's `ActiveModes.minors()`;
/// `Deactivate` removes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffModeAction {
    Activate,
    Deactivate,
}

/// Which diff minor mode a [`DiffModeChange`] toggles. The host's
/// `apply_pending_diff_mode_changes` maps the kind to the concrete
/// `ModeId`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffModeKind {
    /// `diff-gutter-mode`: every participant of every session, a diff or
    /// the gutter's comparison against HEAD.
    Gutter,
    /// `diff-mode`: participants of a diff session only.
    Base,
    /// `diff-conflict-mode`: participants of a diff session whose sign map
    /// carries a `Conflict` region.
    Conflict,
}

/// What a session is for, which decides the modes its participants get.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionRole {
    /// A diff the user opened (`:diffsplit`, `:diffthis`, magit's `dd`, a
    /// conflict). Its participants get `diff-gutter-mode` and `diff-mode`.
    #[default]
    Diff,
    /// The comparison against HEAD that draws a tracked file's gutter. Its
    /// participant gets `diff-gutter-mode` only: the file is not being
    /// diffed, so `diff-mode`'s folds and `do` / `dp` do not apply.
    Gutter,
}

/// One queued toggle. Buffered until the dispatch tail drains
/// the bridge and applies them through the mode registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffModeChange {
    pub buffer: BufferId,
    pub action: DiffModeAction,
    /// CR.3: which mode (`diff-mode` vs `diff-conflict-mode`) to toggle.
    pub kind: DiffModeKind,
}

#[derive(Debug, Default)]
struct BridgeState {
    /// session_key → the participants that session activated
    /// for. Stored so `note_session_closed(session_key)` can
    /// look up which buffers to decrement without re-reading
    /// the descriptor (which has been removed by the time
    /// `drop_session` calls the bridge).
    sessions: HashMap<BufferId, Vec<BufferId>>,
    /// The keys in `sessions` whose role is [`SessionRole::Gutter`]. Their
    /// participants hold `diff-gutter-mode` and not `diff-mode`.
    gutter_sessions: std::collections::HashSet<BufferId>,
    /// participant buffer → the session keys currently holding
    /// `diff-mode` active on it (diff sessions only). Refcount via vec
    /// length.
    refcounts: HashMap<BufferId, Vec<BufferId>>,
    /// participant buffer → the session keys currently holding
    /// `diff-gutter-mode` active on it (every session).
    gutter_refcounts: HashMap<BufferId, Vec<BufferId>>,
    /// CR.3: sessions currently flagged conflict-bearing → the
    /// participants their conflict state activated `diff-conflict-mode`
    /// for. Mirrors `sessions` but for the conflict overlay mode, so
    /// `note_session_closed` can decrement them without re-reading the
    /// (already-removed) sign map.
    conflict_sessions: HashMap<BufferId, Vec<BufferId>>,
    /// CR.3: per-buffer `diff-conflict-mode` refcount, keyed by the
    /// session keys currently holding it conflict-active. A buffer may
    /// hold `diff-mode` (always, while in a session) without holding
    /// `diff-conflict-mode` (only while a conflict region exists).
    conflict_refcounts: HashMap<BufferId, Vec<BufferId>>,
    /// Pending toggle queue drained from the dispatch tail.
    pending: Vec<DiffModeChange>,
}

/// Host-side bridge between [`DiffSubsystem`] session lifecycle
/// and the per-buffer `ActiveModes` set. See module docs for
/// the why.
#[derive(Debug, Default)]
pub struct DiffModeBridge {
    state: Mutex<BridgeState>,
}

impl DiffModeBridge {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that the diff session `session_key` opened with
    /// `participants` as its user-visible sides. Each participant gets
    /// `diff-gutter-mode` and `diff-mode`: for each whose refcount goes
    /// 0 → 1, an `Activate` change is queued. Idempotent on re-open of
    /// the same session_key (subsystem `register_with_sources` is itself
    /// idempotent on session identity).
    pub fn note_session_opened(&self, session_key: BufferId, participants: &[BufferId]) {
        self.note_session_opened_as(session_key, participants, SessionRole::Diff);
    }

    /// [`Self::note_session_opened`] for a session of the given role. A
    /// [`SessionRole::Gutter`] session gives its participants
    /// `diff-gutter-mode` only. Re-opening a key under a different role
    /// moves its participants to the new role's modes.
    pub fn note_session_opened_as(
        &self,
        session_key: BufferId,
        participants: &[BufferId],
        role: SessionRole,
    ) {
        let mut state = self.state.lock().expect("DiffModeBridge mutex poisoned");
        // Re-open of a known session_key: scrub the previous
        // participants first so the refcount stays correct
        // (descriptor may have changed sides).
        Self::scrub_session(&mut state, session_key);
        let owned: Vec<BufferId> = participants.to_vec();
        state.sessions.insert(session_key, owned.clone());
        if role == SessionRole::Gutter {
            state.gutter_sessions.insert(session_key);
        }
        for b in owned {
            Self::inc_participant(&mut state, session_key, b);
        }
    }

    /// Record that `session_key` closed. For each participant
    /// whose refcount drops to 0, queue a `Deactivate` change.
    /// No-op on unknown session keys (close-before-open or
    /// double-close from auto-drop racing the user's
    /// `:diffoff`).
    pub fn note_session_closed(&self, session_key: BufferId) {
        let mut state = self.state.lock().expect("DiffModeBridge mutex poisoned");
        Self::scrub_session(&mut state, session_key);
        // Also clear any `diff-conflict-mode` activation this session
        // held, so the conflict overlay deactivates on close (e.g.
        // `:diffoff` / doc-close auto-drop) even if the recompute never
        // published a no-conflict sign map first.
        if let Some(participants) = state.conflict_sessions.remove(&session_key) {
            for b in participants {
                Self::dec_conflict(&mut state, session_key, b);
            }
        }
    }

    /// Record that a participant `buf` was added to an existing session.
    /// It gets the modes the session's role gives, as the opening
    /// participants did, and a later [`Self::note_session_closed`]
    /// decrements it with them.
    ///
    /// Idempotent: re-adding a buffer that's already a participant of
    /// `session_key` is a no-op. No-op on unknown `session_key` — the
    /// caller has either already torn the session down or the bridge was
    /// never notified of the open. Defensive against races between
    /// `:diffthis` (which goes through the membership API) and
    /// `drop_session` (which goes through `note_session_closed`).
    pub fn note_session_extended(&self, session_key: BufferId, buf: BufferId) {
        let mut state = self.state.lock().expect("DiffModeBridge mutex poisoned");
        let Some(participants) = state.sessions.get_mut(&session_key) else {
            return;
        };
        if participants.contains(&buf) {
            return;
        }
        participants.push(buf);
        Self::inc_participant(&mut state, session_key, buf);
    }

    /// Record that a participant `buf` was removed from `session_key`.
    /// Decrements its refcounts; a mode whose refcount reaches zero on
    /// `buf` gets a `Deactivate` change queued. Removes `buf` from the
    /// session's participant list so a subsequent `note_session_closed`
    /// doesn't double-decrement it.
    ///
    /// No-op on unknown `session_key` or unknown participant.
    pub fn note_session_shrunk(&self, session_key: BufferId, buf: BufferId) {
        let mut state = self.state.lock().expect("DiffModeBridge mutex poisoned");
        let Some(participants) = state.sessions.get_mut(&session_key) else {
            return;
        };
        if let Some(pos) = participants.iter().position(|b| *b == buf) {
            participants.swap_remove(pos);
            Self::dec_participant(&mut state, session_key, buf);
        }
    }

    /// True when `session_key` is open with the [`SessionRole::Gutter`]
    /// role: a tracked file's comparison against HEAD, not a diff.
    pub fn is_gutter_session(&self, session_key: BufferId) -> bool {
        self.state
            .lock()
            .expect("DiffModeBridge mutex poisoned")
            .gutter_sessions
            .contains(&session_key)
    }

    /// Drain every pending change. Callers (the dispatch tail)
    /// apply them via the mode registry, which mutates the
    /// per-buffer `ActiveModes`.
    pub fn drain_pending(&self) -> Vec<DiffModeChange> {
        let mut state = self.state.lock().expect("DiffModeBridge mutex poisoned");
        std::mem::take(&mut state.pending)
    }

    /// Test-only / introspection: how many sessions hold `diff-mode` on
    /// `buffer`. 0 if none does, which is also the answer for a buffer
    /// that only the gutter's comparison holds.
    pub fn refcount(&self, buffer: BufferId) -> usize {
        Self::count(
            &self
                .state
                .lock()
                .expect("DiffModeBridge mutex poisoned")
                .refcounts,
            buffer,
        )
    }

    /// Test-only / introspection: how many sessions hold
    /// `diff-gutter-mode` on `buffer`, of any role.
    pub fn gutter_refcount(&self, buffer: BufferId) -> usize {
        Self::count(
            &self
                .state
                .lock()
                .expect("DiffModeBridge mutex poisoned")
                .gutter_refcounts,
            buffer,
        )
    }

    fn count(map: &HashMap<BufferId, Vec<BufferId>>, buffer: BufferId) -> usize {
        map.get(&buffer).map(Vec::len).unwrap_or(0)
    }

    /// Forget `session_key`: every participant gives up the modes the
    /// session's role gave it.
    fn scrub_session(state: &mut BridgeState, session_key: BufferId) {
        if let Some(old) = state.sessions.remove(&session_key) {
            for b in old {
                Self::dec_participant(state, session_key, b);
            }
        }
        state.gutter_sessions.remove(&session_key);
    }

    /// `buffer` joined `session_key`: it holds `diff-gutter-mode` for any
    /// session, and `diff-mode` for a diff session.
    fn inc_participant(state: &mut BridgeState, session_key: BufferId, buffer: BufferId) {
        Self::inc(
            &mut state.gutter_refcounts,
            &mut state.pending,
            session_key,
            buffer,
            DiffModeKind::Gutter,
        );
        if !state.gutter_sessions.contains(&session_key) {
            Self::inc(
                &mut state.refcounts,
                &mut state.pending,
                session_key,
                buffer,
                DiffModeKind::Base,
            );
        }
    }

    fn dec_participant(state: &mut BridgeState, session_key: BufferId, buffer: BufferId) {
        Self::dec(
            &mut state.refcounts,
            &mut state.pending,
            session_key,
            buffer,
            DiffModeKind::Base,
        );
        Self::dec(
            &mut state.gutter_refcounts,
            &mut state.pending,
            session_key,
            buffer,
            DiffModeKind::Gutter,
        );
    }

    /// Add `session_key` to `buffer`'s holders of `kind`, queueing an
    /// `Activate` on the first. Re-adding the same key is a no-op
    /// (idempotent re-open guard).
    fn inc(
        refcounts: &mut HashMap<BufferId, Vec<BufferId>>,
        pending: &mut Vec<DiffModeChange>,
        session_key: BufferId,
        buffer: BufferId,
        kind: DiffModeKind,
    ) {
        let bucket = refcounts.entry(buffer).or_default();
        if bucket.contains(&session_key) {
            return;
        }
        let was_empty = bucket.is_empty();
        bucket.push(session_key);
        if was_empty {
            pending.push(DiffModeChange {
                buffer,
                action: DiffModeAction::Activate,
                kind,
            });
        }
    }

    /// Remove `session_key` from `buffer`'s holders of `kind`, queueing a
    /// `Deactivate` when none is left. No-op when `buffer` held no `kind`,
    /// which is how a gutter session's participant skips `diff-mode`.
    fn dec(
        refcounts: &mut HashMap<BufferId, Vec<BufferId>>,
        pending: &mut Vec<DiffModeChange>,
        session_key: BufferId,
        buffer: BufferId,
        kind: DiffModeKind,
    ) {
        let Some(bucket) = refcounts.get_mut(&buffer) else {
            return;
        };
        if let Some(pos) = bucket.iter().position(|k| *k == session_key) {
            bucket.swap_remove(pos);
        }
        if bucket.is_empty() {
            refcounts.remove(&buffer);
            pending.push(DiffModeChange {
                buffer,
                action: DiffModeAction::Deactivate,
                kind,
            });
        }
    }

    /// Reconcile `diff-conflict-mode` activation for
    /// `session_key` against its latest hunks. `has_conflicts` comes
    /// from [`has_conflicts`]; the host calls this each cycle off
    /// the active session's published hunks. Idempotent on an unchanged
    /// state (no transition → nothing queued), so per-cycle calls are
    /// cheap. On the `false → true` transition it queues a `Conflict`
    /// Activate for each participant (refcounted, so a buffer shared by
    /// two conflict sessions stays active until the last clears); on
    /// `true → false` it queues a Deactivate for each whose conflict
    /// refcount hits zero.
    ///
    /// Returns whether the session's conflict state changed, which is when
    /// anything can have been queued. The queue drains on the host's next
    /// tick, so a caller off the keystroke path must wake the host when
    /// this is true, or the mode waits for the user's next key.
    pub fn note_conflict_state(
        &self,
        session_key: BufferId,
        participants: &[BufferId],
        has_conflicts: bool,
    ) -> bool {
        let mut state = self.state.lock().expect("DiffModeBridge mutex poisoned");
        let currently = state.conflict_sessions.contains_key(&session_key);
        if has_conflicts && !currently {
            let owned: Vec<BufferId> = participants.to_vec();
            state.conflict_sessions.insert(session_key, owned.clone());
            for b in owned {
                Self::inc_conflict(&mut state, session_key, b);
            }
        } else if !has_conflicts
            && currently
            && let Some(parts) = state.conflict_sessions.remove(&session_key)
        {
            for b in parts {
                Self::dec_conflict(&mut state, session_key, b);
            }
        } else {
            return false;
        }
        true
    }

    fn inc_conflict(state: &mut BridgeState, session_key: BufferId, buffer: BufferId) {
        let bucket = state.conflict_refcounts.entry(buffer).or_default();
        if bucket.contains(&session_key) {
            return;
        }
        let was_empty = bucket.is_empty();
        bucket.push(session_key);
        if was_empty {
            state.pending.push(DiffModeChange {
                buffer,
                action: DiffModeAction::Activate,
                kind: DiffModeKind::Conflict,
            });
        }
    }

    fn dec_conflict(state: &mut BridgeState, session_key: BufferId, buffer: BufferId) {
        let Some(bucket) = state.conflict_refcounts.get_mut(&buffer) else {
            return;
        };
        if let Some(pos) = bucket.iter().position(|k| *k == session_key) {
            bucket.swap_remove(pos);
        }
        if bucket.is_empty() {
            state.conflict_refcounts.remove(&buffer);
            state.pending.push(DiffModeChange {
                buffer,
                action: DiffModeAction::Deactivate,
                kind: DiffModeKind::Conflict,
            });
        }
    }
}

// ──────────────────────────────────────────────────────────────
// Bridge tests — pure refcount semantics. End-to-end tests that
// drive the dispatch tail + assert ActiveModes live next to the
// `do_diff_open` / `register_two_pane_diff` call sites.
// ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn bid(n: u32) -> BufferId {
        BufferId(n)
    }

    /// A conflict counts even when one side of it has no lines; the hunks
    /// of a two-way diff never do.
    #[test]
    fn only_a_conflict_hunk_is_a_conflict() {
        use crate::{DiffAlgorithm, Hunk, HunkIndex, HunkKind, LineRange};
        let index = |kind, side: (u32, u32)| HunkIndex {
            hunks: vec![Hunk {
                kind,
                ranges: smallvec::smallvec![
                    LineRange::new(1, 5),
                    LineRange::new(side.0, side.1),
                    LineRange::new(1, 2)
                ],
                refine: Default::default(),
            }],
            algorithm: DiffAlgorithm::Histogram,
            revision: 1,
        };
        assert!(has_conflicts(&index(HunkKind::Conflict, (1, 2))));
        assert!(has_conflicts(&index(HunkKind::Conflict, (1, 1))));
        for kind in [HunkKind::Add, HunkKind::Change, HunkKind::Remove] {
            assert!(!has_conflicts(&index(kind, (1, 2))), "{kind:?}");
        }
        assert!(!has_conflicts(&HunkIndex::empty(DiffAlgorithm::Histogram)));
    }

    /// DX.8: `register_diff_modes` registers BOTH `diff-mode` and the new
    /// `diff-conflict-mode` shell (the mode decomposition, design §4)
    /// without a registration conflict — and both carry the `-mode` suffix
    /// the registry enforces.
    #[test]
    fn register_diff_modes_registers_base_and_conflict_modes() {
        let mut registry = ModeRegistry::new();
        register_diff_modes(&mut registry);
        assert!(
            registry.is_registered(DiffMode::mode_id()),
            "diff-mode registered"
        );
        assert!(
            registry.is_registered(DiffConflictMode::mode_id()),
            "diff-conflict-mode registered"
        );
        assert!(DiffConflictMode::mode_id().as_str().ends_with("-mode"));
    }

    /// A diff brings the highlight and the gutter does not.
    #[test]
    fn only_diff_mode_brings_the_highlight() {
        let mut registry = ModeRegistry::new();
        register_diff_modes(&mut registry);
        let highlight = DiffHighlightMode::mode_id();
        assert!(registry.is_registered(highlight));
        assert_eq!(Mode::implies(&DiffMode), [highlight]);
        assert!(Mode::implies(&DiffGutterMode).is_empty());
        assert!(Mode::implies(&DiffConflictMode).is_empty());
        // Nor by contributing the option itself, which the toggle could
        // not then turn off.
        assert_eq!(Mode::options(&DiffHighlightMode).iter().count(), 1);
        assert_eq!(Mode::options(&DiffGutterMode).iter().count(), 0);
    }

    /// The `diff-mode` keymap entries map `do`/`dp`/`dq` to the
    /// canonical `action:diff-*` names, in order (catches a name swap or a
    /// dropped chord). The end-to-end resolution on the
    /// `MinorMode(diff-mode)` layer via the host's K.2.4 translate pass is
    /// pinned by `diff_get_put_chords_bound_on_diff_mode_layer` (DX.1) — a
    /// stronger guard than a builder unit test, so the DX.5 trie-builder
    /// tests retire with `diff_mode_layer_bindings`.
    #[test]
    fn keymap_entries_map_the_diff_chords_to_their_actions() {
        let pairs: Vec<(&str, Option<&str>)> = diff_mode_keymap_entries()
            .iter()
            .map(|e| (e.chord, e.command))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("do", Some("action:diff-get")),
                ("dp", Some("action:diff-put")),
                ("dq", Some("action:diff-close")),
            ],
        );
    }

    /// `]c` / `[c` are `diff-gutter-mode`'s, so a tracked file has them
    /// without being in a diff, and a diffed buffer has them through the
    /// gutter mode it also holds.
    #[test]
    fn gutter_keymap_entries_map_hunk_navigation() {
        let pairs: Vec<(&str, Option<&str>)> = diff_gutter_mode_keymap_entries()
            .iter()
            .map(|e| (e.chord, e.command))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("]c", Some("action:hunk-next")),
                ("[c", Some("action:hunk-prev")),
            ],
        );
        let names: Vec<&str> = DiffGutterMode
            .action_handlers()
            .iter()
            .map(|c| c.action_name)
            .collect();
        assert_eq!(names, vec!["action:hunk-next", "action:hunk-prev"]);
    }

    /// CR.1: `DiffMode::action_handlers()` contributes exactly the
    /// `do`/`dp`/`dq` handler bodies, keyed to the `action:diff-get` /
    /// `-put` / `-close` command names — the SAME names the keymap binds,
    /// so the host's `register_mode_action_handlers` boot walk resolves
    /// each to the chord's `CommandId`. Catches a name drift or a
    /// dropped/duplicated handler.
    #[test]
    fn action_handlers_contribute_every_diff_chord() {
        let names: Vec<&str> = DiffMode
            .action_handlers()
            .iter()
            .map(|c| c.action_name)
            .collect();
        assert_eq!(
            names,
            vec!["action:diff-get", "action:diff-put", "action:diff-close"]
        );
    }

    /// CR.3: `DiffConflictMode` keymap maps the 5 vim-fugitive chords to
    /// the conflict action names, in order (catches a name swap / dropped
    /// chord). End-to-end layer resolution is pinned host-side by the
    /// DX.1-style `diff_conflict_chords_bound_on_conflict_mode_layer`.
    #[test]
    fn conflict_keymap_entries_map_chords_to_actions() {
        let pairs: Vec<(&str, Option<&str>)> = diff_conflict_mode_keymap_entries()
            .iter()
            .map(|e| (e.chord, e.command))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("d2o", Some("action:diff-keep-ours")),
                ("d3o", Some("action:diff-keep-theirs")),
                ("d2p", Some("action:diff-put-ours")),
                ("d3p", Some("action:diff-put-theirs")),
                ("dB", Some("action:diff-keep-both")),
                ("]n", Some("action:conflict-next")),
                ("[n", Some("action:conflict-prev")),
            ],
        );
    }

    /// `DiffConflictMode` contributes the resolution and navigation handler
    /// bodies, keyed to the action names its keymap binds.
    #[test]
    fn conflict_action_handlers_match_the_keymap() {
        let names: Vec<&str> = DiffConflictMode
            .action_handlers()
            .iter()
            .map(|c| c.action_name)
            .collect();
        assert_eq!(
            names,
            vec![
                "action:diff-keep-ours",
                "action:diff-keep-theirs",
                "action:diff-put-ours",
                "action:diff-put-theirs",
                "action:diff-keep-both",
                "action:conflict-next",
                "action:conflict-prev",
            ],
        );
    }

    /// CR.3: `note_conflict_state` queues a Conflict Activate per
    /// participant on the false→true transition, a Deactivate on
    /// true→false, and nothing on repeated same-state calls (so the
    /// host's per-cycle reconcile is cheap + idempotent).
    #[test]
    fn conflict_state_activates_and_deactivates_per_transition() {
        let bridge = DiffModeBridge::new();
        assert!(
            bridge.note_conflict_state(bid(2), &[bid(1), bid(2)], true),
            "a transition says so, so the host can wake to drain it"
        );
        let changes = bridge.drain_pending();
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .all(|c| c.kind == DiffModeKind::Conflict && c.action == DiffModeAction::Activate)
        );
        // Idempotent: still conflict-bearing → nothing queued, and no
        // reason to wake.
        assert!(!bridge.note_conflict_state(bid(2), &[bid(1), bid(2)], true));
        assert!(bridge.drain_pending().is_empty());
        // Cleared → one Deactivate per participant.
        assert!(bridge.note_conflict_state(bid(2), &[bid(1), bid(2)], false));
        let changes = bridge.drain_pending();
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .all(|c| c.kind == DiffModeKind::Conflict
                    && c.action == DiffModeAction::Deactivate)
        );
    }

    /// CR.3: closing a session also clears its conflict-mode activation,
    /// even if a no-conflict sign map was never published first
    /// (`:diffoff` / doc-close auto-drop).
    #[test]
    fn closing_session_clears_conflict_activation() {
        let bridge = DiffModeBridge::new();
        bridge.note_conflict_state(bid(2), &[bid(1), bid(2)], true);
        let _ = bridge.drain_pending();
        bridge.note_session_closed(bid(2));
        let changes = bridge.drain_pending();
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .all(|c| c.kind == DiffModeKind::Conflict
                    && c.action == DiffModeAction::Deactivate)
        );
    }

    /// ML.3b: the formatter counts adds vs changes (Change/Conflict/Remove
    /// fold into `~`), and yields empty (hidden) content for a clean map.
    #[test]
    fn diff_content_counts_adds_and_changes() {
        use crate::overlay::{DiffSignKind, DiffSignMap};
        let map = DiffSignMap::from_entries(vec![
            (1, DiffSignKind::Add),
            (2, DiffSignKind::Add),
            (3, DiffSignKind::Change),
            (4, DiffSignKind::Conflict),
            (5, DiffSignKind::Remove),
        ]);
        // 2 adds, 3 changed (Change + Conflict + Remove).
        assert_eq!(diff_content(&map).plain(), "+2 ~3");

        // Clean map → hidden.
        assert!(diff_content(&DiffSignMap::default()).is_empty());

        // Adds only → no `~` segment.
        let adds = DiffSignMap::from_entries(vec![(1, DiffSignKind::Add)]);
        assert_eq!(diff_content(&adds).plain(), "+1");
    }

    /// ML.3b: the descriptor is Global (active-pane only), Left zone,
    /// after `core.path`.
    #[test]
    fn register_diff_element_is_global_left() {
        let svc = ModelineService::new();
        register_diff_modeline_element(&svc);
        let snap = svc.snapshot();
        let el = snap
            .registry
            .get(&ElementId::new(DIFF_ELEMENT))
            .expect("diff descriptor");
        assert_eq!(el.zone, Zone::Left);
        assert_eq!(el.priority, 20);
        assert_eq!(el.scope, Scope::Global);
    }

    /// DX.1 (BC.6 gate): `DiffMode::gutter_decorations` projects the active
    /// buffer's `DiffSignMap` into one `GutterDecoration::Diff` per signed line,
    /// mapping each `DiffSignKind` to its `GutterDiffKind`. This is the
    /// sign-gutter contract the extraction must preserve; it lives in `mode.rs`
    /// (mode-owned) so it moves with the mode into `lattice-diff` at DX.6.
    #[test]
    fn gutter_decorations_emit_diff_signs_from_sign_map() {
        use crate::overlay::{DiffSignKind, DiffSignMap};
        use lattice_mode::ServiceRegistry;

        let sign_map = std::sync::Arc::new(DiffSignMap::from_entries(vec![
            (0, DiffSignKind::Add),
            (2, DiffSignKind::Change),
            (5, DiffSignKind::Remove),
            (7, DiffSignKind::Conflict),
            (8, DiffSignKind::RemovedBelow),
            (9, DiffSignKind::RemovedAbove),
        ]));
        let mut services = ServiceRegistry::new();
        services.register(DiffDecorationData { sign_map });
        // SG.4b: a hunk mark is a SIGN now, so the producer needs the interned
        // built-in ids the renderer injects. Registering a real set here (not
        // `Default`) is what makes the assertions below mean anything — the
        // default ids resolve to nothing on purpose.
        let mut registry = lattice_mode::SignRegistry::new();
        let ids = lattice_mode::register_builtin_signs(
            &mut registry,
            lattice_mode::DiagnosticGlyphs::default(),
        );
        services.register(ids);

        let ctx = DecorationCtx::new(bid(1), &services);
        let decos = DiffGutterMode.gutter_decorations(&ctx);

        let expected = [
            (0u32, ids.for_diff(GutterDiffKind::Add), '+'),
            (2, ids.for_diff(GutterDiffKind::Change), '~'),
            (5, ids.for_diff(GutterDiffKind::Remove), '-'),
            (7, ids.for_diff(GutterDiffKind::Conflict), '?'),
            (8, ids.diff_remove_below, '_'),
            (9, ids.diff_remove_above, '‾'),
        ];
        assert_eq!(
            decos.len(),
            expected.len(),
            "one decoration per signed line"
        );
        for (deco, (eline, esign, glyph)) in decos.iter().zip(expected) {
            match deco {
                GutterDecoration::Sign { line, sign } => {
                    assert_eq!(*line, eline);
                    assert_eq!(
                        *sign, esign,
                        "the hunk kind selects the built-in sign for it"
                    );
                    for nerd_fonts in [true, false] {
                        assert_eq!(
                            registry
                                .get(*sign)
                                .expect("a built-in sign")
                                .glyph_char(nerd_fonts),
                            glyph,
                            "line {eline}, nerd fonts {nerd_fonts}"
                        );
                    }
                    // And that sign lands in the diff column, so a diagnostic
                    // on the same line cannot hide it.
                    assert_eq!(
                        registry.get(*sign).unwrap().column,
                        lattice_mode::SIGN_COLUMN_DIFF
                    );
                }
            }
        }
    }

    /// SG.4b: without the interned built-in ids (a stripped harness), the
    /// producer contributes nothing rather than placements resolving to
    /// whatever sits at id 0 — which would be some plugin's sign.
    #[test]
    fn gutter_decorations_empty_without_builtin_sign_ids() {
        use crate::overlay::{DiffSignKind, DiffSignMap};
        use lattice_mode::ServiceRegistry;
        let sign_map = std::sync::Arc::new(DiffSignMap::from_entries(vec![(0, DiffSignKind::Add)]));
        let mut services = ServiceRegistry::new();
        services.register(DiffDecorationData { sign_map });
        let ctx = DecorationCtx::new(bid(1), &services);
        assert!(DiffGutterMode.gutter_decorations(&ctx).is_empty());
    }

    /// DX.1: without a `DiffDecorationData` service (the renderer injects it
    /// only for the active diff buffer), the gutter contributes nothing — a
    /// non-diff buffer has no diff signs.
    #[test]
    fn gutter_decorations_empty_without_decoration_service() {
        use lattice_mode::ServiceRegistry;
        let services = ServiceRegistry::new();
        let ctx = DecorationCtx::new(bid(1), &services);
        assert!(DiffGutterMode.gutter_decorations(&ctx).is_empty());
    }

    /// The changes of one kind, in queue order.
    fn of(kind: DiffModeKind, changes: &[DiffModeChange]) -> Vec<DiffModeChange> {
        changes.iter().filter(|c| c.kind == kind).copied().collect()
    }

    #[test]
    fn open_session_queues_activates_for_each_participant() {
        let bridge = DiffModeBridge::new();
        bridge.note_session_opened(bid(2), &[bid(1), bid(2)]);
        let all = bridge.drain_pending();
        assert_eq!(
            of(DiffModeKind::Gutter, &all).len(),
            2,
            "each side gets the gutter mode too"
        );
        let changes = of(DiffModeKind::Base, &all);
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .any(|c| c.buffer == bid(1) && c.action == DiffModeAction::Activate)
        );
        assert!(
            changes
                .iter()
                .any(|c| c.buffer == bid(2) && c.action == DiffModeAction::Activate)
        );
    }

    #[test]
    fn close_session_queues_deactivates() {
        let bridge = DiffModeBridge::new();
        bridge.note_session_opened(bid(2), &[bid(1), bid(2)]);
        let _ = bridge.drain_pending();
        bridge.note_session_closed(bid(2));
        let all = bridge.drain_pending();
        assert_eq!(of(DiffModeKind::Gutter, &all).len(), 2);
        let changes = of(DiffModeKind::Base, &all);
        assert_eq!(changes.len(), 2);
        assert!(all.iter().all(|c| c.action == DiffModeAction::Deactivate));
        assert!(changes.iter().any(|c| c.buffer == bid(1)));
        assert!(changes.iter().any(|c| c.buffer == bid(2)));
    }

    #[test]
    fn close_unknown_session_is_noop() {
        let bridge = DiffModeBridge::new();
        bridge.note_session_closed(bid(99));
        assert!(bridge.drain_pending().is_empty());
    }

    #[test]
    fn empty_participants_queues_nothing() {
        let bridge = DiffModeBridge::new();
        bridge.note_session_opened(bid(2), &[]);
        assert!(bridge.drain_pending().is_empty());
        bridge.note_session_closed(bid(2));
        assert!(bridge.drain_pending().is_empty());
    }

    #[test]
    fn two_independent_sessions_do_not_interfere() {
        // Session A: file1 ↔ file2. Session B: file3 ↔ file4.
        // Each open queues two activates; each close queues
        // two deactivates. The buffers never refcount-overlap,
        // so the changes are independent.
        let bridge = DiffModeBridge::new();
        bridge.note_session_opened(bid(2), &[bid(1), bid(2)]);
        bridge.note_session_opened(bid(4), &[bid(3), bid(4)]);
        let changes = of(DiffModeKind::Base, &bridge.drain_pending());
        assert_eq!(changes.len(), 4);

        bridge.note_session_closed(bid(2));
        let after_close_a = of(DiffModeKind::Base, &bridge.drain_pending());
        assert_eq!(after_close_a.len(), 2);
        assert!(
            after_close_a
                .iter()
                .all(|c| c.action == DiffModeAction::Deactivate)
        );
        assert!(after_close_a.iter().any(|c| c.buffer == bid(1)));
        assert!(after_close_a.iter().any(|c| c.buffer == bid(2)));

        // Session B is untouched.
        assert_eq!(bridge.refcount(bid(3)), 1);
        assert_eq!(bridge.refcount(bid(4)), 1);
        assert_eq!(bridge.refcount(bid(1)), 0);
        assert_eq!(bridge.refcount(bid(2)), 0);
    }

    #[test]
    fn shared_buffer_in_two_sessions_holds_mode_until_last_closes() {
        // Pathological but legal: file1 participates in both
        // session A (file1 ↔ file2) and session B (file1 ↔
        // file3). Closing A must NOT deactivate diff-mode on
        // file1 because B still needs it.
        let bridge = DiffModeBridge::new();
        bridge.note_session_opened(bid(2), &[bid(1), bid(2)]);
        bridge.note_session_opened(bid(3), &[bid(1), bid(3)]);
        let _ = bridge.drain_pending();

        assert_eq!(bridge.refcount(bid(1)), 2);
        assert_eq!(bridge.refcount(bid(2)), 1);
        assert_eq!(bridge.refcount(bid(3)), 1);

        // Close session A: file2 deactivates; file1 must NOT
        // (still held by session B).
        bridge.note_session_closed(bid(2));
        let changes = of(DiffModeKind::Base, &bridge.drain_pending());
        assert_eq!(
            changes.len(),
            1,
            "only file2 should deactivate, got {changes:?}"
        );
        assert_eq!(changes[0].buffer, bid(2));
        assert_eq!(changes[0].action, DiffModeAction::Deactivate);
        assert_eq!(bridge.refcount(bid(1)), 1, "file1 still held by B");

        // Close session B: file1 + file3 deactivate.
        bridge.note_session_closed(bid(3));
        let changes = of(DiffModeKind::Base, &bridge.drain_pending());
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .all(|c| c.action == DiffModeAction::Deactivate)
        );
        assert!(changes.iter().any(|c| c.buffer == bid(1)));
        assert!(changes.iter().any(|c| c.buffer == bid(3)));
    }

    #[test]
    fn reopen_same_session_key_is_idempotent_on_refcount() {
        // `register_with_sources` is idempotent on session
        // identity; the bridge mirrors that — re-opening the
        // same session_key with the same participants must not
        // double-count.
        let bridge = DiffModeBridge::new();
        bridge.note_session_opened(bid(2), &[bid(1), bid(2)]);
        bridge.note_session_opened(bid(2), &[bid(1), bid(2)]);
        assert_eq!(bridge.refcount(bid(1)), 1);
        assert_eq!(bridge.refcount(bid(2)), 1);
    }

    #[test]
    fn reopen_with_different_participants_releases_old() {
        // A future `:diff-mode split` may swap a session's
        // participants. The bridge must scrub old refcounts
        // and account the new set.
        let bridge = DiffModeBridge::new();
        bridge.note_session_opened(bid(2), &[bid(1), bid(2)]);
        let _ = bridge.drain_pending();

        // Swap baseline from file1 to file9.
        bridge.note_session_opened(bid(2), &[bid(9), bid(2)]);
        assert_eq!(bridge.refcount(bid(1)), 0, "old baseline released");
        assert_eq!(bridge.refcount(bid(9)), 1, "new baseline held");
        assert_eq!(bridge.refcount(bid(2)), 1, "primary still held");

        let changes = bridge.drain_pending();
        // Expect: file1 → Deactivate; file9 → Activate. file2's
        // refcount went 1 → 0 → 1 in one call, so its change
        // sequence is Deactivate + Activate.
        assert!(
            changes
                .iter()
                .any(|c| c.buffer == bid(1) && c.action == DiffModeAction::Deactivate)
        );
        assert!(
            changes
                .iter()
                .any(|c| c.buffer == bid(9) && c.action == DiffModeAction::Activate)
        );
    }

    #[test]
    fn drain_pending_is_idempotent() {
        let bridge = DiffModeBridge::new();
        bridge.note_session_opened(bid(2), &[bid(1)]);
        assert_eq!(
            bridge.drain_pending().len(),
            2,
            "the gutter mode and diff-mode"
        );
        assert!(bridge.drain_pending().is_empty(), "second drain empty");
    }

    /// The gutter's comparison against HEAD gives its file the gutter mode
    /// and never `diff-mode`: the file is not being diffed.
    #[test]
    fn a_gutter_session_activates_the_gutter_mode_only() {
        let bridge = DiffModeBridge::new();
        bridge.note_session_opened_as(bid(1), &[bid(1)], SessionRole::Gutter);
        let opened = bridge.drain_pending();
        assert_eq!(
            opened,
            vec![DiffModeChange {
                buffer: bid(1),
                action: DiffModeAction::Activate,
                kind: DiffModeKind::Gutter,
            }]
        );
        assert_eq!(bridge.refcount(bid(1)), 0, "no diff-mode");
        assert_eq!(bridge.gutter_refcount(bid(1)), 1);

        bridge.note_session_closed(bid(1));
        assert_eq!(
            bridge.drain_pending(),
            vec![DiffModeChange {
                buffer: bid(1),
                action: DiffModeAction::Deactivate,
                kind: DiffModeKind::Gutter,
            }]
        );
    }

    /// A tracked file that joins a diff: its gutter session steps aside and
    /// a diff session holds it, so it gains `diff-mode` and keeps the gutter
    /// mode throughout. When the diff ends and the gutter comes back, it
    /// loses `diff-mode` only.
    #[test]
    fn a_tracked_file_gains_diff_mode_only_while_diffed() {
        let bridge = DiffModeBridge::new();
        let file = bid(1);
        bridge.note_session_opened_as(file, &[file], SessionRole::Gutter);
        let _ = bridge.drain_pending();

        // The gutter steps aside (its session drops), the diff registers.
        // One drain sees both, as the host's dispatch tail does.
        bridge.note_session_closed(file);
        bridge.note_session_opened(file, &[bid(2), file]);
        let changes = bridge.drain_pending();
        assert_eq!(bridge.refcount(file), 1, "diff-mode while diffed");
        assert_eq!(bridge.gutter_refcount(file), 1);
        assert!(changes.contains(&DiffModeChange {
            buffer: file,
            action: DiffModeAction::Activate,
            kind: DiffModeKind::Base,
        }));

        bridge.note_session_closed(file);
        bridge.note_session_opened_as(file, &[file], SessionRole::Gutter);
        let changes = bridge.drain_pending();
        assert_eq!(bridge.refcount(file), 0, "no diff-mode once it ends");
        assert_eq!(bridge.gutter_refcount(file), 1, "the gutter is back");
        assert!(changes.contains(&DiffModeChange {
            buffer: file,
            action: DiffModeAction::Deactivate,
            kind: DiffModeKind::Base,
        }));
        assert_eq!(
            of(DiffModeKind::Gutter, &changes).last().map(|c| c.action),
            Some(DiffModeAction::Activate),
            "the gutter mode ends on"
        );
    }

    /// Re-registering a key under the other role moves its participants
    /// to that role's modes, in both directions.
    #[test]
    fn reopening_under_another_role_moves_the_modes() {
        let bridge = DiffModeBridge::new();
        bridge.note_session_opened(bid(1), &[bid(1)]);
        assert_eq!(bridge.refcount(bid(1)), 1);
        bridge.note_session_opened_as(bid(1), &[bid(1)], SessionRole::Gutter);
        assert_eq!(bridge.refcount(bid(1)), 0);
        assert_eq!(bridge.gutter_refcount(bid(1)), 1);
        bridge.note_session_opened(bid(1), &[bid(1)]);
        assert_eq!(bridge.refcount(bid(1)), 1);
        assert_eq!(bridge.gutter_refcount(bid(1)), 1);
    }
}
