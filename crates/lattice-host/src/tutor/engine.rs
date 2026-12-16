//! The tutor's engine: opening a lesson, checking the current exercise after
//! each move, advancing, skipping, going back, and keeping the headerline in
//! step. These are `impl Editor` methods because the tutor is a host-native
//! builtin: it opens buffers, moves the cursor and edits the lesson, all host
//! state. Design: `docs/dev/architecture/tutor-mode.md`.

use lattice_grammar::ModalState;
use lattice_protocol::position::{Position, Range};

use crate::action::EchoLevel;
use crate::buffers::BufferId;
use crate::dispatch::{DoEditOutcome, RendererSignal};
use crate::editor::Editor;
use crate::tutor::{Outcome, TutorSession};

impl Editor {
    /// `:tutor [N]` -- open the interactive Lattice tutor at lesson `N`,
    /// afresh, or with no `N` where it was left (`Self::do_tutor_resume`).
    /// The lesson is compiled in; it is written to a temp file with its own
    /// extension, so the user edits a copy in the lesson's major mode.
    /// Returns `do_edit`'s signals.
    pub fn do_tutor(&mut self, lesson: Option<u32>) -> Vec<RendererSignal> {
        let Some(lesson_num) = lesson else {
            return self.do_tutor_resume();
        };
        let Some(shipped) = crate::tutor::shipped_lesson(lesson_num) else {
            self.set_message(
                EchoLevel::Error,
                format!(
                    "lesson {lesson_num} doesn't exist (lessons 1-{} available); \
                     contributions welcome",
                    crate::tutor::LESSONS.len()
                ),
            );
            return Vec::new();
        };
        self.do_tutor_lesson(lesson_num, shipped)
    }

    /// Bare `:tutor`: carry on where the tutor was left, from the progress
    /// record. The lesson, the exercise, the section on screen, the results
    /// so far and the lesson's text all come back; a finished lesson resumes
    /// at the next one. With no record, lesson 1.
    ///
    /// A lesson open in this editor is saved first, so resuming it brings
    /// back the text as it is now, an exercise's unfinished edits included,
    /// rather than as it was when its last exercise ended.
    fn do_tutor_resume(&mut self) -> Vec<RendererSignal> {
        if let Some((buffer_id, session)) = self.tutor_session()
            && self.buffers.document_handle(buffer_id).is_some()
        {
            self.tutor_save_progress(buffer_id, &session);
        }
        let record = self
            .tutor_progress_file()
            .and_then(|p| crate::tutor::TutorProgress::load(&p));
        let Some(record) = record else {
            return self.do_tutor(Some(1));
        };
        let Some(shipped) = crate::tutor::shipped_lesson(record.lesson) else {
            return self.do_tutor(Some(1));
        };
        if record.exercise.is_none() {
            let next = if record.lesson < LESSON_COUNT {
                record.lesson + 1
            } else {
                1
            };
            return self.do_tutor(Some(next));
        }
        self.tutor_open_lesson(record.lesson, shipped, Some(&record))
    }

    /// Open `shipped` as lesson `lesson_num`: the body of `:tutor N`, apart
    /// so a test can play a lesson of its own.
    pub fn do_tutor_lesson(
        &mut self,
        lesson_num: u32,
        shipped: &crate::tutor::ShippedLesson,
    ) -> Vec<RendererSignal> {
        self.tutor_open_lesson(lesson_num, shipped, None)
    }

    /// Open `shipped` as lesson `lesson_num`, afresh, or as `resume` left it.
    ///
    /// Resuming puts back `resume`'s text only when it was played on this
    /// very lesson text (`shipped` matches): a release that changed the
    /// lesson moved its labels and blocks, and the old text would no longer
    /// fit its exercises. The lesson then resumes at the same exercise on its
    /// fresh text, and says so.
    fn tutor_open_lesson(
        &mut self,
        lesson_num: u32,
        shipped: &crate::tutor::ShippedLesson,
        resume: Option<&crate::tutor::TutorProgress>,
    ) -> Vec<RendererSignal> {
        let fingerprint = crate::tutor::fingerprint(shipped.text);
        let saved_text = resume
            .filter(|r| r.shipped == fingerprint && !r.text.is_empty())
            .map(|r| r.text.as_str());
        // What the lesson opens on: the saved text when there is one, else
        // the lesson as shipped. Written to the lesson's file, so the buffer
        // loads it clean, with no edit to undo back past.
        let lesson_text = saved_text.unwrap_or(shipped.text);
        let exercises_toml = shipped.exercises;
        let path = self.tutor_lesson_file(lesson_num, shipped.extension);
        if let Err(e) = std::fs::write(&path, lesson_text) {
            self.set_message(
                EchoLevel::Error,
                format!("tutor: failed to write lesson file: {e}"),
            );
            return Vec::new();
        }
        // Forced, so a lesson you have edited reloads from the file instead
        // of refusing with "no write since last change": `:tutor N` always
        // starts afresh, and a resume opens on the text it saved.
        let outcome = self.do_edit(Some(path), true);
        let signals = match outcome {
            DoEditOutcome::Opened(s) | DoEditOutcome::Activated(s) | DoEditOutcome::Reloaded(s) => {
                s
            }
            DoEditOutcome::Directory(d) => self.do_open_oil(Some(d)),
            DoEditOutcome::NoFileName | DoEditOutcome::Failed | DoEditOutcome::NotText(_) => {
                return Vec::new();
            }
        };
        // A lesson already open in another buffer is switched to with its
        // edits; put its text back to what it opens on.
        if self.document.text() != lesson_text {
            // To the true end: the rope's count includes the empty line
            // after a final newline, which `content_line_count` leaves out.
            // Stopping short kept the old final newline beside the lesson's
            // own, and each restart grew the lesson by a blank line.
            let lines = self.document.snapshot().buffer.rope_line_count();
            let last = lines.saturating_sub(1);
            let last_len = self
                .document
                .snapshot()
                .buffer
                .line(last)
                .map_or(0, |l| l.trim_end_matches('\n').len());
            let edit = lattice_protocol::edit::Edit::replace(
                Range::new(Position::new(0, 0), Position::new(last, last_len as u32)),
                lesson_text,
            );
            if let Err(e) = self.apply_edit_batch_blocking(vec![edit]) {
                self.set_message(
                    EchoLevel::Error,
                    format!("tutor: could not reset the lesson text: {e:?}"),
                );
                return signals;
            }
        }
        // Seed the session on the lesson buffer that was just opened (now
        // `self.document_buffer_id`), then open its section view.
        let buffer_id = self.document_buffer_id;
        let mut session =
            match TutorSession::load(lesson_num, LESSON_COUNT, shipped.text, exercises_toml) {
                Ok(s) => s,
                Err(e) => {
                    self.set_message(
                        EchoLevel::Error,
                        format!("tutor: failed to load session: {e}"),
                    );
                    return signals;
                }
            };
        let registry = self.registry.load_full();
        if let Err(e) = session.resolve(
            |name| registry.id_by_name(name),
            |name| self.config.lookup(name).is_some(),
        ) {
            self.set_message(EchoLevel::Error, e);
            return signals;
        }
        session.high_score = self.tutor_scores_file().map_or(0, |p| {
            crate::tutor::TutorScores::load_or_default(&p).high_score(lesson_num)
        });
        session.shipped = fingerprint;
        if let Some(record) = resume {
            session.restore(&record.results, record.exercise.as_deref());
        }
        let handle = lattice_cells::SimpleHeaderlineHandle::new(
            crate::tutor::TutorViewState::default(),
            crate::tutor::render_tutor_headerline,
        );
        self.tutor_dress(buffer_id, &handle);
        self.tutor_buffer = Some(buffer_id);
        if let Some(old) = self.tutor_view.take() {
            self.tutor_close_view(old);
        }
        match self.tutor_open_view(buffer_id, lesson_num, &handle) {
            Some(view) => {
                self.tutor_view = Some(view);
                let section = resume.map_or(0, |r| {
                    let (text, _) = self.tutor_source_text(buffer_id);
                    let lines: Vec<&str> = text.lines().collect();
                    r.section
                        .min(session.sections(&lines).len().saturating_sub(1))
                });
                self.tutor_show_section(&mut session, section);
            }
            None => self.tutor_seat_current(&mut session),
        }
        if let Some(record) = resume {
            let at = session
                .current_exercise()
                .map_or_else(String::new, |e| format!(", exercise {}", e.id));
            let changed = if saved_text.is_none() {
                "; the lesson has changed since, so its text starts afresh"
            } else {
                ""
            };
            self.set_message(
                EchoLevel::Info,
                format!("tutor: back at lesson {}{at}{changed}", record.lesson),
            );
        }
        self.tutor_store(buffer_id, session);
        self.publish_render_state();
        signals
    }

    /// Put the tutor's headerline and `tutor-mode` on `buffer`: the lesson
    /// buffer and its section view both carry them, so the keys work and the
    /// headerline shows on either.
    fn tutor_dress(
        &mut self,
        buffer: BufferId,
        handle: &lattice_cells::SimpleHeaderlineHandle<crate::tutor::TutorViewState>,
    ) {
        // Unregister any stale provider (a lesson reopened), then register.
        let provider_id = buffer.0 as u64 ^ crate::tutor::TUTOR_PROVIDER_TAG;
        self.virtual_row_providers.unregister(buffer, provider_id);
        self.virtual_row_providers
            .register(buffer, std::sync::Arc::new(handle.provider(provider_id)));
        self.buffer_locals
            .entry(buffer)
            .or_default()
            .insert(crate::tutor::TutorHeaderlineState(handle.clone()));
        let proto_id = lattice_protocol::ids::BufferId::new(buffer.0 as u64);
        let mut active = self.active_modes.remove(&buffer).unwrap_or_default();
        if let Err(e) = self.mode_registry.load_full().activate_minor(
            &mut active,
            &self.mode_guards,
            &self.config,
            &self.event_bus,
            &self.services,
            proto_id,
            crate::tutor::TutorMode::mode_id(),
            self.capabilities_for_proto(proto_id),
        ) {
            self.note_activation_failure(buffer, crate::tutor::TutorMode::mode_id(), &e);
        }
        self.active_modes.insert(buffer, active);
    }

    /// Open the lesson's section view: a one-excerpt multibuffer over the
    /// lesson buffer, as `narrow` makes, with `narrow-mode` on it so `:w`
    /// saves the lesson and `:widen` returns to the whole document. It has no
    /// excerpt header and no `[narrow]` status row: the tutor's headerline
    /// is the row above the text. `None` when the lesson buffer has no
    /// document handle, and the lesson is then played on the whole document.
    fn tutor_open_view(
        &mut self,
        source: BufferId,
        lesson: u32,
        handle: &lattice_cells::SimpleHeaderlineHandle<crate::tutor::TutorViewState>,
    ) -> Option<BufferId> {
        let doc = self.buffers.document_handle(source)?;
        let mut sources = std::collections::HashMap::new();
        sources.insert(source, doc);
        let registry = self.registry.clone();
        let langs = lattice_syntax::LangRegistry::standard().ok();
        let view = lattice_multibuffer::create_multibuffer_view(
            self,
            sources,
            vec![lattice_multibuffer::Excerpt::new(source, 0, 0)],
            lattice_multibuffer::MultibufferViewConfig {
                name: Some(format!("*tutor:lesson-{lesson}*")),
                flags: lattice_core::BufferFlags::default(),
                fold_grouping: lattice_multibuffer::FoldGrouping::HeaderRuns,
            },
            registry,
            langs,
        );
        lattice_mode::ModeActivator::activate_minor_by_id(
            self,
            view,
            lattice_multibuffer::providers::narrow::NarrowMode::mode_id(),
        );
        self.tutor_dress(view, handle);
        let _ = self.activate_buffer(view);
        Some(view)
    }

    /// Close a section view left by a lesson that is no longer open, unless a
    /// pane still shows it.
    fn tutor_close_view(&mut self, view: BufferId) {
        let shown = self.pane_tree.leaves().iter().any(|l| l.buffer_id == view);
        if shown || self.tutor_view_handle(view).is_none() {
            return;
        }
        let provider_id = view.0 as u64 ^ crate::tutor::TUTOR_PROVIDER_TAG;
        self.virtual_row_providers.unregister(view, provider_id);
        self.tutor_end_celebration();
        self.forget_transient_buffer(view);
    }

    /// The section view's multibuffer handle, while the view exists.
    fn tutor_view_handle(
        &self,
        view: BufferId,
    ) -> Option<std::sync::Arc<lattice_multibuffer::MultibufferDocumentHandle>> {
        self.services
            .get::<lattice_multibuffer::MultibufferRegistryHandle>()
            .and_then(|reg| reg.handle(view))
    }

    /// `:tutor-next` / `<C-s>`: move on. Skips the current exercise; when the
    /// section on screen has nothing left, goes to the next section; on a
    /// finished lesson's card opens the next lesson, or says there is none.
    pub fn do_tutor_advance(&mut self) -> Vec<RendererSignal> {
        let Some((buffer_id, session)) = self.tutor_session() else {
            return Vec::new();
        };
        if !session.is_complete() {
            return self.do_tutor_skip();
        }
        self.tutor_next_lesson(buffer_id, session)
    }

    fn tutor_next_lesson(
        &mut self,
        buffer_id: BufferId,
        session: TutorSession,
    ) -> Vec<RendererSignal> {
        if session.lesson >= session.total_lessons {
            self.set_message(EchoLevel::Info, "tutor: that was the last lesson");
            self.tutor_store(buffer_id, session);
            return Vec::new();
        }
        self.do_tutor(Some(session.lesson + 1))
    }

    /// End the current exercise without scoring it and move to the next. A
    /// manual exercise is marked done rather than skipped: `<C-s>` is how
    /// you say you did it. In the section view, an exercise off screen is
    /// not skipped: with nothing left on screen, `<C-s>` goes on to the next
    /// section instead, and a skip that clears the section goes on too.
    fn do_tutor_skip(&mut self) -> Vec<RendererSignal> {
        let Some((buffer_id, mut session)) = self.tutor_session() else {
            return Vec::new();
        };
        if session.is_complete() {
            return Vec::new();
        }
        let in_view = self.tutor_in_view();
        if let Some(frame) = in_view {
            let (text, _) = self.tutor_source_text(frame.source);
            let lines: Vec<&str> = text.lines().collect();
            let secs = session.sections(&lines);
            let on_screen =
                session.exercise_section(session.current, &lines, &secs) == Some(session.section);
            if !on_screen {
                return self.do_tutor_next_section();
            }
        }
        let outcome = if session.current_exercise().is_some_and(|e| e.is_manual()) {
            Outcome::Marked
        } else {
            Outcome::Skipped
        };
        session.finish_current(outcome);
        self.tutor_seat_current(&mut session);
        self.tutor_store(buffer_id, session);
        if let Some(frame) = in_view {
            let (text, _) = self.tutor_source_text(frame.source);
            let lines: Vec<&str> = text.lines().collect();
            if let Some((_, s)) = self.tutor_session()
                && !s.is_complete()
                && s.left_in_section(s.section, &lines, &s.sections(&lines)) == 0
            {
                return self.do_tutor_next_section();
            }
        }
        Vec::new()
    }

    /// `<C-j>` / `:tutor-next-section`: the next section, once every
    /// exercise in the one on screen has ended. Pressed early it says how
    /// many are left and that `<C-s>` skips one. On the last section, the
    /// next lesson.
    pub fn do_tutor_next_section(&mut self) -> Vec<RendererSignal> {
        let Some((buffer_id, mut session)) = self.tutor_session() else {
            return Vec::new();
        };
        let Some(frame) = self.tutor_frame() else {
            return Vec::new();
        };
        self.tutor_key_is_free();
        let (text, _) = self.tutor_source_text(frame.source);
        let lines: Vec<&str> = text.lines().collect();
        let secs = session.sections(&lines);
        let left = session.left_in_section(session.section, &lines, &secs);
        if left > 0 {
            let what = if left == 1 {
                "1 exercise is".to_owned()
            } else {
                format!("{left} exercises are")
            };
            self.set_message(
                EchoLevel::Warn,
                format!("tutor: {what} left in this section; <C-s> skips one"),
            );
            return Vec::new();
        }
        if session.section + 1 >= secs.len() {
            if session.is_complete() {
                return self.tutor_next_lesson(buffer_id, session);
            }
            return Vec::new();
        }
        let next = session.section + 1;
        self.tutor_show_section(&mut session, next);
        self.tutor_store(buffer_id, session);
        Vec::new()
    }

    /// `<C-k>` / `:tutor-prev-section`: the previous section. Nothing is
    /// reset, and `<C-j>` comes back: every section behind is clear.
    pub fn do_tutor_prev_section(&mut self) -> Vec<RendererSignal> {
        let Some((buffer_id, mut session)) = self.tutor_session() else {
            return Vec::new();
        };
        if self.tutor_frame().is_none() || session.section == 0 {
            return Vec::new();
        }
        self.tutor_key_is_free();
        let prev = session.section - 1;
        self.tutor_show_section(&mut session, prev);
        self.tutor_store(buffer_id, session);
        Vec::new()
    }

    /// `:tutor-prev`: go back one exercise and restore its practice block to
    /// the lesson's text, so it can be done again. The restore is one edit,
    /// so `u` brings back what you had.
    pub fn do_tutor_retreat(&mut self) -> Vec<RendererSignal> {
        let Some((buffer_id, mut session)) = self.tutor_session() else {
            return Vec::new();
        };
        if session.current == 0 {
            return Vec::new();
        }
        session.retreat();
        if let Some(frame) = self.tutor_frame() {
            if frame.view.is_some() {
                let (text, _) = self.tutor_source_text(frame.source);
                let lines: Vec<&str> = text.lines().collect();
                let secs = session.sections(&lines);
                if let Some(sec) = session.exercise_section(session.current, &lines, &secs)
                    && sec != session.section
                {
                    // Shown, not seated: the block still holds the answer,
                    // so seating now would pass it again as done early.
                    self.tutor_point_view(&mut session, sec);
                }
            }
            self.tutor_restore_block(&session, session.current);
        }
        self.tutor_seat_current(&mut session);
        self.tutor_store(buffer_id, session);
        Vec::new()
    }

    /// Bring the tutor up to date after a move. Runs at the end of every
    /// top-level action that is a move (`Editor::moves`), and only while the
    /// lesson or its section view is the focused pane with no popup.
    ///
    /// The last exercise's result shows until this move, and the hint
    /// appears once the exercise has taken more than twice par. The
    /// exercise is checked only in Normal mode with no chord pending, only
    /// while it is on screen, and only when the text or cursor changed since
    /// the last check. With nothing to change it returns before the session
    /// is cloned.
    pub(crate) fn tutor_after_move(&mut self) {
        let Some(frame) = self.tutor_frame() else {
            return;
        };
        let checkable = self.modal == ModalState::Normal && self.partial_chord.is_empty();
        let stamp = frame.stamp(self);
        let cursor = frame.to_source(self.cursor);
        let Some(session) = self
            .buffer_locals
            .get(&frame.source)
            .and_then(|l| l.get::<TutorSession>())
        else {
            self.tutor_buffer = None;
            return;
        };
        let check = checkable && session.last_stamp != Some(stamp);
        let hint = session.hint_due(self.moves);
        if !check && session.flash.is_none() && session.hint_shown == hint {
            return;
        }
        let mut session = session.clone();
        session.flash = None;
        session.hint_shown = hint;
        if check {
            session.last_stamp = Some(stamp);
            let (text, _) = self.tutor_source_text(frame.source);
            let lines: Vec<&str> = text.lines().collect();
            let secs = session.sections(&lines);
            if frame.view.is_some() {
                // Edits move the section's bounds; keep all of it on screen.
                self.tutor_fit_view(&frame, &secs, session.section);
            }
            if !session.is_complete() {
                let on_screen = frame.view.is_none()
                    || session.exercise_section(session.current, &lines, &secs)
                        == Some(session.section);
                session.label_missing = session.block(session.current, &lines).is_none();
                let at = Some((cursor.line as usize, cursor.byte as usize));
                if on_screen
                    && session.exercise_done(session.current, &lines, at, &self.tutor_world())
                {
                    let outcome = session.done_now(self.moves);
                    session.finish_current(outcome);
                    self.tutor_seat_current(&mut session);
                }
            }
        }
        self.tutor_store(frame.source, session);
    }

    /// Moving between sections is reading, not playing: the key that did it
    /// is handed back, so looking ahead or back costs the exercise on screen
    /// nothing.
    fn tutor_key_is_free(&mut self) {
        self.moves = self.moves.saturating_sub(1);
    }

    /// Show section `index` in the section view: move the view's excerpt to
    /// it, put its heading at the top, and the cursor on the current
    /// exercise when that is in the section, else on the heading.
    fn tutor_show_section(&mut self, session: &mut TutorSession, index: usize) {
        self.tutor_point_view(session, index);
        self.tutor_seat_current(session);
        self.ensure_cursor_visible();
    }

    /// Point the section view at section `index`, heading at the top and the
    /// cursor on it, without seating an exercise.
    fn tutor_point_view(&mut self, session: &mut TutorSession, index: usize) {
        let Some(frame) = self.tutor_frame().filter(|f| f.view.is_some()) else {
            session.section = index;
            return;
        };
        let (text, _) = self.tutor_source_text(frame.source);
        let lines: Vec<&str> = text.lines().collect();
        let secs = session.sections(&lines);
        let index = index.min(secs.len().saturating_sub(1));
        session.section = index;
        self.tutor_fit_view(&frame, &secs, index);
        self.scroll = 0;
        self.cursor = Position::new(0, 0);
    }

    /// Point the section view at section `index`, if it is not already.
    fn tutor_fit_view(&mut self, frame: &TutorFrame, secs: &[crate::tutor::Section], index: usize) {
        let (Some(view), Some(sec)) = (frame.view, secs.get(index)) else {
            return;
        };
        let Some(handle) = self.tutor_view_handle(view) else {
            return;
        };
        let (start, end) = (sec.start as u32, sec.end.saturating_sub(1) as u32);
        let current = handle.excerpts();
        if current.len() == 1 && current[0].start_line == start && current[0].end_line == end {
            return;
        }
        let Some(doc) = self.buffers.document_handle(frame.source) else {
            return;
        };
        let mut sources = std::collections::HashMap::new();
        sources.insert(frame.source, doc);
        handle.replace_excerpts(
            sources,
            vec![lattice_multibuffer::Excerpt::new(frame.source, start, end)],
        );
    }

    /// Make the current exercise ready to play: pass any exercise that is
    /// already done (you did it while reading ahead), then put the cursor on
    /// its practice text. In the section view only exercises on screen are
    /// seated; one in a later section waits for `<C-j>`. On the whole
    /// document its section heading goes to the top of the view as well.
    /// Only moves the cursor when the lesson is the focused pane.
    fn tutor_seat_current(&mut self, session: &mut TutorSession) {
        // The new exercise's moves and commands start from here, even
        // off-screen.
        session.started_at = self.moves;
        session.hint_shown = false;
        self.tutor_log.clear();
        let Some(frame) = self.tutor_frame() else {
            return;
        };
        let (text, _) = self.tutor_source_text(frame.source);
        let lines: Vec<&str> = text.lines().collect();
        let secs = session.sections(&lines);
        let on_screen = |s: &TutorSession| {
            frame.view.is_none() || s.exercise_section(s.current, &lines, &secs) == Some(s.section)
        };
        while !session.is_complete() && on_screen(session) {
            let start = session.start_position(session.current, &lines);
            let world = self.tutor_world();
            if start
                .is_some_and(|s| session.exercise_done(session.current, &lines, Some(s), &world))
            {
                session.finish_current(Outcome::DoneEarly);
                continue;
            }
            break;
        }
        let stamp_now = |editor: &Editor, frame: &TutorFrame| frame.stamp(editor);
        if session.is_complete() || !on_screen(session) {
            session.last_stamp = Some(stamp_now(self, &frame));
            return;
        }
        let Some((line, col)) = session.start_position(session.current, &lines) else {
            session.label_missing = true;
            session.last_stamp = Some(stamp_now(self, &frame));
            return;
        };
        if frame.view.is_none()
            && let Some(heading) = session.section_line(session.current, &lines)
        {
            self.cursor = Position::new(heading as u32, 0);
            self.do_scroll_cursor_to(lattice_grammar::ScrollPos::Top);
        }
        self.cursor = frame.to_pane(Position::new(line as u32, col as u32));
        self.ensure_cursor_visible();
        // The jump is not a move: the next check starts from here.
        session.last_stamp = Some(stamp_now(self, &frame));
    }

    /// Put exercise `index`'s practice block back the way the lesson ships
    /// it, as one edit in the focused pane, so `u` there undoes it.
    fn tutor_restore_block(&mut self, session: &TutorSession, index: usize) {
        let Some(frame) = self.tutor_frame() else {
            return;
        };
        let (text, _) = self.tutor_source_text(frame.source);
        let lines: Vec<&str> = text.lines().collect();
        let Some(block) = session.block(index, &lines) else {
            return;
        };
        let original = &session.originals[index];
        if block.text(&lines) == **original {
            return;
        }
        // Lines of the focused pane: the view's, or the lesson's.
        let pane_lines = self.document.snapshot().buffer.content_line_count() as usize;
        let start = frame.to_pane(Position::new(block.start as u32, 0)).line;
        let end = frame.to_pane(Position::new(block.end as u32, 0)).line;
        let edit = if (end as usize) < pane_lines {
            let replacement = if original.is_empty() {
                String::new()
            } else {
                format!("{original}\n")
            };
            lattice_protocol::edit::Edit::replace(
                Range::new(Position::new(start, 0), Position::new(end, 0)),
                replacement,
            )
        } else {
            let last = pane_lines.saturating_sub(1) as u32;
            let last_len = self
                .document
                .snapshot()
                .buffer
                .line(last)
                .map_or(0, |l| l.trim_end_matches('\n').len());
            lattice_protocol::edit::Edit::replace(
                Range::new(
                    Position::new(start, 0),
                    Position::new(last, last_len as u32),
                ),
                original.to_string(),
            )
        };
        if let Err(e) = self.apply_edit_batch_blocking(vec![edit]) {
            tracing::debug!(error = ?e, "tutor: could not restore the practice block");
        }
    }

    /// Where the lesson is being played: its section view or the lesson
    /// buffer, when either is the focused pane and no popup has focus.
    fn tutor_frame(&self) -> Option<TutorFrame> {
        let source = self.tutor_buffer?;
        if self.popup_focused {
            return None;
        }
        let active = self.active_pane_buffer_id();
        if active == source {
            return Some(TutorFrame {
                source,
                view: None,
                offset: 0,
            });
        }
        let view = self.tutor_view.filter(|v| *v == active)?;
        let excerpt = self
            .tutor_view_handle(view)?
            .excerpts()
            .into_iter()
            .next()?;
        Some(TutorFrame {
            source,
            view: Some(view),
            offset: excerpt.start_line,
        })
    }

    /// The section view's frame, when it is the focused pane.
    fn tutor_in_view(&self) -> Option<TutorFrame> {
        self.tutor_frame().filter(|f| f.view.is_some())
    }

    /// The lesson's text and text version, read from the lesson buffer
    /// whichever pane is focused.
    ///
    /// The section view forwards its edits to the lesson buffer
    /// asynchronously, so this first waits for those to land. It is only
    /// reached when the tutor has something to do (a check, a skip, a
    /// section move), never on a move that changes nothing.
    fn tutor_source_text(&self, source: BufferId) -> (String, u64) {
        if let Some(handle) = self.tutor_view.and_then(|v| self.tutor_view_handle(v))
            && let Err(e) = lattice_runtime::block_on(handle.sources_settled())
        {
            tracing::debug!(error = ?e, "tutor: the lesson buffer did not settle");
        }
        self.buffers.document_handle(source).map_or_else(
            || (String::new(), 0),
            |d| (d.snapshot().buffer.as_string(), d.text_version()),
        )
    }

    /// The editor state the tutor's checks read: what ran, options, panes.
    pub fn tutor_world(&self) -> impl crate::tutor::World + '_ {
        EditorWorld { editor: self }
    }

    /// Option `name` as `:set name?` shows it in the focused pane: the
    /// buffer's own value when it has one, else the global one.
    fn tutor_option(&self, name: &str) -> Option<String> {
        let opt = self.config.lookup(name)?;
        let key = self.config.key_for_name(name)?;
        let local = self
            .buffer_local_overrides
            .get(&self.active_pane_buffer_id())
            .and_then(|set| set.iter().filter(|ov| ov.key == key).last())
            .and_then(|ov| opt.format_erased_value(&ov.value));
        Some(local.unwrap_or_else(|| opt.get_formatted()))
    }

    /// The live session and the buffer it is on.
    fn tutor_session(&self) -> Option<(BufferId, TutorSession)> {
        let buffer_id = self.tutor_buffer?;
        let session = self
            .buffer_locals
            .get(&buffer_id)
            .and_then(|l| l.get::<TutorSession>())
            .cloned()?;
        Some((buffer_id, session))
    }

    /// Store `session` and redraw the headerline from it. Saves the progress
    /// record when the session moved on, the score when the lesson has just
    /// completed, and tells the section view's `<CR>` whether the lesson card
    /// is showing.
    fn tutor_store(&mut self, buffer_id: BufferId, mut session: TutorSession) {
        session.section_note = self.tutor_section_note(&session);
        if let Some(state) = self
            .buffer_locals
            .get(&buffer_id)
            .and_then(|l| l.get::<crate::tutor::TutorHeaderlineState>())
        {
            state.0.update(|s| s.update_for_display(&session));
        }
        let old = self
            .buffer_locals
            .get(&buffer_id)
            .and_then(|l| l.get::<TutorSession>());
        let just_completed = session.is_complete() && old.is_some_and(|o| !o.is_complete());
        // Where the tutor stands moved: the record follows. Not on a key that
        // only flashed a result or showed a hint, which changes none of it.
        let moved_on = old.is_none_or(|o| {
            o.lesson != session.lesson
                || o.current != session.current
                || o.section != session.section
                || o.results != session.results
        });
        if moved_on {
            self.tutor_save_progress(buffer_id, &session);
        }
        if just_completed {
            let finished_tutor = self.tutor_save_score(&session);
            self.tutor_celebrate(buffer_id, finished_tutor);
        } else if !session.is_complete() {
            self.tutor_end_celebration();
        }
        if let Some(view) = self.tutor_view {
            self.buffer_locals
                .entry(view)
                .or_default()
                .insert(crate::tutor::TutorCard(session.is_complete()));
        }
        self.buffer_locals
            .entry(buffer_id)
            .or_default()
            .insert(session);
    }

    /// What the headerline says about the section on screen, when the
    /// section view exists.
    fn tutor_section_note(&self, session: &TutorSession) -> Option<crate::tutor::SectionNote> {
        let view = self.tutor_view?;
        self.tutor_view_handle(view)?;
        let (text, _) = self.tutor_source_text(self.tutor_buffer?);
        let lines: Vec<&str> = text.lines().collect();
        let secs = session.sections(&lines);
        let sec = secs.get(session.section)?;
        let title = sec
            .heading
            .and_then(|k| session.section_map.headings.get(k))
            .map_or_else(String::new, |h| crate::tutor::section_title(h).to_owned());
        Some(crate::tutor::SectionNote {
            title,
            left: session.left_in_section(session.section, &lines, &secs),
            last: session.section + 1 >= secs.len(),
        })
    }

    /// Record the lesson's score if it beats the saved high score.
    /// Save a finished lesson's score. Returns whether this finished the
    /// tutor: every shipped lesson is now finished, and either this lesson is
    /// the last one or the set was not whole before. Finishing the last
    /// lesson again earns the fireworks again; finishing an earlier one
    /// again does not.
    fn tutor_save_score(&self, session: &TutorSession) -> bool {
        let Some(path) = self.tutor_scores_file() else {
            return false;
        };
        let mut scores = crate::tutor::TutorScores::load_or_default(&path);
        let all = |s: &crate::tutor::TutorScores| (1..=LESSON_COUNT).all(|n| s.finished(n));
        let before = all(&scores);
        if scores.record(session.lesson, session.score()) {
            scores.save(&path);
        }
        all(&scores) && (session.lesson == LESSON_COUNT || !before)
    }

    /// Celebrate a finished lesson: twinkle its banner, and when this
    /// finished the tutor, set off fireworks over the section view. With
    /// `tutor.animations` off, each shows at its last frame.
    fn tutor_celebrate(&mut self, buffer_id: BufferId, finished_tutor: bool) {
        use crate::tutor::celebrate::{SKY_FRAMES, SKY_PROVIDER_TAG};
        self.tutor_end_celebration();
        let animate = self
            .config
            .get_typed::<crate::tutor::TutorAnimations>()
            .is_none_or(|on| *on);
        let sky = match (finished_tutor, self.tutor_view) {
            (true, Some(view)) => {
                let scores = self
                    .tutor_scores_file()
                    .map(|p| crate::tutor::TutorScores::load_or_default(&p))
                    .unwrap_or_default();
                let sky = std::sync::Arc::new(crate::tutor::Fireworks::new(
                    view.0 as u64 ^ SKY_PROVIDER_TAG,
                    crate::tutor::SkyTotals {
                        lessons: LESSON_COUNT,
                        points: scores.total(),
                    },
                ));
                if !animate {
                    sky.set_frame(SKY_FRAMES - 1);
                }
                self.virtual_row_providers.register(view, sky.clone());
                // The sky sits above the view's first line: bring it into
                // sight. The lesson is over, so the cursor is free to move.
                if self.active_pane_buffer_id() == view {
                    self.cursor = Position::new(0, 0);
                    self.do_scroll_cursor_to(lattice_grammar::ScrollPos::Top);
                }
                Some((view, sky))
            }
            _ => None,
        };
        let header = self
            .buffer_locals
            .get(&buffer_id)
            .and_then(|l| l.get::<crate::tutor::TutorHeaderlineState>())
            .map(|state| state.0.clone());
        let gate = if animate {
            if let Some(header) = &header {
                header.update(|s| s.sparkle = Some(0));
            }
            let frames_sky = sky.as_ref().map(|(_, s)| s.clone());
            self.tutor_play(header, frames_sky)
        } else {
            None
        };
        self.tutor_celebration = Some(crate::tutor::Celebration { gate, sky });
    }

    /// `:tutor-fireworks`: play the finale over the focused window, at the
    /// top of what it shows, then take it down. A preview, so it ignores
    /// `tutor.animations` (you asked to see it move) and needs no lesson.
    pub fn do_tutor_fireworks(&mut self) {
        use crate::tutor::celebrate::SKY_PROVIDER_TAG;
        use lattice_cells::virtual_rows::AnchorPosition;
        self.tutor_end_celebration();
        let buffer = self.active_pane_buffer_id();
        let scores = self
            .tutor_scores_file()
            .map(|p| crate::tutor::TutorScores::load_or_default(&p))
            .unwrap_or_default();
        // Above the first line when it is in sight; otherwise under the top
        // line on screen, which is in sight whatever the scroll.
        let (line, position) = match self.scroll {
            0 => (0, AnchorPosition::Above),
            top => (top, AnchorPosition::Below),
        };
        let sky = std::sync::Arc::new(crate::tutor::Fireworks::preview(
            buffer.0 as u64 ^ SKY_PROVIDER_TAG,
            crate::tutor::SkyTotals {
                lessons: LESSON_COUNT,
                points: scores.total(),
            },
            line,
            position,
        ));
        self.virtual_row_providers.register(buffer, sky.clone());
        let gate = self.tutor_play(None, Some(sky.clone()));
        self.tutor_celebration = Some(crate::tutor::Celebration {
            gate,
            sky: Some((buffer, sky)),
        });
    }

    /// Play a celebration's frames on an idle gate that re-arms itself
    /// until the last: the banner's twinkle on `header`, the fireworks on
    /// `sky`. `None` when the editor has no gate registry.
    fn tutor_play(
        &self,
        header: Option<lattice_cells::SimpleHeaderlineHandle<crate::tutor::TutorViewState>>,
        sky: Option<std::sync::Arc<crate::tutor::Fireworks>>,
    ) -> Option<lattice_mode::idle_gate::IdleGateHandle> {
        use crate::tutor::celebrate::{FRAME, SPARKLE_FRAMES};
        let registry = self
            .services
            .get::<lattice_mode::idle_gate::IdleGateRegistryHandle>()?;
        // The banner always gets its full twinkle, so a sky shorter than it
        // still lets it finish.
        let last = sky
            .as_ref()
            .map_or(SPARKLE_FRAMES, |s| s.end_frame().max(SPARKLE_FRAMES));
        let rearm: std::sync::Arc<std::sync::OnceLock<lattice_mode::idle_gate::IdleGateRearmer>> =
            std::sync::Arc::default();
        let mut frame = 0u32;
        let handler = {
            let rearm = rearm.clone();
            Box::new(move || {
                frame += 1;
                if frame <= SPARKLE_FRAMES
                    && let Some(header) = &header
                {
                    header.update(|s| s.sparkle = (frame < SPARKLE_FRAMES).then_some(frame));
                }
                if let Some(sky) = &sky
                    && frame <= sky.end_frame()
                {
                    sky.set_frame(frame);
                }
                if frame < last
                    && let Some(rearm) = rearm.get()
                {
                    rearm.arm(tokio::time::Instant::now() + FRAME);
                }
                Vec::new()
            })
        };
        let gate = registry.register("tutor-celebration", handler);
        let _ = rearm.set(gate.rearmer());
        gate.arm(tokio::time::Instant::now() + FRAME);
        Some(gate)
    }

    /// Stop a celebration and take its fireworks down.
    fn tutor_end_celebration(&mut self) {
        let Some(celebration) = self.tutor_celebration.take() else {
            return;
        };
        if let Some((view, sky)) = celebration.sky {
            use lattice_cells::virtual_rows::VirtualRowProvider;
            self.virtual_row_providers.unregister(view, sky.id());
        }
    }

    /// Where high scores are kept: `tutor_scores_path` when set, else the
    /// config home once the binary has enabled persistence; `None` keeps
    /// nothing.
    fn tutor_scores_file(&self) -> Option<std::path::PathBuf> {
        self.tutor_scores_path.clone().or_else(|| {
            crate::tutor::persistence_enabled()
                .then(crate::tutor::default_scores_path)
                .flatten()
        })
    }

    /// The file lesson `lesson` is played in: `tutor/lesson-N.<ext>` beside
    /// the scores, so it is this editor's own, or in the temp dir when the
    /// tutor keeps nothing. A file in the shared temp dir is shared by every
    /// editor on the machine: two windows, or two users, would each open on
    /// the text the other last wrote.
    fn tutor_lesson_file(&self, lesson: u32, extension: &str) -> std::path::PathBuf {
        let name = format!("lesson-{lesson}.{extension}");
        let own = self
            .tutor_scores_file()
            .and_then(|p| p.parent().map(|d| d.join("tutor")))
            .filter(|dir| match std::fs::create_dir_all(dir) {
                Ok(()) => true,
                Err(e) => {
                    tracing::debug!(
                        path = %dir.display(),
                        error = %e,
                        "tutor: could not create the lesson dir, using the temp dir"
                    );
                    false
                }
            });
        match own {
            Some(dir) => dir.join(name),
            None => std::env::temp_dir().join(format!("lattice-tutor-{name}")),
        }
    }

    /// Where the progress record is kept: beside the scores.
    fn tutor_progress_file(&self) -> Option<std::path::PathBuf> {
        self.tutor_scores_file()
            .map(|p| crate::tutor::progress_path(&p))
    }

    /// Write where the tutor stands to the progress record. A finished
    /// lesson keeps only its number, which resumes at the next lesson; the
    /// last lesson finished clears the record, so `:tutor` starts over.
    fn tutor_save_progress(&self, buffer_id: BufferId, session: &TutorSession) {
        let Some(path) = self.tutor_progress_file() else {
            return;
        };
        if session.is_all_complete() {
            crate::tutor::TutorProgress::clear(&path);
            return;
        }
        let record = if session.is_complete() {
            crate::tutor::TutorProgress {
                lesson: session.lesson,
                ..Default::default()
            }
        } else {
            let (text, _) = self.tutor_source_text(buffer_id);
            crate::tutor::TutorProgress {
                lesson: session.lesson,
                exercise: session.current_exercise().map(|e| e.id.clone()),
                section: session.section,
                results: session.results_by_id(),
                shipped: session.shipped.clone(),
                text,
            }
        };
        record.save(&path);
    }
}

/// The tutor's view of the editor, for `used`, `options` and `panes`.
struct EditorWorld<'a> {
    editor: &'a Editor,
}

impl crate::tutor::World for EditorWorld<'_> {
    fn ran(&self, id: lattice_grammar::CommandId) -> bool {
        self.editor.tutor_log.contains(&id)
    }
    fn option(&self, name: &str) -> Option<String> {
        self.editor.tutor_option(name)
    }
    fn panes(&self) -> usize {
        self.editor.pane_tree.leaves().len()
    }
}

/// Where the lesson is played: the lesson buffer `source`, or its section
/// `view`, whose first line is lesson line `offset`.
#[derive(Debug, Clone, Copy)]
struct TutorFrame {
    source: BufferId,
    view: Option<BufferId>,
    offset: u32,
}

impl TutorFrame {
    /// What a check is keyed on now, in this frame.
    fn stamp(self, editor: &Editor) -> crate::tutor::CheckKey {
        let c = self.to_source(editor.cursor);
        crate::tutor::CheckKey {
            text: editor.document.text_version(),
            cursor: (c.line, c.byte),
            commands: editor.tutor_log.len(),
            panes: editor.pane_tree.leaves().len(),
            options: editor.resolved_options_version,
        }
    }

    /// A position in the focused pane, as a position in the lesson.
    fn to_source(self, p: Position) -> Position {
        Position::new(p.line + self.offset, p.byte)
    }

    /// A position in the lesson, as a position in the focused pane.
    fn to_pane(self, p: Position) -> Position {
        Position::new(p.line.saturating_sub(self.offset), p.byte)
    }
}

/// Lessons in this build.
const LESSON_COUNT: u32 = crate::tutor::LESSONS.len() as u32;
