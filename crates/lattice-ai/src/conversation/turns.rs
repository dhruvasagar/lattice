//! `conversation-turns-mode`: `]]` and `[[` step through a conversation's
//! turns, in every buffer that projects one.
//!
//! Both chat majors (`llm-chat-mode`, `ai-conversation-mode`) imply it, so the
//! keys and their handlers are declared once rather than copied into each.
//! The turns come from the projection frame the transcript publishes with the
//! text, through [`TurnFrames`]: the same labels the label styles paint, so a
//! step lands on a line that is styled as a turn, never on a body line that
//! happens to read `you:`.
//!
//! The keys follow vim's `]]` / `[[`: they jump (so `<C-o>` comes back), take
//! a count, and with no turn left to step to they go to the buffer's last line
//! (the prompt) or its first.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use lattice_core::BufferId;
use lattice_grammar::effect::Effect;
use lattice_mode::{
    ActionContext, ActionHandler, ActionHandlerContribution, ActivationPolicy, BufferStoreHandle,
    Keymap, KeymapEntry, LifecycleFuture, Mode, ModeContext, ModeId, ModeKind, keymap_entry,
};
use lattice_protocol::position::Position;

use crate::conversation::tool_fold::FrameCell;

const ACTION_NEXT_TURN: &str = "action:conversation-next-turn";
const ACTION_PREV_TURN: &str = "action:conversation-prev-turn";

/// Each conversation buffer's projection frames, for the turn keys. The
/// transcript binding sets a buffer's entry and its guard removes it.
#[derive(Clone, Default)]
pub struct TurnFrames(Arc<TurnFramesState>);

#[derive(Default)]
struct TurnFramesState {
    by_buffer: RwLock<HashMap<BufferId, (u64, FrameCell)>>,
    next: AtomicU64,
}

impl TurnFrames {
    /// Sets `buffer`'s frames. The stamp it returns is what removes them, so
    /// a binding that drops after a newer one bound leaves the newer in place.
    pub fn set(&self, buffer: BufferId, frames: FrameCell) -> u64 {
        let stamp = self.0.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.0
            .by_buffer
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(buffer, (stamp, frames));
        stamp
    }

    /// Removes `buffer`'s frames if they are still the ones `stamp` set.
    pub fn remove(&self, buffer: BufferId, stamp: u64) {
        let mut map = self.0.by_buffer.write().unwrap_or_else(|e| e.into_inner());
        if map.get(&buffer).is_some_and(|(s, _)| *s == stamp) {
            map.remove(&buffer);
        }
    }

    /// The label lines of `buffer`'s latest frame, in order.
    pub fn label_lines(&self, buffer: BufferId) -> Option<Vec<u32>> {
        let map = self.0.by_buffer.read().unwrap_or_else(|e| e.into_inner());
        let frame = map.get(&buffer)?.1.latest()?;
        Some(frame.labels.iter().map(|l| l.line).collect())
    }
}

/// Removes a buffer's entry from [`TurnFrames`] when dropped.
pub struct TurnFramesRegistration {
    frames: TurnFrames,
    buffer: BufferId,
    stamp: u64,
}

impl TurnFramesRegistration {
    pub fn new(frames: TurnFrames, buffer: BufferId, cell: FrameCell) -> Self {
        let stamp = frames.set(buffer, cell);
        Self {
            frames,
            buffer,
            stamp,
        }
    }
}

impl Drop for TurnFramesRegistration {
    fn drop(&mut self) {
        self.frames.remove(self.buffer, self.stamp);
    }
}

/// The `conversation-turns-mode` minor.
pub struct ConversationTurnsMode;

impl ConversationTurnsMode {
    pub fn mode_id() -> ModeId {
        ModeId::new("conversation-turns-mode")
    }
}

impl Mode for ConversationTurnsMode {
    type Guard = ();

    fn id(&self) -> ModeId {
        Self::mode_id()
    }

    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }

    /// On where a chat major implies it, or where the user switches it on.
    /// Outside a conversation the keys find no turns and fall back to vim's
    /// first-or-last-line, so switching it on elsewhere does no harm.
    fn activation_policy(&self) -> ActivationPolicy {
        ActivationPolicy::Manual
    }

    fn keymap(&self) -> Keymap {
        Keymap::from_entries(keymap_entries())
    }

    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        vec![
            ActionHandlerContribution {
                action_name: ACTION_NEXT_TURN,
                handler: step_handler(Direction::Forward),
            },
            ActionHandlerContribution {
                action_name: ACTION_PREV_TURN,
                handler: step_handler(Direction::Back),
            },
        ]
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

fn keymap_entries() -> &'static [KeymapEntry] {
    static ENTRIES: OnceLock<Vec<KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![
            keymap_entry! {
                mode: Normal, chord: "]]",
                doc: "conversation: go to the next turn",
                cmd: Some(ACTION_NEXT_TURN)
            },
            keymap_entry! {
                mode: Normal, chord: "[[",
                doc: "conversation: go to the previous turn",
                cmd: Some(ACTION_PREV_TURN)
            },
        ]
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Back,
}

/// The line `count` turns from `cursor`, or `None` when there are not that
/// many: the caller then goes to the buffer's edge, as vim's `]]` does.
fn step(labels: &[u32], cursor: u32, direction: Direction, count: usize) -> Option<u32> {
    let count = count.max(1);
    match direction {
        Direction::Forward => {
            let first_after = labels.partition_point(|&l| l <= cursor);
            labels.get(first_after + count - 1).copied()
        }
        Direction::Back => {
            let before = labels.partition_point(|&l| l < cursor);
            before.checked_sub(count).map(|i| labels[i])
        }
    }
}

fn step_handler(direction: Direction) -> ActionHandler {
    Arc::new(move |ctx: &ActionContext<'_>| -> Option<Effect> {
        let buffer = BufferId(ctx.buffer_id.0 as u32);
        let labels = ctx
            .services
            .get::<TurnFrames>()
            .and_then(|frames| frames.label_lines(buffer))
            .unwrap_or_default();
        let count = ctx.count.map_or(1, |c| c.get() as usize);
        let line = match step(&labels, ctx.cursor.line, direction, count) {
            Some(line) => line,
            None => match direction {
                Direction::Back => 0,
                Direction::Forward => {
                    let store = ctx.services.get::<BufferStoreHandle>()?;
                    let snap = store.handle_for(buffer)?.snapshot();
                    snap.buffer.content_line_count().saturating_sub(1)
                }
            },
        };
        if line == ctx.cursor.line {
            return Some(Effect::None);
        }
        Some(Effect::Many(vec![
            Effect::RecordJump,
            Effect::CursorMove(Position::new(line, 0)),
        ]))
    })
}

/// Wires the turn keys: the minor, the actions its keymap names, and the
/// [`TurnFrames`] service the transcript bindings publish into.
pub fn install(boot: &mut impl lattice_mode::SubsystemBoot) {
    boot.modes_mut()
        .register(ConversationTurnsMode)
        .expect("conversation-turns-mode register");
    register_actions(boot.commands_mut());
    boot.register_service::<TurnFrames>(TurnFrames::default());
}

/// Registers the actions the keymap names, so the chords resolve at boot. The
/// handlers above run in their place.
pub fn register_actions(registry: &mut lattice_grammar::CommandRegistry) {
    use lattice_grammar::registry::ActionSpec;
    for (name, doc) in [
        (
            ACTION_NEXT_TURN,
            "conversation: go to the next turn (mode-owned).",
        ),
        (
            ACTION_PREV_TURN,
            "conversation: go to the previous turn (mode-owned).",
        ),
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use crate::conversation::model::Role;
    use crate::conversation::projection::TurnLabel;
    use crate::conversation::tool_fold::ProjectionFrame;

    const LABELS: &[u32] = &[0, 4, 9];

    #[test]
    fn forward_goes_to_the_next_label_after_the_cursor() {
        assert_eq!(step(LABELS, 0, Direction::Forward, 1), Some(4));
        assert_eq!(step(LABELS, 2, Direction::Forward, 1), Some(4));
        assert_eq!(step(LABELS, 4, Direction::Forward, 1), Some(9));
    }

    #[test]
    fn back_goes_to_the_label_before_the_cursor() {
        assert_eq!(step(LABELS, 9, Direction::Back, 1), Some(4));
        assert_eq!(step(LABELS, 6, Direction::Back, 1), Some(4));
        assert_eq!(step(LABELS, 4, Direction::Back, 1), Some(0));
    }

    #[test]
    fn a_count_steps_that_many_turns() {
        assert_eq!(step(LABELS, 0, Direction::Forward, 2), Some(9));
        assert_eq!(step(LABELS, 10, Direction::Back, 3), Some(0));
    }

    #[test]
    fn past_the_last_turn_there_is_no_label_to_step_to() {
        assert_eq!(step(LABELS, 9, Direction::Forward, 1), None);
        assert_eq!(step(LABELS, 0, Direction::Back, 1), None);
        assert_eq!(step(LABELS, 0, Direction::Forward, 5), None);
        assert_eq!(step(&[], 3, Direction::Forward, 1), None);
    }

    fn frame_with(lines: &[u32]) -> FrameCell {
        let cell = FrameCell::default();
        cell.publish(ProjectionFrame {
            labels: lines
                .iter()
                .map(|&line| TurnLabel {
                    line,
                    text: "you:".to_string(),
                    role: Role::User,
                })
                .collect(),
            ..Default::default()
        });
        cell
    }

    #[test]
    fn a_registration_publishes_its_buffers_labels_until_dropped() {
        let frames = TurnFrames::default();
        let buffer = BufferId(7);
        let reg = TurnFramesRegistration::new(frames.clone(), buffer, frame_with(&[0, 3]));
        assert_eq!(frames.label_lines(buffer), Some(vec![0, 3]));
        drop(reg);
        assert_eq!(frames.label_lines(buffer), None);
    }

    #[test]
    fn an_old_registration_dropping_late_leaves_the_new_one() {
        let frames = TurnFrames::default();
        let buffer = BufferId(7);
        let old = TurnFramesRegistration::new(frames.clone(), buffer, frame_with(&[0]));
        let _new = TurnFramesRegistration::new(frames.clone(), buffer, frame_with(&[0, 5]));
        drop(old);
        assert_eq!(frames.label_lines(buffer), Some(vec![0, 5]));
    }

    #[test]
    fn is_a_manual_minor_binding_both_keys() {
        assert_eq!(ConversationTurnsMode.kind(), ModeKind::Minor);
        assert!(matches!(
            ConversationTurnsMode.activation_policy(),
            ActivationPolicy::Manual
        ));
        let chords: Vec<&str> = keymap_entries().iter().map(|e| e.chord).collect();
        assert_eq!(chords, vec!["]]", "[["]);
    }
}
