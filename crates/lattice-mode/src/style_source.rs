//! Style sources: how a mode styles text it does not own the grammar for.
//!
//! Design: [`mode-styling.md`](../../../docs/dev/architecture/mode-styling.md).
//!
//! A mode registers a [`StyleSource`] for a buffer while it is active, and the
//! host's cells worker asks it for the styles of the lines it is building,
//! from the snapshot it builds their text from. That is what makes the styles
//! exact: never one edit behind the text, in every pane showing the buffer,
//! and in both renderers, which paint the rows the worker built.
//!
//! The worker asks for the lines it builds and no others, so a source costs
//! the window, not the file. A source that needs context from outside the
//! window (a table whose header row is above it) reads it from the snapshot
//! itself, and caps how far it looks.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use lattice_core::BufferId;
use lattice_theme::ElementId;

use crate::context::ModeContext;
use crate::mode::ModeId;

/// One styled byte range of a line, and the theme element it takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleSpan {
    /// Byte range within the line, without its line break.
    pub bytes: Range<u32>,
    /// The element whose foreground and modifiers the range takes.
    pub element: ElementId,
}

/// The styles a source gives one line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineStyle {
    /// 0-based source line.
    pub line: u32,
    /// Styled ranges, in order and not overlapping. Each takes its element's
    /// foreground and modifiers; text outside them keeps the grammar's.
    pub spans: Vec<StyleSpan>,
    /// A full-width background for the row, from the element's `bg`.
    pub row: Option<ElementId>,
}

/// What a source styles from: the text, and what the editor already knows
/// about it that a source should not have to work out again.
#[derive(Debug, Clone, Copy)]
pub struct StyleContext<'a> {
    /// The text the rows are built from.
    pub snapshot: &'a lattice_runtime::DocumentSnapshot,
    /// The lines inside a fenced or indented code block, sorted, as the
    /// syntax tree marks them for the code-block tint. Empty for a buffer
    /// whose grammar marks none. It follows the reparse, so for a moment
    /// after an edit it can be a reparse behind the text.
    pub code_block_lines: &'a [u32],
}

impl StyleContext<'_> {
    /// Whether `line` is inside a code block.
    pub fn in_code_block(&self, line: u32) -> bool {
        self.code_block_lines.binary_search(&line).is_ok()
    }
}

/// A mode's styling of one buffer.
///
/// Called on the cells worker, off the UI thread, for each window it builds.
/// It must be cheap, must not block, and must answer from `snapshot` and from
/// state whose changes move [`Self::version`]: the worker reuses the rows it
/// built until the text or a version moves, so an answer that changed with
/// anything else would stay stale on screen.
pub trait StyleSource: Send + Sync + std::fmt::Debug {
    /// Moves whenever [`Self::styles`] would answer differently for the same
    /// text. `0` forever for a source that reads only the text.
    fn version(&self) -> u64 {
        0
    }

    /// The styles of `lines`, read from `cx`. A line with nothing to style
    /// is left out. Runs on the edit path for the rows an edit rebuilds, so
    /// it must cost the lines asked for, never the file.
    fn styles(&self, cx: &StyleContext<'_>, lines: Range<u32>) -> Vec<LineStyle>;
}

struct Entry {
    owner: ModeId,
    stamp: u64,
    source: Arc<dyn StyleSource>,
}

/// Which sources style each buffer. A mode sets its source when it activates
/// on a buffer and removes it when it leaves, through the
/// [`StyleRegistration`] its Guard holds.
#[derive(Default)]
pub struct StyleSources {
    by_buffer: RwLock<HashMap<BufferId, Vec<Entry>>>,
    next: AtomicU64,
}

/// The shared registry, as it is registered and looked up in a service
/// registry.
pub type StyleSourcesHandle = Arc<StyleSources>;

impl std::fmt::Debug for StyleSources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StyleSources").finish_non_exhaustive()
    }
}

/// A buffer's sources, in registration order, and the stamp that moves
/// whenever their styles may have: a source set or removed, or a source's own
/// version moving.
#[derive(Clone, Default)]
pub struct BufferStyles {
    /// The sources, in the order their modes registered them.
    pub sources: Vec<Arc<dyn StyleSource>>,
    /// Joins the matrix's syntax axis: `0` for a buffer with no source.
    pub version: u64,
}

impl StyleSources {
    /// Make `source` `owner`'s styling of `buffer`, replacing the one `owner`
    /// set before. Returns its stamp, which [`Self::remove`] takes.
    pub fn set(&self, buffer: BufferId, owner: ModeId, source: Arc<dyn StyleSource>) -> u64 {
        let stamp = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut all) = self.by_buffer.write() {
            let list = all.entry(buffer).or_default();
            list.retain(|e| e.owner != owner);
            list.push(Entry {
                owner,
                stamp,
                source,
            });
        }
        stamp
    }

    /// Remove `owner`'s source from `buffer` if it is still the one `stamp`
    /// names, so a mode leaving cannot remove what a later activation set.
    pub fn remove(&self, buffer: BufferId, owner: ModeId, stamp: u64) {
        if let Ok(mut all) = self.by_buffer.write()
            && let Some(list) = all.get_mut(&buffer)
        {
            list.retain(|e| !(e.owner == owner && e.stamp == stamp));
            if list.is_empty() {
                all.remove(&buffer);
            }
        }
    }

    /// `buffer`'s sources and their combined stamp. Empty, at stamp `0`, for a
    /// buffer no mode styles, which is nearly every buffer.
    pub fn for_buffer(&self, buffer: BufferId) -> BufferStyles {
        let Ok(all) = self.by_buffer.read() else {
            return BufferStyles::default();
        };
        let Some(list) = all.get(&buffer) else {
            return BufferStyles::default();
        };
        let version = list.iter().fold(0u64, |acc, e| {
            acc.wrapping_mul(1_099_511_628_211)
                .wrapping_add(e.stamp)
                .wrapping_add(e.source.version().rotate_left(32))
        });
        BufferStyles {
            sources: list.iter().map(|e| Arc::clone(&e.source)).collect(),
            version,
        }
    }
}

/// A source's registration, held in the owning mode's Guard. Dropping it
/// removes the source.
pub struct StyleRegistration {
    sources: StyleSourcesHandle,
    buffer: BufferId,
    owner: ModeId,
    stamp: u64,
}

impl std::fmt::Debug for StyleRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StyleRegistration")
            .field("buffer", &self.buffer)
            .field("owner", &self.owner)
            .finish_non_exhaustive()
    }
}

impl Drop for StyleRegistration {
    fn drop(&mut self) {
        self.sources.remove(self.buffer, self.owner, self.stamp);
    }
}

/// Register `source` as `owner`'s styling of the buffer `ctx` activates on.
/// `None` where the host offers no style registry (a test harness): the mode
/// still activates, unstyled.
pub fn register_style_source(
    ctx: &ModeContext,
    owner: ModeId,
    source: Arc<dyn StyleSource>,
) -> Option<StyleRegistration> {
    let sources = ctx
        .service::<StyleSourcesHandle>()
        .map(|outer| (*outer).clone())?;
    let buffer = BufferId(ctx.buffer_id().raw() as u32);
    let stamp = sources.set(buffer, owner, source);
    Some(StyleRegistration {
        sources,
        buffer,
        owner,
        stamp,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[derive(Debug, Default)]
    struct Versioned(AtomicU64);
    impl StyleSource for Versioned {
        fn version(&self) -> u64 {
            self.0.load(Ordering::Relaxed)
        }
        fn styles(&self, _cx: &StyleContext<'_>, _lines: Range<u32>) -> Vec<LineStyle> {
            Vec::new()
        }
    }

    #[test]
    fn an_unstyled_buffer_has_no_sources_and_a_constant_stamp() {
        let sources = StyleSources::default();
        let styles = sources.for_buffer(BufferId(1));
        assert!(styles.sources.is_empty());
        assert_eq!(styles.version, 0);
    }

    #[test]
    fn setting_again_replaces_the_owners_source_and_moves_the_stamp() {
        let sources = StyleSources::default();
        let owner = ModeId::new("table-mode");
        sources.set(BufferId(1), owner, Arc::new(Versioned::default()));
        let first = sources.for_buffer(BufferId(1)).version;
        sources.set(BufferId(1), owner, Arc::new(Versioned::default()));
        let second = sources.for_buffer(BufferId(1));
        assert_eq!(second.sources.len(), 1);
        assert_ne!(first, second.version);
    }

    #[test]
    fn two_owners_style_the_same_buffer_side_by_side() {
        let sources = StyleSources::default();
        sources.set(
            BufferId(1),
            ModeId::new("table-mode"),
            Arc::new(Versioned::default()),
        );
        sources.set(
            BufferId(1),
            ModeId::new("chat-mode"),
            Arc::new(Versioned::default()),
        );
        assert_eq!(sources.for_buffer(BufferId(1)).sources.len(), 2);
    }

    #[test]
    fn a_stale_removal_leaves_the_newer_source() {
        let sources = StyleSources::default();
        let owner = ModeId::new("table-mode");
        let old = sources.set(BufferId(1), owner, Arc::new(Versioned::default()));
        sources.set(BufferId(1), owner, Arc::new(Versioned::default()));
        sources.remove(BufferId(1), owner, old);
        assert_eq!(sources.for_buffer(BufferId(1)).sources.len(), 1);
    }

    #[test]
    fn a_sources_own_version_moves_the_stamp() {
        let sources = StyleSources::default();
        let source = Arc::new(Versioned::default());
        sources.set(BufferId(1), ModeId::new("chat-mode"), source.clone());
        let before = sources.for_buffer(BufferId(1)).version;
        source.0.store(7, Ordering::Relaxed);
        assert_ne!(before, sources.for_buffer(BufferId(1)).version);
    }
}
