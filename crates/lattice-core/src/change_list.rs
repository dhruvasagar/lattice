//! Where a document was changed, oldest first: vim's change list.
//!
//! The [`Document`](crate::Document) records one entry per undo unit (a
//! whole Insert session, one operator, one batch) at the position the change
//! starts, and moves every entry across later edits, undos and redos the way
//! it moves its selections. Undo and redo move entries but add none: they
//! restore text, they are not new changes.
//!
//! A change on the same line as the newest entry replaces it rather than
//! adding another, so `x` pressed ten times along a line is one stop, not ten.
//! That is vim's rule with the `'textwidth'` distance left out: a line is the
//! unit a reader remembers an edit by.
//!
//! The list is capped at [`CHANGE_LIST_CAP`]; the oldest entry goes first.
//! Each entry carries a process-wide sequence number, so changes in several
//! documents can be put in the order they were made.
//!
//! Walking the list ([`ChangeList::walk`]) is a pure function of the list,
//! a remembered index and the cursor. Where the index is remembered is the
//! caller's business: the document only records.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use lattice_protocol::position::Position;

use crate::buffer::{AppliedEdit, transform_position};

/// The most entries a document keeps, vim's fixed size.
pub const CHANGE_LIST_CAP: usize = 100;

/// One place the document was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    /// Where the change starts, moved across every edit since.
    pub position: Position,
    /// When the change was made, as a process-wide sequence: a larger value
    /// is a later change, in this document or any other.
    pub seq: u64,
}

/// Why a [`ChangeList::walk`] went nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkEnd {
    /// The document has not been changed.
    Empty,
    /// Already at the oldest change; there is nothing older.
    AtStart,
    /// Already at the newest change; there is nothing newer.
    AtEnd,
}

/// The positions a document was changed at, oldest first. See the module
/// docs for what one entry is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeList {
    entries: VecDeque<Change>,
}

fn next_seq() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl ChangeList {
    /// No changes.
    pub fn new() -> Self {
        Self::default()
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the document has been changed at all.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry at `index`, counted from the oldest.
    pub fn get(&self, index: usize) -> Option<Change> {
        self.entries.get(index).copied()
    }

    /// The latest change.
    pub fn newest(&self) -> Option<Change> {
        self.entries.back().copied()
    }

    /// Every entry, oldest first.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = Change> + ExactSizeIterator + '_ {
        self.entries.iter().copied()
    }

    /// Record a change starting at `position`. `continues` says the change
    /// is part of the undo unit the newest entry was recorded for (the next
    /// key of an Insert session): the entry moves to `position` instead of a
    /// new one being added. A change on the newest entry's line replaces it
    /// too. Either way the entry takes a fresh sequence number, since it is
    /// now the latest change.
    pub(crate) fn record(&mut self, position: Position, continues: bool) {
        let change = Change {
            position,
            seq: next_seq(),
        };
        if let Some(last) = self.entries.back_mut()
            && (continues || last.position.line == position.line)
        {
            *last = change;
            return;
        }
        self.entries.push_back(change);
        if self.entries.len() > CHANGE_LIST_CAP {
            self.entries.pop_front();
        }
    }

    /// Move every entry across one applied edit.
    pub(crate) fn transform(&mut self, applied: &AppliedEdit) {
        for change in &mut self.entries {
            change.position = transform_position(change.position, applied);
        }
    }

    /// Step `count` changes older (`older`, vim's `g;`) or newer (`g,`) from
    /// `from`, and return the index landed on.
    ///
    /// `from` is the index the previous walk landed on, or `None` when there
    /// has been no walk since the latest change: the walk then starts just
    /// past the newest entry, so the first `g;` lands on it. When the cursor
    /// already sits on the newest change (`on_newest`), that first `g;` goes
    /// one further, since landing where you are would do nothing. The caller
    /// decides what "on" means: a change recorded past a line's last
    /// character is where a Normal-mode cursor rests on that character.
    ///
    /// A count reaching past either end stops at that end. Only a walk that
    /// starts at the end it is heading for goes nowhere, and says which end.
    pub fn walk(
        &self,
        from: Option<usize>,
        on_newest: bool,
        count: u32,
        older: bool,
    ) -> Result<usize, WalkEnd> {
        let len = self.entries.len();
        if len == 0 {
            return Err(WalkEnd::Empty);
        }
        let count = count.max(1) as usize;
        let mut at = from.map_or(len, |i| i.min(len - 1));
        if from.is_none() && on_newest {
            at = len - 1;
        }
        if older {
            if at == 0 {
                return Err(WalkEnd::AtStart);
            }
            Ok(at.saturating_sub(count))
        } else {
            if at >= len - 1 {
                return Err(WalkEnd::AtEnd);
            }
            Ok((at + count).min(len - 1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: u32, byte: u32) -> Position {
        Position::new(line, byte)
    }

    fn list(lines: &[u32]) -> ChangeList {
        let mut l = ChangeList::new();
        for &line in lines {
            l.record(p(line, 0), false);
        }
        l
    }

    #[test]
    fn a_change_on_the_newest_line_replaces_it() {
        let mut l = list(&[1, 5]);
        l.record(p(5, 7), false);
        assert_eq!(l.len(), 2);
        assert_eq!(l.newest().map(|c| c.position), Some(p(5, 7)));
    }

    #[test]
    fn a_continuing_change_moves_the_newest_entry_even_across_lines() {
        let mut l = list(&[1]);
        l.record(p(2, 0), true);
        assert_eq!(l.len(), 1);
        assert_eq!(l.newest().map(|c| c.position), Some(p(2, 0)));
    }

    #[test]
    fn a_replaced_entry_becomes_the_latest_change() {
        let mut l = list(&[1]);
        let before = l.newest().map(|c| c.seq);
        l.record(p(1, 3), false);
        assert!(l.newest().map(|c| c.seq) > before);
    }

    #[test]
    fn the_oldest_entry_goes_past_the_cap() {
        let lines: Vec<u32> = (0..=CHANGE_LIST_CAP as u32).collect();
        let l = list(&lines);
        assert_eq!(l.len(), CHANGE_LIST_CAP);
        assert_eq!(l.get(0).map(|c| c.position.line), Some(1));
    }

    #[test]
    fn the_first_older_walk_lands_on_the_newest_change() {
        let l = list(&[1, 3, 5]);
        assert_eq!(l.walk(None, false, 1, true), Ok(2));
    }

    #[test]
    fn standing_on_the_newest_change_the_first_older_walk_skips_it() {
        let l = list(&[1, 3, 5]);
        assert_eq!(l.walk(None, true, 1, true), Ok(1));
    }

    #[test]
    fn a_count_past_the_oldest_stops_there() {
        let l = list(&[1, 3, 5]);
        assert_eq!(l.walk(Some(2), false, 9, true), Ok(0));
        assert_eq!(l.walk(Some(0), false, 1, true), Err(WalkEnd::AtStart));
    }

    #[test]
    fn newer_walks_stop_at_the_newest_and_then_refuse() {
        let l = list(&[1, 3, 5]);
        assert_eq!(l.walk(Some(0), false, 9, false), Ok(2));
        assert_eq!(l.walk(Some(2), false, 1, false), Err(WalkEnd::AtEnd));
        assert_eq!(l.walk(None, false, 1, false), Err(WalkEnd::AtEnd));
    }

    #[test]
    fn an_unchanged_document_has_nowhere_to_walk() {
        assert_eq!(
            ChangeList::new().walk(None, false, 1, true),
            Err(WalkEnd::Empty)
        );
    }
}
