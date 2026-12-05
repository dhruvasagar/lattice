//! Field spans: typed, clickable ranges of a line's text.
//!
//! A mode marks the values in its buffer as fields: a `true` / `false` as a
//! toggle, one of a fixed set of words as a choice, free text as text. The
//! cells worker asks the buffer's [`FieldSource`] for each line it builds and
//! stores the answer on the line's display row, so a renderer reads fields
//! the way it reads conceals: from the row, with nothing computed per frame.
//! The window peer draws a widget over each one; a click on one is resolved
//! by the host and becomes an ordinary text edit, so `u` undoes it and the
//! mode's write path applies it as if it were typed.
//!
//! A source answers from the line's text alone. That is what keeps fields
//! right through an edit: the worker reuses an unchanged line's row, fields
//! included, and shifts it when lines are added above, so a widget on a line
//! the user did not edit never moves or blinks.
//!
//! Design: `docs/dev/architecture/customize.md` §5.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use crate::buffers::BufferId;

/// What a field holds, which decides the widget drawn over it and what a
/// click on it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldKind {
    /// A switch: a click writes the other value.
    Toggle {
        /// Whether the text says it is on.
        on: bool,
    },
    /// One of a fixed set of values: a click offers them.
    Choice,
    /// Free text: a click puts the cursor in it.
    Text,
}

/// One field: the bytes of its value in the line, and its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FieldSpan {
    /// First byte of the value, in the line's source text.
    pub start: u32,
    /// One past its last byte.
    pub end: u32,
    /// What it holds.
    pub kind: FieldKind,
}

/// The fields of a buffer's lines.
pub trait FieldSource: Send + Sync + std::fmt::Debug {
    /// The fields in `line`, a line of the buffer without its line break,
    /// in order and not overlapping. Called on the cells worker for each
    /// line it builds, so it must be cheap and must depend on nothing but
    /// the text: an answer that changed with anything else would go stale
    /// on the rows the worker reuses.
    fn fields(&self, line: &str) -> Vec<FieldSpan>;

    /// The text a click on the toggle `field` of `line` writes in its place.
    /// The default swaps `true` and `false`; `None` leaves the text as it is.
    fn toggled(&self, line: &str, field: &FieldSpan) -> Option<String> {
        match line.get(field.start as usize..field.end as usize)? {
            "true" => Some("false".to_string()),
            "false" => Some("true".to_string()),
            _ => None,
        }
    }
}

/// Which source, if any, marks the fields of each buffer. A mode sets its
/// buffer's source when it activates there and removes it when it leaves.
#[derive(Default)]
pub struct FieldSources {
    by_buffer: RwLock<HashMap<BufferId, Stamped>>,
    next: AtomicU64,
}

/// A source and the stamp it was set with.
type Stamped = (u64, Arc<dyn FieldSource>);

/// The shared registry, as it is registered and looked up in a service
/// registry.
pub type FieldSourcesHandle = Arc<FieldSources>;

impl std::fmt::Debug for FieldSources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FieldSources").finish_non_exhaustive()
    }
}

impl FieldSources {
    /// Make `source` the one marking `buffer`'s fields, replacing any other.
    /// Returns its stamp, which [`Self::remove`] takes and which is distinct
    /// for every source set, so the rows built from the last one are known
    /// to be stale.
    pub fn set(&self, buffer: BufferId, source: Arc<dyn FieldSource>) -> u64 {
        let stamp = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut all) = self.by_buffer.write() {
            all.insert(buffer, (stamp, source));
        }
        stamp
    }

    /// Remove `buffer`'s source if it is still the one `stamp` names, so a
    /// mode leaving cannot remove the source a later activation set.
    pub fn remove(&self, buffer: BufferId, stamp: u64) {
        if let Ok(mut all) = self.by_buffer.write()
            && all.get(&buffer).is_some_and(|(s, _)| *s == stamp)
        {
            all.remove(&buffer);
        }
    }

    /// `buffer`'s source and its stamp, if it has one.
    pub fn get(&self, buffer: BufferId) -> Option<Stamped> {
        self.by_buffer
            .read()
            .ok()
            .and_then(|all| all.get(&buffer).cloned())
    }

    /// The field at `byte` of `line` in `buffer`, if one covers it. For the
    /// host resolving a click, which has the line's text at hand.
    pub fn field_at(&self, buffer: BufferId, line: &str, byte: u32) -> Option<FieldSpan> {
        let (_, source) = self.get(buffer)?;
        source
            .fields(line)
            .into_iter()
            .find(|f| f.start <= byte && byte < f.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Words;
    impl FieldSource for Words {
        fn fields(&self, line: &str) -> Vec<FieldSpan> {
            line.find("true")
                .map(|at| FieldSpan {
                    start: at as u32,
                    end: at as u32 + 4,
                    kind: FieldKind::Toggle { on: true },
                })
                .into_iter()
                .collect()
        }
    }

    #[test]
    fn a_source_left_behind_does_not_remove_its_successor() {
        let sources = FieldSources::default();
        let buffer = BufferId(7);
        let first = sources.set(buffer, Arc::new(Words));
        let second = sources.set(buffer, Arc::new(Words));
        assert_ne!(first, second, "each source gets its own stamp");
        sources.remove(buffer, first);
        assert_eq!(sources.get(buffer).map(|(s, _)| s), Some(second));
        sources.remove(buffer, second);
        assert!(sources.get(buffer).is_none());
    }

    #[test]
    fn a_click_finds_the_field_under_it_and_nothing_beside_it() {
        let sources = FieldSources::default();
        let buffer = BufferId(1);
        sources.set(buffer, Arc::new(Words));
        let line = "a = true";
        assert_eq!(
            sources.field_at(buffer, line, 4).map(|f| f.kind),
            Some(FieldKind::Toggle { on: true })
        );
        assert_eq!(sources.field_at(buffer, line, 7).map(|f| f.end), Some(8));
        assert!(
            sources.field_at(buffer, line, 8).is_none(),
            "end is exclusive"
        );
        assert!(sources.field_at(buffer, line, 2).is_none());
        assert!(sources.field_at(BufferId(2), line, 4).is_none());
    }
}
