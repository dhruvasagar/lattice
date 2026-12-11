//! The jump list: where the cursor was before each big move, walked with
//! `<C-o>` / `<C-i>`. Design: `docs/dev/architecture/jump-list.md`.
//!
//! One global ring of [`PositionEntry`]s tagged with the [`PositionSource`]
//! that pushed them (design.md §5.1.1): the jump walk reads the jumps, the
//! mark walk the named marks. The ring is a service ([`JumpListHandle`]),
//! registered by [`install`]; the host's recording funnel writes to it.

use std::sync::{Arc, Mutex, MutexGuard};

use lattice_core::BufferId;
use lattice_protocol::position::Position;

/// How many entries the ring keeps; the oldest goes first.
pub const JUMP_LIST_CAP: usize = 100;

/// Why an entry was pushed onto the ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionSource {
    /// Pushed by "big motions": `gg`, `G`, search, `*`, `#`, `%`, a mark
    /// jump, switching buffers.
    AutoJump,
    /// Reserved: an explicit "remember here" (emacs `set-mark`). Nothing
    /// pushes it yet.
    ExplicitMark,
    /// Pushed on a plugin's or a picker's behalf (go-to-definition, a
    /// picker jump). Walked like [`Self::AutoJump`].
    PluginPush,
    /// `mX`: a named mark. Walked by the mark walk, not the jump walk.
    NamedMark(char),
}

/// One place the cursor was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionEntry {
    /// The buffer it was in. Whether the entry can still be reached is
    /// whether this buffer is still in the registry.
    pub buffer_id: BufferId,
    /// The cursor.
    pub position: Position,
    /// What pushed it.
    pub source: PositionSource,
    /// The view state a jump back must restore beyond the cursor: a
    /// terminal's scrollback offset (`0` is the live edge); `0` for every
    /// other buffer.
    pub anchor: u32,
}

impl PositionEntry {
    /// True for the entries `<C-o>` / `<C-i>` walk.
    pub fn is_jump(&self) -> bool {
        matches!(
            self.source,
            PositionSource::AutoJump | PositionSource::PluginPush
        )
    }

    /// True for the entries the mark walk reads.
    pub fn is_named_mark(&self) -> bool {
        matches!(self.source, PositionSource::NamedMark(_))
    }
}

/// The ring and the walk position in it.
///
/// `cursor == len` means "not walking": the next push appends. A walk moves
/// it to the entry it landed on, and a push made mid-walk drops the entries
/// after it, as vim does, so `<C-i>` cannot return to a future the user
/// branched away from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JumpList {
    entries: Vec<PositionEntry>,
    cursor: usize,
}

impl JumpList {
    /// An empty ring.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `entry`. A repeat of the newest entry (same buffer, position
    /// and source; the anchor is not compared, so scrolling a terminal does
    /// not make a new stop) is dropped; a push made mid-walk drops the
    /// entries after the walk position first; past [`JUMP_LIST_CAP`] the
    /// oldest goes. Leaves the walk at the end.
    pub fn push(&mut self, entry: PositionEntry) {
        if self.entries.last().is_some_and(|last| {
            last.buffer_id == entry.buffer_id
                && last.position == entry.position
                && last.source == entry.source
        }) {
            return;
        }
        if self.cursor < self.entries.len() {
            self.entries.truncate(self.cursor);
        }
        self.entries.push(entry);
        if self.entries.len() > JUMP_LIST_CAP {
            self.entries.remove(0);
        }
        self.cursor = self.entries.len();
    }

    /// Every entry, oldest first.
    pub fn entries(&self) -> &[PositionEntry] {
        &self.entries
    }

    /// The walk position: an index into [`Self::entries`], or its length
    /// when not walking.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Move the walk position; clamped to the length.
    pub fn set_cursor(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.entries.len());
    }

    /// How many entries the ring holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when nothing has been recorded.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The shared ring, registered as a service by [`install`]. A `Mutex`
/// rather than an `ArcSwap`: every access is a short read-modify-write on
/// the editor's thread, and a picker that lists it copies what it needs.
#[derive(Debug, Clone, Default)]
pub struct JumpListHandle(Arc<Mutex<JumpList>>);

impl JumpListHandle {
    /// A handle over an empty ring.
    pub fn new() -> Self {
        Self::default()
    }

    /// Lock the ring. A panic while it was held cannot leave it
    /// inconsistent (every mutation is a single `Vec` operation and a
    /// cursor store), so a poisoned lock is taken as is.
    pub fn lock(&self) -> MutexGuard<'_, JumpList> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// What the jump list needs to know about the views it lands in, which only
/// the host can read. Registered by the host as a [`JumpViewsHandle`].
///
/// Both questions are about view state in general, not about a kind of
/// buffer: any view with scroll state worth restoring, or a back trail of
/// its own, answers them.
pub trait JumpViews: Send + Sync {
    /// The view state a jump to `buffer` must restore beyond the cursor: a
    /// terminal's scrollback offset (`0` is the live edge); `0` for every
    /// other buffer.
    fn anchor(&self, buffer: BufferId) -> u32;

    /// How many steps of its own back history the view showing `buffer`
    /// has: the help popup's trail of followed links for the popup buffer,
    /// `0` otherwise. `<C-o>` walks these before the jump list.
    fn back_depth(&self, buffer: BufferId) -> usize;
}

/// The service handle the host registers [`JumpViews`] under. Register and
/// look up this exact type: the service registry keys on it.
pub type JumpViewsHandle = Arc<dyn JumpViews>;

/// Register the jump list's service.
pub fn install(boot: &mut impl crate::subsystem_boot::SubsystemBoot) {
    boot.register_service(JumpListHandle::new());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: u32) -> PositionEntry {
        PositionEntry {
            buffer_id: BufferId(1),
            position: Position::new(line, 0),
            source: PositionSource::AutoJump,
            anchor: 0,
        }
    }

    #[test]
    fn a_repeat_of_the_newest_entry_is_dropped() {
        let mut l = JumpList::new();
        l.push(at(1));
        l.push(at(1));
        assert_eq!(l.len(), 1);
        assert_eq!(l.cursor(), 1);
    }

    #[test]
    fn a_push_mid_walk_drops_the_entries_after_it() {
        let mut l = JumpList::new();
        for line in [1, 2, 3] {
            l.push(at(line));
        }
        l.set_cursor(1);
        l.push(at(9));
        let lines: Vec<u32> = l.entries().iter().map(|e| e.position.line).collect();
        assert_eq!(lines, vec![1, 9]);
        assert_eq!(l.cursor(), 2);
    }

    #[test]
    fn the_oldest_entry_goes_past_the_cap() {
        let mut l = JumpList::new();
        for line in 0..=JUMP_LIST_CAP as u32 {
            l.push(at(line));
        }
        assert_eq!(l.len(), JUMP_LIST_CAP);
        assert_eq!(l.entries()[0].position.line, 1);
        assert_eq!(l.cursor(), JUMP_LIST_CAP);
    }

    #[test]
    fn jumps_and_marks_are_told_apart() {
        let mark = PositionEntry {
            source: PositionSource::NamedMark('a'),
            ..at(1)
        };
        assert!(at(1).is_jump() && !at(1).is_named_mark());
        assert!(mark.is_named_mark() && !mark.is_jump());
    }
}
