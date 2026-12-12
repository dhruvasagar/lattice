//! Popup placement model -- re-exported from
//! `lattice-core::ui::popup`.
//!
//! Moved from `lattice-ui-tui` in Phase 5.2 first wave.

pub use lattice_core::ui::popup::{PopupFocus, PopupPlacement};
// PU-A.2: `PopupSnapshot` + `HelpMetadata` are help's `<C-o>` back-stack
// history; they live in `lattice-help`. Re-exported here so existing
// `crate::popup::PopupSnapshot` references stay valid.
pub use lattice_help::{HelpMetadata, PopupSnapshot};

use std::sync::{Arc, Mutex};

use lattice_core::BufferId;

/// The open popup's back trail: a snapshot per followed help link, popped by
/// `<C-o>` before the jump list is walked.
///
/// It belongs to one popup buffer (the one that was focused when the first
/// frame went on) and publishes `(owner, depth)` on every change, so the
/// jump list can ask how deep the trail is without reaching into the editor
/// ([`PopupBackDepth`], read through the host's `JumpViews`).
#[derive(Debug, Default)]
pub struct PopupBackStack {
    frames: Vec<PopupSnapshot>,
    owner: Option<BufferId>,
    published: PopupBackDepth,
}

impl PopupBackStack {
    /// Push the frame `owner` is leaving.
    pub fn push(&mut self, owner: BufferId, frame: PopupSnapshot) {
        if self.owner != Some(owner) {
            self.frames.clear();
            self.owner = Some(owner);
        }
        self.frames.push(frame);
        self.publish();
    }

    /// Take the newest frame.
    pub fn pop(&mut self) -> Option<PopupSnapshot> {
        let frame = self.frames.pop();
        self.publish();
        frame
    }

    /// Drop the trail: the popup closed, or a new one opened.
    pub fn clear(&mut self) {
        self.frames.clear();
        self.owner = None;
        self.publish();
    }

    /// How many frames the trail holds.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// True when there is nothing to go back to.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// A reader of the published depth, for the host's `JumpViews`.
    pub fn depth(&self) -> PopupBackDepth {
        self.published.clone()
    }

    fn publish(&self) {
        let mut published = self
            .published
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *published = self.owner.map(|owner| (owner, self.frames.len()));
    }
}

/// The published `(owner, depth)` of a [`PopupBackStack`], shared with the
/// readers that cannot borrow the editor.
#[derive(Debug, Clone, Default)]
pub struct PopupBackDepth(Arc<Mutex<Option<(BufferId, usize)>>>);

impl PopupBackDepth {
    /// The trail's depth if `buffer` is the popup that owns it, else `0`.
    pub fn of(&self, buffer: BufferId) -> usize {
        let published = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match *published {
            Some((owner, depth)) if owner == buffer => depth,
            _ => 0,
        }
    }
}

/// The host's [`JumpViews`](lattice_mode::modes::jump_list::JumpViews): a
/// terminal's scrollback offset from the buffer registry, the popup trail's
/// depth from [`PopupBackDepth`].
pub struct HostJumpViews {
    buffers: crate::buffer_registry::BufferRegistry,
    popup_back: PopupBackDepth,
}

impl HostJumpViews {
    /// Views over `buffers` and the popup trail `popup_back` publishes.
    pub fn new(
        buffers: crate::buffer_registry::BufferRegistry,
        popup_back: PopupBackDepth,
    ) -> Self {
        Self {
            buffers,
            popup_back,
        }
    }
}

impl lattice_mode::modes::jump_list::JumpViews for HostJumpViews {
    fn anchor(&self, buffer: BufferId) -> u32 {
        view_anchor(&self.buffers, buffer)
    }

    fn back_depth(&self, buffer: BufferId) -> usize {
        self.popup_back.of(buffer)
    }
}

/// The view state a jump to `buffer` restores beyond the cursor: a
/// terminal's scrollback offset, `0` for any other buffer.
pub fn view_anchor(buffers: &crate::buffer_registry::BufferRegistry, buffer: BufferId) -> u32 {
    buffers
        .with_terminal(buffer, |t| t.snapshot.load().scroll_offset)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> PopupSnapshot {
        PopupSnapshot {
            title: String::new(),
            content: lattice_core::Buffer::empty(),
            cursor: lattice_protocol::position::Position::ZERO,
            scroll: 0,
            metadata: HelpMetadata::default(),
            placement: PopupPlacement::default(),
        }
    }

    #[test]
    fn the_depth_is_published_for_the_owner_only() {
        let mut stack = PopupBackStack::default();
        let depth = stack.depth();
        let popup = BufferId(7);
        stack.push(popup, frame());
        stack.push(popup, frame());
        assert_eq!(depth.of(popup), 2);
        assert_eq!(depth.of(BufferId(8)), 0);
        stack.pop();
        assert_eq!(depth.of(popup), 1);
        stack.clear();
        assert_eq!(depth.of(popup), 0);
    }

    /// A trail belongs to one popup: a frame pushed for another starts a
    /// trail of its own rather than stepping back into the first.
    #[test]
    fn a_new_owner_starts_a_new_trail() {
        let mut stack = PopupBackStack::default();
        stack.push(BufferId(1), frame());
        stack.push(BufferId(1), frame());
        stack.push(BufferId(2), frame());
        assert_eq!(stack.len(), 1);
        assert_eq!(stack.depth().of(BufferId(1)), 0);
        assert_eq!(stack.depth().of(BufferId(2)), 1);
    }
}
