//! MG.1: magit-global universal minor mode — entry-point chords.
//!
//! Activates on every buffer (Universal policy) so `C-x g`,
//! `C-c g`, and `C-c f` work from any buffer kind — document,
//! help, file tree, oil, terminal, etc.
//!
//! Fold audit fix (MG.8): also contributes the `action:magit-global-*`
//! handlers the root dispatch transient's items fire. These exist
//! precisely because `TransientItemKind::Action` dispatch resolves
//! through `ActionHandlerRegistry::lookup` only — never through the
//! ex-command path — so an item that should "open the log buffer
//! from wherever the user happens to be" can't just target the
//! `magit-log` ex-command's `CommandId`; nothing in
//! `ActionHandlerRegistry` answers for it. Every OTHER
//! `action:magit-*` handler in this crate is registered per-buffer
//! from `on_activate` (only live while its owning magit buffer is
//! the one that activated it) — these are global instead, via
//! [`Mode::action_handlers`], because this mode's
//! `ActivationPolicy::Universal` means they're needed everywhen,
//! matching what a global dispatch menu needs.
//!
//! **Bug fix history:** an earlier version registered these from
//! `on_activate` itself, gated by a `OnceLock` so the
//! process-lifetime handlers were only installed once despite
//! `Universal` re-running `on_activate` on every buffer. That was
//! fundamentally racy: `Mode::on_activate`'s returned future runs
//! through a "try-sync-then-spawn" cascade
//! (`lattice_mode::registry::ModeRegistry::spawn_cascade`) shared
//! with every OTHER mode admitted by the same activation batch — if
//! any mode ordered earlier in that batch has real async work, the
//! WHOLE batch (including this mode's own, otherwise-synchronous,
//! step) defers to a background task with no guarantee it completes
//! before the user's next keystroke. Symptom: `C-c g`/`C-c f` opened
//! the transient fine (its `CommandId`s resolve independently, from
//! `CommandRegistry` at `install()` time), but every item's key just
//! dismissed the menu and did nothing — `ActionHandlerRegistry::lookup`
//! returned `None` because the handler registration hadn't run yet,
//! or (with a separate now-fixed bug where the guard latched on the
//! FIRST ATTEMPT regardless of success) had permanently failed to
//! run at all. [`Mode::action_handlers`] sidesteps the whole hazard:
//! the host's `register_mode_action_handlers` walks every mode's
//! contributed list in a plain synchronous `for` loop at boot,
//! strictly after the command registry is frozen — no cascade, no
//! `Universal`-activation timing dependency, no per-buffer state
//! needed (these handlers close over nothing but read `ActionContext`
//! at call time), so no on-activate registration is needed at all.

use std::sync::{Arc, OnceLock};

use lattice_grammar::{EchoLevel, Effect};
use lattice_mode::{
    ActionContext, ActionHandlerContribution, ActivationPolicy, BufferStoreHandle, CapabilitySet,
    Keymap, KeymapEntry, LifecycleFuture, Mode, ModeContext, ModeId, ModeKind, OptionOverrideSet,
    keymap_entry,
};
use lattice_vcs::Repository;

pub struct MagitGlobalMode;

impl MagitGlobalMode {
    pub fn mode_id() -> ModeId {
        ModeId::new("magit-global-mode")
    }
}

fn magit_global_keymap_entries() -> &'static [KeymapEntry] {
    static ENTRIES: OnceLock<Vec<KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![
            keymap_entry! {
                mode: Normal, chord: "<C-x>g",
                doc: "Open magit-status for the current repo",
               cmd: "magit-status"
            },
            keymap_entry! {
                mode: Normal, chord: "<C-c>g",
                doc: "Open magit dispatch transient (repo-level)",
                cmd: "magit-dispatch"
            },
            keymap_entry! {
                mode: Normal, chord: "<C-c>f",
                doc: "Open magit file-dispatch transient",
                cmd: "magit-file-dispatch"
            },
        ]
    })
}

impl Mode for MagitGlobalMode {
    type Guard = ();

    fn id(&self) -> ModeId {
        Self::mode_id()
    }

    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }

    fn activation_policy(&self) -> ActivationPolicy {
        // Universal: activate on every buffer kind so the entry
        // chords work from help, file tree, oil, terminal, etc.
        ActivationPolicy::Universal
    }

    fn options(&self) -> OptionOverrideSet {
        OptionOverrideSet::new()
    }

    fn required_capabilities(&self) -> CapabilitySet {
        CapabilitySet::empty()
    }

    fn keymap(&self) -> Keymap {
        Keymap::from_entries(magit_global_keymap_entries())
    }

    /// See the module doc for why these are contributed here (a
    /// plain, synchronous, boot-time list) rather than registered
    /// from `on_activate`.
    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        global_action_handler_contributions()
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
        Box::pin(async { Ok(()) })
    }
}

/// The `action:magit-global-*` handler contributions the root
/// dispatch transient's items (and the branch-create wizard's
/// prompt) fire — each just directly builds the same
/// `Effect::OpenSyntheticBuffer` its equivalent ex-command returns
/// (open-status/-commit/-log/-branch/-stash/-rebase), a real remote
/// git operation (pull/push), a real file-scoped stage/diff, or the
/// branch-create wizard's finish step. The host resolves
/// `action_name` -> `CommandId` and performs the actual
/// `ActionHandlerRegistry::register` call; this function only builds
/// the declarative list. See [`Mode::action_handlers`]'s doc comment
/// for why closing over no per-buffer state is what makes this safe.
/// MR.2: the action-handler half of the repo-scoped trigger.
///
/// Reads what an action has that an ex-command does not — the service
/// registry — and hands both halves to the one shared body. When either
/// service is missing (a harness that registered neither) the fixed,
/// unlabelled name is returned: the buffer still opens, on the working
/// directory's repository, which is what magit did before MR.2.
pub(crate) fn open_repo_view_from_action(
    ctx: &ActionContext<'_>,
    view: &str,
    mode_id: &str,
) -> Effect {
    open_repo_view_from_action_with(ctx, view, mode_id, None)
}

/// MR.3: the same, for a view whose name also encodes a target — the
/// commit family's `augment` / `merge-edit` / `reword-commit`.
///
/// These fire *inside* a magit buffer, so the repository they resolve to
/// is that buffer's own (design §2's first question), which is what
/// makes a `w` pressed in repo B's log compose a message for repo B.
pub(crate) fn open_repo_view_from_action_with(
    ctx: &ActionContext<'_>,
    view: &str,
    mode_id: &str,
    rest: Option<&str>,
) -> Effect {
    let store = ctx.services.get::<lattice_mode::BufferStoreHandle>();
    let scopes = ctx.services.get::<crate::repo_scope::RepoScopesHandle>();
    match (store, scopes) {
        (Some(store), Some(scopes)) => Effect::OpenSyntheticBuffer {
            name: crate::repo_scope::repo_view_name_with(
                view,
                rest,
                &store,
                &scopes,
                lattice_core::BufferId(ctx.buffer_id.raw() as u32),
            ),
            mode_id: mode_id.to_string(),
            content: None,
            cursor: None,
            activate_minor: None,
        },
        // Neither service registered (a harness that wired neither):
        // the unlabelled name, which is what magit opened before MR.2 —
        // the buffer still appears, on the working directory's repo.
        _ => Effect::OpenSyntheticBuffer {
            name: match rest {
                Some(rest) => crate::workdir::magit_buffer_name_with(view, "", rest),
                None => crate::workdir::magit_buffer_name(view, ""),
            },
            mode_id: mode_id.to_string(),
            content: None,
            cursor: None,
            activate_minor: None,
        },
    }
}

fn global_action_handler_contributions() -> Vec<ActionHandlerContribution> {
    let mut contributions = Vec::new();

    /// MR.3: a view identified by "this view, this repository" — the
    /// chord half of `lib.rs`'s `mk`, sharing the same body.
    macro_rules! open_repo {
        ($action_name:expr, $view:expr, $mode_id:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    Some(open_repo_view_from_action(ctx, $view, $mode_id))
                }),
            });
        };
    }

    // MR.2: `C-x g` opens the status of the repository the buffer in
    // front of you belongs to, not the one the editor was started in.
    // The resolution, the naming and the record all live in
    // `repo_scope::open_repo_view`, which `:magit-status` calls too —
    // the two surfaces have one body between them by construction, not
    // by two closures that happen to agree today.
    //
    // A handler with no `BufferStoreHandle` service (a harness that did
    // not register one) falls back to the fixed name, which is exactly
    // the pre-MR.2 behaviour: the status buffer still opens, on the cwd
    // repository.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-status",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            Some(open_repo_view_from_action(
                ctx,
                "status",
                "magit-status-mode",
            ))
        }),
    });
    // PD.3 (2026-08-12): the Diff transient's `e` row — the editable
    // cross-file project diff. It cannot use `open!`: the view is a
    // multibuffer, not a synthetic Document, so it routes through the
    // generic provider-view seam instead of `OpenSyntheticBuffer`.
    //
    // The handler is a pure name + args hand-off; everything the view
    // does lives in `providers::project_diff`'s registered opener. The
    // ex-command `:magit-project-diff` returns the identical effect, so
    // the two front-ends cannot drift apart.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-project-diff",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            Some(Effect::AppAction(
                lattice_grammar::app_effect::AppEffect::OpenProviderView {
                    provider: crate::providers::project_diff::PROVIDER_NAME.to_string(),
                    args: ctx.args.clone(),
                },
            ))
        }),
    });
    open_repo!("action:magit-global-commit", "commit", "magit-commit-mode");
    // MG.43h: `d` / `l` carry the argument menu's toggles into the
    // view they open. The values are left under the buffer's name for
    // the mode to take on activation (`ViewArgsRequests`) — the buffer
    // does not exist yet, so there is nothing else to hold them.
    macro_rules! open_view_with_args {
        ($action_name:expr, $view:expr, $mode_id:expr, $flags:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    // MR.3b: the args are keyed by the buffer's name, so
                    // the name has to be resolved FIRST — keying by the
                    // old fixed one would leave the toggles under a name
                    // no buffer has, and the view would open with the
                    // menu's answers silently dropped.
                    let effect = open_repo_view_from_action(ctx, $view, $mode_id);
                    let extra = crate::magit_core_mode::view_argv($flags, &ctx.args);
                    if !extra.is_empty()
                        && let Effect::OpenSyntheticBuffer { ref name, .. } = effect
                        && let Some(reqs) = ctx
                            .services
                            .get::<crate::magit_diff_mode::ViewArgsRequestsHandle>()
                    {
                        reqs.put(name.clone(), extra);
                    }
                    Some(effect)
                }),
            });
        };
    }
    open_view_with_args!(
        "action:magit-global-log",
        "log",
        "magit-log-mode",
        crate::magit_log_mode::LOG_ARGS
    );
    open_repo!("action:magit-global-branch", "branch", "magit-branch-mode");
    open_repo!("action:magit-global-stash", "stash", "magit-stash-mode");
    // MG.21d: `M` on the root dispatch, magit's own key for remote
    // management. It opens the remote BUFFER rather than a submenu —
    // see `magit_remote_mode`'s header for why the list needs a
    // surface that can show URLs.
    open_repo!("action:magit-global-remote", "remote", "magit-remote-mode");
    // MG.21i: `o` on the root dispatch, magit's own key.
    open_repo!(
        "action:magit-global-submodule",
        "submodule",
        "magit-submodule-mode"
    );
    // MG.35: `y` on the root dispatch, magit's own key.
    open_repo!(
        "action:magit-global-refs",
        crate::magit_refs_mode::REFS_VIEW,
        "magit-refs-mode"
    );
    open_repo!("action:magit-global-rebase", "rebase", "magit-rebase-mode");
    open_repo!("action:magit-global-amend", "amend", "magit-commit-mode");
    // MG.42-E1: magit's `w`. Same compose buffer, different intent —
    // the name selects it (see `CommitIntent::from_buffer_name`).
    open_repo!("action:magit-global-reword", "reword", "magit-commit-mode");
    open_view_with_args!(
        "action:magit-global-diff",
        "diff",
        "magit-diff-mode",
        crate::magit_diff_mode::DIFF_ARGS
    );

    // pull/push — real git operations, run off the actor thread.
    // `GIT_TERMINAL_PROMPT=0` makes a missing/expired credential fail
    // fast and cleanly (git errors out immediately) instead of
    // hanging the background task waiting for interactive input that
    // can never arrive. Optimistic `Effect::Echo` returns
    // synchronously; the real outcome lands via `tracing`, same as
    // every other detached background mutation in this crate — no
    // synchronous path exists back to the echo area from a task that
    // outlives the handler call, so success/failure is logged rather
    // than silently dropped (never both silent AND absent).
    // MG.16: the body lives in [`spawn_remote_op`], NOT in this
    // macro. The transient item and the ex-command are two front-ends
    // over one implementation (the unified-dispatch rule) — a second
    // copy behind `:magit-push` would be a second place for the
    // credential handling, the echo text, and the outcome logging to
    // drift.
    macro_rules! remote_op {
        ($action_name:expr, $op:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    // MG.41g: no notification handle. The op publishes
                    // `BackgroundTaskFinished`; the notification layer
                    // subscribes. magit does not depend on it.
                    Some(spawn_remote_op(
                        crate::repo_scope::action_workdir(ctx),
                        $op,
                        &ctx.args,
                        compose_bus(ctx),
                    ))
                }),
            });
        };
    }
    // MG.41c: one handler per destination. The op is the same; only
    // the target differs, which is why seven push rows cost one macro
    // rather than seven functions.
    macro_rules! remote_op_to {
        ($action_name:expr, $op:expr, $target:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    // A `Prompted` target's value rides in as the
                    // `dest` arg the transient filled in; the others
                    // ignore it.
                    let prompted =
                        ctx.args
                            .as_list()
                            .and_then(|l| l.last())
                            .and_then(|v| match v {
                                lattice_grammar::ArgValue::String(s) => Some(s.clone()),
                                _ => None,
                            });
                    Some(spawn_remote_op_to(
                        crate::repo_scope::action_workdir(ctx),
                        $op,
                        &ctx.args,
                        $target,
                        prompted,
                        compose_bus(ctx),
                    ))
                }),
            });
        };
    }

    // Push — magit's seven destinations.
    remote_op_to!(
        "action:magit-global-push-configured",
        RemoteOp::PUSH,
        RemoteTarget::Configured
    );
    remote_op_to!(
        "action:magit-global-push-upstream",
        RemoteOp::PUSH,
        RemoteTarget::Upstream
    );
    remote_op_to!(
        "action:magit-global-push-elsewhere",
        RemoteOp::PUSH,
        RemoteTarget::Prompted
    );
    remote_op_to!(
        "action:magit-global-push-other-branch",
        RemoteOp::PUSH,
        RemoteTarget::Prompted
    );
    remote_op_to!(
        "action:magit-global-push-refspecs",
        RemoteOp::PUSH,
        RemoteTarget::Prompted
    );
    remote_op_to!(
        "action:magit-global-push-tag",
        RemoteOp::PUSH,
        RemoteTarget::Prompted
    );
    remote_op_to!(
        "action:magit-global-push-all-tags",
        RemoteOp::PUSH,
        RemoteTarget::AllTags
    );

    // Pull — magit's three.
    remote_op_to!(
        "action:magit-global-pull-configured",
        RemoteOp::PULL,
        RemoteTarget::Configured
    );
    remote_op_to!(
        "action:magit-global-pull-upstream",
        RemoteOp::PULL,
        RemoteTarget::Upstream
    );
    remote_op_to!(
        "action:magit-global-pull-elsewhere",
        RemoteOp::PULL,
        RemoteTarget::Prompted
    );

    // Fetch — magit's six (submodules is deferred; see the slice plan).
    remote_op_to!(
        "action:magit-global-fetch-configured",
        RemoteOp::FETCH,
        RemoteTarget::Configured
    );
    remote_op_to!(
        "action:magit-global-fetch-upstream",
        RemoteOp::FETCH,
        RemoteTarget::Upstream
    );
    remote_op_to!(
        "action:magit-global-fetch-elsewhere",
        RemoteOp::FETCH,
        RemoteTarget::Prompted
    );
    remote_op_to!(
        "action:magit-global-fetch-other-branch",
        RemoteOp::FETCH,
        RemoteTarget::Prompted
    );
    remote_op_to!(
        "action:magit-global-fetch-refspecs",
        RemoteOp::FETCH,
        RemoteTarget::Prompted
    );
    remote_op_to!(
        "action:magit-global-fetch-all-remotes",
        RemoteOp::FETCH,
        RemoteTarget::AllRemotes
    );

    remote_op!("action:magit-global-pull", RemoteOp::PULL);
    remote_op!("action:magit-global-push", RemoteOp::PUSH);
    // Fetch is the non-merging half of pull — magit gives it its own
    // top-level key (`f`) precisely because "see what's upstream
    // without touching my tree" is a distinct, frequent intent.
    remote_op!("action:magit-global-fetch", RemoteOp::FETCH);
    // Stash-push is local, not remote, but `run_remote_op`'s
    // fail-fast + log-the-outcome shape fits any one-shot git
    // invocation whose result can't come back synchronously.
    remote_op!("action:magit-global-stash-create", RemoteOp::STASH);
    // The merge sequence rows — the two things a stopped merge can do.
    remote_op!(
        "action:magit-global-merge-continue",
        RemoteOp::MERGE_CONTINUE
    );
    remote_op!("action:magit-global-merge-abort", RemoteOp::MERGE_ABORT);
    // MG.41e: the rebase sequencer rows.
    remote_op!(
        "action:magit-global-rebase-continue",
        RemoteOp::REBASE_CONTINUE
    );
    remote_op!("action:magit-global-rebase-skip", RemoteOp::REBASE_SKIP);
    remote_op!("action:magit-global-rebase-abort", RemoteOp::REBASE_ABORT);
    // MG.42-E4: the sequencer controls.
    remote_op!(
        "action:magit-global-cherry-pick-continue",
        RemoteOp::CHERRY_PICK_CONTINUE
    );
    remote_op!(
        "action:magit-global-cherry-pick-skip",
        RemoteOp::CHERRY_PICK_SKIP
    );
    remote_op!(
        "action:magit-global-cherry-pick-abort",
        RemoteOp::CHERRY_PICK_ABORT
    );
    remote_op!(
        "action:magit-global-revert-continue",
        RemoteOp::REVERT_CONTINUE
    );
    remote_op!("action:magit-global-revert-skip", RemoteOp::REVERT_SKIP);
    remote_op!("action:magit-global-revert-abort", RemoteOp::REVERT_ABORT);
    // MG.41d: magit's `x` / `i` stash variants — same spawner, different
    // argv, so they cost a line each rather than a handler each.
    remote_op!(
        "action:magit-global-stash-keep-index",
        RemoteOp::STASH_KEEP_INDEX
    );
    remote_op!("action:magit-global-stash-staged", RemoteOp::STASH_STAGED);
    // MG.42-E2: the snapshots. No input, so they fire directly.
    macro_rules! snapshot_op {
        ($action_name:expr, $label:expr, $extra:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    Some(spawn_git_sequence(
                        crate::repo_scope::action_workdir(ctx),
                        $label,
                        stash_snapshot_steps($extra),
                    ))
                }),
            });
        };
    }
    snapshot_op!(
        "action:magit-global-stash-snapshot",
        "snapshot all changes into a stash",
        &[]
    );
    snapshot_op!(
        "action:magit-global-stash-snapshot-index",
        "snapshot staged changes into a stash",
        &["--staged"]
    );
    snapshot_op!(
        "action:magit-global-stash-snapshot-worktree",
        "snapshot unstaged changes into a stash",
        &["--keep-index"]
    );
    // MG.23b: the two repo-wide index rows magit puts on `S` / `U`.
    // Both need no target — they act on the whole index — which is why
    // they land before the commit-acting rows (`A` / `_` / `O`), whose
    // root-dispatch entries still want a commit picker.
    // MG.21g: bisect. Every mark checks out a different commit, so
    // each of these refreshes EVERY live magit view rather than one —
    // an open log or diff is just as stale as the status buffer after
    // a `good`. See `buffer_state::refresh_all_views`.
    //
    // Start asks for its two ends. `HEAD` seeds the bad one because
    // "the bug is here now" is why you are starting a bisect at all;
    // the good end has no defensible default and is left empty.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-bisect-start",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(prompt_seeded(
                "Bisect — known BAD revision: ",
                "action:magit-global-bisect-start-good",
                "HEAD".to_string(),
            ))
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-bisect-start-good",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let bad = ctx.prompt_value?.trim().to_string();
            if bad.is_empty() {
                return None;
            }
            Some(Effect::OpenPrompt {
                prompt: format!("Bisect {bad} back to — known GOOD revision: "),
                initial: String::new(),
                on_submit_action: "action:magit-global-bisect-start-finish".to_string(),
                buffer_name: Some(bisect_start_buffer_name(&bad)),
                completion: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-bisect-start-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let good = ctx.prompt_value?.trim().to_string();
            let bad = ctx
                .services
                .get::<BufferStoreHandle>()?
                .name_for(lattice_core::BufferId(ctx.buffer_id.0 as u32))
                .and_then(|n| bad_from_bisect_start_buffer_name(&n))?;
            if good.is_empty() {
                return None;
            }
            spawn_bisect(ctx, "start", move |repo| {
                lattice_vcs::Bisect::start(repo, Some(&bad), Some(&good)).map(Some)
            });
            Some(Effect::Echo {
                level: EchoLevel::Info,
                text: "bisecting\u{2026}".to_string(),
            })
        }),
    });

    macro_rules! bisect_mark {
        ($action_name:expr, $verb:literal, $call:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    // `None` = the revision git checked out for you.
                    // Naming one would mean reading a cursor, and this
                    // fires from a menu that has none.
                    spawn_bisect(ctx, $verb, $call);
                    None
                }),
            });
        };
    }
    bisect_mark!("action:magit-global-bisect-good", "good", |repo| {
        lattice_vcs::Bisect::good(repo, None).map(Some)
    });
    bisect_mark!("action:magit-global-bisect-bad", "bad", |repo| {
        lattice_vcs::Bisect::bad(repo, None).map(Some)
    });
    bisect_mark!("action:magit-global-bisect-skip", "skip", |repo| {
        lattice_vcs::Bisect::skip(repo, None).map(Some)
    });
    bisect_mark!("action:magit-global-bisect-reset", "reset", |repo| {
        lattice_vcs::Bisect::reset(repo).map(|()| None)
    });

    // MG.23c1: prompt-backed rows. The first action opens the prompt;
    // the `-finish` half does the work with what was typed.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-tag",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(prompt_for("Tag name: ", "action:magit-global-tag-finish"))
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-tag-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let name = ctx.prompt_value?.trim();
            // An empty prompt is a cancel, not a request to tag HEAD
            // with the empty string (which git would reject anyway,
            // loudly and confusingly).
            (!name.is_empty()).then(|| {
                spawn_git(
                    crate::repo_scope::action_workdir(ctx),
                    tag_argv(name),
                    &format!("tag HEAD as {name}"),
                )
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-gitignore",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(prompt_for(
                "Ignore pattern: ",
                "action:magit-global-gitignore-finish",
            ))
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-gitignore-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let pattern = ctx.prompt_value?.trim();
            (!pattern.is_empty()).then(|| {
                spawn_gitignore(crate::repo_scope::action_workdir(ctx), pattern.to_string())
            })
        }),
    });
    // MG.23d: file operations. Each reads `active_target`, so they act
    // on the visited file from `C-c f` and on the named one from
    // `:magit-other-file-dispatch`.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-untrack",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let (_workdir, rel) = active_target(ctx)?;
            // No confirm: the file stays on disk and only leaves the
            // index, which `git add` puts back. §12.13's bar is work
            // git cannot hand back.
            Some(spawn_git(
                crate::repo_scope::action_workdir(ctx),
                untrack_argv(&rel.to_string_lossy()),
                &format!("untrack {}", rel.display()),
            ))
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-delete",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let (_workdir, rel) = active_target(ctx)?;
            // Carries the path (IX.1): the execute half acts on what
            // this prompt names, not on wherever the cursor ends up.
            Some(crate::confirm::ask_target(
                format!("Delete {}?", rel.display()),
                "action:magit-global-file-delete-execute",
                rel.to_string_lossy().into_owned(),
            ))
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-delete-execute",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let path = match crate::confirm::carried_target(ctx) {
                Some(carried) => carried,
                None => active_target(ctx)?.1.to_string_lossy().into_owned(),
            };
            Some(spawn_git(
                crate::repo_scope::action_workdir(ctx),
                delete_argv(&path),
                &format!("delete {path}"),
            ))
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-rename",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let (_workdir, rel) = active_target(ctx)?;
            let from = rel.to_string_lossy().into_owned();
            Some(Effect::OpenPrompt {
                prompt: "Rename to: ".to_string(),
                // Seeded with the current path so a rename within the
                // same directory is an edit rather than a retype.
                initial: from.clone(),
                on_submit_action: "action:magit-global-file-rename-finish".to_string(),
                // The source rides in the buffer name: by submit time
                // the prompt buffer is the active one, so nothing else
                // still knows which file this was.
                buffer_name: Some(format!("*magit:rename:{from}*")),
                completion: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-rename-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let to = ctx.prompt_value?.trim().to_string();
            let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            let from = ctx
                .services
                .get::<BufferStoreHandle>()?
                .name_for(buffer_id)
                .and_then(|n| rename_source_from_prompt_buffer_name(&n))?;
            // Renaming a file to its own name is what submitting the
            // seeded value unchanged means — a cancel, not a git call
            // that would fail with "source and destination are the
            // same".
            (!to.is_empty() && to != from).then(|| {
                spawn_git(
                    crate::repo_scope::action_workdir(ctx),
                    rename_argv(&from, &to),
                    &format!("rename {from} to {to}"),
                )
            })
        }),
    });

    // MG.23d2: `,c` — this file as it was at some revision, written
    // over the working-tree copy. Prompt for the revision, then confirm,
    // because the write is over uncommitted work and git keeps no copy
    // of what it replaced.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-checkout",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let (_workdir, rel) = active_target(ctx)?;
            let path = rel.to_string_lossy().into_owned();
            // MG.53.c/g: pick the revision — branch, tag or commit.
            // `magit-file-checkout` is
            // `<rev> <path>`, so the pick fills the `{}` — and that
            // ex-command still runs the same confirm, so reaching this
            // by picker does not skip the "discards local changes"
            // guard.
            Some(Effect::OpenPicker {
                source: crate::picker_sources::REVISION_PICK_SOURCE.to_string(),
                args: vec![format!("magit-file-checkout {{}} {path}")],
                root: None,
                fill_action: None,
                query: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-checkout-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let rev = ctx.prompt_value?.trim().to_string();
            if rev.is_empty() {
                return None;
            }
            let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            let path = ctx
                .services
                .get::<BufferStoreHandle>()?
                .name_for(buffer_id)
                .and_then(|n| checkout_target_from_prompt_buffer_name(&n))?;
            // Carries both halves (IX.1): by execute time the prompt
            // buffer is gone and the confirm dialog is what is active,
            // so neither the revision nor the path is re-derivable.
            Some(crate::confirm::ask_with(
                format!("Checkout {path} from {rev}, discarding its uncommitted changes?"),
                "action:magit-global-file-checkout-execute",
                lattice_grammar::Args::List(vec![
                    lattice_grammar::ArgValue::String(rev),
                    lattice_grammar::ArgValue::String(path),
                ]),
            ))
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-checkout-execute",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            // No re-derivation fallback, unlike the other execute
            // halves: there is no sensible guess for a revision, and
            // checking out from the wrong one is the exact damage the
            // confirm exists to prevent. Both slots or nothing.
            let rev = ctx.arg_str(0)?;
            let path = ctx.arg_str(1)?;
            Some(spawn_git(
                crate::repo_scope::action_workdir(ctx),
                checkout_file_argv(rev, path),
                &format!("restore {path} from {}", short_rev(rev)),
            ))
        }),
    });

    // MG.23c2: `I` init and `m` merge, on c1's prompt shape.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-init",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            // Seeded with the working directory: initialising *here* is
            // the overwhelmingly common intent, and creating a `.git`
            // in the wrong place is annoying enough to be worth showing
            // the path before it happens rather than after.
            let cwd = std::env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| ".".to_string());
            Some(prompt_seeded(
                "Initialize repository in: ",
                "action:magit-global-init-finish",
                cwd,
            ))
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-init-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let dir = ctx.prompt_value?.trim();
            (!dir.is_empty()).then(|| {
                spawn_git(
                    crate::repo_scope::action_workdir(ctx),
                    init_argv(dir),
                    &format!("create a repository in {dir}"),
                )
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-merge",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            // MG.52: a picker. A branch that does not exist is not a
            // merge target or a reset destination — it is a typo, and
            // git reports it long after the keystroke that caused it.
            Some(Effect::OpenPicker {
                source: crate::picker_sources::BRANCH_PICK_SOURCE.to_string(),
                args: vec!["magit-merge".to_string()],
                root: None,
                fill_action: None,
                query: None,
            })
        }),
    });
    // MG.43e: a prompt whose answer names a BUFFER rather than an
    // argv — for rows that show something instead of changing it.
    macro_rules! prompted_op_open {
        ($entry:expr, $prompt:expr, $finish:expr, $view:expr, $name:expr, $mode_id:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $entry,
                handler: Arc::new(|_ctx: &ActionContext<'_>| Some(prompt_for($prompt, $finish))),
            });
            contributions.push(ActionHandlerContribution {
                action_name: $finish,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    let value = ctx.prompt_value?.trim();
                    if value.is_empty() {
                        return None;
                    }
                    // MR.3b: `$name` builds the view's own `rest`; the
                    // repository in front of it is resolved from the
                    // buffer the prompt was answered in.
                    Some(open_repo_view_from_action_with(
                        ctx,
                        $view,
                        $mode_id,
                        Some(&($name)(value)),
                    ))
                }),
            });
        };
    }
    // MG.53.a: the picker peer of `prompted_op!`.
    //
    // Same two contributions, but the entry opens the branch picker
    // instead of a prompt and the finish half is gone — the ex-command
    // named here IS the finish half, because a picked candidate reaches
    // an operation only as an ex line. The `*_argv` builder moved with
    // it, so there is still exactly one place that knows each
    // operation's git arguments.
    // MG.53.d: the same shape against a source other than branches.
    macro_rules! picked_from {
        ($entry:expr, $source:expr, $ex_command:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $entry,
                handler: Arc::new(|_ctx: &ActionContext<'_>| {
                    Some(Effect::OpenPicker {
                        source: $source.to_string(),
                        args: vec![$ex_command.to_string()],
                        root: None,
                        fill_action: None,
                        query: None,
                    })
                }),
            });
        };
    }
    macro_rules! picked_op {
        ($entry:expr, $ex_command:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $entry,
                handler: Arc::new(|_ctx: &ActionContext<'_>| {
                    Some(Effect::OpenPicker {
                        source: crate::picker_sources::BRANCH_PICK_SOURCE.to_string(),
                        args: vec![$ex_command.to_string()],
                        root: None,
                        fill_action: None,
                        query: None,
                    })
                }),
            });
        };
    }
    picked_op!(
        "action:magit-global-merge-no-commit",
        "magit-merge-no-commit"
    );
    picked_op!("action:magit-global-merge-squash", "magit-merge-squash");
    // MG.43d: magit's branch `s` spin-off and `S` spin-out.
    //
    // Both create a branch from the current branch's unpushed commits
    // and rewind the current branch to its upstream. `checkout` is the
    // only difference: spin-off leaves you on the new branch, spin-out
    // leaves you where you were.
    macro_rules! spinoff_op {
        ($entry:expr, $finish:expr, $prompt:expr, $checkout:expr, $label:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $entry,
                handler: Arc::new(|_ctx: &ActionContext<'_>| Some(prompt_for($prompt, $finish))),
            });
            contributions.push(ActionHandlerContribution {
                action_name: $finish,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    let branch = ctx.prompt_value?.trim().to_string();
                    if branch.is_empty() {
                        return None;
                    }
                    let label = format!("{} {branch}", $label);
                    Some(spawn_computed(
                        crate::repo_scope::action_workdir(ctx),
                        label.clone(),
                        label,
                        move |wd| crate::cherry_move::branch_spinoff(wd, &branch, $checkout),
                    ))
                }),
            });
        };
    }
    spinoff_op!(
        "action:magit-global-branch-spinoff",
        "action:magit-global-branch-spinoff-finish",
        "Spin off branch: ",
        true,
        "spin off new branch"
    );
    spinoff_op!(
        "action:magit-global-branch-spinout",
        "action:magit-global-branch-spinout-finish",
        "Spin out branch: ",
        false,
        "spin out new branch"
    );

    // MG.43d: the cherry-move rows. Each resolves a commit first (the
    // cursor, or a picker), stashes it, then prompts for the branch —
    // the same carry `two_input_op!` uses, and consumed the same way.
    macro_rules! cherry_move_finish {
        ($finish:expr, $label:literal, $body:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $finish,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    let branch = ctx.prompt_value?.trim().to_string();
                    let commit = take_first_input()?;
                    if branch.is_empty() {
                        return None;
                    }
                    let label = format!($label, commit = short_rev(&commit), branch = branch);
                    Some(spawn_computed(
                        crate::repo_scope::action_workdir(ctx),
                        label.clone(),
                        label,
                        move |wd| {
                            let f: fn(&std::path::Path, &str, &str) -> Result<(), String> = $body;
                            f(wd, &commit, &branch)
                        },
                    ))
                }),
            });
        };
    }
    cherry_move_finish!(
        "action:magit-cherry-harvest-finish",
        "harvest {commit} from {branch}",
        |wd, commit, branch| {
            // Move it FROM `branch` onto the current one, and stay put.
            let current = crate::cherry_move::current_branch_of(wd)
                .ok_or_else(|| "not on a branch".to_string())?;
            crate::cherry_move::cherry_move(wd, commit, Some(branch), &current, None, true)
        }
    );
    cherry_move_finish!(
        "action:magit-cherry-donate-finish",
        "donate {commit} to {branch}",
        |wd, commit, branch| {
            // Move it from the current branch onto `branch`, and stay
            // on the current one.
            let current = crate::cherry_move::current_branch_of(wd)
                .ok_or_else(|| "not on a branch".to_string())?;
            crate::cherry_move::cherry_move(wd, commit, Some(&current), branch, None, false)
        }
    );
    cherry_move_finish!(
        "action:magit-cherry-spinout-finish",
        "spin {commit} out to new branch {branch}",
        |wd, commit, branch| {
            let current = crate::cherry_move::current_branch_of(wd)
                .ok_or_else(|| "not on a branch".to_string())?;
            // The new branch starts at the UPSTREAM, not here — see
            // `spin_start_point`. Starting at the current branch would
            // make the cherry-pick empty, because the commit is
            // already there.
            let start = crate::cherry_move::spin_start_point(wd, commit);
            crate::cherry_move::cherry_move(wd, commit, Some(&current), branch, Some(&start), false)
        }
    );
    cherry_move_finish!(
        "action:magit-cherry-spinoff-finish",
        "spin {commit} off to new branch {branch}",
        |wd, commit, branch| {
            let current = crate::cherry_move::current_branch_of(wd)
                .ok_or_else(|| "not on a branch".to_string())?;
            let start = crate::cherry_move::spin_start_point(wd, commit);
            crate::cherry_move::cherry_move(wd, commit, Some(&current), branch, Some(&start), true)
        }
    );

    // MG.43f: magit's fetch `m` — fetch submodules too.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-fetch-submodules",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            Some(spawn_git(
                crate::repo_scope::action_workdir(ctx),
                ["fetch", "--recurse-submodules"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                "fetch, including submodules",
            ))
        }),
    });

    // MG.43e: merge `p` preview — a read-only diff of what merging
    // would bring in. Opens a buffer rather than running anything.
    prompted_op_open!(
        "action:magit-global-merge-preview",
        "Preview merge with branch: ",
        "action:magit-global-merge-preview-finish",
        "diff",
        |branch: &str| crate::magit_diff_mode::diff_view_rest(
            &crate::magit_diff_mode::DiffScope::MergePreview(branch.to_string()),
            None
        ),
        "magit-diff-mode"
    );

    // MG.43e: merge `i` — merge THIS branch into another and delete
    // this one. The mirror of `a` absorb; the direction is the whole
    // difference, and it deletes a different branch.
    picked_op!("action:magit-global-merge-into", "magit-merge-into");
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-merge-into-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let target = ctx.prompt_value?.trim().to_string();
            if target.is_empty() {
                return None;
            }
            // Detached HEAD has no branch to merge or delete, so this
            // declines rather than acting on `HEAD`.
            let Some(current) = current_branch(&crate::repo_scope::action_workdir(ctx)) else {
                return Some(Effect::Echo {
                    level: lattice_grammar::EchoLevel::Error,
                    text: "magit: not on a branch".to_string(),
                });
            };
            if current == target {
                return Some(Effect::Echo {
                    level: lattice_grammar::EchoLevel::Error,
                    text: "magit: cannot merge a branch into itself".to_string(),
                });
            }
            Some(spawn_git_sequence(
                crate::repo_scope::action_workdir(ctx),
                format!("merge {current} into {target} and delete it"),
                merge_into_steps(&current, &target),
            ))
        }),
    });

    // MG.43e: tag `p` prune.
    picked_from!(
        "action:magit-global-tag-prune",
        crate::picker_sources::REMOTE_PICK_SOURCE,
        "magit-tag-prune"
    );

    // MG.43b: rebase `e` elsewhere, and `f` autosquash.
    picked_op!(
        "action:magit-global-rebase-onto-elsewhere",
        "magit-rebase-onto"
    );
    picked_op!(
        "action:magit-global-rebase-autosquash",
        "magit-rebase-autosquash"
    );
    // MG.42-E2: absorb — merge then delete, as one operation.
    picked_op!("action:magit-global-merge-absorb", "magit-merge-absorb");
    // MG.42-E3: two-input operations. The first prompt's finish opens
    // the second; the second builds the argv from both.
    macro_rules! two_input_op {
        ($entry:expr, $p1:expr, $mid:expr, $p2:expr, $finish:expr, $argv:expr, $label:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $entry,
                handler: Arc::new(|_ctx: &ActionContext<'_>| Some(prompt_for($p1, $mid))),
            });
            contributions.push(ActionHandlerContribution {
                action_name: $mid,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    let first = ctx.prompt_value?.trim();
                    // Cancelling or clearing the FIRST prompt must run
                    // nothing — not a half-applied operation with an
                    // empty argument.
                    if first.is_empty() {
                        return None;
                    }
                    stash_first_input(first.to_string());
                    Some(prompt_for($p2, $finish))
                }),
            });
            contributions.push(ActionHandlerContribution {
                action_name: $finish,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    let second = ctx.prompt_value?.trim();
                    // Same at the second step, and the pending value is
                    // consumed either way so it cannot leak into a later
                    // chain.
                    let first = take_first_input()?;
                    if second.is_empty() {
                        return None;
                    }
                    let label: fn(&str, &str) -> String = $label;
                    Some(spawn_git(
                        crate::repo_scope::action_workdir(ctx),
                        $argv(&first, second),
                        &label(&first, second),
                    ))
                }),
            });
        };
    }
    two_input_op!(
        "action:magit-global-reset-file",
        "Reset file from commit: ",
        "action:magit-global-reset-file-path",
        "File path: ",
        "action:magit-global-reset-file-finish",
        reset_file_argv,
        |commit, path| format!("restore {path} from {}", short_rev(commit))
    );
    // MG.43b: rebase `s` — a subset onto a new base. Two refs, and
    // the order is load-bearing (see `rebase_subset_argv`).
    two_input_op!(
        "action:magit-global-rebase-subset",
        "Rebase onto (new base): ",
        "action:magit-global-rebase-subset-upstream",
        "Commits after (upstream): ",
        "action:magit-global-rebase-subset-finish",
        rebase_subset_argv,
        |base, upstream| format!("rebase the commits after {upstream} onto {base}")
    );
    // MG.43e: tag `r` release — annotated, so two inputs.
    two_input_op!(
        "action:magit-global-tag-release",
        "Release tag name: ",
        "action:magit-global-tag-release-message",
        "Tag message: ",
        "action:magit-global-tag-release-finish",
        tag_release_argv,
        |name, _message| format!("create release tag {name}")
    );
    two_input_op!(
        "action:magit-global-stash-branch",
        "New branch name: ",
        "action:magit-global-stash-branch-stash",
        "Stash (e.g. stash@{0}): ",
        "action:magit-global-stash-branch-finish",
        stash_branch_argv,
        |branch, stash| format!("create branch {branch} from {stash}")
    );

    // MG.43g: magit's `C` configure rows. One prompt-then-write pair
    // per key, generated from the SAME table the menus render from, so
    // a row and its handler cannot drift apart.
    //
    // The prompt is seeded with the current value, so editing an
    // existing setting starts from what it is rather than blank.
    macro_rules! config_op {
        ($action_name:expr, $finish:expr, $config_key:expr, $label:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    // Seeded with the current value: a configure row
                    // edits an EXISTING setting, so starting blank
                    // would mean retyping it to change one character,
                    // and an accidental `<CR>` would clear it.
                    //
                    // MR.6: read from the buffer's repository, which is
                    // also the one the finish half writes to.
                    let current = crate::git_config::value_of(
                        &crate::repo_scope::action_workdir(ctx),
                        $config_key,
                    )
                    .unwrap_or_default();
                    Some(prompt_seeded(
                        concat!($label, " (", $config_key, "): "),
                        $finish,
                        current,
                    ))
                }),
            });
            contributions.push(ActionHandlerContribution {
                action_name: $finish,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    // An empty value UNSETS rather than declining: a
                    // configure row must be able to clear a setting,
                    // and blanking the prompt is how magit does it.
                    let value = ctx.prompt_value?.trim().to_string();
                    Some(crate::git_config::set(
                        crate::repo_scope::action_workdir(ctx),
                        $config_key,
                        &value,
                    ))
                }),
            });
        };
    }
    config_op!(
        "action:magit-config-pull-rebase",
        "action:magit-config-pull-rebase-finish",
        "pull.rebase",
        "Rebase on pull"
    );
    config_op!(
        "action:magit-config-push-default",
        "action:magit-config-push-default-finish",
        "remote.pushDefault",
        "Default push target"
    );
    config_op!(
        "action:magit-config-fetch-prune",
        "action:magit-config-fetch-prune-finish",
        "fetch.prune",
        "Prune on fetch"
    );
    config_op!(
        "action:magit-config-tag-sign",
        "action:magit-config-tag-sign-finish",
        "tag.gpgSign",
        "Sign tags"
    );
    config_op!(
        "action:magit-config-notes-ref",
        "action:magit-config-notes-ref-finish",
        "core.notesRef",
        "Notes ref"
    );

    // MG.43b: magit's rebase `p` / `u` — onto the configured push
    // target or the upstream. Both are plain revisions to git, so
    // neither needs the `RemoteTarget` resolution push/pull use.
    macro_rules! rebase_onto {
        ($action_name:expr, $target:expr, $what:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    Some(spawn_git(
                        crate::repo_scope::action_workdir(ctx),
                        rebase_onto_argv($target),
                        $what,
                    ))
                }),
            });
        };
    }
    rebase_onto!(
        "action:magit-global-rebase-onto-push",
        "@{push}",
        "rebase onto the push branch"
    );
    rebase_onto!(
        "action:magit-global-rebase-onto-upstream",
        "@{upstream}",
        "rebase onto the upstream"
    );

    // MG.43a: magit's commit `e` — add what is staged to the last
    // commit, keeping its message.
    //
    // The one commit row that takes NO argument: it always acts on
    // HEAD, so there is nothing to resolve and no prompt to answer.
    // `--no-edit` is what makes it "extend" rather than "amend" — the
    // message is deliberately left alone.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-commit-extend",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            Some(spawn_git(
                crate::repo_scope::action_workdir(ctx),
                ["commit", "--amend", "--no-edit"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                "extend the last commit",
            ))
        }),
    });

    // MG.43a: magit's branch `x` — reset the current branch to another
    // ref.
    //
    // Destructive in the same way `reset --hard` is, so it asks, and
    // the ref the prompt named is CARRIED to the execute half rather
    // than re-derived (IX.1) — a background refresh while the dialog
    // is open must not change what gets reset.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-reset",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            // MG.52: a picker. A branch that does not exist is not a
            // merge target or a reset destination — it is a typo, and
            // git reports it long after the keystroke that caused it.
            Some(Effect::OpenPicker {
                source: crate::picker_sources::BRANCH_PICK_SOURCE.to_string(),
                args: vec!["magit-branch-reset".to_string()],
                root: None,
                fill_action: None,
                query: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-reset-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let target = ctx.prompt_value?.trim();
            if target.is_empty() {
                return None;
            }
            Some(crate::confirm::ask_target(
                format!("git reset --hard {target} — discard uncommitted changes?"),
                "action:magit-global-branch-reset-execute",
                target.to_string(),
            ))
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-reset-execute",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let target = crate::confirm::carried_target(ctx)?;
            Some(spawn_git(
                crate::repo_scope::action_workdir(ctx),
                vec!["reset".to_string(), "--hard".to_string(), target.clone()],
                &format!("hard-reset the branch to {}", short_rev(&target)),
            ))
        }),
    });

    // MG.42-E1: merge `e` — prompt for the branch, then compose the
    // merge message in a buffer. Genuinely different from the `n`
    // don't-commit row: this completes the merge in one step with an
    // authored message, rather than leaving a staged merge behind.
    picked_op!("action:magit-global-merge-edit", "magit-merge-edit");
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-merge-edit-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let branch = ctx.prompt_value?.trim();
            if branch.is_empty() {
                return None;
            }
            Some(open_repo_view_from_action_with(
                ctx,
                "merge-edit",
                "magit-commit-mode",
                Some(branch),
            ))
        }),
    });

    picked_from!(
        "action:magit-global-tag-delete",
        crate::picker_sources::TAG_PICK_SOURCE,
        "magit-tag-delete"
    );
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-merge-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let branch = ctx.prompt_value?.trim();
            // `--no-edit`: git would otherwise open `$EDITOR` for the
            // merge message, which inside lattice is a wait on a prompt
            // that never appears.
            (!branch.is_empty()).then(|| {
                spawn_git(
                    crate::repo_scope::action_workdir(ctx),
                    merge_argv(branch),
                    &merge_label("merge", branch),
                )
            })
        }),
    });
    remote_op!("action:magit-global-stage-all", RemoteOp::STAGE_ALL);
    remote_op!("action:magit-global-unstage-all", RemoteOp::UNSTAGE_ALL);

    // file-dispatch (`C-c f`) — every item acts on the file in
    // whatever buffer was active when the transient was opened,
    // resolved through `active_file` below.

    /// Open a file-scoped magit buffer named `<prefix><rel-path>*`
    /// in `mode_id` — the shape `C-c f`'s diff/log/blame items share.
    /// MR.3b: open a view scoped to the active file. The repository
    /// comes from the shared trigger body (which resolves it from that
    /// same file), so the path lands in `rest` behind it rather than in
    /// the repository's slot.
    macro_rules! file_open {
        ($action_name:expr, $view:expr, $mode_id:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    let (_workdir, rel) = active_target(ctx)?;
                    Some(open_repo_view_from_action_with(
                        ctx,
                        $view,
                        $mode_id,
                        Some(&rel.display().to_string()),
                    ))
                }),
            });
        };
    }

    /// Run a blocking git mutation against the active file, off the
    /// actor thread, echoing optimistically — the same detached
    /// shape `remote_op!` uses (no synchronous path back to the echo
    /// area from a task that outlives the handler call).
    // NC.5: every file mutation reports through `finish_task`. These
    // used to discard their result (`let _ =`) and echo the past tense
    // when the task was SPAWNED — "staged a.rs" whether or not it was —
    // and, publishing nothing, left open magit views stale too.
    macro_rules! file_mutate {
        ($action_name:expr, $verb:expr, $doing:expr, $body:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    let (workdir, rel) = active_target(ctx)?;
                    let shown = rel.display().to_string();
                    let label = format!("{} {shown}", $verb);
                    let identity = label.clone();
                    if let Err(refused) =
                        spawn_repo_task(workdir, &identity, label, move |workdir| {
                            let repo = Repository::discover(workdir)
                                .map_err(|e| format!("not a git repository: {e}"))?;
                            #[allow(clippy::redundant_closure_call)]
                            ($body)(&repo, &rel).map(|()| String::new())
                        })
                    {
                        return Some(refused);
                    }
                    Some(Effect::Echo {
                        level: lattice_grammar::EchoLevel::Info,
                        text: format!(concat!("magit: ", $doing, " {}\u{2026}"), shown),
                    })
                }),
            });
        };
    }

    file_mutate!(
        "action:magit-global-file-stage",
        "stage",
        "staging",
        |repo: &Repository, rel: &std::path::Path| -> Result<(), String> {
            lattice_vcs::Index::stage_path(repo, rel).map_err(|e| e.to_string())
        }
    );
    file_mutate!(
        "action:magit-global-file-unstage",
        "unstage",
        "unstaging",
        |repo: &Repository, rel: &std::path::Path| -> Result<(), String> {
            lattice_vcs::Index::unstage_path(repo, rel).map_err(|e| e.to_string())
        }
    );
    // Discard is destructive, so it asks first — same `Effect::Confirm`
    // → `<action>-execute` two-step magit-status's own `x` uses.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-discard",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let (_workdir, rel) = active_target(ctx)?;
            // IX.1: carry the path the prompt names, so the execute half
            // acts on exactly what was confirmed. It needs no change to
            // read it — `active_target` already prefers the `file`
            // argument over the visited file, which is the same seam
            // `:magit-other-file-dispatch` uses.
            Some(crate::confirm::ask_with(
                format!("Discard changes to {}?", rel.display()),
                "action:magit-global-file-discard-execute",
                lattice_grammar::Args::List(vec![lattice_grammar::ArgValue::String(
                    rel.to_string_lossy().into_owned(),
                )]),
            ))
        }),
    });
    file_mutate!(
        "action:magit-global-file-discard-execute",
        "discard changes to",
        "discarding changes to",
        |repo: &Repository, rel: &std::path::Path| -> Result<(), String> {
            repo.run_git(["checkout", "--", &rel.to_string_lossy()])
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
    );

    file_open!("action:magit-global-file-diff", "diff", "magit-diff-mode");
    file_open!("action:magit-global-file-log", "log", "magit-log-mode");
    // MG.26b: blame no longer opens a buffer — it activates a minor on
    // the buffer you are already reading, so the file keeps its own
    // major, its parser and therefore its highlighting.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-blame",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(Effect::ToggleMode {
                mode_name: crate::MagitBlameMode::mode_id().as_str().to_string(),
            })
        }),
    });

    // MG.29: the branch submenu's picker-backed rows.
    //
    // The branch buffer's own `<CR>` / `c` read a cursor, and a menu
    // opened from anywhere has none — so these ASK, which is the same
    // answer MG.23j gave `A` / `_` / `O` and the reason magit puts its
    // branch commands in an ungated group.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-checkout",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(Effect::OpenPicker {
                source: crate::picker_sources::BRANCH_CHECKOUT_SOURCE.to_string(),
                args: Vec::new(),
                root: None,
                fill_action: None,
                query: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-create",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            // The same two-step wizard `c` runs in the branch buffer —
            // pick a base, then name the branch. Ungated: the buffer
            // version refuses outside a branch list, which is right for
            // a chord and wrong for a menu row.
            Some(Effect::OpenPicker {
                source: "magit-branch-pick-base".to_string(),
                args: Vec::new(),
                root: None,
                fill_action: None,
                query: None,
            })
        }),
    });

    // MG.28: `v` — this file at a revision you name.
    //
    // The gap it fills: `magit-file-revision-mode` has existed since
    // MG.11, but the only ways in were `<CR>` on a file inside a
    // revision/diff view and `gj`/`gk` to walk from there. There was no
    // way to say "this file, at that revision" directly.
    //
    // Magit prompts for a revision AND a file. Here only the revision
    // is asked, because `C-c f` already means "the file I am visiting"
    // (MG.23a) — asking for something the menu already knows is the
    // deviation magit's own file-dispatch makes for the same reason.
    // `:magit-find-file <rev> [<path>]` is the explicit form.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-at-revision",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let (_workdir, rel) = active_target(ctx)?;
            let path = rel.to_string_lossy().into_owned();
            // MG.53.c/g: a picker over REVISIONS — branches, tags and
            // recent commits. `magit-find-file`
            // is `<rev> <path>`, so the pick goes in the `{}` rather
            // than on the end — see `picker_sources::picked_line`.
            //
            // The picker's first row is HEAD (it is `git log`), which
            // preserves what the prompt's `HEAD` default gave: "what did
            // this look like before my edits" is still one keystroke,
            // and now it shows the subject.
            Some(Effect::OpenPicker {
                source: crate::picker_sources::REVISION_PICK_SOURCE.to_string(),
                args: vec![format!("magit-find-file {{}} {path}")],
                root: None,
                fill_action: None,
                query: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-at-revision-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let rev = ctx.prompt_value?.trim().to_string();
            let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            let store = ctx.services.get::<BufferStoreHandle>()?;
            let path = store
                .name_for(buffer_id)
                .and_then(|n| path_from_prompt_buffer_name(&n, "*magit:show-at:"))?;
            if rev.is_empty() {
                return None;
            }
            Some(Effect::OpenSyntheticBuffer {
                name: crate::magit_file_revision_mode::blob_buffer_name(
                    &crate::repo_scope::label_of_buffer(&store, buffer_id),
                    &rev,
                    std::path::Path::new(&path),
                ),
                mode_id: crate::magit_file_revision_mode::MagitFileRevisionMode::mode_id()
                    .to_string(),
                content: None,
                cursor: None,
                activate_minor: None,
            })
        }),
    });

    // MG.28: `V` — from a blob buffer, back to the LIVE file.
    //
    // The gap: `gj` / `gk` walk a blob's history, and nothing walked
    // back out. From `*magit:file:<rev>:<path>*` the only way to the
    // working-tree copy was to type `:e <path>` yourself, which means
    // knowing the path you are already looking at.
    //
    // Lands on the SAME LINE, via the atomic open-and-position effect.
    // Line numbers drift between revisions, so this is "roughly where
    // you were" rather than a promise — but landing at the top of a
    // file you were reading the middle of is the worse answer, and the
    // alternative (a diff-based line map) is a different feature.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-visit-live",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            let parsed = ctx
                .services
                .get::<BufferStoreHandle>()?
                .name_for(buffer_id)
                .and_then(|n| crate::magit_file_revision_mode::parse_buffer_name(&n));
            Some(match parsed {
                Some((_git_ref, path)) => {
                    let workdir = crate::repo_scope::action_workdir(ctx);
                    let full = workdir.join(&path);
                    if full.exists() {
                        Effect::OpenBufferAt {
                            path: Some(full),
                            position: ctx.cursor,
                            force: false,
                            content: None,
                            activate_minor: None,
                        }
                    } else {
                        // The file existed at that revision and does
                        // not now. Saying so beats opening an empty
                        // buffer named after a deleted path.
                        Effect::Echo {
                            level: lattice_grammar::EchoLevel::Warn,
                            text: format!(
                                "magit: {} no longer exists in the working tree",
                                path.display()
                            ),
                        }
                    }
                }
                // Not a file-at-revision buffer.
                //
                // This used to be an error, and it was wrong. `V` means
                // "take me to the live file"; run from an ordinary file
                // buffer you are ALREADY there, so the request is
                // satisfied, not refused. Erroring told the user they had
                // done something wrong when they had asked for a state
                // they were already in.
                //
                // `Effect::None` rather than an echo: there is nothing to
                // report. An echo saying "you are already on the live
                // file" would be noise on a key whose whole job is to put
                // you there.
                //
                // Contrast reverse blame, which genuinely cannot run
                // outside a revision buffer — it needs a revision to
                // resolve against, so refusing IS the answer there. The
                // two looked alike and are not: one is missing an input,
                // the other has already reached its destination.
                None => Effect::None,
            })
        }),
    });

    // MG.23f2: reverse blame — "when did each of these lines go away",
    // the one blame variant magit has that we had no answer for.
    //
    // It does NOT go through `active_target`, and that is the whole
    // shape of it: reverse blame needs a *revision* as well as a path,
    // and its output is the file **as it was at that revision**. Run
    // from a working-tree file it would replace what you are looking at
    // with an older version of it, annotated with shas that mean the
    // opposite of the ones next door in a normal blame. So it is
    // reachable only from a buffer that is already showing a revision —
    // a blob buffer — which is magit's own rule ("Only blob buffers can
    // be blamed in reverse") reached from the same reasoning rather
    // than copied.
    //
    // `staged` and a conflict's stages are refused with it: the index is
    // not a commit, so there is no range to walk forward from. Same exclusion `gj`/`gk` make,
    // for the same reason.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-file-blame-reverse",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            let store = ctx.services.get::<BufferStoreHandle>()?;
            // MR.3b: reverse blame re-opens the SAME blob, so it must
            // re-name it in the same repository.
            let label = crate::repo_scope::label_of_buffer(&store, buffer_id);
            let parsed = store
                .name_for(buffer_id)
                .and_then(|n| crate::magit_file_revision_mode::parse_buffer_name(&n))
                .filter(|(git_ref, _)| crate::magit_file_revision_mode::is_commit_ref(git_ref));
            Some(match parsed {
                // MG.26b: the blob buffer this was opened from IS the
                // content reverse blame wants to annotate, so the mode
                // activates on it in place. The direction and revision
                // cannot ride on `ToggleMode` — it carries a mode name
                // and nothing else, which is right, since the grammar
                // crate must not learn what a blame direction is — so
                // they are left as a request keyed by the buffer's
                // name and consumed by `on_activate`.
                Some((git_ref, path)) => {
                    let name =
                        crate::magit_file_revision_mode::blob_buffer_name(&label, &git_ref, &path);
                    if let Some(requests) = ctx
                        .services
                        .get::<crate::magit_blame_mode::BlameRequestsHandle>()
                    {
                        requests.put(
                            name,
                            crate::magit_blame_mode::BlameDirection::Reverse,
                            git_ref.clone(),
                        );
                    }
                    Effect::ToggleMode {
                        mode_name: crate::MagitBlameMode::mode_id().as_str().to_string(),
                    }
                }
                // Naming what is missing and where to get it beats a
                // row that appears to do nothing: the answer is one
                // `<CR>` on a log entry away.
                None => Effect::Echo {
                    level: lattice_grammar::EchoLevel::Error,
                    text: "magit: reverse blame needs a revision — open the file at one first \
                           (<CR> on a log entry, then gj/gk to walk)"
                        .to_string(),
                },
            })
        }),
    });

    // MG.38 / MG.39: every one of these needs arguments a menu cannot
    // guess — a subtree prefix, a mailbox path, a commit range — so each
    // row opens a prompt seeded with what IS knowable, and the finish
    // handler reads the operation back out of the prompt buffer's name.
    // Same wizard shape the clone rows and the branch-create flow use.
    macro_rules! prompted {
        ($open:expr, $prompt:expr, $initial:expr, $finish:expr, $buffer:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $open,
                handler: Arc::new(|_ctx: &ActionContext<'_>| {
                    Some(Effect::OpenPrompt {
                        prompt: $prompt.to_string(),
                        initial: $initial.to_string(),
                        on_submit_action: $finish.to_string(),
                        buffer_name: Some($buffer.to_string()),
                        completion: None,
                    })
                }),
            });
        };
    }

    for op in [
        SubtreeOp::ADD,
        SubtreeOp::MERGE,
        SubtreeOp::PULL,
        SubtreeOp::PUSH,
        SubtreeOp::SPLIT,
    ] {
        contributions.push(ActionHandlerContribution {
            action_name: match op.sub {
                "add" => "action:magit-global-subtree-add",
                "merge" => "action:magit-global-subtree-merge",
                "pull" => "action:magit-global-subtree-pull",
                "push" => "action:magit-global-subtree-push",
                _ => "action:magit-global-subtree-split",
            },
            handler: Arc::new(move |_ctx: &ActionContext<'_>| {
                Some(Effect::OpenPrompt {
                    prompt: format!("{} {}: ", op.what, op.usage()),
                    initial: String::new(),
                    on_submit_action: "action:magit-global-subtree-finish".to_string(),
                    // The operation rides in the prompt buffer's name —
                    // one finish handler for all five, rather than five
                    // near-identical ones.
                    buffer_name: Some(format!("*magit:subtree:{}*", op.sub)),
                    completion: None,
                })
            }),
        });
    }
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-subtree-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let line = ctx.prompt_value?.trim().to_string();
            let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            let sub = ctx
                .services
                .get::<BufferStoreHandle>()?
                .name_for(buffer_id)
                .and_then(|n| path_from_prompt_buffer_name(&n, "*magit:subtree:"))?;
            let op = match sub.as_str() {
                "add" => SubtreeOp::ADD,
                "merge" => SubtreeOp::MERGE,
                "pull" => SubtreeOp::PULL,
                "push" => SubtreeOp::PUSH,
                "split" => SubtreeOp::SPLIT,
                _ => return None,
            };
            if line.is_empty() {
                return None;
            }
            Some(spawn_subtree_op(
                crate::repo_scope::action_workdir(ctx),
                op,
                &line,
            ))
        }),
    });

    prompted!(
        "action:magit-global-am-apply",
        "Apply patches (paths, add -3 for three-way): ",
        "",
        "action:magit-global-am-apply-finish",
        "*magit:am*"
    );
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-am-apply-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let line = ctx.prompt_value?.trim().to_string();
            if line.is_empty() {
                return None;
            }
            let Some(argv) = am_argv(&line, am_wants_three_way(&line)) else {
                return Some(Effect::Echo {
                    level: lattice_grammar::EchoLevel::Error,
                    text: "magit: usage — :magit-am <patch>… [-3]".to_string(),
                });
            };
            Some(spawn_git(
                crate::repo_scope::action_workdir(ctx),
                argv.clone(),
                &am_label(&argv),
            ))
        }),
    });

    prompted!(
        "action:magit-global-format-patch",
        "Create patches for range: ",
        "@{upstream}..HEAD",
        "action:magit-global-format-patch-finish",
        "*magit:format-patch*"
    );
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-format-patch-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let range = ctx.prompt_value?.trim().to_string();
            // Written to the repository root rather than the editor's
            // process directory: a scatter of `.patch` files somewhere
            // unexpected is tedious to undo, and the repo root is the
            // one directory the user can predict from here.
            let root = Some(crate::repo_scope::action_workdir(ctx))
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let Some(argv) = format_patch_argv(&range, (!root.is_empty()).then_some(root.as_str()))
            else {
                return Some(Effect::Echo {
                    level: lattice_grammar::EchoLevel::Error,
                    text: "magit: usage — :magit-format-patch <range>".to_string(),
                });
            };
            Some(spawn_git(
                crate::repo_scope::action_workdir(ctx),
                argv.clone(),
                &format_patch_label(&argv),
            ))
        }),
    });

    macro_rules! am_op {
        ($action_name:expr, $op:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    Some(spawn_remote_op(
                        crate::repo_scope::action_workdir(ctx),
                        $op,
                        &lattice_grammar::Args::None,
                        compose_bus(ctx),
                    ))
                }),
            });
        };
    }
    am_op!("action:magit-global-am-continue", RemoteOp::AM_CONTINUE);
    am_op!("action:magit-global-am-skip", RemoteOp::AM_SKIP);
    am_op!("action:magit-global-am-abort", RemoteOp::AM_ABORT);

    // MG.40: `Y` cherries. The upstream is asked for, seeded with
    // `@{upstream}` — the answer in the overwhelmingly common case, and
    // the one thing about this question that IS knowable from here.
    prompted!(
        "action:magit-global-cherries",
        "Cherries against upstream: ",
        "@{upstream}",
        "action:magit-global-cherries-finish",
        "*magit:cherries*"
    );
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-cherries-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let upstream = ctx.prompt_value?.trim().to_string();
            if upstream.is_empty() {
                return None;
            }
            Some(open_repo_view_from_action_with(
                ctx,
                crate::magit_cherry_mode::CHERRY_VIEW,
                crate::MagitCherryMode::mode_id().as_str(),
                Some(&crate::magit_cherry_mode::cherry_view_rest(
                    &upstream, "HEAD",
                )),
            ))
        }),
    });

    // MG.37: the notes submenu's handlers.
    //
    // Edit and remove need a COMMIT, and this menu has no cursor on one
    // when opened outside a magit buffer — so they answer the same two
    // ways `A` / `_` / `O` (MG.23j) and `M` (MG.34) do: the commit under
    // the cursor when there is one, the commit picker when there is not.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-note-edit",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let at_cursor =
                crate::buffer_state::view_for(ctx).and_then(|v| v.commit_at_cursor(ctx.cursor));
            Some(match at_cursor {
                Some(commit) => open_repo_view_from_action_with(
                    ctx,
                    crate::magit_notes_mode::NOTE_VIEW,
                    crate::MagitNotesMode::mode_id().as_str(),
                    Some(&commit),
                ),
                None => Effect::OpenPicker {
                    source: crate::picker_sources::COMMIT_PICK_SOURCE.to_string(),
                    args: vec!["magit-note-edit".to_string()],
                    root: None,
                    fill_action: None,
                    query: None,
                },
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-note-remove",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let at_cursor =
                crate::buffer_state::view_for(ctx).and_then(|v| v.commit_at_cursor(ctx.cursor));
            Some(match at_cursor {
                // No confirm: a note is not history, removing one loses
                // only the note, and it is one `T` away from being
                // retyped. `prune` DOES ask — it can drop many at once
                // and names none of them.
                Some(commit) => spawn_note_remove(crate::repo_scope::action_workdir(ctx), commit),
                None => Effect::OpenPicker {
                    source: crate::picker_sources::COMMIT_PICK_SOURCE.to_string(),
                    args: vec!["magit-note-remove".to_string()],
                    root: None,
                    fill_action: None,
                    query: None,
                },
            })
        }),
    });

    // Prune asks, because it removes an unbounded number of notes and
    // names none of them — the same bar `x` discard and branch-delete
    // are held to (MG.12). The ask half performs no git call, so
    // answering `n` cannot mutate.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-note-prune",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(crate::confirm::ask(
                "Drop every note whose commit no longer exists?".to_string(),
                "action:magit-global-note-prune-execute",
            ))
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-note-prune-execute",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            Some(spawn_note_prune(crate::repo_scope::action_workdir(ctx)))
        }),
    });

    macro_rules! notes_merge_op {
        ($action_name:expr, $op:expr) => {
            contributions.push(ActionHandlerContribution {
                action_name: $action_name,
                handler: Arc::new(|ctx: &ActionContext<'_>| {
                    Some(spawn_remote_op(
                        crate::repo_scope::action_workdir(ctx),
                        $op,
                        &lattice_grammar::Args::None,
                        compose_bus(ctx),
                    ))
                }),
            });
        };
    }
    notes_merge_op!(
        "action:magit-global-note-merge-commit",
        RemoteOp::NOTES_MERGE_COMMIT
    );
    notes_merge_op!(
        "action:magit-global-note-merge-abort",
        RemoteOp::NOTES_MERGE_ABORT
    );

    picked_from!(
        "action:magit-global-note-merge",
        crate::picker_sources::REF_PICK_SOURCE,
        "magit-note-merge"
    );
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-note-merge-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let spec = ctx.prompt_value?.trim().to_string();
            if spec.is_empty() {
                return None;
            }
            Some(spawn_note_merge(
                crate::repo_scope::action_workdir(ctx),
                &spec,
            ))
        }),
    });

    // MG.36: magit's `C` clone — a two-step wizard, the same shape the
    // branch-create wizard uses. URL first, then where to put it.
    //
    // Two prompts rather than one line with both, because the second
    // has a *derived default*: `git clone` picks the directory name off
    // the URL, and re-typing it is the step everyone skips in a
    // terminal. Asking separately is what makes offering that default
    // possible.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-clone",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(Effect::OpenPrompt {
                prompt: "Clone repository: ".to_string(),
                initial: String::new(),
                on_submit_action: "action:magit-global-clone-dest".to_string(),
                buffer_name: Some("*magit:clone*".to_string()),
                completion: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-clone-dest",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let url = ctx.prompt_value?.trim().to_string();
            if url.is_empty() {
                return None;
            }
            // Absolute, so "where did it go" is answered on screen
            // before the clone runs rather than after it.
            let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            let initial = match default_clone_dest(&url) {
                name if name.is_empty() => String::new(),
                name => cwd.join(name).to_string_lossy().into_owned(),
            };
            Some(Effect::OpenPrompt {
                prompt: "Clone into: ".to_string(),
                initial,
                on_submit_action: "action:magit-global-clone-finish".to_string(),
                // The URL rides in the prompt buffer's name — the same
                // way the branch-create wizard carries its base, and
                // magit's blame / rebase / revision modes carry theirs.
                buffer_name: Some(format!("*magit:clone-from:{url}*")),
                completion: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-clone-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let dest = ctx.prompt_value?.trim().to_string();
            let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            let url = ctx
                .services
                .get::<BufferStoreHandle>()?
                .name_for(buffer_id)
                .and_then(|n| path_from_prompt_buffer_name(&n, "*magit:clone-from:"))?;
            if dest.is_empty() {
                return None;
            }
            Some(spawn_clone(url, dest))
        }),
    });

    // MG.34: magit's `M` "Merged" — which merge brought a commit into
    // HEAD.
    //
    // One action answers from two places, the same dual shape MG.23j
    // gave `A` / `_` / `O`: the commit under the cursor when there is
    // one (this row is reachable from a magit log or revision buffer),
    // and the commit picker when there is not — which is the ordinary
    // case, since magit's own home for this row is *file*-dispatch and a
    // file buffer has no commit under the cursor at all.
    //
    // No chord. `M` is mid-screen and `gM` is go-to-middle-of-line, both
    // vim grammar we owe the user; magit binds this as a transient
    // suffix rather than a key for its own reasons, and following that
    // costs the grammar nothing.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-log-merged",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let at_cursor =
                crate::buffer_state::view_for(ctx).and_then(|v| v.commit_at_cursor(ctx.cursor));
            Some(match at_cursor {
                Some(commit) => open_repo_view_from_action_with(
                    ctx,
                    crate::magit_revision_mode::MERGED_VIEW,
                    "magit-revision-mode",
                    Some(&commit),
                ),
                None => Effect::OpenPicker {
                    source: crate::picker_sources::COMMIT_PICK_SOURCE.to_string(),
                    args: vec!["magit-log-merged".to_string()],
                    root: None,
                    fill_action: None,
                    query: None,
                },
            })
        }),
    });

    // MG.34: magit's `e` "Edit line" — start a rebase that stops on the
    // commit that wrote the line at the cursor, so it can be amended
    // instead of fixed up in a follow-on commit.
    //
    // The cursor line is read here (it is the one thing only this
    // context knows) and the blame is left to the rebase mode, because
    // finding the commit is a `git` call and this handler runs on the
    // actor thread — same split `M` above makes.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-edit-line-commit",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let (_workdir, rel) = active_target(ctx)?;
            Some(open_repo_view_from_action_with(
                ctx,
                "rebase-edit",
                crate::magit_rebase_mode::MagitRebaseMode::mode_id().as_str(),
                // `git blame -L` counts from 1; the cursor from 0.
                Some(&crate::magit_rebase_mode::edit_line_rest(
                    ctx.cursor.line + 1,
                    &rel.to_string_lossy(),
                )),
            ))
        }),
    });

    // Branch-create wizard's second step — fired by the prompt
    // opened after `magit-branch-pick-base`'s accept. `ctx.buffer_id`
    // is the PROMPT buffer (see `Editor::do_prompt_line_submit`'s
    // doc comment); its synthetic name carries the picked base
    // branch, exactly like magit's blame/rebase/revision modes
    // encode their target in the buffer name.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-branch-create-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let name = ctx.prompt_value?.trim().to_string();
            if name.is_empty() {
                return Some(Effect::Echo {
                    level: lattice_grammar::EchoLevel::Error,
                    text: "magit: branch name is empty".to_string(),
                });
            }
            let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            let base = ctx
                .services
                .get::<BufferStoreHandle>()?
                .name_for(buffer_id)
                .and_then(|n| base_branch_from_prompt_buffer_name(&n))?;
            // MR.5: the branch operation belongs to the buffer's repository.
            let workdir = crate::repo_scope::action_workdir(ctx);
            let label = format!("create and check out branch {name} from {base}");
            let echo = format!("magit: creating branch {name}\u{2026}");
            if let Err(refused) = spawn_repo_op(workdir, label, move |repo| {
                lattice_vcs::Branch::create(repo, &name, true, Some(&base))
            }) {
                return Some(refused);
            }
            Some(Effect::Echo {
                level: lattice_grammar::EchoLevel::Info,
                text: echo,
            })
        }),
    });

    // ── MG.32: the rest of magit's branch transient ──────────────
    //
    // Keys follow magit with evil-collection-magit's remaps applied
    // (`(magit-branch "k" "x" magit-branch-delete)`), so a row lands in
    // the slot muscle memory already expects — MG.23's policy #1.
    //
    // `b` — checkout a branch **or revision**, magit's own wording.
    // MG.52: a PICKER, not a prompt.
    //
    // This asked for free text because it accepts anything `git
    // checkout` does — a tag, a remote ref, a raw SHA. But nobody types
    // a branch name they are not sure exists: a typo here is reported
    // by git long after the keystroke that caused it, and the branch
    // the user wanted was on a list the editor could have shown.
    //
    // The `-finish` handler below is kept and still reachable through
    // `:magit-checkout <rev>`, which is the scriptable path.
    //
    // **The REVISION picker, not the branch one.** MG.52 first pointed
    // this at `magit-branch` along with every other branch prompt, and
    // that quietly deleted the row: this is magit's `b`
    // (branch/revision) and the submenu also has `l` (local branch),
    // whose whole difference is that `b` reaches a tag, `origin/main`
    // or a SHA and `l` does not. Listing local branches in both made
    // them the same row and made checking out anything else from the
    // menu unreachable. Nothing errored, because
    // `git checkout <local branch>` is a fine command — which is why
    // `the_branch_revision_row_is_not_the_local_branch_row` asserts the
    // two sources differ rather than checking either row alone.
    //
    // `magit-revision` (MG.53.g) is refs + recent commits, which is
    // exactly "anything git can take" minus the typo.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-checkout-rev",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(Effect::OpenPicker {
                source: crate::picker_sources::REVISION_PICK_SOURCE.to_string(),
                args: vec!["magit-checkout".to_string()],
                root: None,
                fill_action: None,
                query: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-checkout-rev-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let rev = ctx.prompt_value?.trim().to_string();
            if rev.is_empty() {
                return Some(Effect::Echo {
                    level: lattice_grammar::EchoLevel::Error,
                    text: "magit: revision is empty".to_string(),
                });
            }
            // MR.5: the branch operation belongs to the buffer's repository.
            let workdir = crate::repo_scope::action_workdir(ctx);
            let label = format!("check out {}", short_rev(&rev));
            let echo = format!("magit: checking out {rev}\u{2026}");
            if let Err(refused) = spawn_repo_op(workdir, label, move |repo| {
                lattice_vcs::Branch::checkout(repo, &rev)
            }) {
                return Some(refused);
            }
            Some(Effect::Echo {
                level: lattice_grammar::EchoLevel::Info,
                text: echo,
            })
        }),
    });

    // `n` — new branch, NOT checked out. The picker + prompt are `c`'s;
    // only the `checkout` flag differs, so `Branch::create` already
    // covers it and no new vcs surface was needed.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-create-no-checkout",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(Effect::OpenPicker {
                source: crate::picker_sources::BRANCH_CREATE_NO_CHECKOUT_SOURCE.to_string(),
                args: Vec::new(),
                root: None,
                fill_action: None,
                query: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-branch-create-no-checkout-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let name = ctx.prompt_value?.trim().to_string();
            if name.is_empty() {
                return Some(Effect::Echo {
                    level: lattice_grammar::EchoLevel::Error,
                    text: "magit: branch name is empty".to_string(),
                });
            }
            let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            let base = ctx
                .services
                .get::<BufferStoreHandle>()?
                .name_for(buffer_id)
                .and_then(|n| {
                    branch_from_prompt_buffer_name(&n, BRANCH_CREATE_NO_CHECKOUT_PROMPT_PREFIX)
                })?;
            // MR.5: the branch operation belongs to the buffer's repository.
            let workdir = crate::repo_scope::action_workdir(ctx);
            let label = format!("create branch {name} from {base}");
            let echo = format!("magit: creating branch {name}\u{2026}");
            if let Err(refused) = spawn_repo_op(workdir, label, move |repo| {
                lattice_vcs::Branch::create(repo, &name, false, Some(&base))
            }) {
                return Some(refused);
            }
            Some(Effect::Echo {
                level: lattice_grammar::EchoLevel::Info,
                text: echo,
            })
        }),
    });

    // `m` — rename. Not destructive in MG.12's sense: nothing is
    // discarded, and `Branch::rename` uses `-m` (not `-M`), which
    // REFUSES to overwrite an existing name rather than clobbering it.
    // So it acts directly, like checkout and merge, rather than asking.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-rename",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(Effect::OpenPicker {
                source: crate::picker_sources::BRANCH_RENAME_SOURCE.to_string(),
                args: Vec::new(),
                root: None,
                fill_action: None,
                query: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-branch-rename-finish",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            let new_name = ctx.prompt_value?.trim().to_string();
            if new_name.is_empty() {
                return Some(Effect::Echo {
                    level: lattice_grammar::EchoLevel::Error,
                    text: "magit: branch name is empty".to_string(),
                });
            }
            let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
            let old = ctx
                .services
                .get::<BufferStoreHandle>()?
                .name_for(buffer_id)
                .and_then(|n| branch_from_prompt_buffer_name(&n, BRANCH_RENAME_PROMPT_PREFIX))?;
            if old == new_name {
                // The prompt is pre-filled with the current name, so
                // submitting unchanged is the likeliest accident. git
                // would error; saying nothing happened is kinder.
                return Some(Effect::Echo {
                    level: lattice_grammar::EchoLevel::Info,
                    text: format!("magit: {old} unchanged"),
                });
            }
            // MR.5: the branch operation belongs to the buffer's repository.
            let workdir = crate::repo_scope::action_workdir(ctx);
            let label = format!("rename branch {old} to {new_name}");
            let echo = format!("magit: renaming branch {old}\u{2026}");
            if let Err(refused) = spawn_repo_op(workdir, label, move |repo| {
                lattice_vcs::Branch::rename(repo, &old, &new_name)
            }) {
                return Some(refused);
            }
            Some(Effect::Echo {
                level: lattice_grammar::EchoLevel::Info,
                text: echo,
            })
        }),
    });

    // `x` — delete (magit's `k`). Opens the picker; the picker's accept
    // routes through `:magit-branch-delete <name>`, which raises the
    // MG.12 confirm. The git call lives only in the execute half below,
    // so answering `n` cannot reach it.
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-delete",
        handler: Arc::new(|_ctx: &ActionContext<'_>| {
            Some(Effect::OpenPicker {
                source: crate::picker_sources::BRANCH_DELETE_SOURCE.to_string(),
                args: Vec::new(),
                root: None,
                fill_action: None,
                query: None,
            })
        }),
    });
    contributions.push(ActionHandlerContribution {
        action_name: "action:magit-global-branch-delete-execute",
        handler: Arc::new(|ctx: &ActionContext<'_>| {
            // Always carried: this pair is only ever raised by the
            // ex-command, which names its target. There is no cursor to
            // fall back to — the menu opens from anywhere.
            let name = crate::confirm::carried_target(ctx)?;
            // MR.5: the branch operation belongs to the buffer's repository.
            let workdir = crate::repo_scope::action_workdir(ctx);
            let label = format!("delete branch {name}");
            let echo = format!("magit: deleting branch {name}\u{2026}");
            if let Err(refused) = spawn_repo_op(workdir, label, move |repo| {
                lattice_vcs::Branch::delete(repo, &name)
            }) {
                return Some(refused);
            }
            Some(Effect::Echo {
                level: lattice_grammar::EchoLevel::Info,
                text: echo,
            })
        }),
    });

    contributions
}

/// NC.5: run one `lattice_vcs` repository call off the actor thread and
/// report it through [`finish_task`].
///
/// The branch rows used to spawn the call and log a failure with
/// `tracing::error!`, so success was invisible, failure reached only
/// `*messages*`, and — publishing nothing — open magit views stayed
/// stale until `gr`.
///
/// CG.7b: `Err` is the echo for a trigger refused because the same
/// operation is still running ([`spawn_repo_task`]).
fn spawn_repo_op(
    workdir: std::path::PathBuf,
    label: String,
    op: impl FnOnce(&Repository) -> lattice_vcs::Result<()> + Send + 'static,
) -> Result<(), Effect> {
    let identity = label.clone();
    spawn_repo_task(workdir, &identity, label, move |workdir| {
        let repo =
            Repository::discover(workdir).map_err(|e| format!("not a git repository: {e}"))?;
        op(&repo).map(|()| String::new()).map_err(|e| e.to_string())
    })
}

/// Resolve the active buffer's file to `(repo-workdir,
/// repo-relative-path)` — every `C-c f` item's first step. `None`
/// when the active buffer has no backing file (a synthetic magit
/// buffer, `*messages*`, a scratch buffer) or isn't inside a git
/// repository; the item then silently does nothing, which is the
/// right outcome for "stage the file" with no file to stage.
/// MG.23a: the file a `C-c f` item acts on — **the argument if one was
/// supplied, else the visited file**.
///
/// `C-c f` supplies none, so it keeps acting on the buffer you were in
/// when you opened it: no "which file?" prompt, which is the one
/// deliberate deviation from magit (magit prompts, defaulting to the
/// current file). `:magit-other-file-dispatch` supplies one, which is
/// how a stand-alone invocation names a file it is not visiting.
///
/// The argument is repo-relative and the repository is discovered from
/// the working directory — the same resolution every other repo-level
/// magit action uses. An empty argument counts as absent, because a
/// transient argument left at its default renders as an empty string.
///
/// This is also the seam a future universal-prefix would use: it would
/// set the same argument rather than needing a mechanism of its own.
fn active_target(ctx: &ActionContext<'_>) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    match ctx.arg_str(FILE_TARGET_SLOT) {
        Some(rel) => {
            // MR.4: a path given as an ARGUMENT (the picker-routed rows)
            // is relative to the buffer's repository, not the process's
            // — the no-argument branch below already resolved from the
            // file itself, and these two must agree.
            let workdir = crate::repo_scope::action_workdir(ctx);
            (!workdir.as_os_str().is_empty()).then(|| (workdir, std::path::PathBuf::from(rel)))
        }
        None => active_file(ctx),
    }
}

/// Slot of the optional `file` argument in every `C-c f` action's
/// `args_schema`. One constant so the schema and the reader cannot
/// disagree about which slot carries the target.
pub(crate) const FILE_TARGET_SLOT: usize = 0;

fn active_file(ctx: &ActionContext<'_>) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let buffer_id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
    let path = ctx
        .services
        .get::<BufferStoreHandle>()?
        .path_for(buffer_id)?;
    // B3: `gix::discover` requires a directory, and `path` is the file
    // — `workdir_for_file` is the form that knows that.
    crate::workdir::workdir_for_file(&path)
}

/// Parse the base branch name stashed in a branch-create prompt
/// buffer's synthetic name (`*magit:branch-create-from:<base>*`).
/// `None` for any other buffer name — the empty-base case
/// (`*magit:branch-create-from:*`) is also rejected since an empty
/// base is never a valid ref.
fn base_branch_from_prompt_buffer_name(buffer_name: &str) -> Option<String> {
    branch_from_prompt_buffer_name(buffer_name, BRANCH_CREATE_PROMPT_PREFIX)
}

/// The prompt-buffer-name prefixes the branch flows carry their target
/// in. **Constants rather than literals**, because the writer
/// (`picker_sources`) and the reader (the finish handlers) live in
/// different files: a name format load-bearing in two places, spelled
/// twice, is exactly the writer/reader drift that left every magit-stash
/// chord dead until MG.15.
pub(crate) const BRANCH_CREATE_PROMPT_PREFIX: &str = "*magit:branch-create-from:";
pub(crate) const BRANCH_CREATE_NO_CHECKOUT_PROMPT_PREFIX: &str =
    "*magit:branch-create-nocheckout-from:";
pub(crate) const BRANCH_RENAME_PROMPT_PREFIX: &str = "*magit:branch-rename:";

/// MG.32: one parser for every `*magit:…:<branch>*` prompt-buffer name.
///
/// Generalised from `base_branch_from_prompt_buffer_name` rather than
/// copied per flow — three near-identical strip-prefix/strip-suffix
/// parsers is the shape where a fix lands in one and misses the others.
fn branch_from_prompt_buffer_name(buffer_name: &str, prefix: &str) -> Option<String> {
    let s = buffer_name.strip_prefix(prefix)?;
    let s = s.strip_suffix("*")?;
    (!s.is_empty()).then(|| s.to_string())
}

/// Test-only window onto [`branch_from_prompt_buffer_name`] so
/// `picker_sources`' round-trip guard exercises the REAL reader.
///
/// The point of that guard is that the writer and the reader live in
/// different modules; asserting against a re-implementation here would
/// prove only that the copy agrees with itself.
#[cfg(test)]
pub(crate) fn branch_from_prompt_buffer_name_for_test(
    buffer_name: &str,
    prefix: &str,
) -> Option<String> {
    branch_from_prompt_buffer_name(buffer_name, prefix)
}

/// MG.17b: what an argument contributes to the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteArgKind {
    /// A toggle: contributes `arg` when on, nothing when off.
    Flag,
    /// A value: contributes `arg` followed by the typed text (or just
    /// the text when `arg` is empty, for a positional like a remote
    /// name). Contributes nothing when unset.
    Value {
        /// Label shown in the minibuffer while typing.
        prompt: &'static str,
    },
    /// MG.23k: a value that must be **joined** to its argument rather
    /// than passed as a separate token.
    ///
    /// Not a stylistic variant — git rejects the separated form for
    /// some options and accepts it for others. `git log --author x`
    /// works; `git diff -U 3` and `git diff --unified 3` are both
    /// errors, because a long option's value needs `=` and `-U`'s
    /// needs gluing on. So the argument carries its own joiner
    /// (`"--unified="`) and the value is appended to it. Verified
    /// against real git rather than assumed — the separated form was
    /// tried first and rejected.
    ValueJoined {
        /// Label shown in the minibuffer while typing.
        prompt: &'static str,
    },
}

/// MG.17a: one argument on a [`RemoteOp`].
///
/// The single definition, read by four consumers that would otherwise
/// drift apart: the ex-command's `args_schema`, the transient menu's
/// item, the live preview string, and the argv builder. Adding
/// `--prune` to fetch means adding one row here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteFlag {
    /// Schema slot + transient-state key (`"force"`).
    pub name: &'static str,
    /// The git argument it contributes (`"--force"`), or `""` for a
    /// bare positional value.
    pub arg: &'static str,
    /// Key that selects it in the transient (`"-f"`).
    pub key: &'static str,
    /// One-line doc, shown in the menu and in `:describe-command`.
    pub doc: &'static str,
    /// MG.17b: toggle or value.
    pub kind: RemoteArgKind,
}

/// MG.16: one detached git operation, named once.
///
/// The transient item (`C-c g p`) and the ex-command (`:magit-pull`)
/// both resolve to one of these constants and call
/// [`spawn_remote_op`] — the operation is defined in exactly one
/// place, so the two surfaces cannot drift in argv, in echo text, or
/// in how the outcome is reported.
///
/// MG.17a: `flags` extends that to the optional arguments. The order
/// of the slice IS the `args_schema` order, which is what lets a
/// transient toggle and a `--force` on the `:` line resolve to the
/// same `Args::List` slot.
/// MG.41c: where a remote operation sends or takes its refs.
///
/// Magit's push / pull / fetch menus are **one operation with several
/// destinations**, not several operations — which is why a single
/// unlabelled "push" row was the wrong shape. Modelling the
/// destination as data means push gains six rows and one handler
/// rather than six handlers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteTarget {
    /// Whatever git itself resolves with no destination argument:
    /// `branch.<name>.pushRemote`, then `remote.pushDefault`, then
    /// `branch.<name>.remote`. Magit's `p`.
    Configured,
    /// The branch's `@{upstream}`, resolved explicitly. Magit's `u`.
    ///
    /// Distinct from [`Self::Configured`] whenever `pushRemote` and
    /// the upstream differ — the triangular-workflow case the two rows
    /// exist to separate. Git has no single-token spelling for it, so
    /// this is resolved with a `rev-parse` at run time.
    Upstream,
    /// Every configured remote (`--all`). Magit's `a`, fetch only.
    AllRemotes,
    /// Every tag (`--tags`). Magit's `t`, push only.
    AllTags,
    /// A destination the user types — a remote, a branch, a refspec, a
    /// tag. Magit's `e` / `o` / `r` / `T`, which differ only in what
    /// they prompt for.
    Prompted,
}

impl RemoteTarget {
    /// Extra argv this target contributes, appended after the flags.
    ///
    /// `resolved` carries the value a [`Self::Prompted`] target asked
    /// for, or the `remote branch` pair a [`Self::Upstream`] lookup
    /// produced. Returning a `Vec` rather than an `Option<String>` is
    /// what lets `Upstream` expand to two tokens.
    pub fn argv(self, resolved: Option<&str>) -> Vec<String> {
        match self {
            Self::Configured => Vec::new(),
            Self::AllRemotes => vec!["--all".to_string()],
            Self::AllTags => vec!["--tags".to_string()],
            // Both carry a caller-resolved value; an empty one
            // contributes nothing rather than an empty argument git
            // would read as a real (empty) ref.
            Self::Upstream | Self::Prompted => resolved
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| v.split_whitespace().map(str::to_string).collect())
                .unwrap_or_default(),
        }
    }
}

/// MG.41c: resolve `@{upstream}` into the `remote branch` pair a push
/// destination needs.
///
/// `git push` has no `@{upstream}` spelling, so magit computes it and
/// so must this. Returns `None` when the branch has no upstream — the
/// caller reports that rather than pushing somewhere unintended, which
/// is the whole risk this row carries.
pub fn resolve_upstream(workdir: &std::path::Path) -> Option<String> {
    // A query, not an operation: read stdout as a value. NC.3 made
    // `run_remote_op`'s output a report (summary line, then detail),
    // which is the wrong shape to parse.
    let output = std::process::Command::new("git")
        .args([
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(workdir)
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let full = String::from_utf8_lossy(&output.stdout).into_owned();
    // `origin/main` -> `origin main`. A remote name cannot contain `/`,
    // but a BRANCH can (`origin/feature/x`), so split once from the
    // left and keep the remainder whole.
    let (remote, branch) = full.trim().split_once('/')?;
    if remote.is_empty() || branch.is_empty() {
        return None;
    }
    Some(format!("{remote} {branch}"))
}

/// One `git` query's trimmed stdout, or `None` if it failed or said
/// nothing — for reading config, not for running operations.
fn git_value(workdir: &std::path::Path, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(workdir)
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!value.is_empty()).then_some(value)
}

/// Where a plain push (magit's `p`) sends a branch that has **no
/// upstream yet** — `Ok(None)` when it has one, or is detached, and git
/// resolves the destination itself.
///
/// Git's default `push.default=simple` refuses a branch with no upstream,
/// with or without `--set-upstream`, so `C-c g p -u p` on a new branch
/// failed every time. Git's own push-remote order is honoured first
/// (`branch.<name>.pushRemote`, `remote.pushDefault`,
/// `branch.<name>.remote`); with none set, a repository with exactly
/// one remote has only one place to push, so that is it. Several
/// remotes and nothing configured is ambiguous, and that is refused
/// rather than guessed (see `spawn_remote_op_to`) — `e` pushes
/// elsewhere, naming the remote.
pub fn resolve_push_destination(workdir: &std::path::Path) -> Result<Option<String>, String> {
    if resolve_upstream(workdir).is_some() {
        return Ok(None);
    }
    let Some(branch) = git_value(workdir, &["symbolic-ref", "--quiet", "--short", "HEAD"]) else {
        return Ok(None);
    };
    let configured = [
        format!("branch.{branch}.pushRemote"),
        "remote.pushDefault".to_string(),
        format!("branch.{branch}.remote"),
    ]
    .iter()
    .find_map(|key| git_value(workdir, &["config", "--get", key]));
    let remote = match configured {
        Some(remote) => remote,
        None => {
            let remotes: Vec<String> = git_value(workdir, &["remote"])
                .map(|r| r.lines().map(str::to_string).collect())
                .unwrap_or_default();
            match remotes.as_slice() {
                [only] => only.clone(),
                [] => return Err("this repository has no remote to push to".to_string()),
                _ => {
                    return Err(format!(
                        "`{branch}` has no upstream and {} remotes, none configured for \
                         pushing — push elsewhere (`e`) to name one",
                        remotes.len()
                    ));
                }
            }
        }
    };
    // The branch by name, not `HEAD`: the same push (`HEAD` resolves to it)
    // and the same upstream with `-u`, but the report reads
    // "push to origin/feature" rather than "origin/HEAD".
    Ok(Some(format!("{remote} {branch}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteOp {
    /// NC.4: what this does, as an imperative phrase a user reads
    /// ("continue rebase", not "rebase --continue"). The notification
    /// label is built from it — see [`Self::label`] — and must read
    /// correctly before "failed" as well as before a summary.
    pub what: &'static str,
    /// The same, in progress, for the fire-time echo ("continuing
    /// rebase…"). Spelled out rather than derived: appending "ing" to
    /// `what` produced "stage alling" and "cherry-pick --continueing".
    pub doing: &'static str,
    /// Base argv passed to `git`, before flags.
    pub args: &'static [&'static str],
    /// Toggleable flags, in `args_schema` order.
    pub flags: &'static [RemoteFlag],
    /// CG.7: what triggering this op again while a run is in flight does
    /// (`cancellation.md` §9). `Supersede` only where a kill is harmless —
    /// push, fetch, notes prune: their ref updates are atomic and the next
    /// run redoes them. Everything that changes the working tree, the index
    /// or a sequencer's state — pull's merge half, continue/skip/abort,
    /// stage-all, stash — is `RunToCompletion`: a kill partway can leave
    /// `.git/index.lock` or a half-applied change. A field, not a match on
    /// `what`, so a new op cannot forget to say.
    pub retrigger: lattice_mode::RePolicy,
}

impl RemoteOp {
    pub const PULL: Self = Self {
        what: "pull",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "pulling",
        // CC.2: git's own `pull.rebase` / `pull.ff` decide, as they do
        // for `git pull` anywhere. This was `--ff-only`, which overrode
        // them: a diverged pull configured to merge just failed.
        // `--no-commit` is what makes a merge safe to allow — git stops
        // before the merge commit and the commit buffer opens on its
        // message (`magit-concluding-commits.md` §2.2). It is inert for a
        // fast-forward and for a rebase.
        args: &["pull", "--no-commit"],
        flags: &[
            RemoteFlag {
                name: "ff-only",
                arg: "--ff-only",
                key: "-f",
                doc: "Fast-forward only: refuse a pull that would merge",
                kind: RemoteArgKind::Flag,
            },
            RemoteFlag {
                name: "rebase",
                arg: "--rebase",
                key: "-r",
                doc: "Rebase local commits onto the fetched head instead of merging",
                kind: RemoteArgKind::Flag,
            },
            RemoteFlag {
                name: "autostash",
                arg: "--autostash",
                key: "-a",
                doc: "Stash local changes for the pull and reapply them after",
                kind: RemoteArgKind::Flag,
            },
        ],
    };
    pub const PUSH: Self = Self {
        what: "push",
        retrigger: lattice_mode::RePolicy::Supersede,
        doing: "pushing",
        args: &["push"],
        flags: &[
            RemoteFlag {
                name: "force-with-lease",
                // `--force-with-lease`, never bare `--force`: it refuses
                // when the remote moved since you last fetched, which is
                // exactly the case where a bare force silently destroys
                // someone else's commits. Magit defaults to the same.
                arg: "--force-with-lease",
                key: "-f",
                doc: "Force-push, but refuse if the remote moved since your last fetch",
                kind: RemoteArgKind::Flag,
            },
            RemoteFlag {
                name: "set-upstream",
                arg: "--set-upstream",
                key: "-u",
                doc: "Set the pushed branch's upstream to the remote branch",
                kind: RemoteArgKind::Flag,
            },
            // MG.41c: magit offers bare `--force` on `-F`. Lattice
            // deliberately does NOT, and that predates this slice —
            // `force_push_uses_force_with_lease` pins its absence
            // because the difference is whether a colleague's commits
            // survive when the remote moved under you.
            // `--force-with-lease` refuses in exactly that case, so the
            // menu is strictly safer and loses nothing a user cannot
            // still do from a shell. Matching magit key-for-key does
            // not extend to re-adding a footgun someone removed on
            // purpose.
            RemoteFlag {
                name: "no-verify",
                arg: "--no-verify",
                key: "-h",
                doc: "Skip the pre-push hook",
                kind: RemoteArgKind::Flag,
            },
            RemoteFlag {
                name: "dry-run",
                arg: "--dry-run",
                key: "-n",
                doc: "Show what would be pushed without sending anything",
                kind: RemoteArgKind::Flag,
            },
        ],
    };
    pub const FETCH: Self = Self {
        what: "fetch",
        retrigger: lattice_mode::RePolicy::Supersede,
        doing: "fetching",
        args: &["fetch"],
        flags: &[
            RemoteFlag {
                name: "all",
                arg: "--all",
                key: "-a",
                doc: "Fetch from every remote, not just the default",
                kind: RemoteArgKind::Flag,
            },
            RemoteFlag {
                name: "prune",
                arg: "--prune",
                key: "-p",
                doc: "Delete local refs whose remote branch is gone",
                kind: RemoteArgKind::Flag,
            },
            // MG.41c: APPENDED, not inserted. The slice order IS the
            // `args_schema` order, so adding a flag mid-table shifts
            // every later slot and silently re-points existing `:`-line
            // positional args at the wrong toggle.
            RemoteFlag {
                name: "tags",
                arg: "--tags",
                key: "-t",
                doc: "Fetch all tags as well as the branches being fetched",
                kind: RemoteArgKind::Flag,
            },
        ],
    };
    /// MG.34: the way out of a rebase that stopped.
    ///
    /// `magit-edit-line-commit` marks a commit `edit`, which is only
    /// useful if the rebase can be resumed afterwards — and until this
    /// slice the ONLY sequencer control was `C-c C-k` inside a todo
    /// buffer, so a stopped rebase left the repository in a state the
    /// editor could not finish. Shipping the `edit` row without these
    /// would have been shipping a trap.
    ///
    /// `GIT_EDITOR` is forced to `true` by [`run_remote_op`] for the
    /// same reason `run_rebase` does it: `--continue` opens the commit
    /// message in `$EDITOR`, and an editor we cannot drive would hang
    /// the task forever.
    // MG.42-E4: the cherry-pick / revert sequencer controls. Both
    // sequences stop on conflict and need the same three ways out;
    // they are separate consts rather than one shared set because
    // `git cherry-pick --continue` and `git revert --continue` are
    // different commands and each errors during the other's sequence.
    pub const CHERRY_PICK_CONTINUE: Self = Self {
        what: "continue cherry-pick",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "continuing cherry-pick",
        args: &["cherry-pick", "--continue"],
        flags: &[],
    };
    pub const CHERRY_PICK_SKIP: Self = Self {
        what: "skip commit in cherry-pick",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "skipping commit in cherry-pick",
        args: &["cherry-pick", "--skip"],
        flags: &[],
    };
    pub const CHERRY_PICK_ABORT: Self = Self {
        what: "abort cherry-pick",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "aborting cherry-pick",
        args: &["cherry-pick", "--abort"],
        flags: &[],
    };
    pub const REVERT_CONTINUE: Self = Self {
        what: "continue revert",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "continuing revert",
        args: &["revert", "--continue"],
        flags: &[],
    };
    pub const REVERT_SKIP: Self = Self {
        what: "skip commit in revert",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "skipping commit in revert",
        args: &["revert", "--skip"],
        flags: &[],
    };
    pub const REVERT_ABORT: Self = Self {
        what: "abort revert",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "aborting revert",
        args: &["revert", "--abort"],
        flags: &[],
    };
    /// Conclude a merge stopped on a conflict. Equivalent to
    /// committing the prepared merge message once the index is clean;
    /// git refuses it while unmerged paths remain, which is the right
    /// answer and is reported rather than swallowed.
    pub const MERGE_CONTINUE: Self = Self {
        what: "conclude merge",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "concluding merge",
        args: &["merge", "--continue"],
        flags: &[],
    };
    /// Throw the merge away and restore the branch.
    pub const MERGE_ABORT: Self = Self {
        what: "abort merge",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "aborting merge",
        args: &["merge", "--abort"],
        flags: &[],
    };
    pub const REBASE_CONTINUE: Self = Self {
        what: "continue rebase",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "continuing rebase",
        args: &["rebase", "--continue"],
        flags: &[],
    };
    pub const REBASE_SKIP: Self = Self {
        what: "skip commit in rebase",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "skipping commit in rebase",
        args: &["rebase", "--skip"],
        flags: &[],
    };
    /// The abort `C-c C-k` runs, reachable when there is no todo buffer
    /// open — which is the case once the rebase has actually started.
    pub const REBASE_ABORT: Self = Self {
        what: "abort rebase",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "aborting rebase",
        args: &["rebase", "--abort"],
        flags: &[],
    };

    /// MG.37: the notes operations with no argument. `spawn_remote_op`'s
    /// shape — one bounded argv, off-thread, notify — fits them for the
    /// same reason it fits the rebase sequencer.
    pub const NOTES_PRUNE: Self = Self {
        what: "prune notes",
        retrigger: lattice_mode::RePolicy::Supersede,
        doing: "pruning notes",
        args: &["notes", "prune"],
        flags: &[RemoteFlag {
            name: "dry-run",
            arg: "--dry-run",
            key: "-n",
            doc: "Report what would be dropped without dropping it",
            kind: RemoteArgKind::Flag,
        }],
    };
    pub const NOTES_MERGE_COMMIT: Self = Self {
        what: "conclude notes merge",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "concluding notes merge",
        args: &["notes", "merge", "--commit"],
        flags: &[],
    };
    pub const NOTES_MERGE_ABORT: Self = Self {
        what: "abort notes merge",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "aborting notes merge",
        args: &["notes", "merge", "--abort"],
        flags: &[],
    };

    /// MG.39: the way out of a `git am` that stopped.
    ///
    /// `am` stops on a patch that does not apply, exactly as `rebase`
    /// stops on `edit` — and for the same reason as MG.34's sequencer
    /// commands, shipping the apply without these would leave the
    /// repository in a state the editor cannot finish.
    pub const AM_CONTINUE: Self = Self {
        what: "continue applying patches",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "continuing to apply patches",
        args: &["am", "--continue"],
        flags: &[],
    };
    pub const AM_SKIP: Self = Self {
        what: "skip patch",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "skipping patch",
        args: &["am", "--skip"],
        flags: &[],
    };
    pub const AM_ABORT: Self = Self {
        what: "abort applying patches",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "aborting patch application",
        args: &["am", "--abort"],
        flags: &[],
    };

    /// MG.23b: magit's `S` — stage every tracked modification at once.
    ///
    /// `add --update`, matching `magit-stage-modified`: tracked changes
    /// only. Untracked files are deliberately NOT swept in — "stage
    /// everything" quietly adding a file you never told git about is
    /// how build artefacts and secrets get committed. Magit reaches
    /// that behaviour behind a prefix argument, which is exactly the
    /// deferred `<C-u>` work; until then `s` on the Untracked entry in
    /// magit-status is the explicit path.
    pub const STAGE_ALL: Self = Self {
        what: "stage all tracked changes",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "staging all tracked changes",
        args: &["add", "--update"],
        flags: &[],
    };
    /// MG.23b: magit's `U` — unstage everything.
    ///
    /// A bare `git reset`: the index goes back to HEAD and the working
    /// tree is untouched, so nothing is lost and every change is still
    /// there to re-stage. That is why it does not ask, per §12.13's
    /// no-confirm set for index-only work — the blast radius is wider
    /// than one file but it is still fully reversible.
    pub const UNSTAGE_ALL: Self = Self {
        what: "unstage everything",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "unstaging everything",
        args: &["reset", "--quiet"],
        flags: &[],
    };
    /// MG.41d: magit's `x` — stash everything but leave the index
    /// staged, so a partially-staged commit can be tried in isolation.
    pub const STASH_KEEP_INDEX: Self = Self {
        what: "stash, keeping the index",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "stashing, keeping the index",
        args: &["stash", "push", "--keep-index"],
        flags: &[],
    };
    /// MG.41d: magit's `i` — stash only what is staged.
    pub const STASH_STAGED: Self = Self {
        what: "stash staged changes",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "stashing staged changes",
        args: &["stash", "push", "--staged"],
        flags: &[],
    };
    pub const STASH: Self = Self {
        what: "stash changes",
        retrigger: lattice_mode::RePolicy::RunToCompletion,
        doing: "stashing changes",
        args: &["stash", "push"],
        flags: &[
            RemoteFlag {
                name: "include-untracked",
                arg: "--include-untracked",
                key: "-u",
                doc: "Stash untracked files too, not just tracked changes",
                kind: RemoteArgKind::Flag,
            },
            // MG.17b: the first real `Argument` — a stash message. This is
            // the reason to have arguments at all: an unlabelled stash is
            // findable only by position, and positions renumber.
            RemoteFlag {
                name: "message",
                arg: "-m",
                key: "-m",
                doc: "Label the stash so you can recognise it later",
                kind: RemoteArgKind::Value {
                    prompt: "Stash message",
                },
            },
        ],
    };

    /// Resolve the full argv for this run: the base plus every flag the
    /// caller enabled. `args` is positional by `flags` order — see
    /// [`RemoteOp::flags`].
    pub fn argv(&self, args: &lattice_grammar::Args) -> Vec<String> {
        let mut argv: Vec<String> = self.args.iter().map(|s| (*s).to_string()).collect();
        for (i, flag) in self.flags.iter().enumerate() {
            let slot = args.as_list().and_then(|l| l.get(i));
            match flag.kind {
                RemoteArgKind::Flag => {
                    if matches!(slot, Some(lattice_grammar::ArgValue::Bool(true))) {
                        argv.push(flag.arg.to_string());
                    }
                }
                // An unset value contributes nothing at all — not an
                // empty string, which git would read as a real (empty)
                // argument.
                RemoteArgKind::Value { .. } => {
                    if let Some(lattice_grammar::ArgValue::String(v)) = slot
                        && !v.is_empty()
                    {
                        if !flag.arg.is_empty() {
                            argv.push(flag.arg.to_string());
                        }
                        argv.push(v.clone());
                    }
                }
                RemoteArgKind::ValueJoined { .. } => {
                    if let Some(lattice_grammar::ArgValue::String(v)) = slot
                        && !v.is_empty()
                    {
                        argv.push(format!("{}{v}", flag.arg));
                    }
                }
            }
        }
        // MG.41c: `--rebase` wins over `--ff-only` rather than joining it
        // — git rejects the pair outright, so both toggled would make the
        // pull fail every time instead of doing the obvious thing.
        // Rebasing already avoids the merge commit `-f` refuses.
        if self.rebase_selected(args) {
            argv.retain(|a| a != "--ff-only");
        }
        argv
    }

    /// CC.2: can this op leave git stopped short of a commit it would
    /// have asked a message for? Then its spawner asks for the commit
    /// buffer once it has run (`conclude::compose_if_pending`).
    pub(crate) fn stops_for_a_message(self) -> bool {
        self == Self::PULL
    }

    /// CC.3: is this a `--continue` that commits when git is waiting on a
    /// commit? Then [`run_then_compose`] opens the commit buffer instead.
    /// `am --continue` is not: it commits the patch's own message.
    pub(crate) fn continues_to_a_commit(self) -> bool {
        [
            Self::MERGE_CONTINUE,
            Self::REBASE_CONTINUE,
            Self::CHERRY_PICK_CONTINUE,
            Self::REVERT_CONTINUE,
        ]
        .contains(&self)
    }

    /// NC.4: the notification label for one run, naming what the
    /// resolved argv acts on.
    ///
    /// Built from the argv rather than the transient state, so it
    /// describes what actually ran — including a destination resolved
    /// at run time. A force-push, a dry run and a push of tags each
    /// read differently from a plain push; before this they all read
    /// "push".
    pub fn label(&self, argv: &[String]) -> String {
        let has = |flag: &str| argv.iter().any(|a| a == flag);
        // Subcommand words (`stash push`) are not destinations.
        let words = self.args.iter().take_while(|a| !a.starts_with('-')).count();
        let mut rest: Vec<&str> = Vec::new();
        let mut message = None;
        let mut tail = argv.iter().skip(words);
        while let Some(a) = tail.next() {
            if a == "-m" {
                message = tail.next().map(String::as_str);
            } else if !a.starts_with('-') {
                rest.push(a);
            }
        }
        // `origin main` is how an upstream resolves; `origin/main` is
        // how people say it.
        let dest = match rest.as_slice() {
            [remote, branch] if !remote.contains(['/', ':']) && !branch.contains(':') => {
                format!("{remote}/{branch}")
            }
            other => other.join(" "),
        };
        let mut label = match self.args.first().copied() {
            Some("push") => {
                let verb = if has("--force-with-lease") {
                    "force-push"
                } else {
                    "push"
                };
                let mut s = if has("--tags") {
                    format!("{verb} tags")
                } else {
                    verb.to_string()
                };
                if !dest.is_empty() {
                    s.push_str(&format!(" to {dest}"));
                }
                s
            }
            Some("fetch") if has("--all") => "fetch all remotes".to_string(),
            Some("fetch") | Some("pull") if !dest.is_empty() => format!("{} {dest}", self.what),
            Some("pull") if has("--rebase") => "pull and rebase".to_string(),
            _ => self.what.to_string(),
        };
        if let Some(message) = message.filter(|m| !m.is_empty()) {
            label.push_str(&format!(" \u{201c}{message}\u{201d}"));
        }
        if has("--dry-run") {
            label.push_str(" (dry run)");
        }
        label
    }

    /// Is the `--rebase` toggle on? Looked up by NAME rather than by
    /// slot index so it stays correct if the flag table is reordered.
    fn rebase_selected(&self, args: &lattice_grammar::Args) -> bool {
        self.flags
            .iter()
            .position(|f| f.name == "rebase")
            .and_then(|i| args.as_list().and_then(|l| l.get(i)))
            .is_some_and(|v| matches!(v, lattice_grammar::ArgValue::Bool(true)))
    }

    /// The command line this run would execute, for the transient's
    /// live preview. Renders what `argv` will actually pass, so the
    /// preview cannot claim one thing and the run do another.
    pub fn preview(&self, value_of: &dyn Fn(&str) -> Option<String>) -> String {
        let mut out = String::from("git");
        for a in self.args {
            out.push(' ');
            out.push_str(a);
        }
        for flag in self.flags {
            let Some(v) = value_of(flag.name) else {
                continue;
            };
            match flag.kind {
                RemoteArgKind::Flag => {
                    if v == "true" {
                        out.push(' ');
                        out.push_str(flag.arg);
                    }
                }
                RemoteArgKind::Value { .. } => {
                    if !v.is_empty() {
                        if !flag.arg.is_empty() {
                            out.push(' ');
                            out.push_str(flag.arg);
                        }
                        // Quoted: a stash message has spaces, and an
                        // unquoted preview would read as several args.
                        out.push_str(&format!(" {v:?}"));
                    }
                }
                RemoteArgKind::ValueJoined { .. } => {
                    if !v.is_empty() {
                        out.push(' ');
                        out.push_str(flag.arg);
                        out.push_str(&v);
                    }
                }
            }
        }
        out
    }

    /// `args_schema` for this operation's ex-command — one optional
    /// bool per flag, in slice order.
    pub fn arg_specs(&self) -> Vec<lattice_grammar::ArgSpec> {
        self.flags
            .iter()
            .map(|f| {
                let kind = match f.kind {
                    RemoteArgKind::Flag => lattice_grammar::ArgKind::Bool,
                    RemoteArgKind::Value { .. } | RemoteArgKind::ValueJoined { .. } => {
                        lattice_grammar::ArgKind::String
                    }
                };
                lattice_grammar::ArgSpec::optional(f.name, kind, f.doc)
            })
            .collect()
    }
}

/// MG.23c1: a repo-level operation whose single argument the user
/// types.
///
/// The shape is the branch-create wizard's, generalised: the menu row
/// (or chord) returns [`Effect::OpenPrompt`], and the `-finish` action
/// named as its submit target does the work with `ctx.prompt_value`.
/// Two actions per operation, no transient state, and the ex-command
/// form skips the prompt entirely by taking the value as an argument —
/// which is what makes these scriptable rather than menu-only.
/// MG.42-E3: the first value of a two-input operation, waiting for the
/// second prompt to be answered.
///
/// A single slot is sufficient and cannot mis-pair. The second prompt
/// is only ever opened BY the first's finish handler, so a read is
/// always preceded by the matching write; and the second finish
/// `take()`s, so a value is consumed once. A cancelled second prompt
/// leaves a stale value, which the next chain's first step overwrites
/// before anything reads it.
static PENDING_FIRST_INPUT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// MG.43d: the cherry-move rows carry their resolved commit across
/// the branch prompt through the same slot `two_input_op!` uses.
pub(crate) fn stash_pending_commit(value: String) {
    stash_first_input(value);
}

/// `prompt_for`, for the half of a cherry-move row that lives in
/// `magit_core_mode`.
pub(crate) fn prompt_for_pub(prompt: &str, finish_action: &str) -> Effect {
    prompt_for(prompt, finish_action)
}

fn stash_first_input(value: String) {
    if let Ok(mut slot) = PENDING_FIRST_INPUT.lock() {
        *slot = Some(value);
    }
}

fn take_first_input() -> Option<String> {
    PENDING_FIRST_INPUT.lock().ok().and_then(|mut s| s.take())
}

fn prompt_for(prompt: &str, finish_action: &str) -> Effect {
    prompt_seeded(prompt, finish_action, String::new())
}

/// [`prompt_for`] with the input pre-filled — for a value that has an
/// obvious default the user will usually accept and occasionally edit,
/// which is what magit does for `init`'s directory.
fn prompt_seeded(prompt: &str, finish_action: &str, initial: String) -> Effect {
    Effect::OpenPrompt {
        prompt: prompt.to_string(),
        initial,
        on_submit_action: finish_action.to_string(),
        buffer_name: None,
        completion: None,
    }
}

/// Run a one-shot git command off the actor thread, echoing what was
/// asked for and logging what happened.
///
/// The dynamic-argv peer of [`spawn_remote_op`], whose `RemoteOp` argv
/// is static. Same discipline: the echo returns synchronously and the
/// real outcome lands in `*messages*` via `tracing`, because there is
/// no synchronous path back from a detached task.
/// MG.41g: the event bus, captured at install so a spawned task can
/// report completion without a handle threaded through every caller.
///
/// A `OnceLock` rather than a parameter deliberately. `spawn_git` has
/// no `ActionContext` to thread anything through, which is precisely
/// why the previous `Option<NotificationStoreHandle>` parameter was
/// forgotten in five of ten spawners. Set once, at install.
static EVENT_BUS: std::sync::OnceLock<std::sync::Arc<lattice_runtime::EventBus>> =
    std::sync::OnceLock::new();

pub(crate) fn set_event_bus(bus: std::sync::Arc<lattice_runtime::EventBus>) {
    let _ = EVENT_BUS.set(bus);
}

/// CG.7: the foreground-cancel service, captured at install for the same
/// reason as [`EVENT_BUS`] — a spawner has no context to look it up
/// through, and a parameter is the thing a spawner forgets. `None` in a
/// harness that never installed one: work then runs as before, unkeyed.
static FOREGROUND_CANCEL: std::sync::OnceLock<lattice_mode::ForegroundCancelHandle> =
    std::sync::OnceLock::new();

pub(crate) fn set_foreground_cancel(cancel: lattice_mode::ForegroundCancelHandle) {
    let _ = FOREGROUND_CANCEL.set(cancel);
}

/// CG.7: begin a keyed run of a git operation (`cancellation.md` §9).
///
/// `Ok(None)` with no service installed — the run proceeds unkeyed, as
/// every git operation did before. `Err` is the refusal the caller
/// echoes: the same operation with the same arguments is already running
/// (it carries on), or one that is unsafe to kill is.
pub(crate) fn begin_task(
    key: lattice_mode::TaskKey,
) -> Result<Option<lattice_mode::TaskTicket>, lattice_mode::AlreadyRunning> {
    match FOREGROUND_CANCEL.get() {
        Some(cancel) => cancel.begin(key).map(Some),
        None => Ok(None),
    }
}

/// What a refused trigger says: the operation, and the repository it is
/// running in.
pub(crate) fn already_running(what: &str, workdir: &std::path::Path) -> Effect {
    let place = task_scope(workdir).unwrap_or_else(|| "this repository".to_string());
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        text: format!("magit: {what} is already running in {place}"),
    }
}

/// CG.7b: one git writer per repository at a time, in the order they
/// were triggered.
///
/// git allows one writer to a repository's index at once: a second
/// `git add` while the first holds `.git/index.lock` fails with "Unable to
/// create '.git/index.lock': File exists". Pressing `s` on one file and
/// then another raced exactly so. Every mutation that writes the index,
/// the working tree or a sequencer's state takes a turn here, so different
/// operations on one repository run one after another (decided with
/// Dhruva, 2026-10-20).
///
/// **First come, first served.** A turn is reserved when the operation is
/// triggered — synchronously, on the actor — and waited for on the
/// blocking pool. Without that, two queued writers race for the lock and
/// `s` then `u` on one file could unstage before it stages. A reservation
/// dropped unused (its task died before its turn) is skipped, so the
/// queue cannot stall behind it.
pub(crate) struct RepoTurn {
    gate: RepoGate,
    number: u64,
    used: bool,
}

/// A held turn: the repository is this operation's until it drops.
pub(crate) struct RepoWriter {
    gate: RepoGate,
}

type RepoGate = std::sync::Arc<(std::sync::Mutex<GateState>, std::sync::Condvar)>;

#[derive(Default)]
struct GateState {
    next: u64,
    serving: u64,
    abandoned: std::collections::BTreeSet<u64>,
}

impl GateState {
    /// Move to the next turn, past any that were given up.
    fn advance(&mut self) {
        self.serving += 1;
        while self.abandoned.remove(&self.serving) {
            self.serving += 1;
        }
    }
}

fn lock_gate(gate: &RepoGate) -> std::sync::MutexGuard<'_, GateState> {
    match gate.0.lock() {
        Ok(state) => state,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl RepoTurn {
    /// Take the next turn on `workdir`'s repository. Cheap and
    /// non-blocking: call it where the operation is triggered, so turns
    /// follow trigger order.
    pub(crate) fn reserve(workdir: &std::path::Path) -> Self {
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock};
        static GATES: OnceLock<Mutex<HashMap<std::path::PathBuf, RepoGate>>> = OnceLock::new();
        let repo = std::fs::canonicalize(workdir).unwrap_or_else(|_| workdir.to_path_buf());
        let gate = {
            let mut gates = match GATES.get_or_init(Default::default).lock() {
                Ok(gates) => gates,
                Err(poisoned) => poisoned.into_inner(),
            };
            gates.entry(repo).or_default().clone()
        };
        let number = {
            let mut state = lock_gate(&gate);
            let number = state.next;
            state.next += 1;
            number
        };
        Self {
            gate,
            number,
            used: false,
        }
    }

    /// Wait for this turn. Blocks — call it on the blocking pool.
    pub(crate) fn wait(mut self) -> RepoWriter {
        self.used = true;
        let gate = self.gate.clone();
        let mut state = lock_gate(&gate);
        while state.serving != self.number {
            state = match gate.1.wait(state) {
                Ok(state) => state,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
        drop(state);
        RepoWriter { gate }
    }
}

impl Drop for RepoTurn {
    fn drop(&mut self) {
        if self.used {
            return;
        }
        let mut state = lock_gate(&self.gate);
        if state.serving == self.number {
            state.advance();
            drop(state);
            self.gate.1.notify_all();
        } else {
            state.abandoned.insert(self.number);
        }
    }
}

impl Drop for RepoWriter {
    fn drop(&mut self) {
        lock_gate(&self.gate).advance();
        self.gate.1.notify_all();
    }
}

/// CG.7b: a mutation of one repository that has been let through — keyed
/// (the same one is not already running) and holding its turn
/// ([`RepoTurn`]). For the call sites that drive their own spawn and
/// refresh: [`begin`](Self::begin) where the operation is triggered,
/// [`run`](Self::run) on the blocking pool. [`spawn_repo_task`] is the
/// whole shape for the ones that do not.
pub(crate) struct RepoMutation {
    ticket: Option<lattice_mode::TaskTicket>,
    turn: RepoTurn,
}

impl RepoMutation {
    /// Key the operation and take its turn. `identity` is what makes two
    /// triggers the same operation; `label` names it in the refusal.
    ///
    /// # Errors
    ///
    /// The echo saying the same operation is still running.
    pub(crate) fn begin(
        workdir: &std::path::Path,
        identity: &str,
        label: &str,
    ) -> Result<Self, Effect> {
        let key = lattice_mode::TaskKey::run_to_completion(
            "magit:repo",
            format!("{} {identity}", workdir.display()),
        );
        let ticket = begin_task(key).map_err(|_| already_running(label, workdir))?;
        Ok(Self {
            ticket,
            turn: RepoTurn::reserve(workdir),
        })
    }

    /// Wait for this operation's turn, then do it. Blocks — call it on the
    /// blocking pool. The operation stays "running" (a repeat is refused)
    /// until `work` returns.
    pub(crate) fn run<R>(self, work: impl FnOnce() -> R) -> R {
        let Self { ticket, turn } = self;
        let writer = turn.wait();
        let result = work();
        drop(writer);
        drop(ticket);
        result
    }
}

/// CG.7b: start one git mutation of `workdir`'s repository — keyed, and
/// one writer at a time (`cancellation.md` §9.2).
///
/// `identity` is what makes two triggers the same operation: the git
/// command, or the label naming the operation and its target. The same
/// operation still running refuses the trigger — `Err` is the echo that
/// says so. A different one waits its turn ([`RepoTurn`]) and runs.
/// Every one of these is `RunToCompletion`: a kill partway through a
/// stage, a stash or a rebase step is what leaves `.git/index.lock`
/// behind.
pub(crate) fn spawn_repo_task<R>(
    workdir: std::path::PathBuf,
    identity: &str,
    label: String,
    work: impl FnOnce(&std::path::Path) -> R + Send + 'static,
) -> Result<(), Effect>
where
    R: Into<TaskResult> + Send + 'static,
{
    spawn_repo_task_then(workdir, identity, label, work, |_| {})
}

/// [`spawn_repo_task`], then `then` with how it ended, after the report.
/// A compose buffer's confirm settles its form there: the buffer closes
/// once git took the message, and stays open with it when git refused.
pub(crate) fn spawn_repo_task_then<R>(
    workdir: std::path::PathBuf,
    identity: &str,
    label: String,
    work: impl FnOnce(&std::path::Path) -> R + Send + 'static,
    then: impl FnOnce(&TaskResult) + Send + 'static,
) -> Result<(), Effect>
where
    R: Into<TaskResult> + Send + 'static,
{
    let mutation = RepoMutation::begin(&workdir, identity, &label)?;
    let scope_dir = workdir.clone();
    tokio::task::spawn(async move {
        let result = tokio::task::spawn_blocking(move || mutation.run(|| work(&workdir).into()))
            .await
            .unwrap_or_else(|e| TaskResult::Failed(e.to_string()));
        finish_task(&scope_dir, &label, result.clone());
        then(&result);
    });
    Ok(())
}

/// The form outcome of a compose buffer's git task. A stop (a conflict, a
/// rebase pausing on `edit`) still consumed the message, so the buffer
/// closes as it does on success; only a failure keeps it, with the text
/// the user can fix and submit again.
pub(crate) fn form_outcome(result: &TaskResult) -> lattice_grammar::FormOutcome {
    match result {
        TaskResult::Done(_) | TaskResult::Stopped(_) => lattice_grammar::FormOutcome::Done,
        TaskResult::Failed(_) => lattice_grammar::FormOutcome::Kept,
    }
}

/// `effect`, and the form keeps its text: a compose buffer's confirm that
/// refused before starting anything.
pub(crate) fn form_kept(effect: Effect) -> Effect {
    Effect::Many(vec![
        effect,
        Effect::Form(lattice_grammar::FormOutcome::Kept),
    ])
}

/// The confirm of a compose buffer: run `work` as a repository task and
/// report `Pending`, settling the form on `ctx`'s buffer when git answers.
/// A refused start (the same task still running) keeps the form, and so
/// does a missing settle bus: a form that could never settle would refuse
/// every later submit, so nothing starts.
pub(crate) fn submit_compose<R>(
    ctx: &lattice_mode::ActionContext<'_>,
    workdir: std::path::PathBuf,
    label: String,
    work: impl FnOnce(&std::path::Path) -> R + Send + 'static,
) -> Effect
where
    R: Into<TaskResult> + Send + 'static,
{
    use lattice_grammar::FormOutcome;
    let buffer = lattice_core::BufferId(ctx.buffer_id.0 as u32);
    let Some(bus) = ctx.services.get::<lattice_mode::FormSettleBus>() else {
        tracing::warn!("magit: no form settle bus is installed; nothing was submitted");
        return form_kept(Effect::Echo {
            level: lattice_grammar::EchoLevel::Error,
            text: format!("magit: cannot {label} here (no form settle bus)"),
        });
    };
    let identity = label.clone();
    let started = spawn_repo_task_then(workdir, &identity, label, work, move |result| {
        lattice_mode::form_mode::settle(Some(&bus), buffer, form_outcome(result));
    });
    match started {
        Ok(()) => Effect::Form(FormOutcome::Pending),
        Err(refused) => form_kept(refused),
    }
}

/// The bus `finish_task` publishes on, for modes that need to LISTEN
/// to it. `None` in a harness that never installed one.
pub(crate) fn event_bus() -> Option<std::sync::Arc<lattice_runtime::EventBus>> {
    EVENT_BUS.get().cloned()
}

/// Does this event mean a magit view is now stale?
///
/// Only magit's own work does. An LSP request or a compilation
/// finishing is also a `BackgroundTaskFinished`, and neither says
/// anything about the repository — refreshing on those would run
/// `git status` every time a build ended.
///
/// Deliberately keyed on the event's `source` rather than its `label`:
/// labels are human sentences that change with wording, and every
/// magit spawner already stamps the same source.
pub(crate) fn invalidates_a_magit_view(event: &lattice_protocol::event::Event) -> bool {
    matches!(
        event,
        lattice_protocol::event::Event::BackgroundTaskFinished { source, .. }
            if source == "magit"
    )
}

/// NC.2: how a magit operation ended.
///
/// Three outcomes, not `Result`'s two: a conflicted merge or a rebase
/// paused on `edit` has not failed and is not done, and saying either
/// sends the user the wrong way. `From<Result<..>>` recognises those
/// from git's own output (`git_report::stopped_reason`), so every
/// producer gets it without deciding anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskResult {
    Done(String),
    /// The line to show, then git's output.
    Stopped(String),
    Failed(String),
}

impl From<Result<String, String>> for TaskResult {
    fn from(result: Result<String, String>) -> Self {
        if let Some(reason) = crate::git_report::stopped_reason(&result) {
            let detail = match result {
                Ok(out) | Err(out) => out,
            };
            return TaskResult::Stopped(format!("{reason}\n{detail}"));
        }
        match result {
            Ok(out) => TaskResult::Done(out),
            Err(err) => TaskResult::Failed(err),
        }
    }
}

/// NC.2: the name a notification shows for `workdir`'s repository.
///
/// The basename, until a second repository with the same basename
/// reports in this session — from then on both are qualified with their
/// parent (`work/api`, `oss/api`). Two notifications that differ only
/// in a repository nobody can tell apart are the ambiguity this field
/// exists to remove. Learnt from what has reported, because a task has
/// no handle on the set of open repositories, and the first report
/// from each checkout is the moment that set grows.
pub(crate) fn task_scope(workdir: &std::path::Path) -> Option<String> {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashMap<String, HashSet<std::path::PathBuf>>>> = OnceLock::new();

    if workdir.as_os_str().is_empty() {
        return None;
    }
    let base = crate::workdir::repo_label(workdir);
    let shared = SEEN
        .get_or_init(Default::default)
        .lock()
        .map(|mut seen| {
            let dirs = seen.entry(base.clone()).or_default();
            dirs.insert(workdir.to_path_buf());
            dirs.len() > 1
        })
        .unwrap_or(false);
    Some(if shared {
        crate::workdir::qualified_repo_label(workdir)
    } else {
        base
    })
}

/// MG.41g: report a finished background operation — log **and**
/// publish, in one call.
///
/// The two are deliberately not separable: a spawner that logged but
/// did not publish is exactly the silent-completion bug this replaces,
/// and making them one call means the failure mode requires actively
/// skipping the helper rather than merely forgetting an argument.
///
/// NC.2: `workdir` is required for the same reason — the repository
/// is what tells two notifications apart, and an optional argument is
/// one a spawner forgets.
///
/// magit never mentions notifications. The notification layer is one
/// subscriber on `BackgroundTaskFinished`; LSP, compilation, or a
/// plugin get the same treatment by publishing the same event.
pub(crate) fn finish_task(workdir: &std::path::Path, label: &str, result: impl Into<TaskResult>) {
    use lattice_protocol::event::{Event, TaskOutcome};
    let outcome = match result.into() {
        TaskResult::Done(out) => {
            // `debug!`, not `info!`: the notification tees itself to
            // `*messages*`, and two lines saying the same thing is the
            // flooding the diagnostic-logging rule warns about.
            tracing::debug!(target: "lattice_magit", "magit: {label} succeeded: {out}");
            TaskOutcome::Succeeded {
                summary: first_line(&out),
            }
        }
        TaskResult::Stopped(why) => {
            // `warn!`-worthy, but the notification tees at Warn
            // already; the full output belongs in the debug record.
            tracing::debug!(target: "lattice_magit", "magit: {label} stopped: {why}");
            TaskOutcome::Stopped {
                message: first_line(&why),
            }
        }
        TaskResult::Failed(err) => {
            // `error!` keeps git's FULL stderr; the published message
            // is the truncated one-liner a notification can show.
            tracing::error!(target: "lattice_magit", "magit: {label} failed: {err}");
            TaskOutcome::Failed {
                message: first_line(&err),
            }
        }
    };
    if let Some(bus) = EVENT_BUS.get() {
        bus.publish(Event::BackgroundTaskFinished {
            source: "magit".to_string(),
            scope: task_scope(workdir),
            label: label.to_string(),
            outcome,
        });
    }
}

/// Git output is often many lines; a notification shows one.
fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().trim().to_string()
}

/// MG.42-E2: one step of a composite operation.
pub struct GitStep {
    /// Names this step in a failure report — "fixup commit", not the
    /// whole argv, which is too long for a notification.
    pub name: &'static str,
    pub argv: Vec<String>,
}

/// MG.42-E2: run several git invocations in order as ONE operation.
///
/// Two properties, both load-bearing:
///
/// 1. **Aborts on the first failure.** Several magit operations are
///    compositions where a half-done result is worse than none — a
///    snapshot whose `stash apply` never ran is silently just a stash,
///    and the user's working tree is empty when they expected it
///    restored. Continuing past a failed step manufactures exactly
///    that.
/// 2. **Reports once.** One logical operation produces one
///    `BackgroundTaskFinished`, naming the step that failed rather
///    than the whole sequence. Per-step reporting would turn a
///    two-command operation into two notifications, which is how a
///    notification surface becomes noise.
pub fn spawn_git_sequence(
    workdir: std::path::PathBuf,
    label: impl Into<String>,
    steps: Vec<GitStep>,
) -> Effect {
    let label = label.into();
    let shown = steps
        .first()
        .map(|s| format!("git {}", s.argv.join(" ")))
        .unwrap_or_else(|| label.clone());
    let identity = std::iter::once(label.clone())
        .chain(steps.iter().map(|s| s.argv.join(" ")))
        .collect::<Vec<_>>()
        .join("; ");
    if let Err(refused) = spawn_repo_task(workdir, &identity, label, move |workdir| {
        let mut last = String::new();
        for step in steps {
            match run_remote_op(workdir, &step.argv) {
                Ok(out) => last = out,
                // The step name, not the argv: a notification is one
                // line and "fixup commit failed" localises the
                // problem better than a truncated command.
                Err(e) => return Err(format!("{}: {e}", step.name)),
            }
        }
        Ok(last)
    }) {
        return refused;
    }
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        text: format!("magit: {shown}"),
    }
}

/// MG.43c: run a one-commit interactive rebase off the actor thread.
///
/// `message` is `Some` only for `reword`, where it is what git's
/// reword step writes — see `run_rebase_with_message`.
pub fn spawn_rebase_verb(workdir: std::path::PathBuf, verb: &'static str, commit: &str) -> Effect {
    spawn_rebase_verb_with(workdir, verb, commit, None)
}

/// NC.4: what a one-commit rebase does, naming the commit.
pub(crate) fn rebase_verb_label(verb: &str, commit: &str) -> String {
    let commit = short_rev(commit);
    match verb {
        "edit" => format!("rebase to edit {commit}"),
        "drop" => format!("drop {commit} from history"),
        "reword" => format!("reword {commit}"),
        other => format!("{other} {commit} in a rebase"),
    }
}

pub fn spawn_rebase_verb_with(
    workdir: std::path::PathBuf,
    verb: &'static str,
    commit: &str,
    message: Option<String>,
) -> Effect {
    let label = rebase_verb_label(verb, commit);
    let commit = commit.to_string();
    let shown = format!("git rebase ({verb} {commit})");
    let identity = label.clone();
    if let Err(refused) = spawn_repo_task(workdir, &identity, label, move |workdir| {
        let result =
            crate::magit_rebase_mode::rebase_one_commit(workdir, &commit, verb, message.as_deref())
                .map(|()| String::new());
        // NC.4: an `edit` that worked has STOPPED, by design — the user
        // is meant to amend and continue. "Done" would say otherwise.
        match result {
            Ok(_) if verb == "edit" => {
                TaskResult::Stopped("amend, then continue the rebase".to_string())
            }
            other => other.into(),
        }
    }) {
        return refused;
    }
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        text: format!("magit: {shown}"),
    }
}

/// MG.43d: run a multi-step operation whose LATER steps depend on
/// state only discoverable part-way through.
///
/// `spawn_git_sequence` takes its steps up front, which cannot express
/// "create the branch only if it is missing" or "compare-and-swap the
/// ref only if the commit was at the tip". Computing those on the
/// actor thread would be git I/O on a keystroke, so the whole
/// operation runs inside one `spawn_blocking` and reports once,
/// exactly like a sequence does.
pub fn spawn_computed<F>(workdir: std::path::PathBuf, label: String, shown: String, f: F) -> Effect
where
    F: FnOnce(&std::path::Path) -> Result<(), String> + Send + 'static,
{
    let identity = label.clone();
    if let Err(refused) = spawn_repo_task(workdir, &identity, label, move |workdir| {
        f(workdir).map(|()| String::new())
    }) {
        return refused;
    }
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        text: format!("magit: {shown}"),
    }
}

pub fn spawn_git(workdir: std::path::PathBuf, argv: Vec<String>, what: &str) -> Effect {
    let shown = format!("git {}", argv.join(" "));
    let identity = argv.join(" ");
    // MG.41g: was log-only, so every `spawn_git` caller finished
    // invisibly; `spawn_repo_task` reports through `finish_task`.
    if let Err(refused) = spawn_repo_task(workdir, &identity, what.to_string(), move |workdir| {
        run_remote_op(workdir, &argv)
    }) {
        return refused;
    }
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        text: format!("magit: {shown}"),
    }
}

// ── MG.39: `w` am / `W` format-patch ────────────────────────────────

/// `git format-patch <range>` — magit's `W` "Create patches".
///
/// Pure. `-o` defaults to the repository root rather than being left to
/// git's cwd: the editor's process directory is not necessarily where
/// the user thinks they are, and a scatter of `.patch` files in an
/// unexpected directory is tedious to undo.
pub(crate) fn format_patch_argv(range: &str, output_dir: Option<&str>) -> Option<Vec<String>> {
    let range = range.trim();
    if range.is_empty() {
        return None;
    }
    let mut argv = vec!["format-patch".to_string()];
    if let Some(dir) = output_dir {
        argv.push("-o".to_string());
        argv.push(dir.to_string());
    }
    argv.push(range.to_string());
    Some(argv)
}

/// `git am <mbox>…` — magit's `w` "Apply patches".
///
/// `--3way` is NOT default. It is magit's `-3` flag, and it changes what
/// happens on a conflict: git falls back to a three-way merge and leaves
/// conflict markers rather than refusing. That is a better outcome only
/// when you expected the patch not to apply cleanly, so it is opt-in —
/// the same judgement `--force-with-lease`-not-`--force` makes on push.
pub(crate) fn am_argv(files: &str, three_way: bool) -> Option<Vec<String>> {
    let files: Vec<&str> = files
        .split_whitespace()
        .filter(|f| !f.starts_with("--"))
        .collect();
    if files.is_empty() {
        return None;
    }
    let mut argv = vec!["am".to_string()];
    if three_way {
        argv.push("--3way".to_string());
    }
    argv.extend(files.iter().map(|f| f.to_string()));
    Some(argv)
}

/// Does the line ask for a three-way apply? Accepts magit's short flag
/// and git's long one, anywhere in the line.
pub(crate) fn am_wants_three_way(line: &str) -> bool {
    line.split_whitespace().any(|w| w == "--3way" || w == "-3")
}

// ── MG.38: `git subtree` ────────────────────────────────────────────

/// One `git subtree` operation.
///
/// Peer of [`CommitOp`] / [`RemoteOp`]: the argv template plus what the
/// operation needs from the user, so the menu row, the ex-command and
/// the prompt all read one definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubtreeOp {
    /// Verb for the echo and the notification.
    pub what: &'static str,
    /// The `git subtree` subcommand.
    pub sub: &'static str,
    /// Ex-command name, without the `:`.
    pub ex_command: &'static str,
    /// Does it take a `<repository>` as well as a `<ref>`? `merge` and
    /// `split` do not; `add` / `pull` / `push` do.
    pub takes_repo: bool,
    /// Does it take a `<ref>` at all? `split` does not.
    pub takes_ref: bool,
}

impl SubtreeOp {
    pub const ADD: Self = Self {
        what: "subtree add",
        sub: "add",
        ex_command: "magit-subtree-add",
        takes_repo: true,
        takes_ref: true,
    };
    pub const MERGE: Self = Self {
        what: "subtree merge",
        sub: "merge",
        ex_command: "magit-subtree-merge",
        takes_repo: false,
        takes_ref: true,
    };
    pub const PULL: Self = Self {
        what: "subtree pull",
        sub: "pull",
        ex_command: "magit-subtree-pull",
        takes_repo: true,
        takes_ref: true,
    };
    pub const PUSH: Self = Self {
        what: "subtree push",
        sub: "push",
        ex_command: "magit-subtree-push",
        takes_repo: true,
        takes_ref: true,
    };
    pub const SPLIT: Self = Self {
        what: "subtree split",
        sub: "split",
        ex_command: "magit-subtree-split",
        takes_repo: false,
        takes_ref: false,
    };

    /// What the prompt asks for, in the order the operation reads them.
    pub fn usage(&self) -> &'static str {
        match (self.takes_repo, self.takes_ref) {
            (true, true) => "<prefix> <repository> <ref>",
            (false, true) => "<prefix> <ref>",
            _ => "<prefix>",
        }
    }
}

/// Build the argv for `op` from one whitespace-separated line.
///
/// Pure, so the flag shape is pinned without running a subtree — and
/// `--prefix=` in particular, which is the one argument every subtree
/// operation requires and the one git errors on last, after doing work.
///
/// `--squash` is accepted as a trailing word on `add` and `pull`, which
/// is where magit offers it. Returns `None` when the line does not carry
/// what the operation needs, so the caller can print `op.usage()`
/// instead of letting git fail with its own less specific message.
pub(crate) fn subtree_argv(op: SubtreeOp, line: &str) -> Option<Vec<String>> {
    let mut words: Vec<&str> = line.split_whitespace().collect();
    let squash = matches!(words.last(), Some(&"--squash") | Some(&"squash"))
        && matches!(op.sub, "add" | "pull");
    if squash {
        words.pop();
    }
    let wanted = 1 + usize::from(op.takes_repo) + usize::from(op.takes_ref);
    if words.len() != wanted {
        return None;
    }
    let mut argv = vec![
        "subtree".to_string(),
        op.sub.to_string(),
        format!("--prefix={}", words[0]),
    ];
    if squash {
        argv.push("--squash".to_string());
    }
    argv.extend(words[1..].iter().map(|w| w.to_string()));
    Some(argv)
}

/// Run a subtree operation off the actor thread, reporting completion.
///
/// A notification rather than `spawn_git`'s fire-time echo: every
/// subtree operation rewrites history or touches a remote, so "did it
/// work" is the question, and an echo written before it starts cannot
/// answer it.
pub fn spawn_subtree_op(workdir: std::path::PathBuf, op: SubtreeOp, line: &str) -> Effect {
    let Some(argv) = subtree_argv(op, line) else {
        return Effect::Echo {
            level: lattice_grammar::EchoLevel::Error,
            text: format!("magit: usage — :{} {}", op.ex_command, op.usage()),
        };
    };
    let what = op.what;
    // NC.4: name the subtree — `--prefix=<dir>` is always argv[2].
    let prefix = argv
        .get(2)
        .and_then(|a| a.strip_prefix("--prefix="))
        .unwrap_or_default();
    let label = format!("{} subtree {prefix}", op.sub);
    let identity = argv.join(" ");
    // MG.41g: publish (through `spawn_repo_task`) rather than hold a
    // notification handle.
    if let Err(refused) = spawn_repo_task(workdir, &identity, label, move |workdir| {
        run_remote_op(workdir, &argv)
    }) {
        return refused;
    }
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        text: format!("magit: {what}…"),
    }
}

// ── MG.37: the notes operations that are not a buffer ───────────────

/// `git notes merge <ref> [--strategy=<s>]`, parsed from one line.
///
/// Pure, so the flag shape is pinned without running a merge — the same
/// reason `clone_argv` / `tag_argv` / `log_merged_argv` are.
///
/// The strategy is optional and trailing (`<ref> ours`). An unrecognised
/// second word is an ERROR rather than a ref with a typo'd strategy
/// silently merged manually — `NoteMergeStrategy::parse` refuses, and
/// this returns `None` so the caller can say so.
pub(crate) fn note_merge_argv(spec: &str) -> Option<Vec<String>> {
    let spec = spec.trim();
    let (git_ref, strategy) = match spec.split_once(char::is_whitespace) {
        Some((r, s)) => (r, lattice_vcs::NoteMergeStrategy::parse(s)?),
        None => (spec, lattice_vcs::NoteMergeStrategy::Manual),
    };
    if git_ref.is_empty() {
        return None;
    }
    Some(vec![
        "notes".to_string(),
        "merge".to_string(),
        format!("--strategy={}", strategy.as_str()),
        git_ref.to_string(),
    ])
}

/// Remove one commit's note, off the actor thread.
pub(crate) fn spawn_note_remove(workdir: std::path::PathBuf, commit: String) -> Effect {
    spawn_git(
        workdir,
        vec![
            "notes".to_string(),
            "remove".to_string(),
            "--ignore-missing".to_string(),
            commit.clone(),
        ],
        &format!("remove the note on {}", short_rev(&commit)),
    )
}

/// Prune unreachable notes, reporting the outcome.
///
/// A notification rather than `spawn_git`'s echo: prune's whole result
/// is *what it removed*, and an echo written at fire time cannot carry
/// it.
pub(crate) fn spawn_note_prune(workdir: std::path::PathBuf) -> Effect {
    spawn_remote_op(
        workdir,
        RemoteOp::NOTES_PRUNE,
        &lattice_grammar::Args::None,
        None,
    )
}

/// Merge a notes ref into the current one.
pub(crate) fn spawn_note_merge(workdir: std::path::PathBuf, spec: &str) -> Effect {
    let label = format!(
        "merge notes from {}",
        spec.split_whitespace().next().unwrap_or(spec)
    );
    let Some(argv) = note_merge_argv(spec) else {
        return Effect::Echo {
            level: lattice_grammar::EchoLevel::Error,
            text: "magit: usage — <notes-ref> [manual|ours|theirs|union|cat_sort_uniq]".to_string(),
        };
    };
    let identity = argv.join(" ");
    if let Err(refused) = spawn_repo_task(workdir, &identity, label, move |workdir| {
        run_remote_op(workdir, &argv)
    }) {
        return refused;
    }
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        text: format!("magit: merging notes from {spec}…"),
    }
}

// ── MG.36: `C` clone ────────────────────────────────────────────────

/// The argv for cloning `url` into `dest`.
///
/// Pure, so the flags are pinned without running a clone — the same
/// shape `tag_argv` / `merge_argv` / `log_merged_argv` have.
///
/// `--` before the operands: a URL or a destination beginning with `-`
/// would otherwise be read as an option. That is not hypothetical for
/// the destination, which the user types.
pub(crate) fn clone_argv(url: &str, dest: &str) -> Vec<String> {
    vec![
        "clone".to_string(),
        "--".to_string(),
        url.to_string(),
        dest.to_string(),
    ]
}

/// The directory name `git clone <url>` would pick on its own.
///
/// Both URL shapes have to work, because both are what people paste:
/// `https://host/owner/repo.git` splits on `/`, and
/// `git@host:owner/repo.git` puts the interesting part after a `:`.
/// Trailing slashes are common in copied URLs and `.git` is usual on
/// the SSH form; neither belongs in a directory name.
///
/// Empty when nothing usable is left — the caller then asks rather than
/// pre-filling a prompt with a name it invented.
pub(crate) fn default_clone_dest(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    let last = trimmed.rsplit(['/', ':']).next().unwrap_or_default().trim();
    last.strip_suffix(".git").unwrap_or(last).to_string()
}

/// Clone `url` into `dest`, off the actor thread.
///
/// Not [`spawn_git`], which runs in `magit_workdir()` — that would put
/// the clone *inside* the repository you are already in, which is
/// almost never what anyone means, and is silent when it happens.
/// `dest` is resolved against the process's own directory instead, and
/// the prompt pre-fills it absolute so the answer to "where did it go"
/// is on screen before the clone starts.
///
/// **The notification says what the clone does NOT do.** Magit shows the
/// new repository's status buffer afterwards; that is not reachable here
/// (`magit_workdir` is process-wide, and there is no `:cd`), so the
/// magit buffers keep pointing at the repository the editor was launched
/// in. Saying so once, at the moment it matters, is the difference
/// between a documented limit and a user concluding the clone failed.
pub fn spawn_clone(url: String, dest: String) -> Effect {
    let argv = clone_argv(&url, &dest);
    let label = format!("clone into {dest}");
    let scope_dir = std::path::PathBuf::from(&dest);
    // CG.7b: keyed (a second clone into the same place is refused), but no
    // `RepoWriter` — it writes a repository that does not exist yet.
    let key = lattice_mode::TaskKey::run_to_completion("magit:clone", dest.clone())
        .with_inputs(argv.join(" "));
    let ticket = match begin_task(key) {
        Ok(ticket) => ticket,
        Err(_) => return already_running(&label, &scope_dir),
    };
    tokio::task::spawn(async move {
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let result = tokio::task::spawn_blocking(move || run_remote_op(&cwd, &argv))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        // MG.41g: publish rather than post.
        finish_task(&scope_dir, &label, result);
        drop(ticket);
    });
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        text: format!("magit: cloning into {dest}…"),
    }
}

/// MG.23c1: append `pattern` to the repository's `.gitignore`.
///
/// Not a git command — git has no "add to gitignore" subcommand, so
/// this is a file append, done on `spawn_blocking` like every other
/// blocking call in this crate.
///
/// **Skips a pattern already present**, comparing whole trimmed lines.
/// Ignoring the same path twice is harmless to git but grows the file
/// and makes it harder to read, and the user pressing `i` twice on the
/// same build artefact is an ordinary mistake rather than an intent to
/// duplicate.
pub fn spawn_gitignore(workdir: std::path::PathBuf, pattern: String) -> Effect {
    let shown = pattern.clone();
    let label = format!("ignore {pattern}");
    let identity = label.clone();
    // MG.41g: was log-only; `spawn_repo_task` reports it.
    if let Err(refused) = spawn_repo_task(workdir, &identity, label, move |workdir| {
        // MR.4: `.gitignore` is written in the repository the buffer
        // belongs to. This discovered from `"."` — a cwd site the
        // `magit_workdir()` sweep did not catch, because it spelled
        // the discovery out rather than calling the helper.
        if workdir.as_os_str().is_empty() {
            return Err("not a git repository".to_string());
        }
        let path = workdir.join(".gitignore");
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let Some(out) = gitignore_append(&existing, &pattern) else {
            return Ok("it was already ignored".to_string());
        };
        std::fs::write(&path, out).map_err(|e| e.to_string())?;
        Ok(String::new())
    }) {
        return refused;
    }
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        text: format!("magit: ignoring {shown}"),
    }
}

/// MG.23d: the argv for each file operation.
///
/// Pure and shared, for the reason the MG.23c builders are — the flags
/// are what matters and a test must not have to run git in the
/// repository it lives in.
///
/// `untrack` is `rm --cached`: the file **stays on disk** and only
/// leaves the index, which is why it does not ask. `delete` is a plain
/// `rm` with no `-f`, so git itself refuses to remove a file with
/// uncommitted changes — the confirm is the second line of defence, not
/// the only one.
pub(crate) fn untrack_argv(path: &str) -> Vec<String> {
    vec![
        "rm".into(),
        "--cached".into(),
        "--".into(),
        path.to_string(),
    ]
}

pub(crate) fn delete_argv(path: &str) -> Vec<String> {
    vec!["rm".into(), "--".into(), path.to_string()]
}

pub(crate) fn rename_argv(from: &str, to: &str) -> Vec<String> {
    vec!["mv".into(), "--".into(), from.to_string(), to.to_string()]
}

/// MG.23d2: `git checkout <rev> -- <path>` — the file as it was at
/// `rev`, written over the working-tree copy.
///
/// `--` is load-bearing rather than decorative: without it a path that
/// happens to match a ref name is ambiguous, and git resolves the
/// ambiguity by checking out the *branch*.
pub(crate) fn checkout_file_argv(rev: &str, path: &str) -> Vec<String> {
    vec![
        "checkout".into(),
        rev.to_string(),
        "--".into(),
        path.to_string(),
    ]
}

/// The path a rename prompt is carrying, from its buffer name.
///
/// The prompt buffer is the active one by the time the user submits, so
/// `active_target` would resolve *it* rather than the file being
/// renamed. The name is the carrier — the same trick the branch-create
/// wizard uses for its base branch.
pub(crate) fn rename_source_from_prompt_buffer_name(buffer_name: &str) -> Option<String> {
    path_from_prompt_buffer_name(buffer_name, "*magit:rename:")
}

/// MG.23d2: the same carrier, for the checkout prompt.
pub(crate) fn checkout_target_from_prompt_buffer_name(buffer_name: &str) -> Option<String> {
    path_from_prompt_buffer_name(buffer_name, "*magit:checkout:")
}

/// MG.21g: the bad end of a bisect, carried from the first prompt to
/// the second. Same carrier as rename/checkout — by submit time the
/// prompt buffer is the active one, so nothing else still knows it.
pub(crate) const BISECT_START_PREFIX: &str = "*magit:bisect-start:";

pub(crate) fn bisect_start_buffer_name(bad: &str) -> String {
    format!("{BISECT_START_PREFIX}{bad}*")
}

pub(crate) fn bad_from_bisect_start_buffer_name(buffer_name: &str) -> Option<String> {
    path_from_prompt_buffer_name(buffer_name, BISECT_START_PREFIX)
}

/// Run a bisect operation off the actor thread, then refresh every
/// live magit view.
///
/// A bisect mark moves HEAD, so nothing that reads HEAD is still
/// accurate — the status buffer, an open log, an open diff. There is no
/// synchronous path back from the detached task (§4.6), so the log is
/// the report and the refresh is what the user sees.
fn spawn_bisect(
    ctx: &ActionContext<'_>,
    what: &'static str,
    op: impl FnOnce(&lattice_vcs::Repository) -> lattice_vcs::Result<Option<lattice_vcs::BisectStep>>
    + Send
    + 'static,
) {
    let Some(views) = ctx.services.get::<crate::buffer_state::MagitViewsHandle>() else {
        return;
    };
    let workdir = crate::repo_scope::action_workdir(ctx);
    // CG.7b: keyed and one writer at a time, as `spawn_repo_task` — inline
    // because the views refresh after the report. A refused mark is logged
    // (this handler has no echo to return); the mark in flight carries on.
    let key = lattice_mode::TaskKey::run_to_completion(
        "magit:repo",
        format!("{} bisect {what}", workdir.display()),
    );
    let ticket = match begin_task(key) {
        Ok(ticket) => ticket,
        Err(refused) => {
            tracing::info!(target: "lattice_magit", "magit: {refused}");
            return;
        }
    };
    let turn = RepoTurn::reserve(&workdir);
    tokio::task::spawn(async move {
        let wd = workdir.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let _writer = turn.wait();
            match lattice_vcs::Repository::discover(&wd) {
                Ok(repo) => op(&repo),
                Err(e) => Err(lattice_vcs::VcsError::Bisect(format!(
                    "no repository at {}: {e}",
                    wd.display()
                ))),
            }
        })
        .await;
        drop(ticket);
        // MG.41g: bisect marks check out a different commit — a
        // completion the user very much wants to see. NC.6: git's own
        // report says which, or that the search is over.
        let label = bisect_label(what);
        let result = match outcome {
            Ok(Ok(step)) => Ok(step.map(|s| bisect_summary(&s)).unwrap_or_default()),
            Ok(Err(e)) => Err(e.to_string()),
            Err(e) => Err(format!("panicked: {e}")),
        };
        finish_task(&workdir, &label, result);
        for view in views.all() {
            let _ = view.refresh();
        }
    });
}

/// NC.4: what each bisect step does, as a user says it.
fn bisect_label(what: &str) -> String {
    match what {
        "start" => "start bisecting".to_string(),
        "reset" => "end the bisect".to_string(),
        mark => format!("mark the bisect commit {mark}"),
    }
}

/// NC.6: what a bisect step did, in one line.
///
/// The culprit is the message a bisect exists to produce, so it leads;
/// an in-progress step names the commit to test next and how far is
/// left, the same numbers `git bisect` prints.
fn bisect_summary(step: &lattice_vcs::BisectStep) -> String {
    use lattice_vcs::BisectStep;
    match step {
        BisectStep::Found { commit, subject } => {
            format!("first bad commit is {} {subject}", short_rev(commit))
        }
        BisectStep::Testing {
            commit,
            subject,
            revisions_left,
            steps,
        } => {
            let mut s = format!("now testing {} {subject}", short_rev(commit));
            if let Some(left) = revisions_left {
                s.push_str(&format!(", {left} left"));
            }
            if let Some(steps) = steps {
                s.push_str(&format!(" (about {steps} more)"));
            }
            s
        }
        BisectStep::Other(line) => line.clone(),
    }
}

fn path_from_prompt_buffer_name(buffer_name: &str, prefix: &str) -> Option<String> {
    let s = buffer_name.strip_prefix(prefix)?;
    let s = s.strip_suffix('*')?;
    (!s.is_empty()).then(|| s.to_string())
}

/// MG.23c: the argv each prompt-backed operation runs.
///
/// Pure, and separate from [`spawn_git`], for two reasons. The flags
/// are the part worth testing — `--no-edit` on merge is what stops git
/// opening an `$EDITOR` that never appears — and a test that reached
/// them through the spawning path would run **real git against the
/// repository the tests live in**. It would also be the only copy: the
/// action handler and the ex-command both build their argv here rather
/// than each inline.
pub(crate) fn tag_argv(name: &str) -> Vec<String> {
    vec!["tag".into(), name.to_string()]
}

pub(crate) fn init_argv(dir: &str) -> Vec<String> {
    vec!["init".into(), dir.to_string()]
}

/// `--no-edit`: git would otherwise open `$EDITOR` for the merge
/// message, and inside lattice that is a wait on a prompt that never
/// appears — a hang `Command::output()` cannot recover from.
/// NC.4: the label for each merge flavour, naming the branch. The
/// flavours leave the repository in different states, so they must not
/// read alike.
pub(crate) fn merge_label(kind: &str, branch: &str) -> String {
    match kind {
        "no-commit" => format!("merge {branch} without committing"),
        "squash" => format!("squash {branch} into the index"),
        _ => format!("merge {branch}"),
    }
}

/// NC.4: `am`'s label, from its argv — the patches it was given.
pub(crate) fn am_label(argv: &[String]) -> String {
    let files: Vec<&str> = argv
        .iter()
        .skip(1)
        .map(String::as_str)
        .filter(|a| !a.starts_with('-'))
        .collect();
    match files.as_slice() {
        [one] => format!("apply patch {one}"),
        many => format!("apply {} patches", many.len()),
    }
}

/// NC.4: `format-patch`'s label, from its argv — the range written.
pub(crate) fn format_patch_label(argv: &[String]) -> String {
    let range = argv.last().map(String::as_str).unwrap_or_default();
    format!("write patches for {range}")
}

pub(crate) fn merge_argv(branch: &str) -> Vec<String> {
    vec!["merge".into(), "--no-edit".into(), branch.to_string()]
}

/// MG.41e: magit's `n` — merge but stop before committing, so the
/// result can be inspected or amended first.
///
/// No `--no-edit`: nothing is committed, so git never opens an editor
/// and the hang that flag exists to avoid cannot happen here.
pub(crate) fn merge_no_commit_argv(branch: &str) -> Vec<String> {
    vec!["merge".into(), "--no-commit".into(), branch.to_string()]
}

/// MG.41e: magit's `s` — take the branch's changes as ONE staged
/// change with no merge commit and no second parent.
pub(crate) fn merge_squash_argv(branch: &str) -> Vec<String> {
    vec!["merge".into(), "--squash".into(), branch.to_string()]
}

/// MG.42-E3: magit's reset `f` — restore ONE path from a commit.
///
/// `checkout <commit> -- <path>`, not `reset`: this replaces the file's
/// content in both index and working tree, which is what "reset a file
/// to that commit" means. A `reset` would move index entries only and
/// leave the file on disk untouched — the same words, a different
/// outcome.
pub(crate) fn reset_file_argv(commit: &str, path: &str) -> Vec<String> {
    vec![
        "checkout".into(),
        commit.to_string(),
        "--".into(),
        path.to_string(),
    ]
}

/// MG.43e: magit's tag `r` — an ANNOTATED release tag.
///
/// `-a` (with `-m`) is what separates this from the plain `t` row: a
/// release tag carries a tagger, a date and a message, and is a real
/// object rather than a pointer. Dropping `-a` would silently produce
/// a lightweight tag that most release tooling ignores.
pub(crate) fn tag_release_argv(name: &str, message: &str) -> Vec<String> {
    vec![
        "tag".into(),
        "-a".into(),
        name.to_string(),
        "-m".into(),
        message.to_string(),
    ]
}

/// MG.43e: magit's tag `p` — drop local tags that are gone from the
/// remote.
///
/// `--prune-tags` implies nothing on its own: it needs `--prune` AND a
/// remote, or git prunes nothing and reports success. Both are
/// therefore explicit here rather than left to config.
pub(crate) fn tag_prune_argv(remote: &str) -> Vec<String> {
    vec![
        "fetch".into(),
        "--prune".into(),
        "--prune-tags".into(),
        remote.to_string(),
    ]
}

/// MG.43e: magit's merge `i` — merge the CURRENT branch into another,
/// then delete the current one.
///
/// The mirror of `a` absorb, which merges another branch into this one
/// and deletes that one. The direction is the whole difference, and
/// getting it backwards deletes the wrong branch — so the steps are
/// spelled out rather than shared with absorb's builder.
///
/// Deletes with `-d`, never `-D`, for absorb's reason: git refuses
/// `-d` on a branch that is not fully merged, so a failed merge leaves
/// the branch intact.
pub(crate) fn merge_into_steps(current: &str, target: &str) -> Vec<GitStep> {
    vec![
        GitStep {
            name: "checkout the target branch",
            argv: vec!["checkout".into(), target.to_string()],
        },
        GitStep {
            name: "merge",
            argv: merge_argv(current),
        },
        GitStep {
            name: "delete the merged branch",
            argv: vec!["branch".into(), "-d".into(), current.to_string()],
        },
    ]
}

/// The branch `HEAD` is on, for operations that act on "this branch".
pub(crate) fn current_branch(workdir: &std::path::Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(workdir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let branch = String::from_utf8(out.stdout).ok()?.trim().to_string();
    // Detached HEAD reports `HEAD`, which is not a branch anyone can
    // merge or delete — the caller must decline rather than act on it.
    (!branch.is_empty() && branch != "HEAD").then_some(branch)
}

/// MG.43b: magit's rebase `p` / `u` / `e` — rebase onto a ref.
///
/// **The target is a single revision, not a `remote branch` pair.**
/// `RemoteTarget::Upstream` expands `@{upstream}` to two tokens
/// because `git push` wants `<remote> <branch>`; `git rebase` wants
/// one revision, and would read a second token as the *upstream*
/// argument — silently rebasing a different range. Git resolves
/// `@{upstream}` and `@{push}` natively as revisions, so these rows
/// pass them through untouched rather than reusing that resolution.
pub(crate) fn rebase_onto_argv(target: &str) -> Vec<String> {
    vec!["rebase".into(), target.to_string()]
}

/// MG.43b: magit's rebase `s` — rebase a SUBSET of commits elsewhere.
///
/// `--onto <newbase> <upstream>` replays the commits after `upstream`
/// onto `newbase`. Both arguments are required and the order is not
/// interchangeable: swapping them replays the wrong range onto the
/// wrong base, and git will happily do it.
pub(crate) fn rebase_subset_argv(newbase: &str, upstream: &str) -> Vec<String> {
    vec![
        "rebase".into(),
        "--onto".into(),
        newbase.to_string(),
        upstream.to_string(),
    ]
}

/// MG.43b: magit's rebase `f` — replay, folding in `fixup!` /
/// `squash!` markers.
///
/// `-i` is required even though nothing is edited interactively:
/// `--autosquash` only applies to the generated todo list, which is an
/// interactive-rebase concept. `run_remote_op`'s
/// `GIT_SEQUENCE_EDITOR=true` accepts that list unchanged, which IS
/// autosquash — git has already ordered the lines.
pub(crate) fn rebase_autosquash_argv(upstream: &str) -> Vec<String> {
    vec![
        "rebase".into(),
        "-i".into(),
        "--autosquash".into(),
        upstream.to_string(),
    ]
}

/// MG.42-E3: magit's stash `b` — start a branch from a stash.
///
/// `git stash branch` checks out a new branch at the commit the stash
/// was made from, applies the stash, and drops it on success. Useful
/// exactly when a stash no longer applies to the current HEAD.
pub(crate) fn stash_branch_argv(branch: &str, stash: &str) -> Vec<String> {
    vec![
        "stash".into(),
        "branch".into(),
        branch.to_string(),
        stash.to_string(),
    ]
}

/// MG.42-E2: magit's `Z` / `I` / `W` snapshots — stash, then put it
/// straight back.
///
/// The point is a restore point that costs nothing: the stack gets an
/// entry, the working tree is untouched. `apply`, never `pop` — a pop
/// would remove the very entry the snapshot exists to create.
pub(crate) fn stash_snapshot_steps(extra: &[&str]) -> Vec<GitStep> {
    let mut push: Vec<String> = vec!["stash".into(), "push".into()];
    push.extend(extra.iter().map(|s| (*s).to_string()));
    vec![
        GitStep {
            name: "stash",
            argv: push,
        },
        GitStep {
            name: "restore working tree",
            argv: vec!["stash".into(), "apply".into()],
        },
    ]
}

/// MG.42-E2: magit's `F` / `S` — record a `fixup!` / `squash!` commit
/// and immediately fold it in.
///
/// The rebase base is `<commit>~1`: the fixup has to be replayed
/// alongside the commit it targets, so the rebase must start one
/// before it. `--autostash` because the user is very often
/// mid-edit — without it an instant fixup fails on a dirty tree,
/// which is precisely when people reach for it.
pub(crate) fn instant_squash_steps(kind: &'static str, commit: &str) -> Vec<GitStep> {
    vec![
        GitStep {
            name: "record the marker commit",
            argv: vec![
                "commit".into(),
                "--no-edit".into(),
                format!("--{kind}"),
                commit.to_string(),
            ],
        },
        GitStep {
            name: "autosquash",
            argv: vec![
                "rebase".into(),
                "-i".into(),
                "--autosquash".into(),
                "--autostash".into(),
                format!("{commit}~1"),
            ],
        },
    ]
}

/// MG.42-E2: magit's `a` absorb — merge a branch, then delete it.
///
/// `-d`, never `-D`: git refuses to delete a branch that is not fully
/// merged, so if the merge did not actually take, the branch survives.
/// A forced delete here would destroy the branch precisely in the case
/// where the merge failed.
pub(crate) fn merge_absorb_steps(branch: &str) -> Vec<GitStep> {
    vec![
        GitStep {
            name: "merge",
            argv: merge_argv(branch),
        },
        GitStep {
            name: "delete the merged branch",
            argv: vec!["branch".into(), "-d".into(), branch.to_string()],
        },
    ]
}

/// MG.41e: magit's `k` — delete a tag.
///
/// Local only. Deleting the remote copy is `push --delete`, a
/// different and far more consequential operation that magit also
/// keeps separate.
pub(crate) fn tag_delete_argv(name: &str) -> Vec<String> {
    vec!["tag".into(), "-d".into(), name.to_string()]
}

/// MG.23c: every prompt-backed operation, as (row, finish) pairs.
///
/// **Hand-kept, and honest about it.** A row added here is checked
/// against production — its prompt must target the finish action named,
/// and that action must exist — but a row added to production and *not*
/// here is simply unchecked. Deriving it would mean invoking every
/// contributed handler to see which return `OpenPrompt`, and some of
/// those handlers spawn git; a test that called them would run real
/// commands against the repository it lives in.
///
/// The pairing check below is the compensation: it is what catches the
/// failure that is otherwise silent from the code's side, where a
/// prompt accepts input and does nothing with it.
#[cfg(test)]
pub(crate) const PROMPTED_OPS: &[(&str, &str)] = &[
    ("action:magit-global-tag", "action:magit-global-tag-finish"),
    (
        "action:magit-global-gitignore",
        "action:magit-global-gitignore-finish",
    ),
    (
        "action:magit-global-init",
        "action:magit-global-init-finish",
    ),
];

/// MG.52: rows that open a BRANCH PICKER, paired with the ex-command the
/// picked branch is handed to.
///
/// The peer of [`PROMPTED_OPS`], and the reason it exists: these used to
/// be prompts and moving them left `each_prompt_row_targets_a_finish_action_that_exists`
/// with nothing to say about them. A row that silently stopped opening
/// its picker — or opened one naming a command nobody registered — would
/// otherwise be invisible to the suite.
#[cfg(test)]
pub(crate) const PICKED_BRANCH_OPS: &[(&str, &str)] = &[
    ("action:magit-global-merge", "magit-merge"),
    ("action:magit-global-branch-reset", "magit-branch-reset"),
    // NOT `branch-checkout-rev` — that row is magit's `b`
    // (branch/revision) and takes the REVISION picker, which is the
    // only thing that keeps it distinct from `l`. See
    // `the_branch_revision_row_is_not_the_local_branch_row`.
    // MG.53.a
    (
        "action:magit-global-merge-no-commit",
        "magit-merge-no-commit",
    ),
    ("action:magit-global-merge-squash", "magit-merge-squash"),
    (
        "action:magit-global-rebase-onto-elsewhere",
        "magit-rebase-onto",
    ),
    (
        "action:magit-global-rebase-autosquash",
        "magit-rebase-autosquash",
    ),
    // MG.53.b — the three whose ex-command is not one git call.
    ("action:magit-global-merge-absorb", "magit-merge-absorb"),
    ("action:magit-global-merge-edit", "magit-merge-edit"),
    ("action:magit-global-merge-into", "magit-merge-into"),
];

/// MG.53.d: rows backed by a picker that is NOT the branch one, as
/// `(action, picker source, ex-command)`.
///
/// Kept apart from [`PICKED_BRANCH_OPS`] because the source is the
/// thing worth asserting here — `t p` prunes tags but takes a REMOTE,
/// and pointing it at the tag picker would list the wrong nouns while
/// still running a real command. Only checking "opens some picker"
/// would miss that.
#[cfg(test)]
pub(crate) const PICKED_OTHER_OPS: &[(&str, &str, &str)] = &[
    (
        "action:magit-global-tag-delete",
        crate::picker_sources::TAG_PICK_SOURCE,
        "magit-tag-delete",
    ),
    (
        "action:magit-global-tag-prune",
        crate::picker_sources::REMOTE_PICK_SOURCE,
        "magit-tag-prune",
    ),
    // MG.53.e
    (
        "action:magit-global-note-merge",
        crate::picker_sources::REF_PICK_SOURCE,
        "magit-note-merge",
    ),
];

/// The `.gitignore` content after adding `pattern`, or `None` when it
/// is already ignored.
///
/// Split from [`spawn_gitignore`] so the rule is testable without a
/// repository or a runtime — the same split `classify_line` /
/// `classify_line_text` uses, and the reason the test exercises this
/// rather than a copy of it.
pub(crate) fn gitignore_append(existing: &str, pattern: &str) -> Option<String> {
    if existing.lines().any(|l| l.trim() == pattern.trim()) {
        return None;
    }
    let mut out = existing.to_string();
    // A file not ending in a newline would otherwise glue the new
    // pattern onto the last one, silently ignoring neither.
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(pattern.trim());
    out.push('\n');
    Some(out)
}

/// Run `op` off the actor thread and return the optimistic echo.
///
/// `GIT_TERMINAL_PROMPT=0` (in [`run_remote_op`]) makes a missing or
/// expired credential fail fast and cleanly instead of hanging the
/// background task on interactive input that can never arrive. The
/// echo returns synchronously; the real outcome lands via `tracing`,
/// same as every other detached background mutation in this crate —
/// no synchronous path exists back to the echo area from a task that
/// outlives the call, so success and failure are logged rather than
/// silently dropped (never both silent AND absent).
/// MG.41c: run a remote op against an explicit [`RemoteTarget`].
///
/// One handler for every destination row. `Upstream` resolves
/// `@{upstream}` on the blocking pool before running — it needs a git
/// call, and doing it here rather than at menu-build time keeps the
/// menu free of I/O.
///
/// A destination that cannot be resolved **aborts rather than falling
/// back** to a bare push. Falling back would silently send refs
/// somewhere the user did not choose, which is the one failure this
/// row must not have.
pub fn spawn_remote_op_to(
    workdir: std::path::PathBuf,
    op: RemoteOp,
    args: &lattice_grammar::Args,
    target: RemoteTarget,
    prompted: Option<String>,
    compose: Option<crate::conclude::ComposeBusHandle>,
) -> Effect {
    let base = op.argv(args);
    let shown = base.join(" ");
    let scope_dir = workdir.clone();
    let key = remote_task_key(op, &workdir, target, prompted.as_deref(), &base);
    let ticket = match begin_task(key) {
        Ok(ticket) => ticket,
        Err(_) => return already_running(op.what, &workdir),
    };
    let token = ticket
        .as_ref()
        .map(|t| t.token().clone())
        .unwrap_or_else(lattice_protocol::CancellationToken::never);
    // CG.7b: a writer's turn is taken here, in trigger order.
    let turn = (op.retrigger == lattice_mode::RePolicy::RunToCompletion)
        .then(|| RepoTurn::reserve(&workdir));
    tokio::task::spawn(async move {
        // The label names the resolved destination, so it is built
        // where the destination resolves; a resolution failure is
        // reported under the base label.
        let fallback = op.label(&base);
        let (label, result) = tokio::task::spawn_blocking(move || {
            let resolved = match target {
                RemoteTarget::Upstream => match resolve_upstream(&workdir) {
                    Some(v) => Some(v),
                    None => {
                        return (
                            op.label(&base),
                            Some(Err("no upstream configured for this branch — set one, \
                                      or pick a destination explicitly"
                                .to_string())),
                        );
                    }
                },
                RemoteTarget::Prompted => match prompted.as_deref() {
                    Some(v) if !v.trim().is_empty() => Some(v.to_string()),
                    _ => {
                        return (
                            op.label(&base),
                            Some(Err("no destination given".to_string())),
                        );
                    }
                },
                _ => None,
            };
            let mut argv = base;
            argv.extend(target.argv(resolved.as_deref()));
            // A plain push of a branch with no upstream yet: name where it
            // goes, or git refuses (`--set-upstream` included).
            if op == RemoteOp::PUSH && target == RemoteTarget::Configured {
                match resolve_push_destination(&workdir) {
                    Ok(Some(destination)) => {
                        argv.extend(destination.split_whitespace().map(str::to_string));
                    }
                    Ok(None) => {}
                    Err(why) => return (op.label(&argv), Some(Err(why))),
                }
            }
            // CG.7b: an op that writes the index or working tree (pull,
            // stash, a sequencer step) takes its turn with every other
            // writer to this repository.
            let _writer = turn.map(RepoTurn::wait);
            let result = run_then_compose(op, &workdir, &argv, &token, compose.as_ref());
            (op.label(&argv), result)
        })
        .await
        .unwrap_or_else(|e| (fallback, Some(Err(e.to_string()))));
        finish_remote_op(&scope_dir, &label, result, ticket.as_ref());
    });
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        text: format!("magit: {shown}"),
    }
}

pub fn spawn_remote_op(
    workdir: std::path::PathBuf,
    op: RemoteOp,
    args: &lattice_grammar::Args,
    compose: Option<crate::conclude::ComposeBusHandle>,
) -> Effect {
    // `:magit-push` is magit's `p`: the configured destination — which,
    // for a branch with no upstream yet, has to be named (see
    // `resolve_push_destination`). One path for both surfaces, so the
    // ex-command and the transient row cannot disagree about it.
    if op == RemoteOp::PUSH {
        return spawn_remote_op_to(workdir, op, args, RemoteTarget::Configured, None, compose);
    }
    let argv = op.argv(args);
    let shown = argv.join(" ");
    let label = op.label(&argv);
    let scope_dir = workdir.clone();
    let key = remote_task_key(op, &workdir, RemoteTarget::Configured, None, &argv);
    let ticket = match begin_task(key) {
        Ok(ticket) => ticket,
        Err(_) => return already_running(op.what, &workdir),
    };
    let token = ticket
        .as_ref()
        .map(|t| t.token().clone())
        .unwrap_or_else(lattice_protocol::CancellationToken::never);
    // CG.7b: a writer's turn is taken here, in trigger order.
    let turn = (op.retrigger == lattice_mode::RePolicy::RunToCompletion)
        .then(|| RepoTurn::reserve(&workdir));
    tokio::task::spawn(async move {
        let result = tokio::task::spawn_blocking(move || {
            // CG.7b: as in `spawn_remote_op_to` — writers take turns.
            let _writer = turn.map(RepoTurn::wait);
            run_then_compose(op, &workdir, &argv, &token, compose.as_ref())
        })
        .await
        .unwrap_or_else(|e| Some(Err(e.to_string())));
        // NOTIF.1d / MG.41g: the completion the echo could never
        // carry — the echo is written at *fire* time, so before this
        // the operation succeeded invisibly and failed only into
        // `*messages*`.
        //
        // Publishes rather than posting: magit no longer knows the
        // notification subsystem exists, and `finish_task` keeps the
        // `debug!`-on-success / `error!`-on-failure split (the failure
        // log carries git's FULL stderr; the published message is the
        // one line a notification can show).
        finish_remote_op(&scope_dir, &label, result, ticket.as_ref());
    });
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        // Naming the flags in the echo matters: a force-push and an
        // ordinary push are the same word otherwise, and the echo is
        // the only synchronous feedback this path produces.
        text: format!("magit: {}… (git {shown})", op.doing),
    }
}

/// MG.20: an operation that acts on ONE commit.
///
/// Reset, revert and cherry-pick share a shape the [`RemoteOp`]s above
/// do not: they need a target — the commit under the cursor — so they
/// cannot be fired from a context-free global handler. The target is
/// resolved through [`crate::buffer_state::MagitView::commit_at_cursor`],
/// which every view answers for its own row format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitOp {
    /// The git spelling, for the echo, the confirm prompt and the
    /// ex-command's doc line — places that show the command.
    pub what: &'static str,
    /// NC.4: what it does, for the notification, completed by the
    /// commit it acted on ("hard-reset to 3f2a1c0"). The argv it used to
    /// show there named a full sha and several flags, and read the same
    /// for every op in a burst.
    pub label: &'static str,
    /// MG.41d: tokens appended AFTER the commit (see [`Self::argv`]).
    /// Empty for every op that takes none.
    pub trailing: &'static [&'static str],
    /// MG.23j: this op's ex-command name, without the `:`.
    ///
    /// Load-bearing in two places beyond documentation. It is the
    /// scriptable surface (`:magit-cherry-pick <sha>`), and it is what
    /// the commit picker fires: a picked candidate resolves to the ex
    /// line `"<ex_command> <sha>"`.
    ///
    /// **That shape was once the ONLY route** — the host's
    /// `InvokeCommand` arm destructured `args` away, so a value not
    /// baked into the line was lost. Fixed 2026-08-03: the arm now
    /// renders `args` onto the line, and both forms work. This one is
    /// kept because it is also the exact text a user would type, which
    /// keeps the picker a front-end to the command rather than a second
    /// way in.
    pub ex_command: &'static str,
    /// argv template; the resolved commit is appended.
    pub args: &'static [&'static str],
    /// When set, the operation asks before running and this is the
    /// `-execute` half it fires on "yes". Reset --hard is the only one
    /// today: it discards working-tree changes irrecoverably, which is
    /// the same bar `x` / branch-delete / stash-drop are held to.
    pub confirm_action: Option<&'static str>,
}

impl CommitOp {
    pub const REVERT: Self = Self {
        what: "revert",
        label: "revert",
        trailing: &[],
        ex_command: "magit-revert",
        // CC.4: magit's `V V` opens git's `Revert "…"` message for
        // editing. Git cannot ask (its `$EDITOR` would hang the task), so
        // it stops before committing and the commit buffer opens on that
        // message instead — see [`Self::composes`]. This was `--no-edit`,
        // which committed the message unseen.
        args: &["revert", "--no-commit"],
        confirm_action: None,
    };
    pub const CHERRY_PICK: Self = Self {
        what: "cherry-pick",
        label: "cherry-pick",
        trailing: &[],
        ex_command: "magit-cherry-pick",
        args: &["cherry-pick"],
        confirm_action: None,
    };
    /// MG.43f: magit's reset `w` — reset the WORKING TREE to a
    /// commit, leaving HEAD and the index alone.
    ///
    /// `git restore --source <commit> --worktree` is exactly this, and
    /// is why the row needs no plumbing: `reset` moves HEAD, and
    /// `checkout <commit> -- .` writes the index too. Verified against
    /// real git — a file staged before the restore is still staged
    /// after it.
    ///
    /// The commit sits between `--source` and the rest, which is what
    /// `trailing` is for.
    pub const RESET_WORKTREE: Self = Self {
        what: "restore worktree",
        label: "restore the worktree from",
        trailing: &["--worktree", "--", "."],
        ex_command: "magit-reset-worktree",
        args: &["restore", "--source"],
        // Overwrites uncommitted working-tree changes, the same bar
        // `--hard` is held to.
        confirm_action: Some("action:magit-reset-worktree-execute"),
    };

    /// CC.4: does this op stop short of the commit it means to make, for
    /// the commit buffer to write? [`Self::REVERT`] does; its argv is
    /// [`Self::REVERT_CHANGES`]'s, and this is the whole difference.
    pub(crate) fn composes(self) -> bool {
        self == Self::REVERT
    }

    /// MG.43a: magit's revert `v` — apply the inverse to the working
    /// tree and index WITHOUT committing.
    ///
    /// `--no-commit` is the whole row: `V` records a revert commit,
    /// `v` leaves the reversal staged so it can be edited, split, or
    /// combined before committing. No `--no-edit` here because nothing
    /// is committed, so git never opens an editor to hang on.
    pub const REVERT_CHANGES: Self = Self {
        what: "revert --no-commit",
        label: "apply the revert of",
        trailing: &[],
        ex_command: "magit-revert-changes",
        args: &["revert", "--no-commit"],
        confirm_action: None,
    };
    /// MG.43a: magit's cherry-pick `a` — apply the commit's changes
    /// without recording a commit. Peer of [`Self::REVERT_CHANGES`].
    pub const CHERRY_PICK_APPLY: Self = Self {
        what: "cherry-pick --no-commit",
        label: "apply the changes of",
        trailing: &[],
        ex_command: "magit-cherry-pick-apply",
        args: &["cherry-pick", "--no-commit"],
        confirm_action: None,
    };
    pub const RESET_SOFT: Self = Self {
        what: "reset --soft",
        label: "soft-reset to",
        trailing: &[],
        ex_command: "magit-reset-soft",
        args: &["reset", "--soft"],
        confirm_action: None,
    };
    pub const RESET_MIXED: Self = Self {
        what: "reset --mixed",
        label: "reset to",
        trailing: &[],
        ex_command: "magit-reset-mixed",
        args: &["reset", "--mixed"],
        confirm_action: None,
    };
    pub const RESET_HARD: Self = Self {
        what: "reset --hard",
        label: "hard-reset to",
        trailing: &[],
        ex_command: "magit-reset-hard",
        args: &["reset", "--hard"],
        // The only one that destroys uncommitted work.
        confirm_action: Some("action:magit-reset-hard-execute"),
    };

    /// MG.41d: magit's `k` — move HEAD but refuse if that would
    /// discard uncommitted work, unlike `--hard` which discards it
    /// silently. No confirm precisely because git itself declines
    /// rather than destroying anything.
    pub const RESET_KEEP: Self = Self {
        what: "reset --keep",
        label: "reset (keeping changes) to",
        trailing: &[],
        ex_command: "magit-reset-keep",
        args: &["reset", "--keep"],
        confirm_action: None,
    };
    /// MG.41d: magit's `i` — set the index to `commit` WITHOUT moving
    /// HEAD. The trailing `--` is what makes it index-only; the same
    /// command without it moves HEAD too.
    pub const RESET_INDEX: Self = Self {
        what: "reset index",
        label: "reset the index to",
        trailing: &["--"],
        ex_command: "magit-reset-index",
        args: &["reset"],
        confirm_action: None,
    };
    /// MG.41d: magit's `f` fixup — record a `fixup!` commit that a
    /// later `rebase --autosquash` folds into `commit`.
    pub const COMMIT_FIXUP: Self = Self {
        what: "commit --fixup",
        label: "record a fixup for",
        trailing: &[],
        ex_command: "magit-commit-fixup",
        args: &["commit", "--no-edit", "--fixup"],
        confirm_action: None,
    };
    /// MG.41d: magit's `s` squash — like fixup, but the message is
    /// kept for editing when the autosquash runs.
    pub const COMMIT_SQUASH: Self = Self {
        what: "commit --squash",
        label: "record a squash for",
        trailing: &[],
        ex_command: "magit-commit-squash",
        args: &["commit", "--no-edit", "--squash"],
        confirm_action: None,
    };

    /// Full argv for `commit`.
    pub fn argv(&self, commit: &str) -> Vec<String> {
        let mut argv: Vec<String> = self.args.iter().map(|s| (*s).to_string()).collect();
        argv.push(commit.to_string());
        // MG.41d: tokens that must follow the commit. `git reset
        // <commit> --` resets the index WITHOUT moving HEAD; the same
        // words before the commit mean something else entirely, so the
        // position is load-bearing rather than cosmetic.
        argv.extend(self.trailing.iter().map(|s| (*s).to_string()));
        argv
    }
}

/// Run a [`CommitOp`] against `commit`, off the actor thread.
///
/// Same detached shape as [`spawn_remote_op`]: optimistic echo now,
/// real outcome through `tracing`, because nothing can carry a result
/// back to an echo area from a task that outlives the handler call.
pub fn spawn_commit_op(
    op: CommitOp,
    workdir: std::path::PathBuf,
    commit: &str,
    compose: Option<crate::conclude::ComposeBusHandle>,
) -> Effect {
    let argv = op.argv(commit);
    let shown = argv.join(" ");
    let label = format!("{} {}", op.label, short_rev(commit));
    let identity = argv.join(" ");
    // MG.41g: was log-only; `spawn_repo_task` reports it.
    if let Err(refused) = spawn_repo_task(workdir, &identity, label, move |workdir| {
        let result = run_remote_op(workdir, &argv);
        // CC.4: on the blocking pool, after git stopped short. A conflict
        // leaves something unmerged, so nothing opens until it is resolved
        // and continued (CC.3).
        if let (true, Ok(_), Some(bus)) = (op.composes(), &result, compose.as_ref()) {
            crate::conclude::compose_if_pending(workdir, bus);
        }
        result
    }) {
        return refused;
    }
    Effect::Echo {
        level: lattice_grammar::EchoLevel::Info,
        // Name the commit: these operations are indistinguishable from
        // each other in the echo area otherwise, and two of them
        // rewrite history.
        text: format!("magit: git {shown}"),
    }
}

/// NC.4: a revision as a notification names it — a full sha cut to
/// the seven characters git itself abbreviates to; anything else (a
/// branch, `HEAD~2`) as given.
pub(crate) fn short_rev(rev: &str) -> &str {
    let rev = rev.trim();
    if rev.len() > 7 && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        &rev[..7]
    } else {
        rev
    }
}

/// Run a git subcommand for a remote operation (pull/push), with
/// `GIT_TERMINAL_PROMPT=0` so a missing credential fails fast instead
/// of hanging. `git push`'s human-readable progress goes to stderr
/// even on success, so both streams are checked.
fn run_remote_op(workdir: &std::path::Path, args: &[String]) -> Result<String, String> {
    run_remote_op_until(workdir, args, &lattice_protocol::CancellationToken::never())
        .unwrap_or_else(|| Err("cancelled".to_string()))
}

/// [`run_remote_op`], stopped when `token` is cancelled (CG.7) — `None`
/// then, since a stopped run has no result to report.
///
/// `ProcessGroup::Shared`: a cancel kills git alone. Its `ssh` may be
/// asking for a key's passphrase on the terminal lattice was started from,
/// and from a process group of its own that read would suspend it — a push
/// that hangs silently instead of prompting (`lattice_core::process`).
fn run_remote_op_until(
    workdir: &std::path::Path,
    args: &[String],
    token: &lattice_protocol::CancellationToken,
) -> Option<Result<String, String>> {
    run_git_op_until(workdir, args, "true", None, token)
}

/// CC.1: [`run_remote_op`] with what git would otherwise ask a person
/// for supplied up front — `git_editor` as `GIT_EDITOR`, `input` on
/// stdin. Concluding a stopped commit hands git its message both ways:
/// `commit -F -` reads stdin, and `rebase --continue` runs the editor
/// (`magit-concluding-commits.md` §2.1).
pub(crate) fn run_git_op(
    workdir: &std::path::Path,
    args: &[String],
    git_editor: &str,
    input: Option<Vec<u8>>,
) -> Result<String, String> {
    run_git_op_until(
        workdir,
        args,
        git_editor,
        input,
        &lattice_protocol::CancellationToken::never(),
    )
    .unwrap_or_else(|| Err("cancelled".to_string()))
}

fn run_git_op_until(
    workdir: &std::path::Path,
    args: &[String],
    git_editor: &str,
    input: Option<Vec<u8>>,
    token: &lattice_protocol::CancellationToken,
) -> Option<Result<String, String>> {
    use lattice_core::process::{ProcessGroup, RunOutcome, run_cancellable};
    let mut command = std::process::Command::new("git");
    command
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        // MG.34: `rebase --continue` opens `$EDITOR` on the commit
        // message. There is no editor here that git can drive, so
        // without this the child blocks forever holding a blocking-pool
        // thread and the operation never reports either way. `true`
        // accepts the message unchanged — the same limitation, and the
        // same reason, as `run_rebase`'s `GIT_EDITOR`. CC.1's callers
        // pass `cp <message>` instead, when they have one.
        .env("GIT_EDITOR", git_editor)
        // MG.42-E2: the todo-list editor, distinct from `GIT_EDITOR`.
        // `rebase -i --autosquash` opens the generated todo list; `true`
        // accepts it unchanged, which is exactly what autosquash means
        // — git has already ordered the fixup!/squash! lines. Without
        // this an instant-fixup hangs the same way `--continue` would
        // without `GIT_EDITOR`.
        .env("GIT_SEQUENCE_EDITOR", "true")
        .current_dir(workdir);
    // NC.3: the line that says what happened goes FIRST, git's full
    // output after it — `finish_task` publishes the first line and
    // logs the rest. Taking stdout-then-stderr as it came made a push
    // read `To <url>` and a conflicted merge read nothing at all.
    match run_cancellable(command, input, ProcessGroup::Shared, token) {
        Ok(RunOutcome::Cancelled) => None,
        Ok(RunOutcome::Finished(o)) => {
            let out = String::from_utf8_lossy(&o.stdout);
            let err = String::from_utf8_lossy(&o.stderr);
            Some(if o.status.success() {
                Ok(crate::git_report::success_report(args, &out, &err))
            } else {
                Err(crate::git_report::failure_report(
                    &out,
                    &err,
                    o.status.code(),
                ))
            })
        }
        Err(e) => Some(Err(e.to_string())),
    }
}

/// CG.7: the key a remote op runs under. Identity is the op, the
/// repository and the destination as the user chose it (the row, and a
/// prompted name) — resolving the actual remote needs git, and the
/// decision to refuse has to be made before anything is spawned. The
/// inputs are git's arguments, flags included: a push re-run with `-f`
/// is a new question, a second press of the same push is not.
fn remote_task_key(
    op: RemoteOp,
    workdir: &std::path::Path,
    target: RemoteTarget,
    prompted: Option<&str>,
    argv: &[String],
) -> lattice_mode::TaskKey {
    let scope = format!(
        "{} {target:?} {}",
        workdir.display(),
        prompted.unwrap_or_default()
    );
    let key = match op.retrigger {
        lattice_mode::RePolicy::Supersede => lattice_mode::TaskKey::supersede(op.what, scope),
        lattice_mode::RePolicy::RunToCompletion => {
            lattice_mode::TaskKey::run_to_completion(op.what, scope)
        }
    };
    key.with_inputs(argv.join(" "))
}

/// CG.7: how a remote op's run ended, for [`finish_task`] — or not. A run
/// that was cancelled, or has since been superseded, reports nothing: the
/// user asked again (or pressed `<C-g>`), and the run that replaced it
/// will report. One quiet line says it happened.
fn finish_remote_op(
    workdir: &std::path::Path,
    label: &str,
    result: Option<Result<String, String>>,
    ticket: Option<&lattice_mode::TaskTicket>,
) {
    let current = ticket.is_none_or(lattice_mode::TaskTicket::is_current);
    match result {
        Some(result) if current => finish_task(workdir, label, result),
        _ => {
            tracing::info!(target: "lattice_magit", "magit: {label} stopped — superseded or cancelled")
        }
    }
}

/// CC.2 / CC.3: the remote spawners' run, with the commit buffer in it.
///
/// Before: a `--continue` that would commit takes the message git
/// prepared unseen (`GIT_EDITOR=true`). It opens the commit buffer
/// instead, whose confirm concludes and carries a sequence on (CC.1).
/// Otherwise — nothing pending, a conflict still unresolved, no bus — it
/// runs as it always did, and git's own answer is the report.
///
/// After: an op that can stop short of a commit and did opens the buffer.
/// Only after a run git accepted — a refused pull leaves an earlier stop
/// in place, and opening a buffer on THAT would answer a question the user
/// did not ask.
pub(crate) fn run_then_compose(
    op: RemoteOp,
    workdir: &std::path::Path,
    argv: &[String],
    token: &lattice_protocol::CancellationToken,
    compose: Option<&crate::conclude::ComposeBusHandle>,
) -> Option<Result<String, String>> {
    if let Some(bus) = compose
        && op.continues_to_a_commit()
        && crate::conclude::compose_if_pending(workdir, bus)
    {
        return Some(Ok(
            "the commit buffer is open \u{2014} C-c C-c to continue".to_string()
        ));
    }
    let result = run_remote_op_until(workdir, argv, token);
    if let (true, Some(Ok(_)), Some(bus)) = (op.stops_for_a_message(), &result, compose) {
        crate::conclude::compose_if_pending(workdir, bus);
    }
    result
}

/// The compose bus, for a trigger to hand its spawner. `None` in a harness
/// that never installed magit — the stop is still reported, and `c c`
/// composes from it.
pub(crate) fn compose_bus(ctx: &ActionContext<'_>) -> Option<crate::conclude::ComposeBusHandle> {
    ctx.services
        .get::<crate::conclude::ComposeBusHandle>()
        .map(|bus| (*bus).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MG.23d — untrack keeps the file, delete does not force.
    ///
    /// The distinction is the whole reason untrack does not ask and
    /// delete does. `--cached` leaves the file on disk; a plain `rm`
    /// with no `-f` makes git itself refuse to remove a file with
    /// uncommitted changes, so the confirm is the second line of
    /// defence rather than the only one.
    #[test]
    fn untrack_keeps_the_file_and_delete_never_forces() {
        let untrack = untrack_argv("src/main.rs");
        assert!(
            untrack.contains(&"--cached".to_string()),
            "untrack must leave the file on disk — without `--cached` it \
             would delete it, and it does not ask: {untrack:?}"
        );
        let delete = delete_argv("src/main.rs");
        assert!(
            !delete.iter().any(|a| a == "-f" || a == "--force"),
            "delete must let git refuse a modified file rather than \
             overriding that refusal: {delete:?}"
        );
        // `--` before the path, or a file named like a flag is read as
        // one.
        for argv in [untrack, delete, rename_argv("a", "b")] {
            assert!(
                argv.contains(&"--".to_string()),
                "paths must be separated from flags: {argv:?}"
            );
        }
    }

    /// MG.23d — the rename prompt carries its source in the buffer
    /// name, because by submit time the prompt buffer is the active one
    /// and nothing else still knows which file this was.
    #[test]
    fn a_rename_prompt_carries_its_source_in_its_buffer_name() {
        assert_eq!(
            rename_source_from_prompt_buffer_name("*magit:rename:src/main.rs*").as_deref(),
            Some("src/main.rs")
        );
        // Another buffer's name must not be read as a rename source —
        // the finish handler would otherwise rename something arbitrary.
        assert!(rename_source_from_prompt_buffer_name("*magit:status*").is_none());
        assert!(
            rename_source_from_prompt_buffer_name("*magit:rename:*").is_none(),
            "an empty source is not a path"
        );
    }

    /// MG.23d2 — the checkout argv, where `--` is not cosmetic.
    ///
    /// `git checkout <rev> <path>` without it is ambiguous when the path
    /// matches a ref name, and git resolves the ambiguity by checking
    /// out the *branch* — a wrong action, not an error.
    #[test]
    fn checkout_file_names_the_revision_then_separates_the_path() {
        let argv = checkout_file_argv("HEAD~2", "main");
        assert_eq!(argv, vec!["checkout", "HEAD~2", "--", "main"]);
        let sep = argv.iter().position(|a| a == "--").expect("a separator");
        assert!(
            sep < argv.len() - 1 && argv.iter().position(|a| a == "HEAD~2").unwrap() < sep,
            "the revision goes before the separator and the path after: {argv:?}"
        );
    }

    /// MG.23d2 — the checkout prompt carries its path the same way the
    /// rename prompt does, and the two carriers must not read each
    /// other's buffers: a checkout finish that accepted a rename prompt's
    /// name would overwrite a file the user was only renaming.
    #[test]
    fn the_checkout_prompt_carries_its_path_and_only_its_own() {
        assert_eq!(
            checkout_target_from_prompt_buffer_name("*magit:checkout:src/main.rs*").as_deref(),
            Some("src/main.rs")
        );
        assert!(checkout_target_from_prompt_buffer_name("*magit:rename:src/main.rs*").is_none());
        assert!(rename_source_from_prompt_buffer_name("*magit:checkout:src/main.rs*").is_none());
        assert!(
            checkout_target_from_prompt_buffer_name("*magit:checkout:*").is_none(),
            "an empty target is not a path"
        );
    }

    /// MG.23d2 — the execute half acts on both carried slots or on
    /// nothing.
    ///
    /// The other execute halves fall back to re-deriving their target,
    /// which is safe because the fallback is "the file you are looking
    /// at". There is no such guess for a revision, and checking out from
    /// the wrong one is exactly the damage the confirm exists to
    /// prevent — so a missing slot must produce no git call at all.
    #[test]
    fn checkout_execute_declines_when_a_slot_is_missing() {
        use lattice_mode::Mode as _;

        let handlers = MagitGlobalMode.action_handlers();
        let handler = handlers
            .iter()
            .find(|c| c.action_name == "action:magit-global-file-checkout-execute")
            .expect("contributed")
            .handler
            .clone();
        let services = lattice_mode::ServiceRegistry::new();
        let events = lattice_runtime::EventBus::new();

        for args in [
            lattice_grammar::Args::None,
            // A revision and no path — the shape a confirm raised by a
            // path that carries less than it should would produce.
            lattice_grammar::Args::List(vec![lattice_grammar::ArgValue::String(
                "HEAD".to_string(),
            )]),
        ] {
            let ctx = ActionContext {
                buffer_id: lattice_protocol::ids::BufferId::new(1),
                cursor: lattice_protocol::position::Position::new(0, 0),
                selection: None,
                services: &services,
                events: &events,
                prompt_value: None,
                count: None,
                args,
                buffer_locals: None,
            };
            assert!(
                handler(&ctx).is_none(),
                "a half-carried confirm must run no git command"
            );
        }
    }

    /// MG.23c2 — merge passes `--no-edit`, and nothing else opens an
    /// editor either.
    ///
    /// Asserted on the argv rather than by running it: git would
    /// otherwise open `$EDITOR` for the merge message and hang on a
    /// prompt that never appears — and a test that spawned it would run
    /// real git against the repository the tests live in.
    #[test]
    fn no_prompted_operation_can_open_an_editor() {
        assert_eq!(
            merge_argv("feature/x"),
            vec!["merge", "--no-edit", "feature/x"],
            "merge must never be able to open an editor"
        );
        // The other two have no editor-spawning form, but pin their
        // argv so a later flag cannot introduce one unnoticed.
        assert_eq!(tag_argv("v1.2.0"), vec!["tag", "v1.2.0"]);
        assert_eq!(init_argv("/tmp/x"), vec!["init", "/tmp/x"]);
        for argv in [merge_argv("b"), tag_argv("t"), init_argv("d")] {
            assert!(
                !argv.iter().any(|a| a == "--edit" || a == "-e"),
                "no prompted operation may request an editor: {argv:?}"
            );
        }
    }

    // ── MG.38: subtree ──────────────────────────────────────────────

    /// `--prefix=` is the argument every subtree operation requires, and
    /// the one git checks LAST — after it has already done work. Pinned
    /// so a refactor cannot drop it silently.
    #[test]
    fn every_subtree_op_carries_its_prefix() {
        for (op, line) in [
            (SubtreeOp::ADD, "vendor/lib https://host/lib.git main"),
            (SubtreeOp::MERGE, "vendor/lib main"),
            (SubtreeOp::PULL, "vendor/lib https://host/lib.git main"),
            (SubtreeOp::PUSH, "vendor/lib https://host/lib.git main"),
            (SubtreeOp::SPLIT, "vendor/lib"),
        ] {
            let argv = subtree_argv(op, line).expect("well-formed");
            assert_eq!(argv[0], "subtree");
            assert_eq!(argv[1], op.sub);
            assert_eq!(
                argv[2], "--prefix=vendor/lib",
                "{} lost its prefix: {argv:?}",
                op.sub
            );
        }
    }

    /// The wrong number of words is refused rather than passed to git.
    ///
    /// `subtree add <prefix> <repo> <ref>` with the ref missing is
    /// `subtree add <prefix> <repo>` — which git accepts as a DIFFERENT
    /// form, so a silent pass-through would do something the user did
    /// not ask for instead of erroring.
    #[test]
    fn the_wrong_argument_count_is_refused() {
        assert_eq!(
            subtree_argv(SubtreeOp::ADD, "vendor/lib https://host/lib.git"),
            None
        );
        assert_eq!(subtree_argv(SubtreeOp::ADD, "vendor/lib"), None);
        assert_eq!(subtree_argv(SubtreeOp::SPLIT, "vendor/lib extra"), None);
        assert_eq!(subtree_argv(SubtreeOp::MERGE, ""), None);
    }

    /// `--squash` is offered where magit offers it and nowhere else:
    /// `git subtree push --squash` is not a thing, and accepting it
    /// would build an argv git rejects.
    #[test]
    fn squash_is_accepted_only_where_it_means_something() {
        let added = subtree_argv(
            SubtreeOp::ADD,
            "vendor/lib https://host/lib.git main --squash",
        )
        .expect("valid");
        assert!(added.contains(&"--squash".to_string()), "{added:?}");
        // On push the trailing word is not a flag, so the count check
        // rejects the line rather than silently dropping the word.
        assert_eq!(
            subtree_argv(
                SubtreeOp::PUSH,
                "vendor/lib https://host/lib.git main --squash"
            ),
            None,
            "push has no --squash; the line must not be silently truncated"
        );
    }

    // ── MG.39: am / format-patch ────────────────────────────────────

    /// `--3way` is opt-in. It changes what a failed apply DOES — falling
    /// back to a three-way merge with conflict markers rather than
    /// refusing — so it must not be on by default, the same judgement
    /// `--force-with-lease`-not-`--force` makes on push.
    #[test]
    fn three_way_apply_is_opt_in_and_reachable_by_both_spellings() {
        assert_eq!(
            am_argv("0001.patch", false),
            Some(vec!["am".to_string(), "0001.patch".to_string()]),
            "no flag unless asked"
        );
        assert!(am_wants_three_way("0001.patch -3"));
        assert!(am_wants_three_way("--3way 0001.patch"));
        assert!(!am_wants_three_way("0001.patch"));
        let three = am_argv("0001.patch", true).expect("valid");
        assert_eq!(three[1], "--3way");
    }

    /// The flag words must not be mistaken for patch files, or `git am`
    /// would be handed `-3` as a path and fail on a file that does not
    /// exist.
    #[test]
    fn flag_words_are_not_treated_as_patch_files() {
        assert_eq!(
            am_argv("--3way a.patch b.patch", true),
            Some(vec![
                "am".to_string(),
                "--3way".to_string(),
                "a.patch".to_string(),
                "b.patch".to_string(),
            ])
        );
        assert_eq!(am_argv("--3way", true), None, "flags alone are not patches");
        assert_eq!(am_argv("", false), None);
    }

    /// The output directory is explicit. `format-patch` with none writes
    /// into the process's current directory, which is not necessarily
    /// where the user thinks they are — and a scatter of `.patch` files
    /// somewhere unexpected is tedious to undo.
    #[test]
    fn format_patch_names_its_output_directory() {
        let argv = format_patch_argv("@{upstream}..HEAD", Some("/repo")).expect("valid");
        assert_eq!(
            argv,
            vec!["format-patch", "-o", "/repo", "@{upstream}..HEAD"]
        );
        assert_eq!(
            format_patch_argv("HEAD~3..HEAD", None).expect("valid"),
            vec!["format-patch", "HEAD~3..HEAD"]
        );
        assert_eq!(
            format_patch_argv("  ", Some("/repo")),
            None,
            "a range is required"
        );
    }

    // ── MG.37: notes ────────────────────────────────────────────────

    /// A bare ref merges with git's own default strategy, and the
    /// strategy is a trailing word when given.
    #[test]
    fn note_merge_argv_defaults_to_manual_and_accepts_a_strategy() {
        assert_eq!(
            note_merge_argv("refs/notes/other"),
            Some(vec![
                "notes".to_string(),
                "merge".to_string(),
                "--strategy=manual".to_string(),
                "refs/notes/other".to_string(),
            ]),
            "no strategy given ⇒ git's default, stated explicitly"
        );
        assert_eq!(
            note_merge_argv("refs/notes/other theirs")
                .expect("valid")
                .get(2)
                .map(String::as_str),
            Some("--strategy=theirs")
        );
    }

    /// A misspelled strategy is REFUSED, not silently merged manually.
    ///
    /// This is the case worth pinning: `ours` and `theirs` resolve a
    /// conflict in opposite directions, and falling back to `manual` on
    /// a typo would stop the merge rather than resolve it — leaving the
    /// user in a state they did not ask for with no sign why.
    #[test]
    fn a_misspelled_strategy_is_refused_rather_than_defaulted() {
        for bad in ["ref our", "ref Theirs", "ref cat-sort-uniq", "ref x y"] {
            assert_eq!(
                note_merge_argv(bad),
                None,
                "{bad:?} must be refused, not merged with the default"
            );
        }
        assert_eq!(note_merge_argv(""), None, "no ref at all");
        assert_eq!(note_merge_argv("   "), None);
    }

    // ── MG.36: `C` clone ────────────────────────────────────────────

    /// Both URL shapes people actually paste. The SSH form is the one a
    /// naive `rsplit('/')` gets wrong for a single-segment path, and
    /// `.git` is usual on it — a destination directory literally named
    /// `repo.git` is not what anyone means.
    #[test]
    fn the_default_destination_is_the_name_git_would_have_picked() {
        for (url, expected) in [
            ("https://github.com/owner/repo.git", "repo"),
            ("https://github.com/owner/repo", "repo"),
            ("https://github.com/owner/repo/", "repo"),
            ("git@github.com:owner/repo.git", "repo"),
            ("git@github.com:repo.git", "repo"),
            ("ssh://git@host:22/owner/repo.git", "repo"),
            ("/srv/git/bare-repo.git", "bare-repo"),
            ("  https://host/owner/repo.git  ", "repo"),
        ] {
            assert_eq!(
                default_clone_dest(url),
                expected,
                "the directory `git clone {url}` would create"
            );
        }
    }

    /// Nothing usable left means the caller must ask rather than invent
    /// a name — an empty string is the signal, and both the ex-command
    /// and the prompt check for it.
    #[test]
    fn a_url_with_no_usable_last_segment_yields_nothing() {
        for url in ["", "   ", "/", "https://", ".git"] {
            assert_eq!(
                default_clone_dest(url),
                "",
                "{url:?} names no directory, so none may be guessed"
            );
        }
    }

    /// `--` before the operands. A destination beginning with `-` is
    /// something a user can type, and without the separator git would
    /// read it as an option — silently, and with a different effect.
    #[test]
    fn clone_argv_separates_operands_from_options() {
        assert_eq!(
            clone_argv("https://host/o/r.git", "/tmp/r"),
            vec!["clone", "--", "https://host/o/r.git", "/tmp/r"]
        );
        let hostile = clone_argv("https://host/o/r.git", "--upload-pack=evil");
        assert_eq!(
            hostile.iter().position(|a| a == "--"),
            Some(1),
            "the separator must precede both operands: {hostile:?}"
        );
    }

    /// MG.23c1 — the `.gitignore` append, against a real file.
    ///
    /// Not a git subcommand (git has none for this), so the file
    /// handling is ours to get right and worth testing directly.
    #[test]
    fn appending_to_gitignore_is_idempotent_and_newline_safe() {
        use super::gitignore_append as append;

        // A file with no trailing newline would otherwise glue the new
        // pattern onto the last one, ignoring neither.
        assert_eq!(
            append("target", "*.log").as_deref(),
            Some("target\n*.log\n"),
            "a missing trailing newline must not fuse two patterns"
        );
        assert_eq!(append("", "*.log").as_deref(), Some("*.log\n"));
        assert_eq!(
            append("target\n", "*.log").as_deref(),
            Some("target\n*.log\n")
        );
        // Pressing `i` twice on the same artefact is an ordinary
        // mistake, not a request for two identical lines.
        assert!(
            append("target\n*.log\n", "*.log").is_none(),
            "an already-ignored pattern is skipped"
        );
        assert!(
            append("target\n", " target ").is_none(),
            "compared as trimmed whole lines"
        );
    }

    /// MG.23c1 — an empty prompt is a cancel, not an empty-named tag.
    ///
    /// Submitting nothing is how you back out of a prompt, and `git tag
    /// ""` would fail with a message about refs rather than about what
    /// the user did.
    #[test]
    fn an_empty_prompt_cancels_rather_than_running_the_operation() {
        use lattice_mode::Mode as _;

        let handlers = MagitGlobalMode.action_handlers();
        // Alternating blank shapes, so neither "empty" nor "whitespace"
        // is the only one ever exercised.
        for (i, (_, action)) in PROMPTED_OPS.iter().enumerate() {
            let blank = if i % 2 == 0 { "   " } else { "" };
            let handler = handlers
                .iter()
                .find(|c| c.action_name == *action)
                .unwrap_or_else(|| panic!("`{action}` is contributed"))
                .handler
                .clone();
            let services = lattice_mode::ServiceRegistry::new();
            let events = lattice_runtime::EventBus::new();
            let ctx = ActionContext {
                buffer_id: lattice_protocol::ids::BufferId::new(1),
                cursor: lattice_protocol::position::Position::new(0, 0),
                selection: None,
                services: &services,
                events: &events,
                prompt_value: Some(blank),
                count: None,
                args: lattice_grammar::Args::None,
                buffer_locals: None,
            };
            assert!(
                handler(&ctx).is_none(),
                "`{action}` must decline a blank submission rather than run \
                 git with an empty argument"
            );
        }
    }

    /// The prompt row and its finish half must name each other, or
    /// pressing the key opens a prompt whose submit goes nowhere.
    #[test]
    fn each_prompt_row_targets_a_finish_action_that_exists() {
        use lattice_mode::Mode as _;

        let handlers = MagitGlobalMode.action_handlers();
        let names: Vec<&str> = handlers.iter().map(|c| c.action_name).collect();
        let services = lattice_mode::ServiceRegistry::new();
        let events = lattice_runtime::EventBus::new();

        for (action, expected_finish) in PROMPTED_OPS {
            let handler = handlers
                .iter()
                .find(|c| c.action_name == *action)
                .unwrap_or_else(|| panic!("`{action}` is contributed"))
                .handler
                .clone();
            let ctx = ActionContext {
                buffer_id: lattice_protocol::ids::BufferId::new(1),
                cursor: lattice_protocol::position::Position::new(0, 0),
                selection: None,
                services: &services,
                events: &events,
                prompt_value: None,
                count: None,
                args: lattice_grammar::Args::None,
                buffer_locals: None,
            };
            match handler(&ctx) {
                Some(Effect::OpenPrompt {
                    on_submit_action, ..
                }) => {
                    assert_eq!(
                        &on_submit_action.as_str(),
                        expected_finish,
                        "`{action}` must submit to its own finish half"
                    );
                    assert!(
                        names.contains(&on_submit_action.as_str()),
                        "`{action}` opens a prompt submitting to \
                         `{on_submit_action}`, which no mode contributes — the \
                         prompt would accept input and do nothing with it"
                    );
                }
                other => panic!("`{action}` should open a prompt, got {other:?}"),
            }
        }
    }

    /// MG.52: **a branch row opens the branch picker, naming a real
    /// ex-command.**
    ///
    /// Two ways these rot, and the suite could see neither before: the
    /// row quietly goes back to a prompt (which is the thing being
    /// removed — a branch that does not exist is a typo, and git reports
    /// it long after the keystroke), or it opens a picker naming a
    /// command nobody registered, in which case picking does nothing.
    #[test]
    fn each_branch_row_opens_the_picker_with_a_registered_command() {
        use lattice_mode::Mode as _;

        let handlers = MagitGlobalMode.action_handlers();
        let services = lattice_mode::ServiceRegistry::new();
        let events = lattice_runtime::EventBus::new();

        // The ex-commands the picker can hand a branch to.
        let mut registry = lattice_grammar::CommandRegistry::new();
        crate::register_action_commands_for_test(&mut registry);
        crate::register_ex_commands_for_test(&mut registry);

        for (action, ex_command) in PICKED_BRANCH_OPS {
            let handler = handlers
                .iter()
                .find(|c| c.action_name == *action)
                .unwrap_or_else(|| panic!("`{action}` is contributed"))
                .handler
                .clone();
            let ctx = ActionContext {
                buffer_id: lattice_protocol::ids::BufferId::new(1),
                cursor: lattice_protocol::position::Position::new(0, 0),
                selection: None,
                services: &services,
                events: &events,
                prompt_value: None,
                count: None,
                args: lattice_grammar::Args::None,
                buffer_locals: None,
            };
            match handler(&ctx) {
                Some(Effect::OpenPicker { source, args, .. }) => {
                    assert_eq!(
                        source,
                        crate::picker_sources::BRANCH_PICK_SOURCE,
                        "`{action}` must open the branch picker"
                    );
                    assert_eq!(
                        args.first().map(String::as_str),
                        Some(*ex_command),
                        "`{action}` must hand the picked branch to `{ex_command}`"
                    );
                    assert!(
                        registry.id_by_name(ex_command).is_some(),
                        "`{action}` picks a branch and runs `{ex_command}`, which is \
                         not a registered ex-command — picking would do nothing"
                    );
                }
                other => panic!("`{action}` should open the branch picker, got {other:?}"),
            }
        }
    }

    /// The branch submenu's `b` and `l` must not list the same thing.
    ///
    /// Magit has both because they answer different questions, and the
    /// difference is the *listing*, not the operation — both end in
    /// `git checkout`:
    ///
    /// - `l` **local branch** — your local branches, nothing else.
    /// - `b` **branch/revision** — anything `git checkout` accepts: a
    ///   branch, a tag, `origin/main`, a raw SHA.
    ///
    /// MG.52 converted every free-text branch prompt to a picker and
    /// swept `b` up with the rest, pointing it at the local-branch
    /// picker. Nothing failed — `git checkout <local branch>` is a
    /// perfectly good command — so the loss was silent: `b` and `l`
    /// became the same row, and checking out `origin/main` or a tag
    /// from the menu stopped being reachable at all. The regression is
    /// only visible as *two menu rows that do the same thing*, which no
    /// assertion about either row alone can see. Hence a test about the
    /// pair.
    ///
    /// MG.53.g built the source that resolves it: `magit-revision`
    /// lists refs **and** recent commits, so `b` covers everything it
    /// used to accept as free text without accepting a typo.
    #[test]
    fn the_branch_revision_row_is_not_the_local_branch_row() {
        use lattice_mode::Mode as _;

        let handlers = MagitGlobalMode.action_handlers();
        let services = lattice_mode::ServiceRegistry::new();
        let events = lattice_runtime::EventBus::new();
        let source_of = |action: &str| -> String {
            let handler = handlers
                .iter()
                .find(|c| c.action_name == action)
                .unwrap_or_else(|| panic!("`{action}` is contributed"))
                .handler
                .clone();
            let ctx = ActionContext {
                buffer_id: lattice_protocol::ids::BufferId::new(1),
                cursor: lattice_protocol::position::Position::new(0, 0),
                selection: None,
                services: &services,
                events: &events,
                prompt_value: None,
                count: None,
                args: lattice_grammar::Args::None,
                buffer_locals: None,
            };
            match handler(&ctx) {
                Some(Effect::OpenPicker { source, .. }) => source,
                other => panic!("`{action}` should open a picker, got {other:?}"),
            }
        };

        let rev = source_of("action:magit-global-branch-checkout-rev");
        let local = source_of("action:magit-global-branch-checkout");
        assert_eq!(
            rev,
            crate::picker_sources::REVISION_PICK_SOURCE,
            "`b` is magit's branch/revision row — it must offer tags, \
             remote-tracking refs and commits, not just local branches, \
             or it is `l` with a different key"
        );
        assert_eq!(
            local,
            crate::picker_sources::BRANCH_CHECKOUT_SOURCE,
            "`l` is the local-branch row and stays local"
        );
        assert_ne!(
            rev, local,
            "`b` and `l` listing the same set makes one of the two rows dead"
        );
    }

    /// MG.53.d: **a non-branch picker row names the right SOURCE.**
    ///
    /// `t p` ("Prune tags gone from remote") takes a remote, not a tag —
    /// its label reads like a tag operation and its argv builder says
    /// otherwise. Pointed at the tag picker it would list tags, hand one
    /// to `fetch --prune-tags`, and fail against a remote that does not
    /// exist. Asserting only "opens a picker" would not catch it.
    #[test]
    fn each_non_branch_row_opens_the_right_picker() {
        use lattice_mode::Mode as _;

        let handlers = MagitGlobalMode.action_handlers();
        let services = lattice_mode::ServiceRegistry::new();
        let events = lattice_runtime::EventBus::new();
        let mut registry = lattice_grammar::CommandRegistry::new();
        crate::register_action_commands_for_test(&mut registry);
        crate::register_ex_commands_for_test(&mut registry);

        for (action, expected_source, ex_command) in PICKED_OTHER_OPS {
            let handler = handlers
                .iter()
                .find(|c| c.action_name == *action)
                .unwrap_or_else(|| panic!("`{action}` is contributed"))
                .handler
                .clone();
            let ctx = ActionContext {
                buffer_id: lattice_protocol::ids::BufferId::new(1),
                cursor: lattice_protocol::position::Position::new(0, 0),
                selection: None,
                services: &services,
                events: &events,
                prompt_value: None,
                count: None,
                args: lattice_grammar::Args::None,
                buffer_locals: None,
            };
            match handler(&ctx) {
                Some(Effect::OpenPicker { source, args, .. }) => {
                    assert_eq!(
                        source, *expected_source,
                        "`{action}` must list the nouns it operates on"
                    );
                    assert_eq!(args.first().map(String::as_str), Some(*ex_command));
                    assert!(
                        registry.id_by_name(ex_command).is_some(),
                        "`{action}` runs `{ex_command}`, which is not registered"
                    );
                }
                other => panic!("`{action}` should open a picker, got {other:?}"),
            }
        }
    }

    /// MG.53.c: **the two file/revision rows open the commit picker,
    /// with the path in the right slot.**
    ///
    /// Not covered by `PICKED_OTHER_OPS`, because these take their
    /// target from `ctx.args` rather than being context-free — which is
    /// exactly why they needed their own guard rather than being left
    /// out. A gap here was invisible: `C-c f v` reverting to a prompt
    /// would look like nothing had changed.
    ///
    /// The placeholder is the part worth asserting. `magit-find-file`
    /// is `<rev> <path>`, so a command built without `{}` would append
    /// the revision and open a file named after a sha — a plausible
    /// command that does the wrong thing.
    #[test]
    fn the_file_revision_rows_open_the_commit_picker_with_a_placeholder() {
        use lattice_mode::Mode as _;

        let handlers = MagitGlobalMode.action_handlers();
        let services = lattice_mode::ServiceRegistry::new();
        let events = lattice_runtime::EventBus::new();

        for (action, ex_command) in [
            ("action:magit-global-file-at-revision", "magit-find-file"),
            ("action:magit-global-file-checkout", "magit-file-checkout"),
        ] {
            let handler = handlers
                .iter()
                .find(|c| c.action_name == action)
                .unwrap_or_else(|| panic!("`{action}` is contributed"))
                .handler
                .clone();
            // The target comes from the args slot, the same way the
            // file dispatch supplies it.
            let args = lattice_grammar::Args::List(vec![lattice_grammar::ArgValue::String(
                "src/main.rs".to_string(),
            )]);
            let ctx = ActionContext {
                buffer_id: lattice_protocol::ids::BufferId::new(1),
                cursor: lattice_protocol::position::Position::new(0, 0),
                selection: None,
                services: &services,
                events: &events,
                prompt_value: None,
                count: None,
                args,
                buffer_locals: None,
            };
            match handler(&ctx) {
                Some(Effect::OpenPicker { source, args, .. }) => {
                    assert_eq!(
                        source,
                        crate::picker_sources::REVISION_PICK_SOURCE,
                        "`{action}` picks a REVISION — a branch or tag as much \
                         as a commit. The commit-only picker cannot reach a \
                         file that lives on another branch, because it is not \
                         in this branch's history at all."
                    );
                    let line = args.first().map(String::as_str).unwrap_or("");
                    assert!(
                        line.starts_with(ex_command),
                        "`{action}` must run `{ex_command}`, got {line:?}"
                    );
                    assert!(
                        line.contains("{}"),
                        "`{action}` builds `{line}` — without a `{{}}` the \
                         revision is appended after the path, which opens a \
                         file named after a sha"
                    );
                    assert!(
                        line.contains("src/main.rs"),
                        "`{action}` must carry the target path: {line:?}"
                    );
                }
                other => panic!("`{action}` should open the commit picker, got {other:?}"),
            }
        }
    }

    /// MG.23b — `S` stages tracked modifications ONLY.
    ///
    /// `add --update` and not `add --all`: "stage everything" quietly
    /// adding a file git was never told about is how build artefacts and
    /// secrets get committed. Magit reaches the include-untracked
    /// behaviour behind a prefix argument; until that exists the
    /// explicit path is `s` on the Untracked entry.
    #[test]
    fn stage_all_stages_tracked_modifications_not_untracked_files() {
        let argv = RemoteOp::STAGE_ALL.argv(&lattice_grammar::Args::None);
        assert_eq!(argv, vec!["add", "--update"]);
        assert!(
            !argv.iter().any(|a| a == "--all" || a == "-A"),
            "an untracked sweep must be opt-in, never the default: {argv:?}"
        );
    }

    /// `U` is a bare `git reset`: index back to HEAD, working tree
    /// untouched. That is what makes it safe to fire without asking —
    /// nothing is lost and every change is still there to re-stage.
    #[test]
    fn unstage_all_resets_the_index_and_leaves_the_working_tree() {
        let argv = RemoteOp::UNSTAGE_ALL.argv(&lattice_grammar::Args::None);
        assert_eq!(argv, vec!["reset", "--quiet"]);
        assert!(
            !argv.iter().any(|a| a == "--hard" || a == "--merge"),
            "a reset that touches the working tree would need MG.12's \
             confirm, and would not belong on an unprompted key: {argv:?}"
        );
    }

    /// Neither takes a target, which is precisely why they could land
    /// ahead of `A` / `_` / `O` — those act on the commit at the cursor,
    /// and the root dispatch has no cursor context.
    #[test]
    fn the_repo_wide_index_ops_take_no_arguments() {
        assert!(RemoteOp::STAGE_ALL.arg_specs().is_empty());
        assert!(RemoteOp::UNSTAGE_ALL.arg_specs().is_empty());
    }

    /// MG.20 — a commit operation appends its target.
    #[test]
    fn a_commit_op_appends_the_commit_to_its_argv() {
        assert_eq!(
            CommitOp::CHERRY_PICK.argv("a1b2c3d"),
            vec!["cherry-pick", "a1b2c3d"]
        );
        assert_eq!(
            CommitOp::RESET_HARD.argv("a1b2c3d"),
            vec!["reset", "--hard", "a1b2c3d"]
        );
    }

    /// Only `--hard` asks. `--soft` and `--mixed` keep your changes —
    /// a prompt on those would be noise that trains you to dismiss the
    /// one that matters.
    #[test]
    fn only_the_destructive_reset_asks_first() {
        assert!(CommitOp::RESET_HARD.confirm_action.is_some());
        assert!(CommitOp::RESET_SOFT.confirm_action.is_none());
        assert!(CommitOp::RESET_MIXED.confirm_action.is_none());
        assert!(CommitOp::REVERT.confirm_action.is_none());
        assert!(CommitOp::CHERRY_PICK.confirm_action.is_none());
    }

    /// Revert never lets git open `$EDITOR` for the message — inside
    /// lattice that hangs the operation on a prompt the user has no way to
    /// answer. CC.4: it stops before committing instead, and the commit
    /// buffer is where the message is written.
    #[test]
    fn revert_does_not_open_an_editor() {
        assert!(
            CommitOp::REVERT.args.contains(&"--no-commit"),
            "revert must not block on $EDITOR"
        );
        assert!(CommitOp::REVERT.composes());
    }

    /// Every destructive commit op's confirm target must be a real
    /// registered `-execute` action — `confirm::ask` debug-asserts the
    /// pairing, so a typo here fails loudly for the author instead of
    /// quietly for the user.
    #[test]
    fn the_hard_reset_confirm_targets_its_execute_half() {
        assert_eq!(
            CommitOp::RESET_HARD.confirm_action,
            Some("action:magit-reset-hard-execute")
        );
    }

    /// MG.17a — the flag table drives argv, and only when enabled.
    #[test]
    fn argv_appends_exactly_the_enabled_flags_in_schema_order() {
        use lattice_grammar::{ArgValue, Args};
        let op = RemoteOp::PUSH;
        assert_eq!(op.argv(&Args::None), vec!["push"], "no args = bare push");
        assert_eq!(
            op.argv(&Args::List(vec![
                ArgValue::Bool(false),
                ArgValue::Bool(false)
            ])),
            vec!["push"]
        );
        assert_eq!(
            op.argv(&Args::List(vec![
                ArgValue::Bool(true),
                ArgValue::Bool(false)
            ])),
            vec!["push", "--force-with-lease"]
        );
        assert_eq!(
            op.argv(&Args::List(vec![
                ArgValue::Bool(true),
                ArgValue::Bool(true)
            ])),
            vec!["push", "--force-with-lease", "--set-upstream"]
        );
    }

    /// A bare chord press (no transient, no args) must behave exactly
    /// as it did before flags existed — this is the regression that
    /// would break every existing `C-c g F` muscle memory.
    #[test]
    fn an_argless_invocation_runs_the_unflagged_command() {
        use lattice_grammar::Args;
        for op in [
            RemoteOp::PULL,
            RemoteOp::PUSH,
            RemoteOp::FETCH,
            RemoteOp::STASH,
        ] {
            assert_eq!(
                op.argv(&Args::None),
                op.args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                "`{}` with no args must be the bare command",
                op.what
            );
        }
    }

    /// The preview and the run must agree. A preview that renders a
    /// different command than the one that executes is worse than no
    /// preview — it actively misleads before a push.
    #[test]
    fn the_preview_string_matches_the_argv_that_will_run() {
        use lattice_grammar::{ArgValue, Args};
        let op = RemoteOp::FETCH;
        for (all, prune) in [(false, false), (true, false), (false, true), (true, true)] {
            let args = Args::List(vec![ArgValue::Bool(all), ArgValue::Bool(prune)]);
            let preview = op.preview(&|name| match name {
                "all" => Some(all.to_string()),
                "prune" => Some(prune.to_string()),
                _ => None,
            });
            let from_argv = format!("git {}", op.argv(&args).join(" "));
            assert_eq!(preview, from_argv, "preview must render what runs");
        }
    }

    /// Push force-pushes with `--force-with-lease`, never bare
    /// `--force`. Pinned deliberately: the difference is whether a
    /// colleague's commits survive when the remote moved under you.
    #[test]
    fn force_push_uses_force_with_lease() {
        let force = RemoteOp::PUSH.flags[0];
        assert_eq!(force.arg, "--force-with-lease");
        assert!(
            !RemoteOp::PUSH.flags.iter().any(|f| f.arg == "--force"),
            "bare --force must not be offered"
        );
    }

    /// MG.17b — a value argument contributes `-m <text>`, and only
    /// when actually set. An unset value must contribute NOTHING, not
    /// an empty string: `git stash push -m ""` labels the stash with
    /// an empty message, which is worse than no label.
    #[test]
    fn a_value_argument_contributes_only_when_set() {
        use lattice_grammar::{ArgValue, Args};
        let op = RemoteOp::STASH;
        // slots: [include-untracked: Bool, message: String]
        assert_eq!(
            op.argv(&Args::List(vec![
                ArgValue::Bool(false),
                ArgValue::String(String::new())
            ])),
            vec!["stash", "push"],
            "an empty message must not reach git at all"
        );
        assert_eq!(
            op.argv(&Args::List(vec![
                ArgValue::Bool(false),
                ArgValue::String("wip: parser".into())
            ])),
            vec!["stash", "push", "-m", "wip: parser"],
            "the message is one argv entry, spaces and all"
        );
        assert_eq!(
            op.argv(&Args::List(vec![
                ArgValue::Bool(true),
                ArgValue::String("wip".into())
            ])),
            vec!["stash", "push", "--include-untracked", "-m", "wip"],
            "a flag and a value compose in schema order"
        );
    }

    /// A message with spaces must survive as ONE argument. Passing it
    /// unsplit is the whole reason argv is a `Vec<String>` rather than
    /// a formatted string.
    #[test]
    fn a_multi_word_message_stays_a_single_argv_entry() {
        use lattice_grammar::{ArgValue, Args};
        let argv = RemoteOp::STASH.argv(&Args::List(vec![
            ArgValue::Bool(false),
            ArgValue::String("refactor the parser and fix tests".into()),
        ]));
        assert_eq!(argv.last().unwrap(), "refactor the parser and fix tests");
        assert_eq!(argv.len(), 4, "push + -m + the message, not one word each");
    }

    /// The preview quotes a value so a multi-word message doesn't read
    /// as several arguments in the menu.
    #[test]
    fn the_preview_quotes_a_value_argument() {
        let preview = RemoteOp::STASH.preview(&|name| match name {
            "message" => Some("wip: two words".to_string()),
            _ => None,
        });
        assert_eq!(preview, r#"git stash push -m "wip: two words""#);
    }

    /// `arg_specs` is the ex-command's schema and must line up 1:1 with
    /// the flag table the transient and argv builder read — the whole
    /// point of one definition.
    #[test]
    fn arg_specs_mirror_the_flag_table_positionally() {
        for op in [
            RemoteOp::PULL,
            RemoteOp::PUSH,
            RemoteOp::FETCH,
            RemoteOp::STASH,
        ] {
            let specs = op.arg_specs();
            assert_eq!(specs.len(), op.flags.len(), "`{}` schema length", op.what);
            for (spec, flag) in specs.iter().zip(op.flags) {
                assert_eq!(spec.name.as_ref(), flag.name);
                let expected = match flag.kind {
                    RemoteArgKind::Flag => lattice_grammar::ArgKind::Bool,
                    RemoteArgKind::Value { .. } | RemoteArgKind::ValueJoined { .. } => {
                        lattice_grammar::ArgKind::String
                    }
                };
                assert_eq!(spec.kind, expected, "`{}` slot `{}`", op.what, flag.name);
            }
        }
    }

    #[test]
    fn base_branch_from_prompt_buffer_name_extracts_the_stashed_base() {
        assert_eq!(
            base_branch_from_prompt_buffer_name("*magit:branch-create-from:feature/foo*"),
            Some("feature/foo".to_string())
        );
    }

    #[test]
    fn base_branch_from_prompt_buffer_name_rejects_an_empty_base() {
        assert_eq!(
            base_branch_from_prompt_buffer_name("*magit:branch-create-from:*"),
            None
        );
    }

    #[test]
    fn base_branch_from_prompt_buffer_name_rejects_unrelated_names() {
        assert_eq!(base_branch_from_prompt_buffer_name("*magit:status*"), None);
        assert_eq!(base_branch_from_prompt_buffer_name("*prompt*"), None);
    }
}

#[cfg(test)]
mod task_labels {
    use super::{CommitOp, RemoteOp, short_rev};

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    /// NC.4: a burst of pushes must say which is which.
    #[test]
    fn a_push_label_names_its_destination_and_its_kind() {
        let p = RemoteOp::PUSH;
        assert_eq!(p.label(&argv(&["push"])), "push");
        assert_eq!(
            p.label(&argv(&["push", "origin", "main"])),
            "push to origin/main"
        );
        assert_eq!(
            p.label(&argv(&["push", "--force-with-lease", "origin", "main"])),
            "force-push to origin/main"
        );
        assert_eq!(p.label(&argv(&["push", "--tags"])), "push tags");
        assert_eq!(p.label(&argv(&["push", "--dry-run"])), "push (dry run)");
        assert_eq!(
            p.label(&argv(&["push", "origin", "HEAD:refs/for/main"])),
            "push to origin HEAD:refs/for/main",
            "a refspec is shown as typed, not joined into a path"
        );
    }

    #[test]
    fn fetch_and_pull_labels_name_their_source() {
        assert_eq!(
            RemoteOp::FETCH.label(&argv(&["fetch", "--all", "--prune"])),
            "fetch all remotes"
        );
        assert_eq!(
            RemoteOp::FETCH.label(&argv(&["fetch", "upstream"])),
            "fetch upstream"
        );
        assert_eq!(
            RemoteOp::PULL.label(&argv(&["pull", "--rebase"])),
            "pull and rebase"
        );
        assert_eq!(
            RemoteOp::PULL.label(&argv(&["pull", "--ff-only", "origin", "dev"])),
            "pull origin/dev"
        );
    }

    /// The subcommand word of `stash push` is not a destination, and the
    /// message is how a stash is recognised later.
    #[test]
    fn a_stash_label_carries_its_message() {
        assert_eq!(
            RemoteOp::STASH.label(&argv(&["stash", "push"])),
            "stash changes"
        );
        assert_eq!(
            RemoteOp::STASH.label(&argv(&["stash", "push", "-u", "-m", "wip"])),
            "stash changes \u{201c}wip\u{201d}"
        );
    }

    /// No label is raw git syntax, and none is shared: a label that
    /// reads like a flag, or two operations that read the same, is the
    /// ambiguity NC.4 removes.
    #[test]
    fn remote_op_labels_are_plain_and_distinct() {
        let ops = [
            RemoteOp::PULL,
            RemoteOp::PUSH,
            RemoteOp::FETCH,
            RemoteOp::CHERRY_PICK_CONTINUE,
            RemoteOp::CHERRY_PICK_SKIP,
            RemoteOp::CHERRY_PICK_ABORT,
            RemoteOp::REVERT_CONTINUE,
            RemoteOp::REVERT_SKIP,
            RemoteOp::REVERT_ABORT,
            RemoteOp::MERGE_CONTINUE,
            RemoteOp::MERGE_ABORT,
            RemoteOp::REBASE_CONTINUE,
            RemoteOp::REBASE_SKIP,
            RemoteOp::REBASE_ABORT,
            RemoteOp::NOTES_PRUNE,
            RemoteOp::NOTES_MERGE_COMMIT,
            RemoteOp::NOTES_MERGE_ABORT,
            RemoteOp::AM_CONTINUE,
            RemoteOp::AM_SKIP,
            RemoteOp::AM_ABORT,
            RemoteOp::STAGE_ALL,
            RemoteOp::UNSTAGE_ALL,
            RemoteOp::STASH_KEEP_INDEX,
            RemoteOp::STASH_STAGED,
            RemoteOp::STASH,
        ];
        let mut seen = std::collections::HashSet::new();
        for op in ops {
            assert!(!op.what.contains("--"), "`{}` reads like a flag", op.what);
            assert!(!op.doing.contains("--"), "`{}` reads like a flag", op.doing);
            assert!(seen.insert(op.what), "`{}` is shared", op.what);
        }
    }

    #[test]
    fn commit_op_labels_are_plain_and_distinct() {
        let ops = [
            CommitOp::REVERT,
            CommitOp::CHERRY_PICK,
            CommitOp::RESET_WORKTREE,
            CommitOp::REVERT_CHANGES,
            CommitOp::CHERRY_PICK_APPLY,
            CommitOp::RESET_SOFT,
            CommitOp::RESET_MIXED,
            CommitOp::RESET_HARD,
            CommitOp::RESET_KEEP,
            CommitOp::RESET_INDEX,
            CommitOp::COMMIT_FIXUP,
            CommitOp::COMMIT_SQUASH,
        ];
        let mut seen = std::collections::HashSet::new();
        for op in ops {
            assert!(!op.label.contains("--"), "`{}` reads like a flag", op.label);
            assert!(seen.insert(op.label), "`{}` is shared", op.label);
        }
    }

    /// NC.4b: the merge flavours leave the repository in different
    /// states, so each names the branch and none reads like another.
    #[test]
    fn merge_flavours_read_differently() {
        use super::merge_label;
        let labels = [
            merge_label("merge", "feature"),
            merge_label("no-commit", "feature"),
            merge_label("squash", "feature"),
        ];
        assert!(labels.iter().all(|l| l.contains("feature")), "{labels:?}");
        assert_eq!(
            labels
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            3
        );
    }

    #[test]
    fn patch_labels_name_what_they_touch() {
        use super::{am_label, format_patch_label};
        assert_eq!(
            am_label(&argv(&["am", "--3way", "0001-fix.patch"])),
            "apply patch 0001-fix.patch"
        );
        assert_eq!(
            am_label(&argv(&["am", "a.patch", "b.patch"])),
            "apply 2 patches"
        );
        assert_eq!(
            format_patch_label(&argv(&["format-patch", "-o", "/r", "main..feature"])),
            "write patches for main..feature"
        );
    }

    #[test]
    fn a_one_commit_rebase_names_the_commit_and_the_verb() {
        use super::rebase_verb_label;
        let sha = "3f2a1c09b8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f3";
        assert_eq!(rebase_verb_label("edit", sha), "rebase to edit 3f2a1c0");
        assert_eq!(rebase_verb_label("drop", sha), "drop 3f2a1c0 from history");
    }

    /// NC.6: the culprit is named; an ongoing step names the next
    /// commit and how far is left.
    #[test]
    fn a_bisect_summary_names_the_commit() {
        use super::bisect_summary;
        use lattice_vcs::BisectStep;
        let sha = "4408d81987933a1275554215cacb0eb9b26df0ce".to_string();
        assert_eq!(
            bisect_summary(&BisectStep::Found {
                commit: sha.clone(),
                subject: "c5".into()
            }),
            "first bad commit is 4408d81 c5"
        );
        assert_eq!(
            bisect_summary(&BisectStep::Testing {
                commit: sha,
                subject: "c6".into(),
                revisions_left: Some(1),
                steps: Some(1),
            }),
            "now testing 4408d81 c6, 1 left (about 1 more)"
        );
    }

    #[test]
    fn bisect_steps_read_as_steps() {
        use super::bisect_label;
        assert_eq!(bisect_label("good"), "mark the bisect commit good");
        assert_eq!(bisect_label("start"), "start bisecting");
        assert_eq!(bisect_label("reset"), "end the bisect");
    }

    #[test]
    fn a_full_sha_is_shortened_and_a_ref_is_not() {
        assert_eq!(
            short_rev("3f2a1c09b8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f3"),
            "3f2a1c0"
        );
        assert_eq!(
            short_rev("feature/very-long-name"),
            "feature/very-long-name"
        );
        assert_eq!(short_rev("HEAD~2"), "HEAD~2");
    }
}

#[cfg(test)]
mod run_remote_op_reports {
    use super::{RemoteOp, resolve_push_destination, resolve_upstream, run_remote_op};
    use std::path::Path;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(ok, "git {args:?}");
    }

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    /// A repository where merging `other` into `main` conflicts on a.txt.
    fn conflicted() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        let d = dir.path();
        git(d, &["init", "-q", "-b", "main"]);
        // In the repo's own config, not only the helper's environment: the
        // merge under test is run by `run_remote_op`, which does not carry
        // the `GIT_*` variables, and a machine with no global identity (a CI
        // runner) answers "Please tell me who you are" instead of CONFLICT.
        git(d, &["config", "user.name", "t"]);
        git(d, &["config", "user.email", "t@t"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        std::fs::write(d.join("a.txt"), "base\n").expect("write");
        git(d, &["add", "a.txt"]);
        git(d, &["commit", "-q", "-m", "base"]);
        git(d, &["checkout", "-q", "-b", "other"]);
        std::fs::write(d.join("a.txt"), "other\n").expect("write");
        git(d, &["commit", "-q", "-am", "other"]);
        git(d, &["checkout", "-q", "main"]);
        std::fs::write(d.join("a.txt"), "main\n").expect("write");
        git(d, &["commit", "-q", "-am", "main"]);
        dir
    }

    /// NC.3, against real git: the conflict is on stdout and stderr is
    /// empty, which is what made this read `merge failed: ` before.
    #[test]
    fn a_real_merge_conflict_reports_the_conflict() {
        let dir = conflicted();
        let err = run_remote_op(dir.path(), &argv(&["merge", "--no-edit", "other"]))
            .expect_err("the merge conflicts");
        let first = err.lines().next().unwrap_or_default();
        assert!(first.starts_with("CONFLICT"), "{err}");
        // NC.4d: and it is reported as stopped, not failed — the merge
        // is in progress, waiting for the user.
        let outcome = super::TaskResult::from(Err(err));
        assert!(
            matches!(&outcome, super::TaskResult::Stopped(why) if why.starts_with("CONFLICT")),
            "a conflict must be a stop, got {outcome:?}"
        );
    }

    /// A bare origin, a clone of it on `main` tracking `origin/main`, and a
    /// new local branch `feature` with no upstream — the branch
    /// `C-c g p -u p` could not push.
    fn new_branch_without_upstream() -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().expect("temp dir");
        git(root.path(), &["init", "-q", "--bare", "origin.git"]);
        git(root.path(), &["clone", "-q", "origin.git", "work"]);
        let work = root.path().join("work");
        git(&work, &["config", "user.email", "t@example.invalid"]);
        git(&work, &["config", "user.name", "t"]);
        git(&work, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(&work, &["push", "-q", "-u", "origin", "HEAD:main"]);
        git(&work, &["checkout", "-q", "-b", "feature"]);
        git(&work, &["commit", "-q", "--allow-empty", "-m", "feature"]);
        (root, work)
    }

    #[test]
    fn a_branch_without_an_upstream_pushes_to_its_only_remote() {
        let (_root, work) = new_branch_without_upstream();
        assert_eq!(
            resolve_push_destination(&work),
            Ok(Some("origin feature".to_string()))
        );
        // The argv the `p` row now runs, with `-u`: it pushes, and the
        // branch has an upstream afterwards.
        let mut push = argv(&["push", "--set-upstream"]);
        push.extend(argv(&["origin", "feature"]));
        assert_eq!(
            RemoteOp::PUSH.label(&push),
            "push to origin/feature",
            "the report names the branch, not `HEAD`"
        );
        run_remote_op(&work, &push).expect("the push succeeds");
        assert_eq!(resolve_upstream(&work).as_deref(), Some("origin feature"));
        // Now it has one, git resolves the destination itself again.
        assert_eq!(resolve_push_destination(&work), Ok(None));
    }

    #[test]
    fn the_push_remote_git_is_configured_with_wins_and_several_remotes_are_not_guessed() {
        let (root, work) = new_branch_without_upstream();
        git(root.path(), &["init", "-q", "--bare", "fork.git"]);
        git(
            &work,
            &[
                "remote",
                "add",
                "fork",
                &root.path().join("fork.git").to_string_lossy(),
            ],
        );
        let err = resolve_push_destination(&work).expect_err("two remotes, none configured");
        assert!(err.contains("push elsewhere"), "{err}");

        git(&work, &["config", "remote.pushDefault", "fork"]);
        assert_eq!(
            resolve_push_destination(&work),
            Ok(Some("fork feature".to_string()))
        );
        git(&work, &["config", "branch.feature.pushRemote", "origin"]);
        assert_eq!(
            resolve_push_destination(&work),
            Ok(Some("origin feature".to_string())),
            "the branch's own pushRemote outranks remote.pushDefault, as in git"
        );
    }

    /// `resolve_upstream` reads its own stdout: the report shape
    /// `run_remote_op` now returns would have split into garbage.
    #[test]
    fn upstream_resolution_still_reads_a_plain_value() {
        let origin = conflicted();
        let clone = tempfile::tempdir().expect("temp dir");
        git(
            clone.path(),
            &["clone", "-q", "--", &origin.path().to_string_lossy(), "c"],
        );
        assert_eq!(
            resolve_upstream(&clone.path().join("c")).as_deref(),
            Some("origin main")
        );
    }
}

#[cfg(test)]
mod task_scope_tests {
    use super::task_scope;
    use std::path::Path;

    /// The static set is shared by every test in the binary, so each
    /// test invents basenames nobody else uses.
    #[test]
    fn a_lone_repository_is_named_by_its_basename() {
        assert_eq!(
            task_scope(Path::new("/tmp/nc2-lone/nc2-solo")).as_deref(),
            Some("nc2-solo")
        );
    }

    /// Two checkouts sharing a basename would make two notifications
    /// read the same, so once both have reported, both are qualified.
    #[test]
    fn a_shared_basename_is_qualified_by_its_parent() {
        let work = Path::new("/tmp/nc2-work/nc2-api");
        let oss = Path::new("/tmp/nc2-oss/nc2-api");
        assert_eq!(task_scope(work).as_deref(), Some("nc2-api"));
        assert_eq!(task_scope(oss).as_deref(), Some("nc2-oss/nc2-api"));
        assert_eq!(
            task_scope(work).as_deref(),
            Some("nc2-work/nc2-api"),
            "and the first one stops using the bare name too"
        );
    }

    #[test]
    fn an_empty_workdir_has_no_scope() {
        assert_eq!(task_scope(Path::new("")), None);
    }
}

#[cfg(test)]
mod reactive_refresh {
    use super::invalidates_a_magit_view;
    use lattice_protocol::event::{Event, TaskOutcome};

    fn finished(source: &str) -> Event {
        Event::BackgroundTaskFinished {
            source: source.to_string(),
            scope: None,
            label: "push".to_string(),
            outcome: TaskOutcome::Succeeded {
                summary: "done".to_string(),
            },
        }
    }

    /// The whole point: a magit mutation reported by ANY surface — the
    /// branch view, a transient row, an ex-command, another pane —
    /// invalidates this buffer, so it refreshes without the user
    /// pressing `gr`.
    #[test]
    fn a_magit_task_invalidates_the_view() {
        assert!(invalidates_a_magit_view(&finished("magit")));
    }

    /// And nothing else does. An LSP request or a compilation
    /// finishing publishes the same event KIND and says nothing about
    /// the repository; refreshing on those would run `git status`
    /// every time a build ended.
    #[test]
    fn another_subsystems_task_does_not() {
        for source in ["lsp", "compilation", "plugin", ""] {
            assert!(
                !invalidates_a_magit_view(&finished(source)),
                "{source:?} must not trigger a magit refresh"
            );
        }
    }
}

/// CG.7: a remote op triggered again is decided by what the re-trigger asks
/// for (`cancellation.md` §9), proven against real git. A `pre-receive`
/// hook that sleeps makes the push slow enough to re-trigger into.
#[cfg(all(test, unix))]
mod keyed_remote_ops {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use lattice_grammar::{ArgValue, Args};
    use lattice_protocol::event::{Event, EventKind, TaskOutcome};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The cancel service and the bus are process-wide in magit (set once,
    /// at install); every test in this binary shares them, and tells its
    /// own events apart by repository.
    fn installed() -> Arc<lattice_runtime::EventBus> {
        set_foreground_cancel(Arc::new(lattice_mode::ForegroundCancel::default()));
        if event_bus().is_none() {
            set_event_bus(Arc::new(lattice_runtime::EventBus::new()));
        }
        event_bus().unwrap()
    }

    /// A clone named `name` with an unpushed commit, whose origin takes
    /// `secs` to accept a push. Named per test: the bus labels a repository
    /// by its directory name, qualified once two share one, so two tests
    /// cloning into `work` would see each other's label change under them.
    fn slow_origin(name: &str, secs: u32) -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "--bare", "origin.git"]);
        git(root.path(), &["clone", "-q", "origin.git", name]);
        let work = root.path().join(name);
        // The local branch is named `main` explicitly, to match the upstream
        // below. Left to git it takes `init.defaultBranch` — `master` on CI
        // — and git's default `push.default=simple` then refuses the plain
        // push this fixture exists to make: "The upstream branch of your
        // current branch does not match the name of your current branch".
        git(&work, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        git(&work, &["config", "user.email", "t@example.invalid"]);
        git(&work, &["config", "user.name", "t"]);
        git(&work, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(&work, &["push", "-q", "-u", "origin", "HEAD:main"]);
        git(&work, &["commit", "-q", "--allow-empty", "-m", "unpushed"]);
        let hook = root.path().join("origin.git/hooks/pre-receive");
        std::fs::write(&hook, format!("#!/bin/sh\nsleep {secs}\n")).unwrap();
        Command::new("chmod")
            .args(["+x"])
            .arg(&hook)
            .status()
            .unwrap();
        (root, work)
    }

    /// Every `BackgroundTaskFinished` for `work`'s repository within `wait`.
    async fn finished(
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<Event>,
        work: &Path,
        wait: Duration,
    ) -> Vec<TaskOutcome> {
        let scope = task_scope(work);
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + wait;
        while let Ok(Some(event)) = tokio::time::timeout_at(deadline, rx.recv()).await {
            if let Event::BackgroundTaskFinished {
                scope: s, outcome, ..
            } = event
                && s == scope
            {
                seen.push(outcome);
            }
        }
        seen
    }

    fn subscribe(bus: &lattice_runtime::EventBus) -> tokio::sync::mpsc::UnboundedReceiver<Event> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        bus.subscribe(
            lattice_runtime::EventFilter::kind(EventKind::BackgroundTaskFinished),
            lattice_runtime::SubscriptionTarget::Channel(tx),
        );
        rx
    }

    fn echo_text(effect: &Effect) -> &str {
        match effect {
            Effect::Echo { text, .. } => text,
            other => panic!("expected an echo, got {other:?}"),
        }
    }

    /// The case that started CG: a double-pressed push. The second press
    /// is refused and says so; the first carries on and is the only one
    /// to report — no restart, no rejected ref race.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_double_pressed_push_runs_once() {
        let bus = installed();
        let mut rx = subscribe(&bus);
        let (_root, work) = slow_origin("cg7-double-press", 2);

        let first = spawn_remote_op_to(
            work.clone(),
            RemoteOp::PUSH,
            &Args::None,
            RemoteTarget::Configured,
            None,
            None,
        );
        assert!(!echo_text(&first).contains("already running"));
        let second = spawn_remote_op_to(
            work.clone(),
            RemoteOp::PUSH,
            &Args::None,
            RemoteTarget::Configured,
            None,
            None,
        );
        assert!(
            echo_text(&second).contains("push is already running in"),
            "{}",
            echo_text(&second)
        );

        let outcomes = finished(&mut rx, &work, Duration::from_secs(8)).await;
        assert_eq!(outcomes.len(), 1, "one push ran: {outcomes:?}");
        assert!(
            matches!(outcomes[0], TaskOutcome::Succeeded { .. }),
            "{outcomes:?}"
        );
    }

    /// A push re-run with a new flag is a new question: the run in flight
    /// is stopped without reporting, and the new one is what reports.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_push_re_run_with_a_new_flag_supersedes_the_first() {
        let bus = installed();
        let mut rx = subscribe(&bus);
        let (_root, work) = slow_origin("cg7-new-flag", 2);

        let _first = spawn_remote_op_to(
            work.clone(),
            RemoteOp::PUSH,
            &Args::None,
            RemoteTarget::Configured,
            None,
            None,
        );
        let forced = spawn_remote_op_to(
            work.clone(),
            RemoteOp::PUSH,
            &Args::List(vec![ArgValue::Bool(true), ArgValue::Bool(false)]),
            RemoteTarget::Configured,
            None,
            None,
        );
        assert!(!echo_text(&forced).contains("already running"));

        let outcomes = finished(&mut rx, &work, Duration::from_secs(8)).await;
        assert_eq!(
            outcomes.len(),
            1,
            "the superseded push reports nothing: {outcomes:?}"
        );
        // …and the one report is the new push's, which succeeded. Counting
        // alone passed on CI while every push in this fixture was failing.
        assert!(
            matches!(outcomes[0], TaskOutcome::Succeeded { .. }),
            "{outcomes:?}"
        );
    }

    /// Pull is unsafe to kill (its merge half): a re-trigger is refused
    /// even when its flags differ.
    #[test]
    fn pull_refuses_a_re_trigger_even_with_new_flags() {
        installed();
        let dir = tempfile::tempdir().unwrap();
        let key = |args: &Args| {
            remote_task_key(
                RemoteOp::PULL,
                dir.path(),
                RemoteTarget::Configured,
                None,
                &RemoteOp::PULL.argv(args),
            )
        };
        let _running = begin_task(key(&Args::None)).unwrap();
        let rebase = Args::List(vec![ArgValue::Bool(true), ArgValue::Bool(false)]);
        assert!(begin_task(key(&rebase)).is_err());
    }

    /// Different destinations are different tasks: a push to a prompted
    /// remote does not refuse, or stop, a push to the configured one.
    #[test]
    fn a_push_elsewhere_is_another_task() {
        installed();
        let dir = tempfile::tempdir().unwrap();
        let argv = RemoteOp::PUSH.argv(&Args::None);
        let configured = begin_task(remote_task_key(
            RemoteOp::PUSH,
            dir.path(),
            RemoteTarget::Configured,
            None,
            &argv,
        ))
        .unwrap()
        .unwrap();
        let elsewhere = begin_task(remote_task_key(
            RemoteOp::PUSH,
            dir.path(),
            RemoteTarget::Prompted,
            Some("fork main"),
            &argv,
        ));
        assert!(elsewhere.is_ok());
        assert!(configured.is_current());
    }
}

/// CG.7b: magit's repository mutations — the same one again is refused;
/// different ones on one repository run one after another, never at once
/// (decided with Dhruva, 2026-10-20: git allows one index writer, and
/// rapid `s s s` across files raced on `.git/index.lock`).
#[cfg(test)]
mod keyed_repo_tasks {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    fn installed() {
        set_foreground_cancel(Arc::new(lattice_mode::ForegroundCancel::default()));
    }

    type Spans = Arc<Mutex<Vec<(&'static str, Instant, Instant)>>>;

    /// Work that records when it ran, and takes long enough to overlap
    /// with anything that ran beside it.
    fn timed(
        spans: &Spans,
        name: &'static str,
    ) -> impl FnOnce(&std::path::Path) -> Result<String, String> + use<> {
        let spans = spans.clone();
        move |_| {
            let start = Instant::now();
            std::thread::sleep(Duration::from_millis(150));
            spans.lock().unwrap().push((name, start, Instant::now()));
            Ok(String::new())
        }
    }

    async fn settle(spans: &Spans, n: usize) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while spans.lock().unwrap().len() < n && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn different_operations_on_one_repository_take_turns() {
        installed();
        let repo = tempfile::tempdir().unwrap();
        let spans: Spans = Arc::default();
        for (identity, name) in [("add a.rs", "a"), ("add b.rs", "b"), ("add c.rs", "c")] {
            assert!(
                spawn_repo_task(
                    repo.path().to_path_buf(),
                    identity,
                    format!("stage {name}"),
                    timed(&spans, name)
                )
                .is_ok(),
                "a different operation is not refused"
            );
        }
        settle(&spans, 3).await;
        let mut spans = spans.lock().unwrap().clone();
        assert_eq!(spans.len(), 3, "all three ran");
        spans.sort_by_key(|s| s.1);
        assert_eq!(
            spans.iter().map(|s| s.0).collect::<Vec<_>>(),
            ["a", "b", "c"],
            "in the order they were triggered — `s` then `u` must not unstage first"
        );
        for pair in spans.windows(2) {
            assert!(
                pair[1].1 >= pair[0].2,
                "{} started before {} finished — the index has one writer",
                pair[1].0,
                pair[0].0
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn other_repositories_do_not_wait() {
        installed();
        let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let spans: Spans = Arc::default();
        spawn_repo_task(
            one.path().to_path_buf(),
            "add a.rs",
            "stage a".into(),
            timed(&spans, "one"),
        )
        .unwrap();
        spawn_repo_task(
            two.path().to_path_buf(),
            "add a.rs",
            "stage a".into(),
            timed(&spans, "two"),
        )
        .unwrap();
        settle(&spans, 2).await;
        let spans = spans.lock().unwrap().clone();
        let (a, b) = (spans[0], spans[1]);
        assert!(
            b.1 < a.2 || a.1 < b.2,
            "two repositories run side by side: {spans:?}"
        );
    }

    /// The same operation again is refused — while it runs, and while it
    /// is still waiting its turn — and the one in flight carries on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_same_operation_again_is_refused() {
        installed();
        let repo = tempfile::tempdir().unwrap();
        let spans: Spans = Arc::default();
        spawn_repo_task(
            repo.path().to_path_buf(),
            "add a.rs",
            "stage a.rs".into(),
            timed(&spans, "a"),
        )
        .unwrap();
        // Queued behind `a`, not yet running.
        spawn_repo_task(
            repo.path().to_path_buf(),
            "add b.rs",
            "stage b.rs".into(),
            timed(&spans, "b"),
        )
        .unwrap();
        for identity in ["add a.rs", "add b.rs"] {
            let refused = spawn_repo_task(
                repo.path().to_path_buf(),
                identity,
                format!("stage {}", &identity[4..]),
                timed(&spans, "again"),
            )
            .unwrap_err();
            let Effect::Echo { text, .. } = refused else {
                panic!("a refusal is an echo");
            };
            assert!(text.contains("is already running in"), "{text}");
        }
        settle(&spans, 2).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        let names: Vec<_> = spans.lock().unwrap().iter().map(|s| s.0).collect();
        assert_eq!(
            names,
            ["a", "b"],
            "each ran once; the refused triggers never did"
        );

        // Finished, it can run again.
        let again: Spans = Arc::default();
        spawn_repo_task(
            repo.path().to_path_buf(),
            "add a.rs",
            "stage a.rs".into(),
            timed(&again, "a"),
        )
        .unwrap();
        settle(&again, 1).await;
        assert_eq!(again.lock().unwrap().len(), 1);
    }

    /// The view helpers' piece (CG.7b-ii): `begin` refuses the same
    /// operation while it is let through, admits a different one, and
    /// `run` does the work — after which the same one may begin again.
    #[test]
    fn a_repo_mutation_refuses_its_repeat_until_it_has_run() {
        installed();
        let repo = tempfile::tempdir().unwrap();
        let stage = RepoMutation::begin(repo.path(), "stage hunk A", "stage hunk A").unwrap();
        let refused = RepoMutation::begin(repo.path(), "stage hunk A", "stage hunk A");
        assert!(refused.is_err(), "the same hunk again is refused");
        let other = RepoMutation::begin(repo.path(), "stage hunk B", "stage hunk B")
            .expect("a different hunk is let through, to wait its turn");

        assert_eq!(stage.run(|| 1), 1);
        assert_eq!(other.run(|| 2), 2, "its turn comes once the first has run");
        assert!(
            RepoMutation::begin(repo.path(), "stage hunk A", "stage hunk A").is_ok(),
            "done, it can run again"
        );
    }

    /// A turn given up unused never stalls the ones behind it — whether
    /// it was being served when dropped, or still waiting.
    #[test]
    fn an_abandoned_turn_is_skipped() {
        let repo = tempfile::tempdir().unwrap();
        let first = RepoTurn::reserve(repo.path());
        let second = RepoTurn::reserve(repo.path());
        let third = RepoTurn::reserve(repo.path());
        drop(second); // waiting, not serving: marked to skip
        drop(first); // serving: hands on, past `second`
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _writer = third.wait();
            tx.send(()).unwrap();
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("the third turn runs: neither abandoned turn stalled it");
    }
}
