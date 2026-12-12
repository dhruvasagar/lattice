//! `form-mode`'s lifecycle: what `:w`, `:wq`, `:x`, `:q`, `:q!`, `C-c C-c`
//! and `C-c C-k` do in a buffer whose modes declare a form.
//!
//! The mode that owns a form supplies two bodies, submit and discard, and
//! declares them with [`lattice_mode::Mode::form`]. Everything around the
//! bodies is here, once, for every form: running them, reading the outcome
//! they report, closing the form by id, marking it clean, holding a pending
//! submit until it settles, and refusing a `:q` that would lose typed text.
//! The chords reach this through the effects their actions evaluate to
//! (`SaveBuffer`, `FormDiscard`), so a chord and its ex-command cannot drift
//! apart.
//!
//! See `docs/dev/architecture/form-mode.md`.

use lattice_core::BufferId;
use lattice_grammar::{Effect, FormOutcome, ModalState, QuitScope};

use crate::action::EchoLevel;
use lattice_mode::{FormKind, FormSpec};

use crate::dispatch::{DispatchOutcome, apply_effect_host};
use crate::editor::Editor;

/// What `:q` says on a form holding text that was never submitted.
const UNSUBMITTED: &str = "form has unsubmitted changes (:w submits, :q! or C-c C-k discards)";

/// What `:q` says on a compose form that is a file of its own, holding
/// text that was neither saved nor submitted.
const UNSAVED: &str =
    "form has unsaved changes (:w saves, C-c C-c submits, :q! or C-c C-k discards)";

/// A form whose submit reported [`FormOutcome::Pending`] and has not settled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PendingForm {
    /// A `:wq` / `:x` was waiting on it: when it settles `Done`, the quit
    /// follows as it would have.
    pub quit_after: bool,
}

/// The outcome a body reported in `effect`, if any.
fn reported_outcome(effect: &Effect) -> Option<FormOutcome> {
    match effect {
        Effect::Form(outcome) => Some(*outcome),
        Effect::Many(parts) => parts.iter().find_map(reported_outcome),
        _ => None,
    }
}

/// Apply a body's `effect` and return the outcome it reported, `silence`
/// when it reported none.
///
/// A write that does not land stops the batch it is in, and nothing after
/// it is applied; a body puts its outcome after its write for exactly that
/// reason. An outcome in a stopped batch therefore never landed, and the
/// form is kept: a capture whose filing failed stays on screen with its
/// text rather than closing over it.
fn apply_body(
    editor: &mut Editor,
    effect: Effect,
    silence: FormOutcome,
    out: &mut DispatchOutcome,
) -> FormOutcome {
    let outcome = reported_outcome(&effect).unwrap_or(silence);
    if apply_effect_host(editor, effect, out) {
        outcome
    } else {
        FormOutcome::Kept
    }
}

impl Editor {
    /// Leave Insert (or Replace) if `buffer` is the one being typed in, as
    /// it is about to close.
    ///
    /// The modal state is the editor's, not the buffer's, so a closed form
    /// left in Insert would hand the next keystrokes to whatever buffer is
    /// shown next, as text. This runs while the form is still active, so
    /// the insert session is torn down against the form's own document. A
    /// body may move focus before the close (org's capture returns to its
    /// caller), which is why a submit or discard that will close the form
    /// leaves Insert before its body runs, not after.
    fn leave_insert_in(&mut self, buffer: BufferId) {
        if self.active_pane_buffer_id() == buffer
            && matches!(self.modal, ModalState::Insert | ModalState::Replace)
        {
            self.enter_mode(ModalState::Normal);
        }
    }

    /// Is `buffer` a compose form that is also a file of its own? Its `:w`,
    /// `:wq` and `:x` keep their file meanings, and only `C-c C-c` submits.
    /// An org capture is a draft file: `:w` saves it to come back to, and
    /// `C-c C-c` files the entry where it belongs. A view is never one: its
    /// buffer may name a directory, and its `:w` is its apply.
    fn form_is_its_own_file(&self, buffer: BufferId) -> bool {
        self.form_spec(buffer)
            .is_some_and(|spec| spec.kind == FormKind::Compose)
            && self.buffers.document_path(buffer).is_some()
    }

    /// What `:q` says when `buffer`, a compose form, refuses to close.
    fn unsubmitted_message(&self, buffer: BufferId) -> &'static str {
        if self.form_is_its_own_file(buffer) {
            UNSAVED
        } else {
            UNSUBMITTED
        }
    }

    /// The form `buffer`'s modes declare, most specific first: minors
    /// most-recently-activated, then the major. `None` for an ordinary
    /// buffer.
    pub fn form_spec(&self, buffer: BufferId) -> Option<FormSpec> {
        let modes = self.active_modes.get(&buffer)?;
        let registry = self.mode_registry.load();
        let mut found: Option<FormSpec> = None;
        for mode_id in modes.minors().iter().rev().copied().chain(modes.major()) {
            let Some(mode) = registry.get(mode_id) else {
                continue;
            };
            let Some(spec) = mode.form() else {
                continue;
            };
            match &found {
                None => found = Some(spec),
                // Two modes claiming one buffer's form is a wiring bug in one
                // of them; picking silently is how it would stay invisible.
                Some(winner) => tracing::debug!(
                    %mode_id,
                    shadowed = %spec.submit,
                    winner = %winner.submit,
                    "several active modes declare a form; the most specific wins"
                ),
            }
        }
        found
    }

    /// Run the action named `action` against `buffer` and return what it
    /// asks for: a mode's action handler, else a plugin's grammar action.
    /// `None` when the name resolves to neither, a wiring bug logged at
    /// `warn!`.
    fn run_form_action(&mut self, buffer: BufferId, action: &str) -> Option<Effect> {
        let commands = self
            .services
            .get::<lattice_grammar::CommandRegistryHandle>()?
            .load_full();
        let Some(command) = commands.id_by_name(action) else {
            tracing::warn!(action, "a form names a command nothing registered");
            return None;
        };
        let handler = self
            .services
            .get::<lattice_mode::ActionHandlerRegistryHandle>()
            .and_then(|handlers| handlers.lookup(command));
        let Some(handler) = handler else {
            // A plugin's submit is a grammar action, evaluated as its chord
            // would be. The form is the active buffer whenever one of its
            // ways in or out runs, so the action reads the form's own text.
            return self.run_form_grammar_action(buffer, &commands, command, action);
        };
        let ctx = lattice_mode::ActionContext {
            buffer_id: lattice_protocol::ids::BufferId::new(buffer.0 as u64),
            cursor: self.cursor,
            selection: None,
            services: &self.services,
            events: &self.event_bus,
            prompt_value: None,
            count: None,
            args: lattice_grammar::Args::None,
            // The form's own state: what its text is a form over (oil's
            // directory and the snapshot a submit diffs against).
            buffer_locals: self.buffer_locals.get(&buffer),
        };
        Some(handler(&ctx).unwrap_or(Effect::None))
    }

    fn run_form_grammar_action(
        &mut self,
        buffer: BufferId,
        commands: &lattice_grammar::CommandRegistry,
        command: lattice_protocol::ids::CommandId,
        action: &str,
    ) -> Option<Effect> {
        // A grammar action reads the active buffer; reading any other would
        // hand the plugin the wrong form's text.
        debug_assert_eq!(
            buffer, self.document_buffer_id,
            "a form's grammar action runs only in the active form"
        );
        let is_action = commands
            .lookup(command)
            .is_some_and(|spec| matches!(spec.kind, lattice_grammar::CommandKind::Action));
        if !is_action {
            tracing::warn!(action, "a form names a command that is not an action");
            return None;
        }
        let inv = lattice_grammar::CommandInvocation::of(command);
        match self.execute_grammar_action(commands, inv) {
            Ok(Effect::Declined) => Some(Effect::None),
            Ok(effect) => Some(effect),
            Err(e) => {
                tracing::warn!(action, error = ?e, "a form's action failed");
                self.set_message(EchoLevel::Error, format!("form: `{action}` failed: {e:?}"));
                // A failed submit keeps the text; so does a failed discard
                // cleanup, which may not have done what the close relies on.
                Some(Effect::Form(FormOutcome::Kept))
            }
        }
    }

    fn mark_form_clean(&self, buffer: BufferId) {
        if let Some(handle) = self.buffers.document_handle(buffer) {
            let _ = lattice_runtime::block_on(handle.mark_clean());
        }
    }

    /// Close `buffer` by id, wherever it is shown, leaving focus where it
    /// is. In the active pane it returns to where it came from, as
    /// `KillBuffer` does; in another pane that pane does the same while the
    /// active one stays put; shown nowhere, it just leaves the registry.
    ///
    /// The echo line is left as it was unless the close itself warns. The
    /// close is the form's consequence, not a switch the user asked for, so
    /// its `switched to buffer` echo must not bury what the submit or
    /// cleanup just said (`[main abc123] message`); a close that went wrong
    /// still says so.
    pub(crate) fn close_form(&mut self, buffer: BufferId, out: &mut DispatchOutcome) {
        let said = self.last_message.clone();
        self.close_form_buffer(buffer, out);
        let close_warned = self
            .last_message
            .as_ref()
            .is_some_and(|m| matches!(m.level, EchoLevel::Warn | EchoLevel::Error));
        if !close_warned {
            self.last_message = said;
        }
    }

    fn close_form_buffer(&mut self, buffer: BufferId, out: &mut DispatchOutcome) {
        self.pending_forms.remove(&buffer);
        self.leave_insert_in(buffer);
        if self.active_pane_buffer_id() == buffer {
            if self.kill_buffer() {
                out.renderer_signals.extend(self.activate_buffer_state());
            }
            return;
        }
        let shown_in = self
            .pane_tree
            .leaves()
            .iter()
            .position(|pane| pane.buffer_id == buffer);
        match shown_in {
            Some(pane) => {
                // Within one application, so nothing is drawn with the other
                // pane focused.
                let home = self.pane_tree.active_index();
                self.activate_pane(pane);
                self.kill_buffer();
                self.activate_pane(home);
            }
            None => self.forget_buffer(buffer),
        }
        out.renderer_signals.extend(self.activate_buffer_state());
    }
}

/// Does a bare `:w` in the active buffer write its file rather than submit
/// it? Only in a compose form that is a file of its own.
pub(crate) fn writes_its_own_file(editor: &Editor) -> bool {
    editor.form_is_its_own_file(editor.document_buffer_id)
}

/// `C-c C-c` (`Effect::FormSubmit`): submit the active form.
pub(crate) fn submit_chord(editor: &mut Editor, out: &mut DispatchOutcome) {
    if !submit_active_form(editor, out) {
        editor.set_message(EchoLevel::Info, "nothing to submit here");
    }
}

/// A bare `:w` in the active buffer, or `C-c C-c`: submit it if it is a
/// form. `false` when it is not, so the caller writes the file.
pub(crate) fn submit_active_form(editor: &mut Editor, out: &mut DispatchOutcome) -> bool {
    let buffer = editor.document_buffer_id;
    let Some(spec) = editor.form_spec(buffer) else {
        return false;
    };
    if editor.pending_forms.contains_key(&buffer) {
        editor.set_message(EchoLevel::Warn, "form: already submitting");
        out.write_failed = true;
        return true;
    }
    let Some(effect) = editor.run_form_action(buffer, &spec.submit) else {
        editor.set_message(
            EchoLevel::Error,
            format!(
                "form: `{}` has no handler; nothing was submitted",
                spec.submit
            ),
        );
        out.write_failed = true;
        return true;
    };
    match reported_outcome(&effect) {
        None => tracing::warn!(
            submit = %spec.submit,
            "a form's submit reported no outcome; keeping the form and its text"
        ),
        Some(FormOutcome::Done) if spec.kind == FormKind::Compose => {
            editor.leave_insert_in(buffer);
        }
        Some(_) => {}
    }
    match apply_body(editor, effect, FormOutcome::Kept, out) {
        FormOutcome::Done => match spec.kind {
            FormKind::Compose => {
                editor.close_form(buffer, out);
                // The form is gone: a `:wq` quit after it would land on
                // whatever the close left in the pane.
                out.write_failed = true;
            }
            FormKind::View => editor.mark_form_clean(buffer),
        },
        // The form keeps its text, so a `:wq` does not quit.
        FormOutcome::Kept => out.write_failed = true,
        // The batch goes on: a `:wq`'s quit reaches `quit_form`, which
        // holds it until the form settles.
        FormOutcome::Pending => {
            editor.pending_forms.insert(buffer, PendingForm::default());
        }
    }
    true
}

/// `C-c C-k` (`Effect::FormDiscard`), and `:q!` in a compose form: run the
/// form's discard cleanup, then close it. A cleanup that reports `Kept` (it
/// asked a question) leaves the form open; its yes-action settles it.
pub(crate) fn discard_form(
    editor: &mut Editor,
    buffer: BufferId,
    spec: &FormSpec,
    out: &mut DispatchOutcome,
) {
    if let Some(cleanup) = &spec.discard
        && let Some(effect) = editor.run_form_action(buffer, cleanup)
    {
        // Losing the text is what a discard is for, so silence means done.
        if reported_outcome(&effect).is_none_or(|o| o == FormOutcome::Done) {
            editor.leave_insert_in(buffer);
        }
        if apply_body(editor, effect, FormOutcome::Done, out) != FormOutcome::Done {
            return;
        }
    }
    editor.close_form(buffer, out);
}

/// `Effect::FormDiscard` in the active buffer.
pub(crate) fn discard_active_form(editor: &mut Editor, out: &mut DispatchOutcome) {
    let buffer = editor.document_buffer_id;
    match editor.form_spec(buffer) {
        Some(spec) => discard_form(editor, buffer, &spec, out),
        None => editor.set_message(EchoLevel::Info, "nothing to discard here"),
    }
}

/// A quit (`:q`, `:q!`, `:qa`, and the quit half of `:wq` / `:x`) that may
/// concern a form. `true` when the form lifecycle handled it, so the
/// ordinary quit must not run; `false` to let it.
pub(crate) fn quit_form(
    editor: &mut Editor,
    force: bool,
    scope: QuitScope,
    out: &mut DispatchOutcome,
) -> bool {
    if scope == QuitScope::All {
        // `:qa` treats a modified compose form as it treats a modified file,
        // which the ordinary guard does not: compose buffers opt out of it.
        // Views keep the ordinary guard's answer.
        if !force && let Some(form) = first_modified_form(editor) {
            editor.set_message(
                EchoLevel::Error,
                format!("{} in buffer #{}", editor.unsubmitted_message(form), form.0),
            );
            return true;
        }
        return false;
    }
    let buffer = editor.document_buffer_id;
    let Some(spec) = editor.form_spec(buffer) else {
        return false;
    };
    if !force && let Some(pending) = editor.pending_forms.get_mut(&buffer) {
        pending.quit_after = true;
        editor.set_message(EchoLevel::Info, "form: closes when the submit lands");
        return true;
    }
    match spec.kind {
        // A compose form never quits a pane, a tab or the editor: every way
        // out of it returns to where it came from.
        FormKind::Compose => {
            if !force && editor.buffers.document_dirty(buffer) {
                let message = editor.unsubmitted_message(buffer);
                editor.set_message(EchoLevel::Error, message);
                return true;
            }
            if force {
                discard_form(editor, buffer, &spec, out);
            } else {
                editor.close_form(buffer, out);
            }
            true
        }
        // A view's quits are the ordinary ones, dirty guard included: a
        // listing is a buffer the user lives in, so `:q` closes its pane or
        // quits the editor as it would anywhere else. `:q!` runs the
        // discard cleanup first.
        FormKind::View => {
            if force && let Some(cleanup) = &spec.discard {
                let cleanup = cleanup.clone();
                if let Some(effect) = editor.run_form_action(buffer, &cleanup)
                    && apply_body(editor, effect, FormOutcome::Done, out) != FormOutcome::Done
                {
                    return true;
                }
            }
            editor.pending_forms.remove(&buffer);
            false
        }
    }
}

/// `Effect::FormSettled`: a pending submit finished, or a question a body
/// asked was answered and acted on.
pub(crate) fn settle_form(
    editor: &mut Editor,
    buffer: BufferId,
    outcome: FormOutcome,
    out: &mut DispatchOutcome,
) {
    let pending = editor.pending_forms.remove(&buffer);
    let Some(spec) = editor.form_spec(buffer) else {
        // Closed while its work ran: nothing left to settle.
        tracing::debug!(buffer = buffer.0, "a form settled after it was closed");
        return;
    };
    match outcome {
        FormOutcome::Done => match spec.kind {
            FormKind::Compose => editor.close_form(buffer, out),
            FormKind::View => {
                editor.mark_form_clean(buffer);
                // A `:wq` that waited quits now, but only from where it was
                // typed: moving the user's own pane from under them is not
                // what they asked for.
                if pending.is_some_and(|p| p.quit_after) && editor.document_buffer_id == buffer {
                    out.effects.push(Effect::QuitEditor {
                        force: false,
                        scope: QuitScope::Pane,
                    });
                }
            }
        },
        FormOutcome::Kept => {}
        FormOutcome::Pending => {
            tracing::warn!(
                buffer = buffer.0,
                "FormSettled carries Pending; a settled form is done or kept"
            );
        }
    }
}

/// The first open compose form holding unsubmitted text.
fn first_modified_form(editor: &Editor) -> Option<BufferId> {
    let mut forms: Vec<BufferId> = editor
        .active_modes
        .keys()
        .copied()
        .filter(|id| {
            editor
                .form_spec(*id)
                .is_some_and(|spec| spec.kind == FormKind::Compose)
        })
        .collect();
    forms.sort_by_key(|id| id.0);
    forms
        .into_iter()
        .find(|id| editor.buffers.document_dirty(*id))
}
