//! The tutor's engine: opening a lesson, checking the current exercise after
//! each move, advancing, skipping, going back, and keeping the headerline in
//! step. These are `impl Editor` methods because the tutor is a host-native
//! builtin: it opens buffers, moves the cursor and edits the lesson, all host
//! state. Design: `docs/dev/architecture/tutor-mode.md`.

use lattice_grammar::ModalState;
use lattice_protocol::position::{Position, Range};

use crate::action::EchoLevel;
use crate::buffers::{BufferId, BufferKind};
use crate::dispatch::{DoEditOutcome, RendererSignal};
use crate::editor::Editor;
use crate::tutor::{Outcome, TutorSession};

impl Editor {
    /// `:tutor [N]` -- open the interactive Lattice tutor lesson
    /// `N`. Embeds the lesson via `include_str!`; copies to a temp
    /// path so the user can edit. Phase 5.8.AD.5: returns
    /// `Vec<RendererSignal>` because `do_edit` may emit signals.
    pub fn do_tutor(&mut self, lesson: Option<u32>) -> Vec<RendererSignal> {
        let lesson_num = lesson.unwrap_or(1);
        let (lesson_text, exercises_toml): (&'static str, &'static str) = match lesson_num {
            1 => (
                include_str!("../../../../docs/user/tutor/lesson-1.md"),
                include_str!("../../../../docs/user/tutor/lesson-1.exercises.toml"),
            ),
            2 => (
                include_str!("../../../../docs/user/tutor/lesson-2.md"),
                include_str!("../../../../docs/user/tutor/lesson-2.exercises.toml"),
            ),
            3 => (
                include_str!("../../../../docs/user/tutor/lesson-3.md"),
                include_str!("../../../../docs/user/tutor/lesson-3.exercises.toml"),
            ),
            4 => (
                include_str!("../../../../docs/user/tutor/lesson-4.md"),
                include_str!("../../../../docs/user/tutor/lesson-4.exercises.toml"),
            ),
            5 => (
                include_str!("../../../../docs/user/tutor/lesson-5.md"),
                include_str!("../../../../docs/user/tutor/lesson-5.exercises.toml"),
            ),
            6 => (
                include_str!("../../../../docs/user/tutor/lesson-6.md"),
                include_str!("../../../../docs/user/tutor/lesson-6.exercises.toml"),
            ),
            7 => (
                include_str!("../../../../docs/user/tutor/lesson-7.md"),
                include_str!("../../../../docs/user/tutor/lesson-7.exercises.toml"),
            ),
            n => {
                self.set_message(
                    EchoLevel::Error,
                    format!(
                        "lesson {n} doesn't exist (lessons 1-7 available); \
                         contributions welcome"
                    ),
                );
                return Vec::new();
            }
        };
        let mut path = std::env::temp_dir();
        path.push(format!("lattice-tutor-lesson-{lesson_num}.md"));
        if let Err(e) = std::fs::write(&path, lesson_text) {
            self.set_message(
                EchoLevel::Error,
                format!("tutor: failed to write lesson file: {e}"),
            );
            return Vec::new();
        }
        // `:tutor N` always starts the lesson afresh: forced, so a lesson you
        // have edited reloads instead of refusing with "no write since last
        // change".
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
        // edits; put its text back the way the lesson ships it.
        if self.document.text() != lesson_text {
            let lines = self.document.snapshot().buffer.content_line_count();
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
        // Seed the session, the headerline and tutor-mode on the buffer that
        // was just opened (now `self.document_buffer_id`).
        let buffer_id = self.document_buffer_id;
        let mut session =
            match TutorSession::load(lesson_num, LESSON_COUNT, lesson_text, exercises_toml) {
                Ok(s) => s,
                Err(e) => {
                    self.set_message(
                        EchoLevel::Error,
                        format!("tutor: failed to load session: {e}"),
                    );
                    return signals;
                }
            };
        session.high_score = self.tutor_scores_file().map_or(0, |p| {
            crate::tutor::TutorScores::load_or_default(&p).high_score(lesson_num)
        });
        // Provider: unregister any stale one (re-open path), then register fresh.
        let provider_id = buffer_id.0 as u64 ^ crate::tutor::TUTOR_PROVIDER_TAG;
        self.virtual_row_providers
            .unregister(buffer_id, provider_id);
        let handle = lattice_cells::SimpleHeaderlineHandle::new(
            crate::tutor::TutorViewState::default(),
            crate::tutor::render_tutor_headerline,
        );
        self.virtual_row_providers
            .register(buffer_id, std::sync::Arc::new(handle.provider(provider_id)));
        self.buffer_locals
            .entry(buffer_id)
            .or_default()
            .insert(crate::tutor::TutorHeaderlineState(handle));
        // Activate tutor-mode on this buffer.
        let proto_id = lattice_protocol::ids::BufferId::new(buffer_id.0 as u64);
        let mut active = self.active_modes.remove(&buffer_id).unwrap_or_default();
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
            self.note_activation_failure(buffer_id, crate::tutor::TutorMode::mode_id(), &e);
        }
        self.active_modes.insert(buffer_id, active);
        self.tutor_buffer = Some(buffer_id);
        self.tutor_seat_current(&mut session);
        self.tutor_store(buffer_id, session);
        self.publish_render_state();
        signals
    }

    /// `:tutor-next` / `<C-s>`: move on. Skips the current exercise; on a
    /// finished lesson's card (where `<CR>` and `<C-j>` send it too) opens
    /// the next lesson, or says there is none.
    pub fn do_tutor_advance(&mut self) -> Vec<RendererSignal> {
        let Some((buffer_id, session)) = self.tutor_session() else {
            return Vec::new();
        };
        if !session.is_complete() {
            return self.do_tutor_skip();
        }
        if session.lesson >= session.total_lessons {
            self.set_message(EchoLevel::Info, "tutor: that was the last lesson");
            self.tutor_store(buffer_id, session);
            return Vec::new();
        }
        self.do_tutor(Some(session.lesson + 1))
    }

    /// End the current exercise without scoring it and move to the next. A
    /// manual exercise is marked done rather than skipped: `<C-s>` is how
    /// you say you did it.
    fn do_tutor_skip(&mut self) -> Vec<RendererSignal> {
        let Some((buffer_id, mut session)) = self.tutor_session() else {
            return Vec::new();
        };
        if session.is_complete() {
            return Vec::new();
        }
        let outcome = if session.current_exercise().is_some_and(|e| e.is_manual()) {
            Outcome::Marked
        } else {
            Outcome::Skipped
        };
        session.finish_current(outcome);
        self.tutor_seat_current(&mut session);
        self.tutor_store(buffer_id, session);
        Vec::new()
    }

    /// `<C-k>` / `:tutor-prev`: go back one exercise and restore its practice
    /// block to the lesson's text, so it can be done again. The restore is one
    /// edit, so `u` brings back what you had.
    pub fn do_tutor_retreat(&mut self) -> Vec<RendererSignal> {
        let Some((buffer_id, mut session)) = self.tutor_session() else {
            return Vec::new();
        };
        if session.current == 0 {
            return Vec::new();
        }
        session.retreat();
        if self.document_buffer_id == buffer_id {
            self.tutor_restore_block(&session, session.current);
        }
        self.tutor_seat_current(&mut session);
        self.tutor_store(buffer_id, session);
        Vec::new()
    }

    /// Bring the tutor up to date after a move. Runs at the end of every
    /// top-level action that is a move (`Editor::moves`), and only while the
    /// lesson buffer is the focused document with no popup.
    ///
    /// The last exercise's result shows until this move, and the hint
    /// appears once the exercise has taken more than twice par. The
    /// exercise is checked only in Normal mode with no chord pending, and
    /// only when the text or cursor changed since the last check. With
    /// nothing to change it returns before the session is cloned.
    pub(crate) fn tutor_after_move(&mut self) {
        let Some(buffer_id) = self.tutor_buffer else {
            return;
        };
        if self.document_buffer_id != buffer_id
            || self.active_buffer != BufferKind::Document
            || self.popup_focused
        {
            return;
        }
        let checkable = self.modal == ModalState::Normal && self.partial_chord.is_empty();
        let stamp = (self.document.version(), self.cursor.line, self.cursor.byte);
        let Some(session) = self
            .buffer_locals
            .get(&buffer_id)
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
            if !session.is_complete() {
                let text = self.document.snapshot().buffer.as_string();
                let lines: Vec<&str> = text.lines().collect();
                let cursor = Some((self.cursor.line as usize, self.cursor.byte as usize));
                session.label_missing = session.block(session.current, &lines).is_none();
                if session.exercise_done(session.current, &lines, cursor) {
                    let outcome = session.done_now(self.moves);
                    session.finish_current(outcome);
                    self.tutor_seat_current(&mut session);
                }
            }
        }
        self.tutor_store(buffer_id, session);
    }

    /// Make the current exercise ready to play: pass any exercise that is
    /// already done (you did it while reading ahead), then put its section
    /// heading at the top of the view and the cursor on its practice text.
    /// Only moves the cursor when the lesson buffer is the focused document.
    fn tutor_seat_current(&mut self, session: &mut TutorSession) {
        let Some(buffer_id) = self.tutor_buffer else {
            return;
        };
        // The new exercise's moves start from here, even off-screen.
        session.started_at = self.moves;
        session.hint_shown = false;
        if self.document_buffer_id != buffer_id {
            return;
        }
        let text = self.document.snapshot().buffer.as_string();
        let lines: Vec<&str> = text.lines().collect();
        while !session.is_complete() {
            let start = session.start_position(session.current, &lines);
            if start.is_some_and(|s| session.exercise_done(session.current, &lines, Some(s))) {
                session.finish_current(Outcome::DoneEarly);
                continue;
            }
            break;
        }
        let Some((line, col)) = session.start_position(session.current, &lines) else {
            session.label_missing = !session.is_complete();
            session.last_stamp =
                Some((self.document.version(), self.cursor.line, self.cursor.byte));
            return;
        };
        if let Some(heading) = session.section_line(session.current, &lines) {
            self.cursor = Position::new(heading as u32, 0);
            self.do_scroll_cursor_to(lattice_grammar::ScrollPos::Top);
        }
        self.cursor = Position::new(line as u32, col as u32);
        self.ensure_cursor_visible();
        // The jump is not a move: the next check starts from here.
        session.last_stamp = Some((self.document.version(), self.cursor.line, self.cursor.byte));
    }

    /// Put exercise `index`'s practice block back the way the lesson ships it.
    fn tutor_restore_block(&mut self, session: &TutorSession, index: usize) {
        let text = self.document.snapshot().buffer.as_string();
        let lines: Vec<&str> = text.lines().collect();
        let Some(block) = session.block(index, &lines) else {
            return;
        };
        let original = &session.originals[index];
        let current = block.text(&lines);
        if current == **original {
            return;
        }
        let edit = if block.end < lines.len() {
            let replacement = if block.start == block.end {
                format!("{original}\n")
            } else if original.is_empty() {
                String::new()
            } else {
                format!("{original}\n")
            };
            lattice_protocol::edit::Edit::replace(
                Range::new(
                    Position::new(block.start as u32, 0),
                    Position::new(block.end as u32, 0),
                ),
                replacement,
            )
        } else {
            let last = lines.len().saturating_sub(1);
            lattice_protocol::edit::Edit::replace(
                Range::new(
                    Position::new(block.start as u32, 0),
                    Position::new(last as u32, lines.get(last).map_or(0, |l| l.len()) as u32),
                ),
                original.to_string(),
            )
        };
        if let Err(e) = self.apply_edit_batch_blocking(vec![edit]) {
            tracing::debug!(error = ?e, "tutor: could not restore the practice block");
        }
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

    /// Store `session` and redraw the headerline from it. Saves the score
    /// when the lesson has just completed.
    fn tutor_store(&mut self, buffer_id: BufferId, session: TutorSession) {
        if let Some(state) = self
            .buffer_locals
            .get(&buffer_id)
            .and_then(|l| l.get::<crate::tutor::TutorHeaderlineState>())
        {
            state.0.update(|s| s.update_for_display(&session));
        }
        let just_completed = session.is_complete()
            && self
                .buffer_locals
                .get(&buffer_id)
                .and_then(|l| l.get::<TutorSession>())
                .is_some_and(|old| !old.is_complete());
        if just_completed {
            self.tutor_save_score(&session);
        }
        self.buffer_locals
            .entry(buffer_id)
            .or_default()
            .insert(session);
    }

    /// Record the lesson's score if it beats the saved high score.
    fn tutor_save_score(&self, session: &TutorSession) {
        let Some(path) = self.tutor_scores_file() else {
            return;
        };
        let mut scores = crate::tutor::TutorScores::load_or_default(&path);
        if scores.record(session.lesson, session.score()) {
            scores.save(&path);
        }
    }

    /// Where high scores are kept: `tutor_scores_path` when set, else the
    /// config home.
    fn tutor_scores_file(&self) -> Option<std::path::PathBuf> {
        self.tutor_scores_path
            .clone()
            .or_else(crate::tutor::default_scores_path)
    }
}

/// Lessons in this build.
const LESSON_COUNT: u32 = 7;
