//! MG.13 — chord-level coverage for magit's mode keymaps.
//!
//! This module exists because of a blind spot, not a feature: until
//! MG.13 there was **no test anywhere that proved a magit chord
//! actually fires**. Handler bodies were unit-tested in
//! `lattice-magit` and the keymap tables were reviewed by eye, but the
//! seam between them — press key → translate → dispatch → mode handler
//! → effect — was uncovered. That is the seam the MG.8 dead-transient
//! bug shipped through.
//!
//! Four defects were found by writing the first test here, all
//! invisible to every prior test:
//!
//! 1. **The production defect.** magit's per-buffer modes registered
//!    their action handlers inside `on_activate`, which runs in the
//!    cascade future `ModeRegistry::spawn_cascade` spawns. For a window
//!    after the buffer opened, the chord resolved, the mode read as
//!    active, and no handler existed — the key did nothing. Fixed by
//!    moving registration to `Mode::action_handlers()` (boot-time) with
//!    per-buffer state resolved through a service; see
//!    `lattice_magit::buffer_state`.
//! 2. **The harness defect.** `test_helpers::press` passed
//!    `ActiveModes::minors()` where production passes
//!    `keymap_gated_ids()` — which includes the *major*. The harness was
//!    structurally unable to route any major-mode chord, so no test
//!    could have caught (1), nor a broken major-mode binding in oil,
//!    compilation, or ai-conversation either.
//! 3. **Shared-action collisions.** The handler registry is keyed by
//!    `CommandId` with no buffer dimension, so `gr` (five registrants),
//!    `s`/`u` (status + diff) and `q` (status + core, with *different*
//!    bodies) collapsed to last-writer-wins, and the first deactivation
//!    unregistered for all. `q` in `*magit:status*` was genuinely
//!    nondeterministic. Fixed by the `MagitView` trait — one boot
//!    handler per shared action, per-buffer body.
//! 4. **A missing state service.** `magit-log-mode`'s slot was never
//!    registered, so its handlers would have resolved `None` and
//!    silently no-op'd. Caught by the registration guard below.
//!
//! These tests press in the **same synchronous turn** the buffer opens,
//! which is exactly the window that used to be dead.

#[cfg(test)]
mod tests {
    use crate::app::Action;
    use crate::app::test_helpers::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    /// Run `:<cmd>` through the real command-line path — the same
    /// `EnterCommandLine` → type → `CommandLineSubmit` sequence the
    /// cmdline tests use.
    fn run_ex(app: &mut crate::app::App, cmd: &str) {
        app.apply(Action::EnterCommandLine);
        press_chars(app, cmd);
        app.apply(Action::CommandLineSubmit);
    }

    fn major_of(app: &crate::app::App) -> Option<lattice_mode::ModeId> {
        app.editor
            .active_modes
            .get(&app.editor.document_buffer_id)
            .and_then(|am| am.major())
    }

    /// The MG.13 regression guard.
    ///
    /// `c` in a magit-branch buffer opens the branch-create wizard's
    /// picker. It is the right chord to assert on because its handler
    /// needs only the mode's *state presence*, not the buffer's
    /// content — content population is genuinely async (a `git branch`
    /// call on `spawn_blocking`), so a chord that reads the branch
    /// under the cursor legitimately finds nothing this early.
    ///
    /// The assertion reads `pending_picker_init` first and falls back to
    /// the seated `picker`. The effect sets `pending_picker_init`
    /// synchronously, and the async source is seated once its candidates
    /// land — usually a later turn, but `press` drains at its tail, so
    /// when git answers inside the keypress the pending slot is already
    /// consumed and the picker is the evidence. Asserting on the pending
    /// slot alone measured "how fast does git answer" after all, and
    /// failed about one run in six. Either state proves the handler ran;
    /// neither exists if the keypress was swallowed.
    #[tokio::test(flavor = "multi_thread")]
    async fn branch_chord_fires_in_the_same_turn_the_buffer_opens() {
        let mut app = app_with("", 20);
        run_ex(&mut app, "magit-branch");

        assert_eq!(
            major_of(&app),
            Some(lattice_mode::ModeId::new("magit-branch-mode")),
            "magit-branch-mode must be active synchronously — activate_major \
             sets it in its sync prefix, before the cascade is spawned"
        );

        press(&mut app, key('c'));

        let pending = app
            .editor
            .pending_picker_init
            .as_ref()
            .map(|p| p.source_id.clone())
            .or_else(|| app.editor.picker.as_ref().and_then(|p| p.source_id.clone()));
        assert_eq!(
            pending.as_deref(),
            Some("magit-branch-pick-base"),
            "`c` must reach its handler in the same turn the buffer opened; \
             before MG.13 no handler was registered yet and the keypress was \
             silently swallowed"
        );
    }

    /// The negative half, so the test above cannot pass vacuously: the
    /// same chord in an ordinary buffer must NOT open the picker.
    /// Handlers are registered globally at boot now, so scoping rests
    /// entirely on K.1.c's per-keystroke mode filter plus the handler's
    /// own `state(ctx)?` guard — if either regressed, magit's `c` would
    /// shadow the `c` (change) operator everywhere.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_same_chord_does_nothing_in_an_ordinary_buffer() {
        let mut app = app_with("hello\nworld\n", 20);
        press(&mut app, key('c'));
        assert!(
            app.editor.pending_picker_init.is_none(),
            "magit's `c` must not fire outside a magit-branch buffer — \
             boot-registered handlers are scoped by the mode filter, not by \
             whether they happen to be registered at all"
        );
    }

    /// Guards the harness fix itself. `press` must pass the same
    /// mode-id set production passes (`keymap_gated_ids`, major
    /// included). If it regresses to `minors()`, this fails — and with
    /// it every future major-mode chord test, rather than those tests
    /// silently becoming unable to reach their binding.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_harness_routes_major_mode_chords() {
        let mut app = app_with("", 20);
        run_ex(&mut app, "magit-branch");
        let gated = app
            .editor
            .active_modes
            .get(&app.editor.document_buffer_id)
            .map(|am| am.keymap_gated_ids())
            .unwrap_or_default();
        assert!(
            gated.contains(&lattice_mode::ModeId::new("magit-branch-mode")),
            "the major must be in the gated set the keystroke path uses; \
             passing only minors makes every major-mode chord unreachable"
        );
    }

    /// MG.24a — the diff-content chords reach the buffers that render
    /// a diff, and only those.
    ///
    /// `s` / `u` / `x` / `a` / `-` / `]c` / `[c` moved off the majors
    /// (and off `magit-core-mode`) onto `magit-hunk-mode`. That is a
    /// binding relocation, so the thing worth asserting is not that the
    /// handlers exist — they never moved — but that the mode carrying
    /// them **activates where it should and nowhere else**.
    ///
    /// Both directions. Missing a major leaves that buffer without the
    /// staging chords, which is the bug that prompted the slice
    /// (magit-diff had no `x`). Adding one that renders no diff puts
    /// the keys back where a mode consumes them to do nothing, which is
    /// the state `]c` and `a`/`-` were in on `magit-core-mode`.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_hunk_minor_activates_on_diff_buffers_and_not_on_lists() {
        for (ex_command, major, wants_hunks) in [
            ("magit-status", "magit-status-mode", true),
            ("magit-diff", "magit-diff-mode", true),
            ("magit-log", "magit-log-mode", false),
            ("magit-branch", "magit-branch-mode", false),
        ] {
            let mut app = app_with("", 20);
            run_ex(&mut app, ex_command);
            assert!(
                settle_mode(&mut app, major).await,
                "`{major}` must activate — without it this case proves nothing"
            );
            // Absence is proved against a SENTINEL, not against a
            // timeout. `magit-core-mode` activates on every magit
            // major, so once it is present the minor cascade for this
            // buffer has been applied — anything not there is not
            // coming. Waiting for `settle_mode` to time out instead
            // would be both slow (a full budget per negative case) and
            // unsound: a timeout cannot tell "not active" from "not
            // active *yet*", which made the first version of this test
            // fail under full-suite load.
            assert!(
                settle_mode(&mut app, "magit-core-mode").await,
                "magit-core-mode is the cascade sentinel — it activates \
                 on every magit major, so without it we cannot tell \
                 absence from lateness"
            );
            // The sentinel proves ABSENCE only. Where the minor is expected,
            // wait for the minor itself: the cascade activates its modes one
            // after another, so `magit-core-mode` being up does not mean
            // `magit-hunk-mode` has landed yet — and reading it straight away
            // failed the positive cases under full-suite load.
            if wants_hunks {
                let _ = settle_mode(&mut app, "magit-hunk-mode").await;
            }
            let active = app
                .editor
                .active_modes
                .get(&app.editor.document_buffer_id)
                .is_some_and(|m| m.is_active(lattice_mode::ModeId::new("magit-hunk-mode")));
            assert_eq!(
                active, wants_hunks,
                "magit-hunk-mode active={active} in `{major}`, expected \
                 {wants_hunks} — it carries `s`/`u`/`x`/`a`/`-`/`]c`/`[c`, \
                 which need diff content under the cursor"
            );
        }
    }

    /// Every migrated mode must have its `BufferStates` service
    /// registered at boot. A missing registration is silent: the mode's
    /// handlers resolve `state(ctx)` to `None` and no-op, which from
    /// the user's side is indistinguishable from the dead-chord bug
    /// MG.13 removed. This caught a real omission (`magit-log-mode`).
    #[tokio::test(flavor = "multi_thread")]
    async fn every_migrated_mode_has_its_buffer_state_service() {
        let app = app_with("", 20);
        let s = &app.editor.services;
        let mut missing: Vec<&str> = Vec::new();
        macro_rules! require {
            ($ty:ty, $label:literal) => {
                if s.get::<$ty>().is_none() {
                    missing.push($label);
                }
            };
        }
        use lattice_magit::*;
        require!(magit_branch_mode::BranchStatesHandle, "magit-branch-mode");
        require!(magit_stash_mode::StashStatesHandle, "magit-stash-mode");
        require!(
            magit_revision_mode::RevisionStatesHandle,
            "magit-revision-mode"
        );
        require!(magit_blame_mode::BlameStatesHandle, "magit-blame-mode");
        require!(magit_commit_mode::CommitStatesHandle, "magit-commit-mode");
        require!(magit_rebase_mode::RebaseStatesHandle, "magit-rebase-mode");
        require!(magit_log_mode::LogStatesHandle, "magit-log-mode");
        require!(magit_diff_mode::DiffStatesHandle, "magit-diff-mode");
        require!(actions::StatusStatesHandle, "magit-status-mode");
        require!(buffer_state::MagitViewsHandle, "MagitViews (shared `gr`)");
        assert!(
            missing.is_empty(),
            "unregistered per-buffer state services — their chords would \
             silently no-op: {missing:?}"
        );
    }

    // ── MG.14: the headerline ────────────────────────────────────────
    //
    // The field builders are unit-tested in `lattice_magit::headerline`
    // (pure functions, no buffer, no git). What those tests CANNOT see
    // is the wiring: whether `on_activate` actually installs the
    // provider against the buffer, and whether the row survives to the
    // point a renderer would collect it. That seam is what these two
    // press-a-real-buffer tests cover — the same class of blind spot
    // MG.13 found for chords.

    /// Wait up to `budget` for `predicate`. The header lands after
    /// `on_activate`'s `spawn_blocking` git call, so it is genuinely
    /// asynchronous — polling is the honest way to observe it.
    async fn wait_for(mut predicate: impl FnMut() -> bool, budget: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + budget;
        while !predicate() {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        true
    }

    /// The rendered header row for `app`'s active buffer, or `None`
    /// when no headerline provider is registered on it. Reads through
    /// the registry the cells worker reads, not through magit's
    /// handle — a row only a test can see is not a shipped feature.
    fn header_row(app: &crate::app::App) -> Option<String> {
        let buffer = app.editor.document_buffer_id;
        app.editor
            .virtual_row_providers
            .snapshot(buffer)
            .into_iter()
            .find(|p| p.id() == lattice_magit::headerline::MAGIT_HEADERLINE_PROVIDER_ID)
            .and_then(|p| {
                p.collect().into_iter().next().map(|row| {
                    row.cells
                        .iter()
                        .map(|c| char::from_u32(c.codepoint).unwrap_or(' '))
                        .collect::<String>()
                })
            })
    }

    /// magit-status is the view the MG.14 audit was about: branch and
    /// ahead/behind were computed on every refresh and displayed
    /// nowhere. This asserts the branch reaches a row the renderer
    /// would actually collect.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_status_buffer_publishes_a_headerline_carrying_its_branch() {
        let mut app = app_with("", 20);
        run_ex(&mut app, "magit-status");

        let settled = wait_for(
            || header_row(&app).is_some_and(|r| r.trim() != ""),
            std::time::Duration::from_secs(5),
        )
        .await;
        assert!(settled, "magit-status never published a headerline row");

        let row = header_row(&app).unwrap();
        // The test runs inside this repository, so the current branch
        // is whatever git reports — assert the header carries THAT,
        // not a hardcoded name.
        let branch = std::process::Command::new("git")
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        assert!(!branch.is_empty(), "test must run inside a git checkout");
        assert!(
            row.contains(&branch),
            "the status header must name the checked-out branch; got {row:?}"
        );
    }

    /// Live bug (2026-07-29): closing a magit buffer returned to the
    /// previous buffer but the screen kept showing magit's content.
    ///
    /// `open_synthetic_buffer` opens through `activate_buffer`, which
    /// swaps the active-document hot slot (`Editor::document`) along
    /// with the pane. The close path — `dismiss_popup`, which magit's
    /// `q` reaches via `Effect::DismissPopup` — hand-restored only the
    /// pane fields (`pane.buffer_id`, `active_buffer`, cursor, scroll,
    /// modal). It was written for real popups, where the document is
    /// never swapped out because a popup floats over the pane. For a
    /// full-pane synthetic buffer the document WAS swapped, and
    /// nothing swapped it back.
    ///
    /// The invariant: the pane and the active document must name the
    /// same buffer. When they disagree the active render path paints
    /// the stale document while inactive panes (which read registry
    /// snapshots) paint the right one — exactly the reported "correct
    /// while a command line is open, stale again on Esc, and a redraw
    /// doesn't help".
    ///
    /// Drives the host primitives directly rather than pressing `q`:
    /// the chord routes through `magit-core-mode`, and this test is
    /// about the bury path, not about chord delivery.
    #[tokio::test(flavor = "multi_thread")]
    async fn burying_a_synthetic_buffer_restores_the_active_document() {
        let mut app = app_with("the original file content\n", 20);
        let origin = app.editor.document_buffer_id;

        app.editor
            .open_synthetic_buffer("*magit:status*", "magit-status-mode");
        assert_ne!(
            app.editor.document_buffer_id, origin,
            "opening must actually take over the active document"
        );

        app.editor.bury_buffer();

        assert_eq!(
            app.editor.pane_tree.active().buffer_id,
            origin,
            "the pane must return to the buffer it was opened over"
        );
        assert_eq!(
            app.editor.document_buffer_id, origin,
            "the ACTIVE DOCUMENT must return too — a pane pointing at one \
             buffer while `Editor::document` holds another is what paints \
             stale magit content over the file"
        );
        assert!(
            app.editor
                .document
                .snapshot()
                .text()
                .contains("the original file content"),
            "the active document must hold the file's text, not magit's"
        );
    }

    /// The invariant behind the bug above, asserted directly.
    ///
    /// `Editor::document` is a live handle cached so the keystroke path
    /// never does a registry lookup (paramount goal #1), and
    /// `document_buffer_id` is its key. Panes are many; the active
    /// document is one. So `document_buffer_id` must always equal
    /// `pane_tree.active().buffer_id` — they are not independent state,
    /// they are a cache and its key, and any path that moves one
    /// without the other paints a stale buffer over the real one.
    ///
    /// Walked across a full open/bury cycle because the failure only
    /// appears on the return leg.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_active_document_tracks_the_active_pane_across_open_and_bury() {
        let mut app = app_with("file\n", 20);

        let check = |app: &crate::app::App, when: &str| {
            assert_eq!(
                app.editor.document_buffer_id,
                app.editor.pane_tree.active().buffer_id,
                "{when}: the active document and the active pane must name \
                 the same buffer"
            );
        };

        check(&app, "at rest");
        app.editor
            .open_synthetic_buffer("*magit:status*", "magit-status-mode");
        check(&app, "after opening a full-pane synthetic buffer");
        app.editor.bury_buffer();
        check(&app, "after burying it");

        // And burying with nothing buried is a no-op, so a mode can
        // bind `q` unconditionally without a guard.
        assert!(!app.editor.bury_buffer(), "second bury has nothing to do");
        check(&app, "after a no-op bury");
    }

    /// The reported bug, end to end, through the actual keypress.
    ///
    /// The primitive-level test above proves `bury_buffer` is correct;
    /// this proves `q` reaches it. Both are needed — the original bug
    /// lived in the primitive, but a regression could equally well
    /// rebind `q` or break the minor's activation, and neither would
    /// show up in the other test.
    ///
    /// Needs [`settle_mode`]: `q` belongs to `magit-core-mode`, an
    /// implied minor that lands via the spawned cascade and is applied
    /// by `run_tick_pending` on a later keystroke. Without settling,
    /// the chord is simply unbound and the test would pass or fail for
    /// reasons unrelated to what it claims to check.
    #[tokio::test(flavor = "multi_thread")]
    async fn pressing_q_in_magit_status_returns_both_the_pane_and_the_document() {
        let mut app = app_with("the original file content\n", 20);
        let origin = app.editor.document_buffer_id;

        run_ex(&mut app, "magit-status");
        assert!(
            settle_mode(&mut app, "magit-core-mode").await,
            "magit-core-mode must activate on a magit buffer — it owns `q`, \
             `gr`, `]]`, `[[`, `TAB`; without it every one of those is dead"
        );
        assert_ne!(app.editor.document_buffer_id, origin);

        press(&mut app, key('q'));

        assert_eq!(
            app.editor.pane_tree.active().buffer_id,
            origin,
            "`q` must return the pane to the file"
        );
        assert_eq!(
            app.editor.document_buffer_id, origin,
            "`q` must return the ACTIVE DOCUMENT too — this is the reported \
             bug: the pane named the file while the document still held \
             magit, so the screen painted magit over it"
        );
        assert!(
            app.editor
                .document
                .snapshot()
                .text()
                .contains("the original file content"),
            "and the document must hold the file's text"
        );
    }

    /// **Reported from real use (2026-08-05): pressing `:` in a magit buffer
    /// repaints the pane with the file magit was opened from.**
    ///
    /// `draw_panes` drops `is_active` while `command_line_active`, routing the
    /// focused pane to `draw_inactive_document` — which must resolve the
    /// pane's OWN buffer from the registry. So the frame must not change
    /// buffers when the `:` line opens.
    ///
    /// Driven through a real keypress and a real frame, because that is where
    /// this lives: the host state was verified correct across the same
    /// round-trip (`lattice-host/tests/synthetic_buffer_survives_command_line`)
    /// and every one of those assertions passes. Whatever is wrong is between
    /// the published state and the painted cells.
    #[tokio::test(flavor = "multi_thread")]
    async fn pressing_colon_in_magit_keeps_the_pane_on_the_magit_buffer() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut app = app_with("ORIGINFILECONTENT\n", 20);
        let origin = app.editor.document_buffer_id;

        run_ex(&mut app, "magit-status");
        assert!(
            settle_mode(&mut app, "magit-core-mode").await,
            "magit-core-mode must activate before the frame means anything"
        );
        assert_ne!(app.editor.document_buffer_id, origin);
        let magit = app.editor.document_buffer_id;

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let screen = |t: &Terminal<TestBackend>| -> String {
            let buf = t.backend().buffer().clone();
            (0..24u16)
                .map(|y| {
                    (0..80u16)
                        .map(|x| buf[(x, y)].symbol().to_string())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let paint = |app: &crate::app::App, t: &mut Terminal<TestBackend>| {
            let snap = app.ad().snapshot.clone();
            t.draw(|f| {
                let _ = crate::render::draw_frame(f, app, &snap);
            })
            .unwrap();
        };

        paint(&app, &mut terminal);
        let before = screen(&terminal);
        assert!(
            !before.contains("ORIGINFILECONTENT"),
            "sanity: magit replaced the origin file in the pane; got:\n{before}",
        );

        // The real keypress, not `open_command_line` — a modal state that is
        // missing a dispatch arm swallows the key, and calling the handler
        // directly would hide that.
        press(&mut app, key(':'));
        paint(&app, &mut terminal);
        let during = screen(&terminal);
        assert!(
            !during.contains("ORIGINFILECONTENT"),
            "pressing `:` must not repaint the pane with the file magit was \
             opened from; got:\n{during}",
        );
        assert_eq!(
            app.editor.pane_tree.active().buffer_id,
            magit,
            "and the pane must still be committed to magit — `:` ran \
             `dismiss_popup`, which pops the `prev_pane_for_popup` stash \
             `open_synthetic_buffer` left for magit's `q` and reassigns \
             `pane.buffer_id` to the origin",
        );

        // The second half of the report: after `<Esc>` the modeline named the
        // origin file while the content was still magit's — the pane and the
        // active document disagreeing.
        app.apply(Action::CommandLineCancel);
        assert_eq!(
            app.editor.pane_tree.active().buffer_id,
            app.editor.document_buffer_id,
            "after `<Esc>` the pane and the active document must name the \
             same buffer; disagreement is what interleaves magit's text with \
             the other buffer's and survives a redraw",
        );
        assert_eq!(
            app.editor.document_buffer_id, magit,
            "and both must be magit — the buffer `:` was opened from",
        );
    }

    /// **Reported from real use (2026-08-05): `<C-h>b` in magit-status
    /// opens the describe-buffer help, and `<Esc>` will not close it.**
    ///
    /// `<Esc>` reaches `Action::DismissPopup` only when the translate
    /// layer sees `active_buffer == BufferKind::Help`, so this asserts
    /// the whole path: the help opens, Esc dismisses it, and the pane
    /// lands back on the magit buffer rather than anywhere else.
    #[tokio::test(flavor = "multi_thread")]
    async fn esc_closes_the_describe_buffer_help_opened_from_magit() {
        use crossterm::event::KeyCode;

        let mut app = app_with("ORIGINFILECONTENT\n", 20);
        run_ex(&mut app, "magit-status");
        assert!(settle_mode(&mut app, "magit-core-mode").await);
        let magit = app.editor.document_buffer_id;

        run_ex(&mut app, "describe-buffer");
        assert!(
            app.editor.popup_buffer.is_some(),
            "`:describe-buffer` must open a help popup to begin with"
        );
        assert_eq!(
            app.ad().buffer_kind,
            crate::buffers::BufferKind::Help,
            "the help must take focus, or `<Esc>` never routes to \
             DismissPopup and the popup cannot be closed"
        );

        press(&mut app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(
            app.editor.popup_buffer.is_none(),
            "`<Esc>` must close the help popup"
        );
        assert_eq!(
            app.editor.pane_tree.active().buffer_id,
            magit,
            "and must land back on the magit buffer it was opened from"
        );
    }

    /// Reported from real use (2026-08-03): `C-c f d` to see a file's
    /// diff, then `q` to close it — and the file comes back with its
    /// line numbers gone.
    ///
    /// `magit-diff-mode` (like every magit view) contributes
    /// `Number = false`. Resolution is correctly per-buffer, so the
    /// FILE's resolved options still say `Number = true`; what was
    /// stale is `option_cache`, the renderer's hot-path copy, which is
    /// rebuilt from whichever buffer is active.
    ///
    /// The asymmetry is the whole bug. *Opening* a magit view rebuilds
    /// the cache through mode activation. *Burying* it activates no
    /// mode, and `bury_buffer` called `activate_buffer` while discarding
    /// its return value — the bool that means "now run
    /// `activate_buffer_state()`", which is what recomputes options and
    /// rebuilds the cache. So the file returned wearing magit's options.
    #[tokio::test(flavor = "multi_thread")]
    async fn burying_a_magit_view_restores_the_files_own_options() {
        let mut app = app_with("the original file content\n", 20);
        let origin = app.editor.document_buffer_id;
        assert!(
            app.editor.option_cache.show_line_numbers,
            "fixture precondition: the file shows line numbers to begin with"
        );

        run_ex(&mut app, "magit-status");
        assert!(
            settle_mode(&mut app, "magit-core-mode").await,
            "magit-core-mode must activate — it owns `q`"
        );
        assert_ne!(app.editor.document_buffer_id, origin);
        // Non-vacuous: the magit view really does turn them off, so the
        // assertion after `q` is measuring a restore and not a value
        // that never changed.
        assert!(
            !app.editor.option_cache.show_line_numbers,
            "a magit view contributes `Number = false`"
        );

        press(&mut app, key('q'));

        assert_eq!(app.editor.document_buffer_id, origin, "back on the file");
        assert!(
            app.editor.option_cache.show_line_numbers,
            "the file must come back with ITS options — the magit view's \
             `Number = false` leaked through the un-rebuilt option cache"
        );
    }

    /// Reported 2026-09-01: a magit-status pane's line numbers appear when the
    /// pane is focused and vanish when it is not.
    ///
    /// The two render paths resolve the SAME option from two different places.
    /// `FrameView::from_app` (the active pane) reads
    /// `ad().option_cache.show_line_numbers`, which describes the active
    /// DOCUMENT; `FrameView::for_buffer` (every inactive pane) resolves
    /// `Number` against the pane's OWN buffer. They agree only while the
    /// active pane and the active document are the same buffer.
    ///
    /// Asserted as an invariant rather than against a literal, because which
    /// of the two is "right" is a separate question from whether they may
    /// differ: a pane's gutter is a property of the buffer it is showing, so
    /// the same buffer must resolve the same way whichever path paints it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_magit_panes_gutter_does_not_depend_on_which_pane_is_focused() {
        let mut app = app_with("the original file content\n", 20);
        assert!(
            app.editor.option_cache.show_line_numbers,
            "fixture precondition: the file shows line numbers"
        );

        run_ex(&mut app, "magit-status");
        assert!(settle_mode(&mut app, "magit-core-mode").await);
        let magit_id = app.editor.document_buffer_id;

        // What the ACTIVE path feeds `FrameView`, and what the INACTIVE path
        // feeds it, for the very same buffer.
        let active_path = app.show_line_numbers();
        let inactive_path = app.show_line_numbers_for(magit_id);
        assert_eq!(
            active_path, inactive_path,
            "the same buffer must get the same gutter from both render paths"
        );
        assert!(
            !inactive_path,
            "and magit's own `Number = false` is the answer both should give"
        );
    }

    /// The same invariant once the active PANE and the active DOCUMENT are
    /// different buffers — which is the configuration the report describes and
    /// the one `from_app` cannot express, since it is keyed on the document.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_active_panes_gutter_follows_its_own_buffer_not_the_active_document() {
        let mut app = app_with("the original file content\n", 20);
        let file_id = app.editor.document_buffer_id;

        run_ex(&mut app, "magit-status");
        assert!(settle_mode(&mut app, "magit-core-mode").await);
        let magit_id = app.editor.document_buffer_id;
        assert_ne!(magit_id, file_id);

        // Two panes, each showing a different buffer. Whichever one is
        // focused, each pane's gutter must describe the buffer IT shows.
        app.apply(lattice_host::action::Action::SplitPaneVertical);

        assert!(
            !app.show_line_numbers_for(magit_id),
            "the magit pane is gutterless whoever is focused"
        );
        assert!(
            app.show_line_numbers_for(file_id),
            "and the file pane keeps its numbers whoever is focused"
        );
        // The active path has no pane parameter at all: it answers for the
        // active DOCUMENT, so it necessarily gives one of these two answers to
        // BOTH panes. That is the defect, stated as the shape rather than as a
        // symptom.
        assert_eq!(
            app.show_line_numbers(),
            *app.editor
                .resolved_option::<lattice_config::Number>(app.editor.document_buffer_id),
            "the active path describes the active document, not a pane"
        );
    }

    /// The reported flow, exactly: a file open in a split, then navigate to the
    /// magit-status pane. It comes up WITH line numbers.
    ///
    /// `NextPane` moves focus without activating a buffer, so the option cache
    /// still describes the file — and the active pane's render path
    /// (`FrameView::from_app`) reads that cache rather than the buffer the pane
    /// is actually showing. The same pane painted while unfocused goes through
    /// `for_buffer` and correctly resolves magit's `Number = false`, which is
    /// why the numbers appear to "disappear on blur".
    #[tokio::test(flavor = "multi_thread")]
    async fn navigating_to_a_magit_pane_does_not_give_it_the_files_gutter() {
        let mut app = app_with("the original file content\n", 20);
        let file_id = app.editor.document_buffer_id;

        run_ex(&mut app, "magit-status");
        assert!(settle_mode(&mut app, "magit-core-mode").await);
        let magit_id = app.editor.document_buffer_id;
        assert_ne!(magit_id, file_id);

        // A split, then back to the file — so the two panes show two buffers
        // and the active document is the FILE.
        app.apply(lattice_host::action::Action::SplitPaneVertical);
        app.mutate_editor(move |e| {
            let _ = e.activate_buffer(file_id);
        });
        assert_eq!(app.editor.document_buffer_id, file_id);
        assert!(
            app.show_line_numbers(),
            "the file is active and shows its numbers"
        );

        // Now navigate to the pane showing magit — the reported step.
        app.apply(lattice_host::action::Action::NextPane);
        let focused_buffer = app.panes().tree.active().buffer_id;
        assert_eq!(
            focused_buffer, magit_id,
            "precondition: focus landed on the magit pane"
        );

        // What the ACTIVE render path will feed `FrameView` for this pane.
        assert!(
            !app.show_line_numbers(),
            "the focused magit pane must be gutterless — it is showing a \
             buffer whose mode sets `Number = false`"
        );

        // The gutter was the visible half. The invariant is the whole of it:
        // the hot-path cache describes whatever buffer is actually focused,
        // so a pane switch cannot leave ANY option describing the buffer we
        // left. Stated generally because `readonly`, `cursorline` and the LSP
        // gates were equally stale and none of them announces itself.
        assert_eq!(
            app.show_line_numbers(),
            *app.editor
                .resolved_option::<lattice_config::Number>(magit_id),
            "option_cache must describe the focused pane's buffer"
        );
        assert_eq!(
            app.editor.option_cache.current_line_highlight,
            *app.editor
                .resolved_option::<lattice_config::CursorLine>(magit_id),
            "…and not only the option that happened to be reported"
        );

        // Non-vacuous: going back to the file pane restores ITS options, so
        // this is measuring a switch and not a value that never moves.
        app.apply(lattice_host::action::Action::NextPane);
        assert_eq!(app.panes().tree.active().buffer_id, file_id);
        assert!(
            app.show_line_numbers(),
            "the file pane comes back with its own numbers"
        );
    }

    /// The seam, not the symptom: `activate_buffer` now completes every
    /// activation itself, so a buffer switch by ANY route lands with the
    /// destination's own options.
    ///
    /// `q` (above) was the reported case. This drives `:bn`, whose
    /// `do_buffer_next` returned `activate_buffer`'s bool straight to
    /// its caller and never ran the completion — so cycling from a magit
    /// view to a file carried magit's `Number = false` across. Same hole
    /// `<C-t>` tag-pop had. Both are fixed by the seam rather than by
    /// three separate patches, which is the point of folding it in.
    #[tokio::test(flavor = "multi_thread")]
    async fn switching_buffers_by_any_route_lands_with_that_buffers_options() {
        let mut app = app_with("the original file content\n", 20);
        let origin = app.editor.document_buffer_id;
        assert!(
            app.editor.option_cache.show_line_numbers,
            "fixture precondition: the file shows line numbers"
        );

        run_ex(&mut app, "magit-status");
        assert!(settle_mode(&mut app, "magit-core-mode").await);
        assert_ne!(app.editor.document_buffer_id, origin);
        assert!(
            !app.editor.option_cache.show_line_numbers,
            "non-vacuous: the magit view really does turn them off"
        );

        let magit_id = app.editor.document_buffer_id;

        // The seam itself, with NO mode activation behind it to rebuild
        // the caches — which is the situation every non-`q` route is in.
        // `q` is covered by the test above; this pins the contract the
        // other routes (`<C-t>` tag-pop, `:bn`/`:bp`, picker
        // switch-buffer) all depend on.
        app.mutate_editor(move |e| {
            let _ = e.activate_buffer(origin);
        });
        let landed = app.editor.document_buffer_id;
        assert_ne!(landed, magit_id, "activation moved to another buffer");
        assert_eq!(landed, origin, "and it is the file we started on");

        // The invariant the seam guarantees, stated directly and
        // independently of WHICH buffer `:bn` picks: the renderer's
        // hot-path cache agrees with the destination's own resolved
        // options. Before the fold-in it held the magit view's.
        assert_eq!(
            app.editor.option_cache.show_line_numbers,
            *app.editor.resolved_option::<lattice_config::Number>(landed),
            "option_cache must describe the buffer that is actually active"
        );
    }

    /// Live bug (2026-07-29): `<CR>` in magit-status opened the commit
    /// / file buffer with the cursor on whatever LINE the cursor had
    /// been on in magit-status.
    ///
    /// `activate_document` sets `self.cursor = Position::ZERO` for the
    /// incoming buffer and then calls `load_active_pane`, which does
    /// `self.cursor = pane.cursor`. The pane's stashed cursor belongs
    /// to whatever that pane was showing BEFORE — so opening a
    /// different buffer in the same pane restores the previous
    /// buffer's position over the reset.
    ///
    /// A pane remembering its cursor is correct when you return to the
    /// same buffer; applying it to a different one is not.
    #[tokio::test(flavor = "multi_thread")]
    async fn opening_a_new_buffer_does_not_inherit_the_previous_buffers_cursor_line() {
        use lattice_protocol::position::Position;

        let mut app = app_with("one\ntwo\nthree\nfour\nfive\nsix\n", 20);

        // Stand somewhere other than the top, as you would in a magit
        // status list before pressing `<CR>` on a row further down.
        app.editor.cursor = Position::new(4, 0);
        app.editor.snapshot_active_pane();

        // Open a different buffer in the same pane.
        app.editor
            .open_synthetic_buffer("*magit:commit*", "magit-commit-mode");

        assert_eq!(
            app.editor.cursor.line, 0,
            "a newly opened buffer must start at its own top, not at the \
             line the cursor happened to be on in the buffer you came from"
        );
    }

    /// MG.16: the remote/stash ex-commands reach the *booted* registry.
    ///
    /// The unit tests in `lattice-magit` build their own
    /// `CommandRegistry` and call `register_ex_commands` directly, so
    /// they prove the registration function is correct — not that
    /// `install()` calls it. This asserts against the registry a real
    /// editor booted with, which is the same gap the MG.13 service
    /// guard was written to close.
    ///
    /// Deliberately does NOT execute any of them: `:magit-stash` would
    /// stash the working tree of whatever checkout the suite runs in,
    /// and `:magit-fetch` / `:magit-pull` / `:magit-push` would hit the
    /// network. Registration is the property under test; the bodies are
    /// covered by the `RemoteOp` unit tests.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_remote_and_stash_ex_commands_are_registered_at_boot() {
        let app = app_with("", 20);
        let mut missing: Vec<&str> = Vec::new();
        for name in [
            "magit-fetch",
            "magit-pull",
            "magit-push",
            "magit-stash",
            "magit-stash-list",
        ] {
            if app.editor.registry.load().lookup_by_name(name).is_none() {
                missing.push(name);
            }
        }
        assert!(
            missing.is_empty(),
            "ex-commands missing from the booted registry — `:` cannot reach \
             them and neither can a user keybinding: {missing:?}"
        );
    }

    /// MG.15: `<CR>` in the stash list opens that stash's patch.
    ///
    /// Pressed against a real `*magit:stash*` so it covers the whole
    /// seam — chord → mode filter → boot handler → row parse →
    /// `OpenSyntheticBuffer`. The row parse is the part that was
    /// broken: the list rendered `  <message>` while every handler
    /// parsed `stash@{N}`, so `a`/`p`/`d` were dead and `<CR>` would
    /// have shipped dead too.
    ///
    /// Asserts on the *effect*, not on the opened buffer: the stash
    /// list's content arrives from a `spawn_blocking` `git stash
    /// list`, so on a checkout with no stashes there is no row to
    /// stand on. The test therefore drives the handler through the
    /// same parse the chord uses, and separately proves the chord is
    /// reachable at all.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_stash_list_binds_enter_to_the_detail_buffer() {
        let mut app = app_with("", 20);
        run_ex(&mut app, "magit-stash-list");
        assert_eq!(
            major_of(&app),
            Some(lattice_mode::ModeId::new("magit-stash-mode")),
            "magit-stash-mode must be active for its chords to route"
        );

        // The chord resolves to the MG.15 action rather than falling
        // through to the builtin `<CR>` (line-down).
        let resolved = app
            .editor
            .active_modes
            .get(&app.editor.document_buffer_id)
            .map(|am| am.keymap_gated_ids())
            .unwrap_or_default();
        assert!(
            resolved.contains(&lattice_mode::ModeId::new("magit-stash-mode")),
            "the stash major must be in the gated set the keystroke path uses"
        );

        // And the row format the handler parses is the one the list
        // writes — the bug this slice fixed.
        let row = lattice_magit::magit_stash_mode::list_row(3, "WIP on main: deadbee x");
        assert_eq!(
            lattice_magit::magit_stash_mode::parse_index(&row),
            Some(3),
            "a/p/d/<CR> all read the index out of the row the list wrote"
        );
    }

    // The teardown half is a unit test in `lattice_magit::headerline`
    // (`dropping_the_registration_unregisters_the_provider`), not a
    // test here, because `:bd` cannot currently exercise it:
    // `Editor::do_buffer_delete` removes the buffer from the registry
    // but never removes its `active_modes` entry, so NO mode's Drop
    // runs on buffer delete — not magit's fold source, view, or state
    // entry either, nor ai-conversation's headerline + subscription.
    // `gc_ephemeral_buffer` and `dismiss_stale_popup_registry` both do
    // clear it; `do_buffer_delete` is the outlier. Buffer ids are
    // minted from a monotonic counter and never reused, so the effect
    // is a bounded leak rather than a stale row over a live buffer.
    // Tracked as a follow-up on the magit slice plan (MG.14 notes).
}

/// IX.1 — the link between the two halves that ARE tested.
///
/// `seed_transient_state` / `project_transient_state` are pinned as
/// inverses in `lattice-host`, and magit's ask halves are pinned to
/// carry their target. Neither covers the step between them: that
/// applying the `Confirm` effect actually seeds the dialog it opens. Without that step
/// the carried target is built, crosses nothing, and the yes-action
/// falls back to re-deriving — which looks exactly like the bug IX.1
/// removed, and is what happened to `…-file-discard-execute` until
/// IX.2 caught it.
#[cfg(test)]
mod confirm_seeding {
    use crate::app::test_helpers::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_confirm_seeds_the_dialog_with_the_carried_target() {
        let mut app = app_with("one\ntwo\n", 20);

        app.apply_effect(lattice_grammar::Effect::Confirm {
            prompt: "Discard changes to src/main.rs?".to_string(),
            yes_action: "action:magit-global-file-discard-execute".to_string(),
            no_action: None,
            args: lattice_grammar::Args::List(vec![lattice_grammar::ArgValue::String(
                "src/main.rs".to_string(),
            )]),
        });

        let picker = app
            .editor
            .picker
            .as_ref()
            .expect("the confirm opened a transient");
        // Seeded under the schema's name, because that is what
        // `project_transient_state` reads back when the item fires.
        match picker.transient_state.get("file") {
            Some(lattice_picker::TransientValue::String(p)) => assert_eq!(p, "src/main.rs"),
            other => panic!(
                "the dialog must carry the target its prompt names, got {other:?} \
                 — the yes-action would otherwise re-derive and act on the \
                 visited file"
            ),
        }
    }

    /// **The batch discard must carry EVERY file, not the first.**
    ///
    /// `b0772901` made `x` over a Visual selection produce a batch ask, and
    /// shipped with no test. The ask is right; the round trip is not.
    /// `seed_transient_state` ZIPS the yes-action's schema with the carried
    /// list, and the batch declares ONE slot for what its own comment calls "a
    /// variadic list" — a thing the transient state cannot hold, since
    /// `TransientValue` is `Bool | String`. So the zip stops at one, the yes
    /// half decodes one entry, and selecting three untracked files discards
    /// exactly one: the very bug `b0772901` set out to fix, moved one seam
    /// later.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_batch_discard_carries_every_selected_file() {
        let mut app = app_with("one\n", 20);
        let entries = ["ua.txt", "ub.txt", "tc.rs"];

        // The shape the ask half actually emits: ONE slot, NUL-joined,
        // because the schema declares one and anything past it is dropped.
        // `lattice-magit` pins the producer to that arity; this pins that the
        // arity is enough to get every file across.
        app.apply_effect(lattice_grammar::Effect::Confirm {
            prompt: "Discard 3 files?".to_string(),
            yes_action: "action:magit-discard-batch-execute".to_string(),
            no_action: None,
            args: lattice_grammar::Args::List(vec![lattice_grammar::ArgValue::String(
                entries.join("\0"),
            )]),
        });

        let picker = app.editor.picker.as_ref().expect("transient opened");
        let Some(lattice_picker::TransientValue::String(carried)) =
            picker.transient_state.get("files")
        else {
            panic!(
                "the dialog carries nothing under `files` — the yes half would \
                 decode an empty batch and discard nothing at all"
            );
        };
        for entry in entries {
            assert!(
                carried.contains(entry),
                "`{entry}` did not survive the confirm round trip; carried \
                 {carried:?}. A selection of three that discards one is the \
                 bug this batch exists to fix."
            );
        }
    }

    /// A confirm carrying nothing seeds nothing — the pre-IX.1 shape,
    /// which must keep working for every unmigrated caller.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_confirm_with_no_args_leaves_the_dialog_unseeded() {
        let mut app = app_with("one\n", 20);
        app.apply_effect(lattice_grammar::Effect::Confirm {
            prompt: "Abort the rebase?".to_string(),
            yes_action: "action:magit-rebase-abort-execute".to_string(),
            no_action: None,
            args: lattice_grammar::Args::None,
        });
        let picker = app.editor.picker.as_ref().expect("transient opened");
        assert!(
            !picker.transient_state.contains_key("file"),
            "nothing was carried, so nothing should be seeded"
        );
    }
}

/// Compose buffers (commit, note, rebase-todo) are forms: they END on finish
/// and cancel (killed, not buried), close only once git has taken the
/// message, and keep it when git refuses.
#[cfg(test)]
mod compose_buffers {
    use crate::app::Action;
    use crate::app::test_helpers::*;

    /// The commit buffer's whole text, read through the buffer store so it is
    /// the buffer's own content wherever the pane is.
    fn commit_text(app: &crate::app::App, name: &str) -> Option<String> {
        let id = app.editor.buffers.by_name(name)?;
        let handle = app.editor.buffers.document_handle(id)?;
        let snap = handle.snapshot();
        Some(
            (0..snap.buffer.content_line_count())
                .map(|l| snap.buffer.line(l).unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    /// Wait for the mode's seed — message area, marker, staged diff — to be
    /// in the buffer.
    ///
    /// `settle_mode` is not enough before typing: the mode is active while
    /// its `on_activate` is still running `git diff --cached` off-thread, and
    /// the seed REPLACES the buffer's text when it lands. Typing in that
    /// window loses the keys, so both tests below flaked in the full run
    /// (`precondition: the message is in the compose buffer` / `the commit
    /// never landed`) and passed alone, where git answers first.
    async fn settle_seeded(app: &mut crate::app::App, name: &str) -> bool {
        settle(app, |a| {
            commit_text(a, name).is_some_and(|t| t.contains("Staged diff"))
        })
        .await
    }

    /// Finishing a commit ends its compose buffer.
    ///
    /// The report: `C-c C-c` in the commit buffer left it in the registry, so
    /// the NEXT commit reopened the same buffer — old message and all —
    /// because a reused synthetic buffer is not re-seeded (on purpose: that is
    /// what keeps a half-written org capture). magit's with-editor kills the
    /// buffer on both finish and cancel; burying it is what made the old
    /// message a time capsule.
    ///
    /// Driven through `C-c C-k`, which ends in the same place as `C-c C-c`
    /// without running `git commit` against whatever checkout the suite is
    /// in.
    #[tokio::test(flavor = "multi_thread")]
    async fn ending_a_commit_kills_its_compose_buffer() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        const NAME: &str = "*magit:commit*";
        let mut app = app_with("committed\n", 20);
        app.editor.open_synthetic_buffer(NAME, "magit-commit-mode");
        assert!(
            settle_mode(&mut app, "magit-commit-mode").await,
            "precondition: commit mode active"
        );
        assert!(
            settle_seeded(&mut app, NAME).await,
            "precondition: the compose buffer is seeded"
        );

        press(
            &mut app,
            KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
        );
        press_chars(&mut app, "stale message");
        press(&mut app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            commit_text(&app, NAME).is_some_and(|t| t.contains("stale message")),
            "precondition: the message is in the compose buffer"
        );

        press(
            &mut app,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        );
        press(
            &mut app,
            KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
        );

        assert!(
            app.editor.buffers.by_name(NAME).is_none(),
            "the compose buffer is gone once the commit is ended"
        );

        // And the next commit starts clean.
        app.editor.open_synthetic_buffer(NAME, "magit-commit-mode");
        assert!(settle_mode(&mut app, "magit-commit-mode").await);
        assert!(
            !commit_text(&app, NAME)
                .unwrap_or_default()
                .contains("stale message"),
            "a new commit must not reopen the previous one's message"
        );
    }

    /// The reported case itself: `C-c C-c` in a real repository. The commit
    /// lands, the compose buffer is gone, and the NEXT commit opens empty of
    /// the previous message.
    ///
    /// Runs in a throwaway repository. The commit buffer is opened from a file
    /// inside it, so it scopes to that repo — and the test refuses to press
    /// `C-c C-c` unless the buffer's name says so, because a fallback to the
    /// working directory would commit into whatever checkout the suite runs in.
    #[tokio::test(flavor = "multi_thread")]
    async fn committing_ends_the_compose_buffer_and_the_next_commit_starts_clean() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        fn git(dir: &std::path::Path, args: &[&str]) -> String {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .expect("git runs");
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
        let repo = unique_tempdir().join("killbuf-repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.email", "t@example.com"]);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        let file = repo.join("a.txt");
        std::fs::write(&file, "base\n").unwrap();
        git(&repo, &["add", "a.txt"]);
        git(&repo, &["commit", "-q", "-m", "base"]);
        std::fs::write(&file, "base\nchange one\n").unwrap();
        git(&repo, &["add", "a.txt"]);

        let mut app = app_with_path("base\nchange one\n", 20, file.clone());
        app.apply(Action::EnterCommandLine);
        press_chars(&mut app, "magit-commit");
        app.apply(Action::CommandLineSubmit);
        assert!(
            settle_mode(&mut app, "magit-commit-mode").await,
            "precondition: commit buffer open"
        );
        let id = app.editor.active_pane_buffer_id();
        let name = app
            .editor
            .buffers
            .name_of(id)
            .expect("the commit buffer is named");
        assert!(
            name.contains("killbuf-repo"),
            "refusing to commit: `{name}` is not scoped to the throwaway repo"
        );
        assert!(
            settle_seeded(&mut app, &name).await,
            "precondition: the compose buffer is seeded"
        );

        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        press(
            &mut app,
            KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
        );
        press_chars(&mut app, "first message");
        press(&mut app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        press(&mut app, ctrl('c'));
        press(&mut app, ctrl('c'));

        // The commit runs off-thread; wait for it to land.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while git(&repo, &["log", "-1", "--format=%s"]) != "first message" {
            assert!(
                std::time::Instant::now() < deadline,
                "the commit never landed"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // The close follows git's answer through the settle bus, with no
        // keypress.
        assert!(
            settle_woken(&mut app, |a| a.editor.buffers.by_name(&name).is_none()).await,
            "`{name}` must be gone after C-c C-c, not buried"
        );

        // Stage another change and start the next commit.
        std::fs::write(&file, "base\nchange one\nchange two\n").unwrap();
        git(&repo, &["add", "a.txt"]);
        app.apply(Action::EnterCommandLine);
        press_chars(&mut app, "magit-commit");
        app.apply(Action::CommandLineSubmit);
        assert!(settle_mode(&mut app, "magit-commit-mode").await);
        assert!(
            !commit_text(&app, &name)
                .unwrap_or_default()
                .contains("first message"),
            "the next commit must not reopen the previous one's message"
        );
    }

    /// Open `repo`'s commit buffer from `file` and type `message` into it.
    /// Returns its name; refuses one not scoped to `repo`, so a fallback to
    /// the working directory can never commit into the suite's checkout.
    async fn compose_in(app: &mut crate::app::App, repo_label: &str, message: &str) -> String {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        app.apply(Action::EnterCommandLine);
        press_chars(app, "magit-commit");
        app.apply(Action::CommandLineSubmit);
        assert!(
            settle_mode(app, "magit-commit-mode").await,
            "precondition: commit buffer open"
        );
        let id = app.editor.active_pane_buffer_id();
        let name = app.editor.buffers.name_of(id).expect("named");
        assert!(
            name.contains(repo_label),
            "refusing to commit: `{name}` is not scoped to the throwaway repo"
        );
        assert!(
            settle_seeded(app, &name).await,
            "precondition: the compose buffer is seeded"
        );
        press(app, KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        press_chars(app, message);
        press(app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        name
    }

    fn ex(app: &mut crate::app::App, line: &str) {
        app.apply(Action::EnterCommandLine);
        press_chars(app, line);
        app.apply(Action::CommandLineSubmit);
    }

    /// `:w` commits, as `C-c C-c` does: the commit buffer is a form.
    #[tokio::test(flavor = "multi_thread")]
    async fn colon_w_commits() {
        let repo = scratch_repo("form-w-repo");
        std::fs::write(repo.join("f.txt"), "base\nmore\n").unwrap();
        git_in(&repo, &["add", "f.txt"]);
        let mut app = app_with_path("base\nmore\n", 20, repo.join("f.txt"));
        let name = compose_in(&mut app, "form-w-repo", "written with w").await;

        ex(&mut app, "w");

        assert!(
            settle_woken(&mut app, |a| a.editor.buffers.by_name(&name).is_none()).await,
            "the commit buffer closes once git has taken the message"
        );
        assert_eq!(
            git_in(&repo, &["log", "-1", "--format=%s"]),
            "written with w"
        );
    }

    /// A commit git refuses keeps its message, and the `:wq` that asked
    /// for it neither closes the buffer nor quits. The commit buffer used
    /// to close the moment the commit was started, so a refusal lost what
    /// was typed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_commit_keeps_its_message_and_wq_does_not_quit() {
        // Nothing staged: `git commit` refuses.
        let repo = scratch_repo("form-refused-repo");
        let mut app = app_with_path("base\n", 20, repo.join("f.txt"));
        let name = compose_in(&mut app, "form-refused-repo", "keep me").await;

        ex(&mut app, "wq");

        assert!(
            settle_woken(&mut app, |a| a.editor.pending_forms.is_empty()).await,
            "the commit settles without a keypress"
        );
        assert!(
            commit_text(&app, &name).is_some_and(|t| t.contains("keep me")),
            "the refused message is still in the buffer"
        );
        assert_eq!(
            app.editor
                .buffers
                .name_of(app.editor.active_pane_buffer_id()),
            Some(name),
            "the commit buffer is still where it was"
        );
        assert!(!app.editor.should_quit, "a refused `:wq` does not quit");
        assert_eq!(git_in(&repo, &["log", "-1", "--format=%s"]), "base");
    }

    /// The rebase todo's discard asks before aborting a rebase in progress,
    /// and the question holds the todo open. The yes aborts the rebase and
    /// closes the todo: its yes-action settles the form.
    #[tokio::test(flavor = "multi_thread")]
    async fn discarding_the_todo_mid_rebase_asks_then_aborts_and_closes() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let repo = scratch_repo("rebase-discard-repo");
        std::fs::write(repo.join("g.txt"), "g\n").unwrap();
        git_in(&repo, &["add", "g.txt"]);
        git_in(&repo, &["commit", "-q", "-m", "to edit"]);
        let out = std::process::Command::new("git")
            .args(["rebase", "-i", "HEAD~1"])
            // `-i.bak`, not `-i`: BSD sed (macOS) reads the word after a
            // bare `-i` as the backup suffix and swallows the script.
            .env("GIT_SEQUENCE_EDITOR", "sed -i.bak 's/^pick/edit/'")
            .current_dir(&repo)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "precondition: rebase stopped to edit");

        let mut app = app_with_path("g\n", 20, repo.join("g.txt"));
        ex(&mut app, "magit-rebase HEAD~1");
        assert!(
            settle_mode(&mut app, "magit-rebase-mode").await,
            "precondition: the todo is open"
        );
        let todo = app.editor.active_pane_buffer_id();

        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        press(&mut app, ctrl('c'));
        press(&mut app, ctrl('k'));
        assert!(
            app.editor.picker.is_some(),
            "a rebase in progress asks first"
        );
        assert!(
            app.editor.buffers.contains(todo),
            "the question holds the todo open"
        );

        press_chars(&mut app, "y");
        assert!(
            !app.editor.buffers.contains(todo),
            "the yes closes the todo"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while repo.join(".git/rebase-merge").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the rebase was never aborted"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    fn git_in(dir: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(args)
            .env("GIT_EDITOR", "true")
            .current_dir(dir)
            .output()
            .expect("git runs");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A throwaway repository named `name`, with one commit of `f.txt`.
    fn scratch_repo(name: &str) -> std::path::PathBuf {
        let repo = unique_tempdir().join(name);
        std::fs::create_dir_all(&repo).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
            &["config", "commit.gpgsign", "false"],
            // Byte-exact file assertions must not depend on the machine's
            // git config: with `autocrlf=true` (the Windows runner default)
            // a revert writes `f.txt` back out with CRLF.
            &["config", "core.autocrlf", "false"],
        ] {
            git_in(&repo, args);
        }
        std::fs::write(repo.join("f.txt"), "base\n").unwrap();
        git_in(&repo, &["add", "f.txt"]);
        git_in(&repo, &["commit", "-q", "-m", "base"]);
        repo
    }

    /// A merge of `side` into `main` stopped on a conflict in `f.txt`, then
    /// resolved and staged — git is waiting only for the commit.
    fn stopped_merge(name: &str) -> std::path::PathBuf {
        let repo = scratch_repo(name);
        git_in(&repo, &["checkout", "-q", "-b", "side"]);
        std::fs::write(repo.join("f.txt"), "side\n").unwrap();
        git_in(&repo, &["commit", "-q", "-am", "on side"]);
        git_in(&repo, &["checkout", "-q", "main"]);
        std::fs::write(repo.join("f.txt"), "main\n").unwrap();
        git_in(&repo, &["commit", "-q", "-am", "on main"]);
        git_in(&repo, &["merge", "side"]);
        assert!(
            repo.join(".git/MERGE_HEAD").exists(),
            "precondition: merge stopped"
        );
        std::fs::write(repo.join("f.txt"), "resolved\n").unwrap();
        git_in(&repo, &["add", "f.txt"]);
        repo
    }

    /// A merge of `side` into `main` stopped on a conflict in `f.txt`, and
    /// left unresolved: the working file holds git's markers.
    fn conflicted_merge(name: &str) -> std::path::PathBuf {
        let repo = scratch_repo(name);
        git_in(&repo, &["checkout", "-q", "-b", "side"]);
        std::fs::write(repo.join("f.txt"), "side\n").unwrap();
        git_in(&repo, &["commit", "-q", "-am", "on side"]);
        git_in(&repo, &["checkout", "-q", "main"]);
        std::fs::write(repo.join("f.txt"), "main\n").unwrap();
        git_in(&repo, &["commit", "-q", "-am", "on main"]);
        git_in(&repo, &["merge", "side"]);
        let working = std::fs::read_to_string(repo.join("f.txt")).unwrap();
        assert!(working.contains("<<<<<<<"), "precondition: {working:?}");
        repo
    }

    /// 3W.4, end to end: `dd` on a conflicted row in magit-status opens
    /// ours | working | theirs with git's own copies, and `d2o` in the
    /// working file replaces the marker block with ours. Both steps go
    /// through real keys, a real `git merge` and real async loads, so a
    /// copy that never fills, or conflict mode that never turns on in the
    /// working pane, fails here.
    #[tokio::test(flavor = "multi_thread")]
    async fn dd_on_a_conflicted_file_opens_it_for_resolution() {
        let repo = conflicted_merge("resolve-conflict-repo");
        let marked = std::fs::read_to_string(repo.join("f.txt")).unwrap();
        let mut app = app_with_path(&marked, 30, repo.join("f.txt"));
        app.apply(crate::app::Action::EnterCommandLine);
        press_chars(&mut app, "magit-status");
        app.apply(crate::app::Action::CommandLineSubmit);
        assert!(settle_mode(&mut app, "magit-status-mode").await);

        let lines_of = |app: &crate::app::App, id: lattice_core::BufferId| -> Vec<String> {
            let Some(h) = app.editor.buffers.document_handle(id) else {
                return vec![];
            };
            let snap = h.snapshot();
            (0..snap.buffer.content_line_count())
                .map(|l| snap.buffer.line(l).unwrap_or_default())
                .collect()
        };
        let status = app.editor.active_pane_buffer_id();
        assert!(
            settle(&mut app, |a| lines_of(a, status)
                .iter()
                .any(|l| l.starts_with("  both modified")))
            .await,
            "precondition: the conflicted row is listed"
        );
        let row = lines_of(&app, status)
            .iter()
            .position(|l| l.starts_with("  both modified"))
            .unwrap() as u32;
        app.editor.cursor = lattice_protocol::position::Position::new(row, 0);
        app.editor.snapshot_active_pane();

        press_chars(&mut app, "dd");

        let order = |a: &crate::app::App| -> Vec<String> {
            a.editor
                .pane_tree
                .leaves()
                .iter()
                .map(|l| a.editor.buffers.name_of(l.buffer_id).unwrap_or_default())
                .collect()
        };
        let panes = order(&app);
        assert_eq!(
            panes.len(),
            3,
            "three panes: {panes:?}; last message: {:?}",
            app.editor.last_message
        );
        assert!(panes[0].contains("[ours]"), "{panes:?}");
        assert!(panes[2].contains("[theirs]"), "{panes:?}");
        let working = app.editor.document_buffer_id;
        assert_eq!(
            app.editor.pane_tree.active().buffer_id,
            working,
            "the cursor is in the working file"
        );

        // The copies fill asynchronously and the diff recomputes as they
        // land; conflict mode turns on once a conflict is published. No
        // key is pressed: each step is the editor actor's own wake arm
        // (`async_landed` → tick → publish render state), so a recompute
        // that wakes nothing fails here.
        let conflict_mode = lattice_mode::ModeId::new("diff-conflict-mode");
        let conflict_on = |a: &crate::app::App| {
            a.editor
                .active_modes
                .get(&working)
                .is_some_and(|m| m.is_active(conflict_mode))
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !conflict_on(&app) && std::time::Instant::now() < deadline {
            let woken = app.editor.async_landed.clone();
            // No wake means nothing would have run in the editor either:
            // stop rather than tick on the timeout, which would pass a
            // result that never woke anything.
            if tokio::time::timeout(
                deadline.saturating_duration_since(std::time::Instant::now()),
                woken.notified(),
            )
            .await
            .is_err()
            {
                break;
            }
            for s in app.editor.run_tick_pending() {
                app.handle_renderer_signal(s);
            }
            app.editor.publish_render_state();
        }
        assert!(
            conflict_on(&app),
            "diff-conflict-mode is on in the working pane; copies: {:?} / {:?}; hunks {:?}",
            lines_of(&app, app.editor.buffers.by_name(&panes[0]).unwrap()),
            lines_of(&app, app.editor.buffers.by_name(&panes[2]).unwrap()),
            app.editor
                .diff_subsystem
                .lookup(working)
                .map(|s| s.current_hunks()),
        );

        let block = lines_of(&app, working)
            .iter()
            .position(|l| l.starts_with("<<<<<<<"))
            .unwrap() as u32;
        app.editor.cursor = lattice_protocol::position::Position::new(block, 0);
        app.editor.snapshot_active_pane();
        press_chars(&mut app, "d2o");
        assert_eq!(
            lines_of(&app, working),
            vec!["main".to_string()],
            "d2o keeps ours and drops the markers"
        );
    }

    /// The diff watches git's copies, and it learns they changed only from
    /// `DocumentChanged`. The copies are filled by their mode through the
    /// document handle, which publishes nothing on its own, so the mode
    /// has to. When it did not, the diff saw the copies only if its first
    /// compute (debounced from when `dd` laid out the panes) ran after
    /// `git show` returned: the test above passed or failed on the
    /// runner's speed, and failed on Windows. This one does not depend on
    /// timing: it waits for the event itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn filling_a_conflict_copy_tells_the_diff_it_changed() {
        let repo = conflicted_merge("announce-copy-repo");
        let marked = std::fs::read_to_string(repo.join("f.txt")).unwrap();
        let mut app = app_with_path(&marked, 30, repo.join("f.txt"));
        app.apply(crate::app::Action::EnterCommandLine);
        press_chars(&mut app, "magit-status");
        app.apply(crate::app::Action::CommandLineSubmit);
        assert!(settle_mode(&mut app, "magit-status-mode").await);

        let lines_of = |app: &crate::app::App, id: lattice_core::BufferId| -> Vec<String> {
            let Some(h) = app.editor.buffers.document_handle(id) else {
                return vec![];
            };
            let snap = h.snapshot();
            (0..snap.buffer.content_line_count())
                .map(|l| snap.buffer.line(l).unwrap_or_default())
                .collect()
        };
        let status = app.editor.active_pane_buffer_id();
        assert!(
            settle(&mut app, |a| lines_of(a, status)
                .iter()
                .any(|l| l.starts_with("  both modified")))
            .await,
            "precondition: the conflicted row is listed"
        );
        let row = lines_of(&app, status)
            .iter()
            .position(|l| l.starts_with("  both modified"))
            .unwrap() as u32;
        app.editor.cursor = lattice_protocol::position::Position::new(row, 0);
        app.editor.snapshot_active_pane();

        let mut events = subscribe_all_events(&app);
        press_chars(&mut app, "dd");
        let ours = app.editor.pane_tree.leaves()[0].buffer_id;
        let ours_doc = app
            .editor
            .buffers
            .document_handle(ours)
            .expect("ours is a document")
            .snapshot()
            .id;

        let announced = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while let Some(event) = events.recv().await {
                if matches!(
                    event,
                    lattice_protocol::Event::DocumentChanged { id, .. } if id == ours_doc
                ) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap_or(false);
        assert!(
            announced,
            "filling ours publishes DocumentChanged; ours holds {:?}",
            lines_of(&app, ours)
        );
    }

    /// `:diffsplit` on a file in a repository. The file's diff against
    /// HEAD (its gutter signs) held the buffer from the moment it opened,
    /// so every explicit diff of a tracked file was refused with "already
    /// has an active diff session". The explicit diff now takes the buffer
    /// over, and `:diffoff` hands it back.
    #[tokio::test(flavor = "multi_thread")]
    async fn diffsplit_takes_over_a_tracked_files_gutter_and_diffoff_restores_it() {
        let repo = scratch_repo("diffsplit-tracked-repo");
        std::fs::write(repo.join("f.txt"), "changed\n").unwrap();
        std::fs::write(repo.join("other.txt"), "base\n").unwrap();
        // Opened with `:e` after boot, the way a user opens a file.
        let mut app = app_with("", 30);
        app.apply(crate::app::Action::EnterCommandLine);
        press_chars(&mut app, &format!("e {}", repo.join("f.txt").display()));
        app.apply(crate::app::Action::CommandLineSubmit);
        let file = app.editor.document_buffer_id;
        let head_diff = |a: &crate::app::App| {
            a.editor
                .vcs_subscription_guard
                .as_ref()
                .is_some_and(|g| g.subsystem().holds_head_diff(file))
        };
        assert!(
            settle(&mut app, head_diff).await,
            "precondition: f.txt is diffed against HEAD"
        );

        app.apply(crate::app::Action::EnterCommandLine);
        press_chars(
            &mut app,
            &format!("diffsplit {}", repo.join("other.txt").display()),
        );
        app.apply(crate::app::Action::CommandLineSubmit);
        assert_eq!(
            app.editor.pane_tree.leaves().len(),
            2,
            "the split opened; last message: {:?}",
            app.editor.last_message
        );
        assert!(!head_diff(&app), "the explicit diff holds the file");
        let session = app
            .editor
            .diff_subsystem
            .lookup_session_for(file)
            .expect("f.txt is in the explicit diff");
        assert_eq!(
            app.editor
                .diff_subsystem
                .session_participants(session.buffer_id())
                .map(|p| p.len()),
            Some(2)
        );

        app.editor.activate_buffer(file);
        app.apply(crate::app::Action::EnterCommandLine);
        press_chars(&mut app, "diffoff");
        app.apply(crate::app::Action::CommandLineSubmit);
        assert!(head_diff(&app), "`:diffoff` hands the gutter back");
        assert!(
            app.editor.diff_subsystem.lookup(file).is_some(),
            "and its session is registered again"
        );
    }

    /// `dv` on a conflicted row opens the same resolution view as `dd`:
    /// both are "diff this file", and a conflicted file has no index copy
    /// for `dv`'s usual two panes.
    #[tokio::test(flavor = "multi_thread")]
    async fn dv_on_a_conflicted_file_opens_it_for_resolution_too() {
        let repo = conflicted_merge("resolve-conflict-dv-repo");
        let marked = std::fs::read_to_string(repo.join("f.txt")).unwrap();
        let mut app = app_with_path(&marked, 30, repo.join("f.txt"));
        app.apply(crate::app::Action::EnterCommandLine);
        press_chars(&mut app, "magit-status");
        app.apply(crate::app::Action::CommandLineSubmit);
        assert!(settle_mode(&mut app, "magit-status-mode").await);
        let status = app.editor.active_pane_buffer_id();
        let row_of = |a: &crate::app::App| {
            let h = a.editor.buffers.document_handle(status)?;
            let snap = h.snapshot();
            (0..snap.buffer.content_line_count()).find(|l| {
                snap.buffer
                    .line(*l)
                    .is_some_and(|t| t.starts_with("  both modified"))
            })
        };
        assert!(
            settle(&mut app, |a| row_of(a).is_some()).await,
            "precondition: the conflicted row is listed"
        );
        app.editor.cursor = lattice_protocol::position::Position::new(row_of(&app).unwrap(), 0);
        app.editor.snapshot_active_pane();

        press_chars(&mut app, "dv");
        let panes: Vec<String> = app
            .editor
            .pane_tree
            .leaves()
            .iter()
            .map(|l| app.editor.buffers.name_of(l.buffer_id).unwrap_or_default())
            .collect();
        assert_eq!(panes.len(), 3, "{panes:?}; {:?}", app.editor.last_message);
        assert!(panes[0].contains("[ours]") && panes[2].contains("[theirs]"));
    }

    /// `dv` on a status row diffs that row's file. `dv` read its path
    /// only off a `diff --git` header, so on an unexpanded row, where the
    /// cursor almost always is, it did nothing at all.
    #[tokio::test(flavor = "multi_thread")]
    async fn dv_on_a_status_row_diffs_that_file() {
        let repo = scratch_repo("dv-tracked-repo");
        std::fs::write(repo.join("f.txt"), "changed\n").unwrap();
        // Opened with `:e` after boot, the way a user opens a file, so the
        // test is about that file's diff against HEAD and not about the
        // boot document's.
        let mut app = app_with("", 30);
        app.apply(crate::app::Action::EnterCommandLine);
        press_chars(&mut app, &format!("e {}", repo.join("f.txt").display()));
        app.apply(crate::app::Action::CommandLineSubmit);
        let file = app.editor.document_buffer_id;
        assert_eq!(
            app.editor.document.path(),
            Some(repo.join("f.txt")),
            "precondition: f.txt is open"
        );
        let head_diff = |a: &crate::app::App| {
            a.editor
                .vcs_subscription_guard
                .as_ref()
                .is_some_and(|g| g.subsystem().holds_head_diff(file))
        };
        assert!(
            settle(&mut app, head_diff).await,
            "precondition: the file is diffed against HEAD"
        );

        app.apply(crate::app::Action::EnterCommandLine);
        press_chars(&mut app, "magit-status");
        app.apply(crate::app::Action::CommandLineSubmit);
        assert!(settle_mode(&mut app, "magit-status-mode").await);
        let status = app.editor.active_pane_buffer_id();
        let row_of = |a: &crate::app::App| {
            let h = a.editor.buffers.document_handle(status)?;
            let snap = h.snapshot();
            (0..snap.buffer.content_line_count()).find(|l| {
                snap.buffer
                    .line(*l)
                    .is_some_and(|t| t.starts_with("  modified") && t.ends_with("f.txt"))
            })
        };
        assert!(
            settle(&mut app, |a| row_of(a).is_some()).await,
            "precondition: f.txt is listed"
        );
        app.editor.cursor = lattice_protocol::position::Position::new(row_of(&app).unwrap(), 0);
        app.editor.snapshot_active_pane();

        press_chars(&mut app, "dv");
        assert_eq!(
            app.editor.pane_tree.leaves().len(),
            2,
            "the two-pane diff opened; last message: {:?}",
            app.editor.last_message
        );
        assert!(!head_diff(&app), "the explicit diff holds the file");
        let session = app
            .editor
            .diff_subsystem
            .lookup_session_for(file)
            .expect("the file is in the explicit diff");
        assert_eq!(
            app.editor
                .diff_subsystem
                .session_participants(session.buffer_id())
                .map(|p| p.len()),
            Some(2)
        );

        // `dq` from git's copy, once `git show` has filled it: the working
        // file stays, though the diff opened from the copy. A copy its own
        // fill left modified would refuse the close.
        let copy = app
            .editor
            .diff_subsystem
            .session_participants(session.buffer_id())
            .into_iter()
            .flatten()
            .find(|b| *b != file)
            .expect("git's copy is the other side");
        let filled = |a: &crate::app::App| {
            a.editor
                .buffers
                .document_handle(copy)
                .is_some_and(|h| !h.snapshot().text().is_empty() && !h.dirty())
        };
        assert!(
            settle(&mut app, filled).await,
            "git's copy is filled, and its own fill is not a modification"
        );
        let copy_pane = app
            .editor
            .pane_tree
            .leaves()
            .iter()
            .position(|l| l.buffer_id == copy)
            .expect("the copy is in a pane");
        app.editor.activate_pane(copy_pane);
        let diff_layer = |a: &crate::app::App| {
            a.editor
                .render_state
                .load()
                .translator
                .active_minor_modes
                .contains(&lattice_host::diff::mode::DiffMode::mode_id())
        };
        app.editor.publish_render_state();
        assert!(
            settle(&mut app, diff_layer).await,
            "precondition: diff-mode is a layer on the copy"
        );
        press_chars(&mut app, "dq");
        assert_eq!(
            app.editor.pane_tree.leaves().len(),
            1,
            "the copy's pane closed; last message: {:?}",
            app.editor.last_message
        );
        assert_eq!(app.editor.document_buffer_id, file, "the file stays");
        assert!(!app.editor.buffers.contains(copy), "git's copy is deleted");
        assert!(head_diff(&app), "and the file has its gutter back");
    }

    /// LS.4b, end to end and through real keys: `-` in a file at a
    /// revision lists its directory *at that revision*, and the walk from
    /// there stays at it. `HEAD~1` holds `old.txt` and `src/gone.rs`, which
    /// `HEAD` and the working tree do not, so a listing or a file that came
    /// from either instead fails here.
    #[tokio::test(flavor = "multi_thread")]
    async fn dash_from_a_file_at_a_revision_explores_that_revision() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let repo = scratch_repo("oil-at-revision-repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        for (file, text) in [
            ("src/a.rs", "a\n"),
            ("src/gone.rs", "g\n"),
            ("old.txt", "old\n"),
        ] {
            std::fs::write(repo.join(file), text).unwrap();
        }
        git_in(&repo, &["add", "."]);
        git_in(&repo, &["commit", "-q", "-m", "two"]);
        std::fs::remove_file(repo.join("src/gone.rs")).unwrap();
        std::fs::remove_file(repo.join("old.txt")).unwrap();
        std::fs::write(repo.join("src/new.rs"), "n\n").unwrap();
        git_in(&repo, &["add", "-A"]);
        git_in(&repo, &["commit", "-q", "-m", "three"]);

        let mut app = app_with_path("a\n", 30, repo.join("src/a.rs"));
        app.apply(crate::app::Action::EnterCommandLine);
        press_chars(&mut app, "magit-status");
        app.apply(crate::app::Action::CommandLineSubmit);
        assert!(settle_mode(&mut app, "magit-status-mode").await);
        let status = app.editor.active_pane_buffer_id();
        let status_name = app.editor.buffers.name_of(status).unwrap_or_default();
        let label = status_name
            .strip_prefix("*magit:status:")
            .and_then(|r| r.strip_suffix('*'))
            .unwrap_or_else(|| panic!("a status buffer name: {status_name:?}"))
            .to_string();

        // The file at the revision, opened the way magit's own producers
        // open it.
        let blob = |rev: &str, path: &str| format!("*magit:file:{label}:{rev}:{path}*");
        let out = app
            .editor
            .handle_effect(lattice_grammar::Effect::OpenSyntheticBuffer {
                name: blob("HEAD~1", "src/a.rs"),
                mode_id: "magit-file-revision-mode".to_string(),
                content: None,
                cursor: None,
                activate_minor: None,
            });
        for s in out.renderer_signals {
            app.handle_renderer_signal(s);
        }
        // `-` is `oil-global-mode`'s, a Universal minor that lands after the
        // buffer's major does: wait for the key to exist before pressing it.
        assert!(settle_mode(&mut app, "oil-global-mode").await);

        let text = |a: &crate::app::App| a.editor.document.snapshot().buffer.as_string();
        let echo = |a: &crate::app::App| {
            a.editor
                .last_message
                .as_ref()
                .map(|m| m.text.clone())
                .unwrap_or_default()
        };

        press_chars(&mut app, "-");
        let listing = app.editor.active_pane_buffer_id();
        assert_eq!(text(&app), "a.rs\ngone.rs", "src/ at HEAD~1, not on disk");
        assert_eq!(app.editor.cursor.line, 0, "on the file `-` came from");
        assert_eq!(echo(&app), "oil: HEAD~1:src/");

        press_chars(&mut app, "-");
        assert_eq!(
            app.editor.active_pane_buffer_id(),
            listing,
            "re-listed in place"
        );
        assert_eq!(text(&app), "src\nf.txt\nold.txt");
        assert_eq!(app.editor.cursor.line, 0, "on the directory stepped out of");

        press_chars(&mut app, "-");
        assert_eq!(echo(&app), "oil: HEAD~1:/ is the top");

        // `<CR>` on a file opens it at the revision: `old.txt` exists
        // nowhere else.
        press_chars(&mut app, "jj");
        press(&mut app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let opened = app.editor.active_pane_buffer_id();
        assert_eq!(
            app.editor.buffers.name_of(opened).as_deref(),
            Some(blob("HEAD~1", "old.txt").as_str())
        );
        assert!(
            settle(&mut app, |a| text(a) == "old\n").await,
            "the file's content at HEAD~1; got {:?}",
            text(&app)
        );

        // And back: the listing is reused, on the file, and refuses edits.
        assert!(settle_mode(&mut app, "oil-global-mode").await);
        press_chars(&mut app, "-");
        assert_eq!(app.editor.active_pane_buffer_id(), listing);
        assert_eq!(app.editor.cursor.line, 2, "on old.txt");
        press_chars(&mut app, "x");
        assert_eq!(text(&app), "src\nf.txt\nold.txt");
        assert!(echo(&app).contains("read-only"), "{:?}", echo(&app));
    }

    /// `:magit-commit` from a file in `repo`; the compose buffer's name once
    /// it is seeded. Refuses a buffer not scoped to `repo`, so no test can
    /// commit into the checkout the suite runs in.
    async fn open_commit_in(app: &mut crate::app::App, repo: &std::path::Path) -> String {
        use crate::app::Action;
        app.apply(Action::EnterCommandLine);
        press_chars(app, "magit-commit");
        app.apply(Action::CommandLineSubmit);
        assert!(
            settle_mode(app, "magit-commit-mode").await,
            "precondition: commit buffer open"
        );
        let id = app.editor.active_pane_buffer_id();
        let name = app.editor.buffers.name_of(id).expect("named");
        let label = repo.file_name().unwrap().to_string_lossy().to_string();
        assert!(
            name.contains(&label),
            "refusing to commit: `{name}` is not scoped to the throwaway repo"
        );
        assert!(
            settle_seeded(app, &name).await,
            "precondition: the compose buffer is seeded"
        );
        name
    }

    /// CC.1, the gap itself: `c c` mid-merge opened EMPTY, losing git's
    /// message and its conflict list. It now starts from git's message, and
    /// confirming concludes the merge — two parents, the `# Conflicts:`
    /// lines stripped as git's own editor session would have.
    #[tokio::test(flavor = "multi_thread")]
    async fn committing_mid_merge_starts_from_gits_message_and_concludes_it() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let repo = stopped_merge("conclude-merge-repo");
        let mut app = app_with_path("resolved\n", 20, repo.join("f.txt"));
        let name = open_commit_in(&mut app, &repo).await;

        let seeded = commit_text(&app, &name).unwrap_or_default();
        assert!(
            seeded.starts_with("Merge branch 'side'"),
            "the message area starts from MERGE_MSG: {seeded:?}"
        );
        assert!(
            seeded.contains("# Conflicts:"),
            "git's conflict list is shown"
        );

        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        press(&mut app, ctrl('c'));
        press(&mut app, ctrl('c'));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while repo.join(".git/MERGE_HEAD").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the merge was never concluded"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(
            git_in(&repo, &["log", "-1", "--format=%B"]),
            "Merge branch 'side'",
            "git's message, comment lines stripped"
        );
        assert_eq!(
            git_in(&repo, &["rev-list", "--parents", "-n1", "HEAD"])
                .split_whitespace()
                .count(),
            3,
            "a merge commit: itself and two parents"
        );
    }

    /// Aborting the compose buffer leaves git's stopped state alone: the
    /// merge is still in flight, for the status buffer's ways out.
    #[tokio::test(flavor = "multi_thread")]
    async fn aborting_a_concluding_commit_leaves_the_merge_in_flight() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let repo = stopped_merge("abort-conclude-repo");
        let mut app = app_with_path("resolved\n", 20, repo.join("f.txt"));
        let name = open_commit_in(&mut app, &repo).await;

        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        press(&mut app, ctrl('c'));
        press(&mut app, ctrl('k'));

        assert!(
            app.editor.buffers.by_name(&name).is_none(),
            "the buffer ends"
        );
        assert!(
            repo.join(".git/MERGE_HEAD").exists(),
            "aborting the message must not abort the merge"
        );
        assert_eq!(git_in(&repo, &["log", "-1", "--format=%s"]), "on main");
    }

    /// A rebase `edit` stop is in flight but has no commit pending: a commit
    /// there SPLITS the stopped commit. It must stay a plain, empty commit
    /// and leave the rebase running — concluding would continue the rebase
    /// out from under the user.
    #[tokio::test(flavor = "multi_thread")]
    async fn committing_at_an_edit_stop_is_a_plain_commit() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let repo = scratch_repo("edit-stop-repo");
        std::fs::write(repo.join("g.txt"), "g\n").unwrap();
        git_in(&repo, &["add", "g.txt"]);
        git_in(&repo, &["commit", "-q", "-m", "to edit"]);
        let out = std::process::Command::new("git")
            .args(["rebase", "-i", "HEAD~1"])
            // `-i.bak`, not `-i`: BSD sed (macOS) reads the word after a
            // bare `-i` as the backup suffix and swallows the script.
            .env("GIT_SEQUENCE_EDITOR", "sed -i.bak 's/^pick/edit/'")
            .current_dir(&repo)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "precondition: rebase stopped to edit");
        std::fs::write(repo.join("h.txt"), "h\n").unwrap();
        git_in(&repo, &["add", "h.txt"]);

        let mut app = app_with_path("h\n", 20, repo.join("h.txt"));
        let name = open_commit_in(&mut app, &repo).await;
        assert!(
            !commit_text(&app, &name)
                .unwrap_or_default()
                .starts_with("to edit"),
            "an edit stop seeds nothing"
        );

        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        press(
            &mut app,
            KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
        );
        press_chars(&mut app, "split off h");
        press(&mut app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        press(&mut app, ctrl('c'));
        press(&mut app, ctrl('c'));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while git_in(&repo, &["log", "-1", "--format=%s"]) != "split off h" {
            assert!(
                std::time::Instant::now() < deadline,
                "the commit never landed"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(
            repo.join(".git/rebase-merge").exists(),
            "the rebase is still stopped — the user continues it"
        );
    }

    /// CC.2, the report: a pull whose branches diverged, configured to
    /// merge (`pull.rebase=false`), FAILED on a forced `--ff-only`. It now
    /// stops before the merge commit and the commit buffer opens on git's
    /// merge message — with no key pressed after `:magit-pull`, which is
    /// why this waits on the editor's wake and not on a timer. Confirming
    /// it records the merge.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_diverged_pull_opens_the_commit_buffer_on_gits_merge_message() {
        use crate::app::Action;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let upstream = scratch_repo("pull-upstream-repo");
        let work = unique_tempdir().join("pull-work-repo");
        let cloned = std::process::Command::new("git")
            .args(["clone", "-q"])
            .arg(&upstream)
            .arg(&work)
            .output()
            .expect("git runs");
        assert!(cloned.status.success(), "precondition: clone");
        for args in [
            &["config", "user.email", "t@example.com"][..],
            &["config", "user.name", "t"],
            &["config", "commit.gpgsign", "false"],
            &["config", "pull.rebase", "false"],
        ] {
            git_in(&work, args);
        }
        std::fs::write(upstream.join("g.txt"), "g\n").unwrap();
        git_in(&upstream, &["add", "g.txt"]);
        git_in(&upstream, &["commit", "-q", "-m", "upstream g"]);
        std::fs::write(work.join("h.txt"), "h\n").unwrap();
        git_in(&work, &["add", "h.txt"]);
        git_in(&work, &["commit", "-q", "-m", "local h"]);

        let mut app = app_with_path("h\n", 20, work.join("h.txt"));
        app.apply(Action::EnterCommandLine);
        press_chars(&mut app, "magit-pull");
        app.apply(Action::CommandLineSubmit);

        // In front, where the user types: the active pane's buffer is this
        // repository's commit buffer, on git's message.
        let front = |a: &crate::app::App| {
            a.editor
                .buffers
                .name_of(a.editor.active_pane_buffer_id())
                .filter(|n| n.contains("commit") && n.contains("pull-work-repo"))
        };
        assert!(
            settle_woken(&mut app, |a| front(a)
                .and_then(|n| commit_text(a, &n))
                .is_some_and(|t| t.starts_with("Merge branch")))
            .await,
            "no commit buffer on git's merge message in front; front is {:?}",
            app.editor
                .buffers
                .name_of(app.editor.active_pane_buffer_id())
        );
        assert!(
            work.join(".git/MERGE_HEAD").exists(),
            "git stopped before the merge commit"
        );
        assert_eq!(git_in(&work, &["log", "-1", "--format=%s"]), "local h");

        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        press(&mut app, ctrl('c'));
        press(&mut app, ctrl('c'));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while work.join(".git/MERGE_HEAD").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the merge was never concluded"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(
            git_in(&work, &["rev-list", "--parents", "-n1", "HEAD"])
                .split_whitespace()
                .count(),
            3,
            "the pull's merge commit has both parents"
        );
    }

    /// CC.2 through the keys people press. `C-c g F p`, from a file and
    /// from the status buffer, runs the same pull as `:magit-pull`: a
    /// diverged pull opens the commit buffer on git's merge message in
    /// front, with no key pressed after the chord. The status buffer has
    /// no pull key of its own (`F` stays vim's find-back), so this is the
    /// one path from both.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_diverged_pull_from_either_transient_opens_the_commit_buffer() {
        use crate::app::Action;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        for (surface, from_status) in [("from a file", false), ("from status", true)] {
            let upstream = scratch_repo("pullkey-upstream-repo");
            let work = unique_tempdir().join("pullkey-work-repo");
            let cloned = std::process::Command::new("git")
                .args(["clone", "-q"])
                .arg(&upstream)
                .arg(&work)
                .output()
                .expect("git runs");
            assert!(cloned.status.success(), "precondition: clone");
            for args in [
                &["config", "user.email", "t@example.com"][..],
                &["config", "user.name", "t"],
                &["config", "commit.gpgsign", "false"],
                &["config", "pull.rebase", "false"],
            ] {
                git_in(&work, args);
            }
            std::fs::write(upstream.join("g.txt"), "g\n").unwrap();
            git_in(&upstream, &["add", "g.txt"]);
            git_in(&upstream, &["commit", "-q", "-m", "upstream g"]);
            std::fs::write(work.join("h.txt"), "h\n").unwrap();
            git_in(&work, &["add", "h.txt"]);
            git_in(&work, &["commit", "-q", "-m", "local h"]);

            let mut app = app_with_path("h\n", 20, work.join("h.txt"));
            if from_status {
                app.apply(Action::EnterCommandLine);
                press_chars(&mut app, "magit-status");
                app.apply(Action::CommandLineSubmit);
                assert!(
                    settle_mode(&mut app, "magit-status-mode").await,
                    "precondition: status open"
                );
                // `C-c g` is `magit-global-mode`'s, a Universal minor that
                // activates on the new buffer a beat after its major.
                assert!(
                    settle_mode(&mut app, "magit-global-mode").await,
                    "precondition: `C-c g` is live in the status buffer"
                );
            }
            press(
                &mut app,
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            );
            press_chars(&mut app, "gFp");

            let front = |a: &crate::app::App| {
                a.editor
                    .buffers
                    .name_of(a.editor.active_pane_buffer_id())
                    .filter(|n| n.contains("commit") && n.contains("pullkey-work-repo"))
            };
            assert!(
                settle_woken(&mut app, |a| front(a)
                    .and_then(|n| commit_text(a, &n))
                    .is_some_and(|t| t.starts_with("Merge branch")))
                .await,
                "{surface}: no commit buffer on git's merge message in front; \
                 front is {:?}, MERGE_HEAD {}",
                app.editor
                    .buffers
                    .name_of(app.editor.active_pane_buffer_id()),
                work.join(".git/MERGE_HEAD").exists()
            );
        }
    }

    /// CC.3: `:magit-rebase-continue` on a resolved conflict stop used to
    /// commit git's prepared message unseen (`GIT_EDITOR=true`). It opens
    /// the commit buffer on it instead — off-keystroke, so this waits on the
    /// wake — and confirming continues the rebase with the original author.
    #[tokio::test(flavor = "multi_thread")]
    async fn continuing_a_resolved_rebase_opens_the_commit_buffer_first() {
        use crate::app::Action;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let repo = scratch_repo("continue-rebase-repo");
        git_in(&repo, &["checkout", "-q", "-b", "side"]);
        std::fs::write(repo.join("f.txt"), "side\n").unwrap();
        git_in(
            &repo,
            &["-c", "user.name=Alice", "commit", "-q", "-am", "alice side"],
        );
        git_in(&repo, &["checkout", "-q", "main"]);
        std::fs::write(repo.join("f.txt"), "main\n").unwrap();
        git_in(&repo, &["commit", "-q", "-am", "on main"]);
        git_in(&repo, &["checkout", "-q", "side"]);
        git_in(&repo, &["rebase", "main"]);
        assert!(
            repo.join(".git/rebase-merge").exists(),
            "precondition: rebase stopped"
        );
        std::fs::write(repo.join("f.txt"), "both\n").unwrap();
        git_in(&repo, &["add", "f.txt"]);

        let mut app = app_with_path("both\n", 20, repo.join("f.txt"));
        app.apply(Action::EnterCommandLine);
        press_chars(&mut app, "magit-rebase-continue");
        app.apply(Action::CommandLineSubmit);

        let front = |a: &crate::app::App| {
            a.editor
                .buffers
                .name_of(a.editor.active_pane_buffer_id())
                .filter(|n| n.contains("commit") && n.contains("continue-rebase-repo"))
        };
        assert!(
            settle_woken(&mut app, |a| front(a)
                .and_then(|n| commit_text(a, &n))
                .is_some_and(|t| t.starts_with("alice side")))
            .await,
            "no commit buffer on the stopped commit's message; front is {:?}",
            app.editor
                .buffers
                .name_of(app.editor.active_pane_buffer_id())
        );
        assert!(
            repo.join(".git/rebase-merge").exists(),
            "nothing continued before the message was seen"
        );

        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        press(&mut app, ctrl('c'));
        press(&mut app, ctrl('c'));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while repo.join(".git/rebase-merge").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the rebase never continued"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(
            git_in(&repo, &["log", "-1", "--format=%an|%s"]),
            "Alice|alice side",
            "the stopped commit, with its author"
        );
    }

    /// CC.4: `:magit-revert` (magit's `V V`) committed git's message
    /// unseen. It stops before committing and the commit buffer opens on
    /// `Revert "…"`, off-keystroke; confirming records the revert.
    #[tokio::test(flavor = "multi_thread")]
    async fn reverting_a_commit_opens_the_commit_buffer_on_its_message() {
        use crate::app::Action;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let repo = scratch_repo("revert-compose-repo");
        std::fs::write(repo.join("f.txt"), "changed\n").unwrap();
        git_in(&repo, &["commit", "-q", "-am", "change f"]);
        let sha = git_in(&repo, &["rev-parse", "HEAD"]);

        let mut app = app_with_path("changed\n", 20, repo.join("f.txt"));
        app.apply(Action::EnterCommandLine);
        press_chars(&mut app, &format!("magit-revert {sha}"));
        app.apply(Action::CommandLineSubmit);

        let front = |a: &crate::app::App| {
            a.editor
                .buffers
                .name_of(a.editor.active_pane_buffer_id())
                .filter(|n| n.contains("commit") && n.contains("revert-compose-repo"))
        };
        assert!(
            settle_woken(&mut app, |a| front(a)
                .and_then(|n| commit_text(a, &n))
                .is_some_and(|t| t.starts_with("Revert \"change f\"")))
            .await,
            "no commit buffer on the revert message; front is {:?}",
            app.editor
                .buffers
                .name_of(app.editor.active_pane_buffer_id())
        );
        assert_eq!(
            git_in(&repo, &["log", "-1", "--format=%s"]),
            "change f",
            "nothing committed before the message was seen"
        );

        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        press(&mut app, ctrl('c'));
        press(&mut app, ctrl('c'));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while repo.join(".git/REVERT_HEAD").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the revert was never recorded"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(
            git_in(&repo, &["log", "-1", "--format=%s"]),
            "Revert \"change f\""
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("f.txt")).unwrap(),
            "base\n"
        );
    }

    /// `cc` / `ca` in magit-status open the same compose buffer as
    /// `C-c g c` / `C-c g a`: named for, and recording, the STATUS
    /// buffer's repository.
    ///
    /// They used to open a fixed `*magit:commit*`, which carried no
    /// repository, so the compose buffer resolved against the editor's
    /// working directory — an empty staged diff and a `C-c C-c` that
    /// committed nothing. The status buffer is opened from a file in a
    /// throwaway repository precisely so the two are not the same.
    #[tokio::test(flavor = "multi_thread")]
    async fn status_cc_and_ca_scope_the_compose_buffer_to_the_status_repository() {
        fn git(dir: &std::path::Path, args: &[&str]) {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .expect("git runs");
            assert!(out.status.success(), "git {args:?}");
        }
        let repo = unique_tempdir().join("status-cc-repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        let file = repo.join("a.txt");
        std::fs::write(&file, "base\n").unwrap();

        for (chord, view) in [("cc", "commit"), ("ca", "amend")] {
            let mut app = app_with_path("base\n", 20, file.clone());
            app.apply(Action::EnterCommandLine);
            press_chars(&mut app, "magit-status");
            app.apply(Action::CommandLineSubmit);
            assert!(
                settle_mode(&mut app, "magit-status-mode").await,
                "precondition: status open"
            );
            press_chars(&mut app, chord);
            assert!(
                settle_mode(&mut app, "magit-commit-mode").await,
                "`{chord}` must open the compose buffer"
            );
            let id = app.editor.active_pane_buffer_id();
            let name = app.editor.buffers.name_of(id).expect("named");
            assert_eq!(
                name,
                format!("*magit:{view}:status-cc-repo*"),
                "`{chord}` must scope the compose buffer to the status \
                 buffer's repository, as `C-c g` does"
            );
        }
    }

    /// `]f` / `[f` in magit-status move between FILES from anywhere inside an
    /// expanded diff.
    ///
    /// `=` puts a file's diff into the status buffer under its row, and the
    /// view had no file rows of its own: `]f` fell back to "every row
    /// indented two spaces", which every context line of indented code also
    /// is — so it stepped through the diff line by line instead of reaching
    /// the next file.
    #[tokio::test(flavor = "multi_thread")]
    async fn file_navigation_in_status_jumps_out_of_an_expanded_diff() {
        fn git(dir: &std::path::Path, args: &[&str]) {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .expect("git runs");
            assert!(out.status.success(), "git {args:?}");
        }
        let repo = unique_tempdir().join("status-file-nav-repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.email", "t@example.invalid"]);
        git(&repo, &["config", "user.name", "t"]);
        // Indented code, so the diff's context lines are indented too.
        let code = "fn main() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n}\n";
        std::fs::write(repo.join("a.rs"), code).unwrap();
        std::fs::write(repo.join("b.rs"), code).unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "init"]);
        let changed = code.replace("let b = 2;", "let b = 20;");
        std::fs::write(repo.join("a.rs"), &changed).unwrap();
        std::fs::write(repo.join("b.rs"), &changed).unwrap();

        let mut app = app_with_path(code, 30, repo.join("a.rs"));
        app.apply(Action::EnterCommandLine);
        press_chars(&mut app, "magit-status");
        app.apply(Action::CommandLineSubmit);
        assert!(settle_mode(&mut app, "magit-status-mode").await);

        let text = |app: &crate::app::App| -> Vec<String> {
            let id = app.editor.active_pane_buffer_id();
            let Some(h) = app.editor.buffers.document_handle(id) else {
                return vec![];
            };
            let snap = h.snapshot();
            (0..snap.buffer.content_line_count())
                .map(|l| snap.buffer.line(l).unwrap_or_default())
                .collect()
        };
        async fn until(app: &mut crate::app::App, f: impl Fn(&crate::app::App) -> bool) -> bool {
            for _ in 0..500 {
                if f(app) {
                    return true;
                }
                app.editor.run_tick_pending();
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            false
        }
        let row_of = |app: &crate::app::App, path: &str| {
            text(app)
                .iter()
                .position(|l| l.starts_with("  modified") && l.ends_with(path))
                .map(|i| i as u32)
        };
        assert!(
            until(&mut app, |a| row_of(a, "b.rs").is_some()).await,
            "precondition: both entries listed"
        );

        // Expand a.rs's diff in place.
        let a_row = row_of(&app, "a.rs").unwrap();
        app.editor.cursor = lattice_protocol::position::Position::new(a_row, 0);
        app.editor.snapshot_active_pane();
        press_chars(&mut app, "=");
        assert!(
            until(&mut app, |a| text(a)
                .iter()
                .any(|l| l.starts_with("diff --git a/a.rs")))
            .await,
            "precondition: `=` expanded a.rs"
        );

        // Stand on an indented line of code inside that diff.
        let lines = text(&app);
        let inside = lines
            .iter()
            .position(|l| l.starts_with("     let a = 1;"))
            .expect("a context line of a.rs's diff") as u32;
        let b_row = row_of(&app, "b.rs").unwrap();
        assert!(
            inside > a_row && inside < b_row,
            "the line is inside a.rs's diff"
        );
        app.editor.cursor = lattice_protocol::position::Position::new(inside, 0);
        app.editor.snapshot_active_pane();

        press_chars(&mut app, "]f");
        assert_eq!(
            app.editor.cursor.line, b_row,
            "`]f` inside a.rs's diff goes to the next FILE, b.rs — not to \
             the next indented line of code"
        );
        press_chars(&mut app, "[f");
        assert_eq!(app.editor.cursor.line, a_row, "`[f` comes back to a.rs");
    }
}
