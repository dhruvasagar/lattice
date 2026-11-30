//! Buffer: a thin, edit-aware wrapper around `ropey::Rope`.
//!
//! All edits flow through `apply_edit`, which:
//! - validates the range against current bounds
//! - mutates the rope in O(log n)
//! - returns enough information for the caller to record an inverse for undo
//!   and an `AppliedEdit` for change events
//!
//! This crate does not own the actor that serializes edits; that lives in the
//! dispatcher (later phase). Callers are expected to hold the buffer behind
//! whatever single-writer discipline they prefer.

use ropey::Rope;

use lattice_protocol::edit::{Edit, EditDelta, EditKind};
use lattice_protocol::error::ProtocolError;
use lattice_protocol::position::{Position, Range};

use crate::error::CoreResult;

/// A rope-backed text buffer: the raw text storage under every
/// [`Document`](crate::Document).
///
/// Addressing is by [`Position`] — a **0-based line** plus a **0-based
/// UTF-8 byte offset within that line** (not a char or column index).
/// Every mutation goes through [`Buffer::apply_edit`], which returns an
/// [`AppliedEdit`] carrying both the inverse (for undo) and the
/// tree-sitter-shaped [`EditDelta`] (for incremental reparse).
///
/// `Buffer` knows nothing about versions, undo, dirtiness or cursors — that
/// bookkeeping is [`Document`](crate::Document)'s. Reach for `Buffer`
/// directly only when you need text without the document around it.
///
/// Cloning is cheap: `ropey::Rope` shares its chunks by `Arc`.
///
/// # Examples
///
/// ```
/// use lattice_core::Buffer;
/// use lattice_core::protocol::edit::Edit;
/// use lattice_core::protocol::position::{Position, Range};
///
/// # fn main() -> lattice_core::CoreResult<()> {
/// let mut buf = Buffer::from_text("hello\nworld\n");
///
/// // Replace "world" (line 1, bytes 0..5) with "there".
/// let range = Range::new(Position::new(1, 0), Position::new(1, 5));
/// let applied = buf.apply_edit(&Edit::replace(range, "there"))?;
///
/// assert_eq!(buf.as_string(), "hello\nthere\n");
/// assert_eq!(applied.replaced_text, "world"); // what undo re-inserts
/// assert_eq!(buf.line(1).as_deref(), Some("there"));
///
/// // Two lines as a user counts them; ropey counts the empty tail too.
/// assert_eq!(buf.content_line_count(), 2);
/// assert_eq!(buf.rope_line_count(), 3);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct Buffer {
    rope: Rope,
}

/// What an `apply_edit` produced. The caller uses this to log change events
/// and to construct an inverse `Edit` for the undo stack.
///
/// `inserted_text` is the text that was placed into `inserted_range`. We
/// keep it on the struct so subscribers (notably the LSP fan-in, which
/// needs `range + text` per change) don't have to re-read the buffer
/// after every applied edit.
///
/// `delta` is the tree-sitter-shaped sibling: byte/position deltas
/// the syntax worker uses to drive incremental reparse via
/// `Tree::edit` + `Parser::parse(_, Some(&old_tree))`. Constructed
/// from values already computed during the rope mutation -- no
/// extra rope reads. See [`EditDelta`] for field semantics.
#[derive(Debug, Clone)]
pub struct AppliedEdit {
    /// The range the edit targeted, in pre-edit coordinates (exactly the
    /// [`Edit::range`] that was applied).
    pub original_range: Range,
    /// Where the inserted text now sits, in post-edit coordinates: starts at
    /// `original_range.start` and ends after the last inserted byte. Empty
    /// for a pure delete.
    pub inserted_range: Range,
    /// The text the edit removed from `original_range` (empty for a pure
    /// insert). Replacing `inserted_range` with this text undoes the edit.
    pub replaced_text: String,
    /// The text the edit placed at `inserted_range` (empty for a pure
    /// delete).
    pub inserted_text: String,
    /// Byte offsets and positions of the edit in tree-sitter's
    /// `InputEdit` shape. Byte offsets are absolute (from the start of the
    /// buffer) and saturate at `u32::MAX`.
    pub delta: EditDelta,
}

impl Buffer {
    /// An empty buffer: zero bytes, one (empty) line.
    pub fn empty() -> Self {
        Self { rope: Rope::new() }
    }

    /// A buffer holding a copy of `text`. No line-ending normalisation is
    /// done: `\r\n` stays two bytes.
    pub fn from_text(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
        }
    }

    /// ropey's raw line count: the number of line *starts*, so a buffer
    /// ending in `\n` reports one extra (empty) line and an empty buffer
    /// reports 1. Saturates at `u32::MAX`.
    ///
    /// This is the right bound for [`Position::line`] validity — the empty
    /// line after a trailing newline is addressable (it is where an append
    /// at end-of-file lands). For "how many lines does this file have", use
    /// [`Self::content_line_count`].
    ///
    /// # Examples
    ///
    /// ```
    /// use lattice_core::Buffer;
    ///
    /// assert_eq!(Buffer::empty().rope_line_count(), 1);
    /// assert_eq!(Buffer::from_text("a\nb").rope_line_count(), 2);
    /// assert_eq!(Buffer::from_text("a\nb\n").rope_line_count(), 3);
    /// assert_eq!(Buffer::from_text("a\nb\n").content_line_count(), 2);
    /// ```
    pub fn rope_line_count(&self) -> u32 {
        // ropey's `len_lines` counts the trailing implicit empty line for any
        // rope ending in a newline. For an empty rope it returns 1. We surface
        // ropey's count directly; callers compose semantics they need.
        u32::try_from(self.rope.len_lines()).unwrap_or(u32::MAX)
    }

    /// Lines the document actually *has*, in the sense every editor
    /// and every user means: `"a\nb\n"` is two lines, and so is
    /// `"a\nb"`. A trailing newline terminates the last line rather
    /// than starting a new one.
    ///
    /// This is the count for anything that lays out, addresses or
    /// counts document content — display rows, `G`, `:$`, `%`
    /// progress. [`Self::rope_line_count`] is ropey's raw count and reports
    /// one more for any rope ending in `\n`; feeding that to a layout
    /// or coverage range is what puts a phantom empty row at the end
    /// of every normal file (CV.2).
    ///
    /// Never zero: an empty buffer is one empty line, matching
    /// [`Self::rope_line_count`] and vim.
    pub fn content_line_count(&self) -> u32 {
        let rope_lines = self.rope_line_count();
        if rope_lines >= 2 && self.line_byte_len(rope_lines - 1) == 0 {
            rope_lines - 1
        } else {
            rope_lines
        }
    }

    /// Total length of the buffer in bytes, newlines included.
    pub fn byte_len(&self) -> u64 {
        self.rope.len_bytes() as u64
    }

    /// The whole buffer as one `String`. `O(n)` allocation — never call
    /// this on a per-frame or per-keystroke path; use [`Self::line`],
    /// [`Self::slice`] or [`Self::to_rope`] instead.
    pub fn as_string(&self) -> String {
        self.rope.to_string()
    }

    /// Borrow the underlying rope for crate-internal callers that
    /// need streaming access (chunk iteration, byte slicing) without
    /// the O(n) `as_string` allocation. Kept `pub(crate)` so the
    /// rope abstraction stays internal -- if the storage ever
    /// changes (sled, sumtree, ...) we want a single point of
    /// adaptation.
    pub(crate) fn rope(&self) -> &Rope {
        &self.rope
    }

    /// Clone the underlying rope. `Rope::clone`
    /// is `Arc`-share of the underlying chunks (no deep copy), so
    /// the cost is one refcount bump per chunk. Used by the
    /// diff subsystem's `BufferTextProvider` impl to hand a
    /// snapshot rope to `BufferSource`
    /// from inside the worker's `spawn_blocking` body. Exposes
    /// only `Rope` (not the internal `Rope` field), so the
    /// abstraction barrier the `pub(crate) rope()` method
    /// protects stays in place.
    ///
    /// Slice: D.3.a (2026-05-29).
    pub fn to_rope(&self) -> Rope {
        self.rope.clone()
    }

    /// Materialise one logical line (without its trailing `\n`).
    /// Returns `None` if `line` is past the end. Locating the line
    /// is `O(log n)`; copying its bytes is `O(line_len)`.
    ///
    /// Why this exists: the renderer's hot path needs only the
    /// visible window of lines per frame. Calling [`Self::as_string`]
    /// followed by `split('\n').collect::<Vec<_>>()` once per frame
    /// allocates `O(buffer size)` bytes; a 100MB log blows the §8.2
    /// frame budget on every paint. Iterating one line at a time
    /// keeps the per-frame work proportional to the viewport, not
    /// the document.
    pub fn line(&self, line: u32) -> Option<String> {
        if line >= self.rope_line_count() {
            return None;
        }
        let slice = self.rope.line(line as usize);
        let text = slice.to_string();
        // ropey includes the trailing newline in line slices; the
        // renderer wants the line content without it.
        Some(match text.strip_suffix('\n') {
            Some(s) => s.to_string(),
            None => text,
        })
    }

    /// Allocation-free [`LineShape`](crate::indent_blocks::LineShape)s from `start` to the end of the
    /// rope — the indent-guide builder's read path.
    ///
    /// Two properties, and the guide layer needs both:
    ///
    /// - **Allocation-free.** [`Self::line`] allocates a `String` per
    ///   call, and the guide layer is rebuilt over its whole *covered*
    ///   range on every keystroke — below `WINDOW_CAP_LINES` that is the
    ///   whole document. Streaming the rope slice's chars instead keeps
    ///   the pass allocation-free, and `LineShape::from_chars` stops
    ///   reading each line as soon as the answer cannot change.
    /// - **Sequential.** Asking for line `i` costs a `O(log n)` B-tree
    ///   descent; asking for `n` lines one index at a time costs `n` of
    ///   them. `Lines` is a cursor that walks chunk by chunk, so the
    ///   whole covered range costs one descent plus a linear walk —
    ///   which is what the builder's forward pass wants. Callers that
    ///   genuinely need one line probe with `line_shapes_from(i).next()`
    ///   and pay the single descent knowingly.
    ///
    /// `start` past the end of the rope yields nothing rather than
    /// panicking, so an out-of-range probe reads as "no such line".
    pub fn line_shapes_from<'a>(
        &'a self,
        start: u32,
        unit: &'a crate::indent::IndentUnit,
    ) -> impl Iterator<Item = crate::indent_blocks::LineShape> + 'a {
        let start = (start as usize).min(self.rope.len_lines());
        self.rope
            .lines_at(start)
            .map(move |line| crate::indent_blocks::LineShape::from_chars(line.chars(), unit))
    }

    /// Byte length of one line excluding the trailing newline.
    /// O(log n). Cheap helper for renderers that want to know a
    /// line's width without materialising its text.
    pub fn line_byte_len(&self, line: u32) -> u32 {
        if line >= self.rope_line_count() {
            return 0;
        }
        let slice = self.rope.line(line as usize);
        let bytes = slice.len_bytes();
        // Subtract 1 if the slice ends in a newline (ropey
        // includes trailing `\n` in its line slice). ropey's
        // `Chars` isn't double-ended so we peek the last byte
        // directly.
        let has_trailing_newline = bytes > 0 && slice.byte(bytes - 1) == b'\n';
        let len = if has_trailing_newline {
            bytes - 1
        } else {
            bytes
        };
        u32::try_from(len).unwrap_or(u32::MAX)
    }

    /// Copy the text in the half-open `range` (`[start, end)`).
    ///
    /// Both endpoints are validated like [`Self::position_to_byte`] and then
    /// rounded *down* to a UTF-8 char boundary, so a mid-codepoint offset
    /// never panics. A range may span lines; the newlines between are
    /// included.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::PositionOutOfBounds`] if either endpoint is out of
    /// bounds, [`ProtocolError::InvalidRange`] if `end` precedes `start`
    /// (both wrapped in [`CoreError::Protocol`](crate::CoreError::Protocol)).
    ///
    /// # Examples
    ///
    /// ```
    /// use lattice_core::Buffer;
    /// use lattice_core::protocol::position::{Position, Range};
    ///
    /// let buf = Buffer::from_text("héllo\nworld");
    /// // "é" is two bytes, so "llo" starts at byte 3.
    /// let r = Range::new(Position::new(0, 3), Position::new(1, 2));
    /// assert_eq!(buf.slice(r).ok().as_deref(), Some("llo\nwo"));
    ///
    /// // Line 5 does not exist.
    /// let bad = Range::new(Position::new(0, 0), Position::new(5, 0));
    /// assert!(buf.slice(bad).is_err());
    /// ```
    pub fn slice(&self, range: Range) -> CoreResult<String> {
        let start = snap_to_char_boundary(&self.rope, self.position_to_byte(range.start)?);
        let end = snap_to_char_boundary(&self.rope, self.position_to_byte(range.end)?);
        if end < start {
            return Err(ProtocolError::InvalidRange("end < start").into());
        }
        Ok(self.rope.byte_slice(start..end).to_string())
    }

    /// Apply an edit and return what was applied. The returned
    /// `AppliedEdit::replaced_text` is exactly what the caller needs to push
    /// onto the undo stack as the inverse.
    ///
    /// The range endpoints are validated and snapped down to UTF-8 char
    /// boundaries exactly as in [`Self::slice`]. On error the buffer is left
    /// untouched. Note that [`AppliedEdit::original_range`] and the delta's
    /// positions echo the edit's range *as given*, before snapping.
    ///
    /// # Errors
    ///
    /// Same as [`Self::slice`]: an out-of-bounds endpoint or `end < start`.
    pub fn apply_edit(&mut self, edit: &Edit) -> CoreResult<AppliedEdit> {
        let start_byte =
            snap_to_char_boundary(&self.rope, self.position_to_byte(edit.range.start)?);
        let end_byte = snap_to_char_boundary(&self.rope, self.position_to_byte(edit.range.end)?);
        if end_byte < start_byte {
            return Err(ProtocolError::InvalidRange("end < start").into());
        }

        let replaced_text = self.rope.byte_slice(start_byte..end_byte).to_string();

        match &edit.kind {
            EditKind::Replace { text } => {
                if start_byte != end_byte {
                    self.rope.remove(
                        byte_to_char(&self.rope, start_byte)..byte_to_char(&self.rope, end_byte),
                    );
                }
                if !text.is_empty() {
                    let char_idx = byte_to_char(&self.rope, start_byte);
                    self.rope.insert(char_idx, text);
                }
            }
        }

        let inserted_end_byte = match &edit.kind {
            EditKind::Replace { text } => start_byte + text.len(),
        };
        let inserted_end = self.byte_to_position(inserted_end_byte)?;

        let inserted_text = match &edit.kind {
            EditKind::Replace { text } => text.clone(),
        };
        // Tree-sitter-shaped delta. Every field is already
        // computed above; this is a six-cast struct literal --
        // ~ns regime, no rope reads. The casts to u32 honour
        // lattice's existing Position-byte cap (Position::byte
        // is u32, so documents are already capped at 4 GB on
        // the line-byte axis); a saturating cast keeps wildly
        // oversized buffers from panicking on cast overflow.
        let delta = EditDelta {
            start_byte: u32::try_from(start_byte).unwrap_or(u32::MAX),
            old_end_byte: u32::try_from(end_byte).unwrap_or(u32::MAX),
            new_end_byte: u32::try_from(inserted_end_byte).unwrap_or(u32::MAX),
            start_position: edit.range.start,
            old_end_position: edit.range.end,
            new_end_position: inserted_end,
        };
        Ok(AppliedEdit {
            original_range: edit.range,
            inserted_range: Range::new(edit.range.start, inserted_end),
            replaced_text,
            inserted_text,
            delta,
        })
    }

    /// Convert a [`Position`] to an absolute byte offset from the start of
    /// the buffer.
    ///
    /// `pos.line` must be `< rope_line_count()`. `pos.byte` may be anywhere
    /// up to and **including** the line's full length *with* its trailing
    /// `\n` — so the offset just past the newline is accepted and equals the
    /// next line's start. The offset is not snapped to a char boundary.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::PositionOutOfBounds`] if the line does not exist or
    /// the byte offset is past the end of the line.
    ///
    /// # Examples
    ///
    /// ```
    /// use lattice_core::Buffer;
    /// use lattice_core::protocol::position::Position;
    ///
    /// let buf = Buffer::from_text("ab\ncd");
    /// assert_eq!(buf.position_to_byte(Position::new(1, 1)).ok(), Some(4));
    /// assert!(buf.position_to_byte(Position::new(1, 3)).is_err());
    /// assert_eq!(
    ///     buf.byte_to_position(4).ok(),
    ///     Some(Position::new(1, 1)),
    /// );
    /// ```
    pub fn position_to_byte(&self, pos: Position) -> CoreResult<usize> {
        let line_count = self.rope_line_count();
        if pos.line >= line_count {
            return Err(ProtocolError::PositionOutOfBounds {
                position: pos,
                line_count,
            }
            .into());
        }
        let line_start = self.rope.line_to_byte(pos.line as usize);
        let line_end = if (pos.line as usize + 1) < self.rope.len_lines() {
            self.rope.line_to_byte(pos.line as usize + 1)
        } else {
            self.rope.len_bytes()
        };
        let line_byte_len = line_end - line_start;
        if pos.byte as usize > line_byte_len {
            return Err(ProtocolError::PositionOutOfBounds {
                position: pos,
                line_count,
            }
            .into());
        }
        Ok(line_start + pos.byte as usize)
    }

    /// Convert an absolute byte offset into a [`Position`] (line + byte
    /// within that line). The inverse of [`Self::position_to_byte`].
    ///
    /// # Errors
    ///
    /// [`ProtocolError::OffsetOutOfBounds`] if `byte` is greater than
    /// [`Self::byte_len`]. The end of the text is a position.
    pub fn byte_to_position(&self, byte: usize) -> CoreResult<Position> {
        let len = self.rope.len_bytes();
        if byte > len {
            return Err(ProtocolError::OffsetOutOfBounds { offset: byte, len }.into());
        }
        let line = self.rope.byte_to_line(byte);
        let line_start = self.rope.line_to_byte(line);
        Ok(Position {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            byte: u32::try_from(byte - line_start).unwrap_or(u32::MAX),
        })
    }
}

fn byte_to_char(rope: &Rope, byte: usize) -> usize {
    rope.byte_to_char(byte)
}

/// Round `byte` DOWN to the start of the UTF-8 scalar it falls within, so it is
/// always a valid char boundary. A mid-scalar byte offset would panic ropey's
/// `byte_slice` / `byte_to_char` on the hot path (paramount #1: never panic on
/// a keystroke). The char motions produce boundary-aligned offsets after the
/// scalar-step fix; this is the defensive net for any residual byte-off offset
/// from other motions (word/find/till) or future plugin-contributed motions.
/// `byte_to_char` is monotonic, so snapping both ends of a range preserves
/// `start <= end`.
fn snap_to_char_boundary(rope: &Rope, byte: usize) -> usize {
    rope.char_to_byte(rope.byte_to_char(byte))
}

/// Transform a position across an edit (§4.1 of owner-write-caret.md).
///
/// Pure, total function: every position has a well-defined result after any
/// edit. Composes left-to-right across batches.
///
/// | Where `p` is relative to `edit.original_range` | Result |
/// |---|---|
/// | strictly before `original_range.start` | unchanged |
/// | at or after `original_range.end`, on its line | re-measured from `inserted_range.end` |
/// | on a later line | line shifted by the edit's line delta; column unchanged |
/// | strictly inside `original_range` | clamped to `inserted_range.end` |
/// | at `original_range.start` (non-empty range) | stays at `inserted_range.start` |
///
/// # Examples
///
/// ```
/// use lattice_core::Buffer;
/// use lattice_core::buffer::transform_position;
/// use lattice_core::protocol::edit::Edit;
/// use lattice_core::protocol::position::Position;
///
/// # fn main() -> lattice_core::CoreResult<()> {
/// let mut buf = Buffer::from_text("abc def");
/// // Insert "XY" at byte 1 of line 0.
/// let applied = buf.apply_edit(&Edit::insert(Position::new(0, 1), "XY"))?;
///
/// // A caret after the insert point shifts right by the inserted length…
/// assert_eq!(transform_position(Position::new(0, 4), &applied), Position::new(0, 6));
/// // …one before it does not move.
/// assert_eq!(transform_position(Position::new(0, 0), &applied), Position::new(0, 0));
/// # Ok(())
/// # }
/// ```
pub fn transform_position(pos: Position, edit: &AppliedEdit) -> Position {
    transform_position_over(pos, edit.original_range, edit.inserted_range)
}

/// [`transform_position`] over an edit given as its two ranges: the range it
/// replaced and where its text now sits.
pub(crate) fn transform_position_over(pos: Position, original: Range, inserted: Range) -> Position {
    if pos >= original.end {
        // On the edit's last line, the text after the edit moved with it:
        // re-measure from where the replacement ends. On a later line only
        // the line number moves; the line's own text, and the column on it,
        // is untouched. (Before LL.13a the byte was shifted on every later
        // line when the edit kept the line count, and kept on the edit's own
        // line when it did not; both put a caret on different text.)
        if pos.line == original.end.line {
            let column = pos.byte.saturating_sub(original.end.byte);
            return Position::new(inserted.end.line, inserted.end.byte.saturating_add(column));
        }
        let d_line = inserted.end.line as i64 - original.end.line as i64;
        let new_line = if d_line >= 0 {
            pos.line.saturating_add(d_line as u32)
        } else {
            pos.line.saturating_sub((-d_line) as u32)
        };
        return Position::new(new_line, pos.byte);
    }

    if pos < original.start {
        return pos;
    }

    if pos == original.start {
        inserted.start
    } else {
        inserted.end
    }
}

impl Default for Buffer {
    fn default() -> Self {
        Self::empty()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use lattice_protocol::edit::Edit;

    #[test]
    fn a_position_on_a_later_line_keeps_its_column() {
        let mut buf = Buffer::from_text("abc\ndef\n");
        let applied = buf
            .apply_edit(&Edit::insert(Position::new(0, 1), "XY"))
            .unwrap();
        assert_eq!(
            transform_position(Position::new(1, 2), &applied),
            Position::new(1, 2)
        );
    }

    #[test]
    fn a_position_after_a_line_adding_insert_on_its_line_is_remeasured() {
        let mut buf = Buffer::from_text("Hello world\n");
        // "lo\nWor" at byte 5: the text after it moves to the new line.
        let applied = buf
            .apply_edit(&Edit::insert(Position::new(0, 5), "lo\nWor"))
            .unwrap();
        assert_eq!(buf.as_string(), "Hellolo\nWor world\n");
        // A caret on " world"'s `w` (byte 6) is now on line 1, after "Wor ".
        assert_eq!(
            transform_position(Position::new(0, 6), &applied),
            Position::new(1, 4)
        );
    }

    #[test]
    fn a_position_after_a_line_joining_delete_on_its_line_is_remeasured() {
        let mut buf = Buffer::from_text("ab\ncd\nef\n");
        // Delete from (0,1) to (1,1): "b\nc".
        let applied = buf
            .apply_edit(&Edit::delete(lattice_protocol::position::Range::new(
                Position::new(0, 1),
                Position::new(1, 1),
            )))
            .unwrap();
        assert_eq!(buf.as_string(), "ad\nef\n");
        assert_eq!(
            transform_position(Position::new(1, 2), &applied),
            Position::new(0, 2)
        );
        assert_eq!(
            transform_position(Position::new(2, 1), &applied),
            Position::new(1, 1)
        );
    }

    #[test]
    fn from_str_roundtrips() {
        let b = Buffer::from_text("hello\nworld\n");
        assert_eq!(b.as_string(), "hello\nworld\n");
    }

    #[test]
    fn line_shapes_stream_matches_the_per_line_projection() {
        // The streaming read is a pure optimisation of "project each
        // line in turn", so it must agree with the `&str` projection
        // line for line — including the tab, the blank, the closer and
        // the phantom line ropey reports after a trailing newline.
        let unit = crate::indent::IndentUnit::new(4, true, 4);
        let text = "fn f() {\n\tif c {\n\n        work();\n\t});\n}\n";
        let b = Buffer::from_text(text);

        let streamed: Vec<_> = b.line_shapes_from(0, &unit).collect();
        let projected: Vec<_> = text
            .split('\n')
            .map(|l| crate::indent_blocks::LineShape::from_line(l, &unit))
            .collect();
        assert_eq!(streamed, projected);
        assert_eq!(streamed.len(), b.rope_line_count() as usize);
    }

    #[test]
    fn line_shapes_from_offsets_and_clamps() {
        let unit = crate::indent::IndentUnit::new(4, true, 4);
        let b = Buffer::from_text("a\n    b\nc");

        // Starting mid-rope yields the tail, so a single-line probe is
        // `.next()` on a stream started at that line.
        let tail: Vec<_> = b.line_shapes_from(1, &unit).collect();
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[0].columns, 4);
        assert!(
            b.line_shapes_from(2, &unit)
                .next()
                .is_some_and(|s| s.unindented)
        );

        // Past the end is empty, not a panic — how an out-of-range
        // look-back probe reports "no such line".
        assert!(b.line_shapes_from(3, &unit).next().is_none());
        assert!(b.line_shapes_from(9_999, &unit).next().is_none());
    }

    #[test]
    fn insert_at_origin() {
        let mut b = Buffer::empty();
        let applied = b.apply_edit(&Edit::insert(Position::ZERO, "hi")).unwrap();
        assert_eq!(b.as_string(), "hi");
        assert_eq!(applied.replaced_text, "");
        assert_eq!(applied.inserted_range.end, Position::new(0, 2));
    }

    #[test]
    fn insert_appends_at_end() {
        let mut b = Buffer::from_text("ab");
        b.apply_edit(&Edit::insert(Position::new(0, 2), "cd"))
            .unwrap();
        assert_eq!(b.as_string(), "abcd");
    }

    #[test]
    fn delete_replaces_with_empty() {
        let mut b = Buffer::from_text("abcdef");
        let range = Range::new(Position::new(0, 1), Position::new(0, 4));
        let applied = b.apply_edit(&Edit::delete(range)).unwrap();
        assert_eq!(b.as_string(), "aef");
        assert_eq!(applied.replaced_text, "bcd");
    }

    #[test]
    fn replace_returns_replaced_text() {
        let mut b = Buffer::from_text("hello");
        let range = Range::new(Position::new(0, 0), Position::new(0, 5));
        let applied = b.apply_edit(&Edit::replace(range, "world!")).unwrap();
        assert_eq!(b.as_string(), "world!");
        assert_eq!(applied.replaced_text, "hello");
    }

    #[test]
    fn position_out_of_bounds_is_an_error() {
        let mut b = Buffer::from_text("abc");
        let bad = Position::new(5, 0);
        assert!(b.apply_edit(&Edit::insert(bad, "x")).is_err());
    }

    #[test]
    fn slice_extracts_substring() {
        let b = Buffer::from_text("hello\nworld");
        let r = Range::new(Position::new(0, 1), Position::new(1, 3));
        assert_eq!(b.slice(r).unwrap(), "ello\nwor");
    }

    #[test]
    fn slice_snaps_mid_scalar_byte_offset_without_panicking() {
        // Defensive hot-path guard: a range whose end lands mid-UTF-8-scalar
        // (byte 1 inside `│` U+2502, bytes 0..3) must not panic ropey's
        // byte_slice. It snaps DOWN to the nearest boundary (byte 0 here), so
        // the slice is empty rather than a crash.
        let b = Buffer::from_text("│x");
        let r = Range::new(Position::new(0, 0), Position::new(0, 1));
        assert_eq!(b.slice(r).unwrap(), "");
    }

    #[test]
    fn apply_edit_snaps_mid_scalar_range_without_panicking() {
        // Same guard on the edit path: a delete range ending mid-scalar must
        // not panic; it snaps to a boundary before touching the rope.
        let mut b = Buffer::from_text("│x");
        let edit = Edit::delete(Range::new(Position::new(0, 0), Position::new(0, 1)));
        // No panic; the mid-scalar end snaps down so nothing is removed.
        assert!(b.apply_edit(&edit).is_ok());
        assert_eq!(b.as_string(), "│x");
    }

    #[test]
    fn line_returns_one_line_without_newline() {
        let b = Buffer::from_text("hello\nworld\nfoo");
        assert_eq!(b.line(0), Some("hello".into()));
        assert_eq!(b.line(1), Some("world".into()));
        assert_eq!(b.line(2), Some("foo".into()));
    }

    #[test]
    fn line_out_of_range_is_none() {
        let b = Buffer::from_text("a\nb");
        assert_eq!(b.line(99), None);
    }

    #[test]
    fn line_handles_trailing_newline() {
        // Trailing newline -> ropey reports an extra empty line;
        // it must materialise as the empty string.
        let b = Buffer::from_text("a\nb\n");
        assert_eq!(b.line(0), Some("a".into()));
        assert_eq!(b.line(1), Some("b".into()));
        assert_eq!(b.line(2), Some(String::new()));
    }

    #[test]
    fn line_byte_len_excludes_newline() {
        let b = Buffer::from_text("hello\nworld");
        assert_eq!(b.line_byte_len(0), 5);
        assert_eq!(b.line_byte_len(1), 5);
    }

    #[test]
    fn line_byte_len_for_empty_line_is_zero() {
        let b = Buffer::from_text("\n");
        assert_eq!(b.line_byte_len(0), 0);
    }

    #[test]
    fn empty_buffer_default_is_equivalent() {
        let b: Buffer = Default::default();
        assert_eq!(b.as_string(), "");
        assert_eq!(b.byte_len(), 0);
    }

    #[test]
    fn empty_buffer_has_one_logical_line() {
        // Ropey's convention: an empty rope still presents one (empty) line.
        let b = Buffer::empty();
        assert_eq!(b.rope_line_count(), 1);
    }

    #[test]
    fn line_count_counts_trailing_empty_line() {
        // Ropey's convention: a rope ending with `\n` reports one extra (empty)
        // trailing line. Documenting current behavior so changes are intentional.
        let b = Buffer::from_text("a\nb\n");
        assert_eq!(b.rope_line_count(), 3);
    }

    /// The content-space peer of the test above: the same rope that
    /// ropey calls 3 lines is the 2-line file every editor shows.
    #[test]
    fn content_line_count_excludes_the_trailing_empty_line() {
        assert_eq!(Buffer::from_text("a\nb\n").content_line_count(), 2);
        // No terminating newline — nothing to exclude.
        assert_eq!(Buffer::from_text("a\nb").content_line_count(), 2);
        // A genuinely blank final line is content: the file ends with
        // an empty line, then the terminator.
        assert_eq!(Buffer::from_text("a\nb\n\n").content_line_count(), 3);
        // Degenerate shapes stay at vim's one-empty-line floor.
        assert_eq!(Buffer::empty().content_line_count(), 1);
        assert_eq!(Buffer::from_text("").content_line_count(), 1);
        assert_eq!(Buffer::from_text("\n").content_line_count(), 1);
    }

    #[test]
    fn byte_len_reports_utf8_byte_count() {
        let b = Buffer::from_text("café");
        // café = 5 UTF-8 bytes (c=1, a=1, f=1, é=2)
        assert_eq!(b.byte_len(), 5);
    }

    #[test]
    fn unicode_insert_preserves_byte_count() {
        let mut b = Buffer::from_text("c");
        b.apply_edit(&Edit::insert(Position::new(0, 1), "é"))
            .unwrap();
        assert_eq!(b.as_string(), "cé");
        assert_eq!(b.byte_len(), 3);
    }

    #[test]
    fn cross_line_replace_works() {
        let mut b = Buffer::from_text("ab\ncd\nef");
        let range = Range::new(Position::new(0, 1), Position::new(2, 1));
        let applied = b.apply_edit(&Edit::replace(range, "X")).expect("replace");
        assert_eq!(b.as_string(), "aXf");
        assert_eq!(applied.replaced_text, "b\ncd\ne");
        assert_eq!(applied.inserted_range.end, Position::new(0, 2));
    }

    #[test]
    fn delete_then_insert_via_replace_yields_correct_inserted_range() {
        let mut b = Buffer::from_text("hello\nworld");
        let range = Range::new(Position::new(0, 0), Position::new(0, 5));
        let applied = b
            .apply_edit(&Edit::replace(range, "BIG\nNEW"))
            .expect("replace");
        assert_eq!(b.as_string(), "BIG\nNEW\nworld");
        assert_eq!(applied.inserted_range.start, Position::new(0, 0));
        // "BIG\nNEW" -> 7 bytes, line 1 byte 3 (NEW = 3 bytes).
        assert_eq!(applied.inserted_range.end, Position::new(1, 3));
    }

    #[test]
    fn insert_at_end_of_final_line_works() {
        let mut b = Buffer::from_text("xy");
        let pos = Position::new(0, 2);
        let applied = b.apply_edit(&Edit::insert(pos, "z")).expect("insert");
        assert_eq!(b.as_string(), "xyz");
        assert_eq!(applied.inserted_range.end, Position::new(0, 3));
    }

    #[test]
    fn end_before_start_is_an_error_via_apply() {
        let mut b = Buffer::from_text("abc");
        let range = Range::new(Position::new(0, 2), Position::new(0, 1));
        let err = b.apply_edit(&Edit::delete(range));
        assert!(err.is_err(), "expected error for inverted range");
    }

    #[test]
    fn end_before_start_is_an_error_via_slice() {
        let b = Buffer::from_text("abc");
        let range = Range::new(Position::new(0, 2), Position::new(0, 1));
        assert!(b.slice(range).is_err());
    }

    #[test]
    fn slice_at_zero_width_returns_empty_string() {
        let b = Buffer::from_text("hello");
        let range = Range::new(Position::new(0, 2), Position::new(0, 2));
        assert_eq!(b.slice(range).unwrap(), "");
    }

    #[test]
    fn applied_edit_round_trip_via_inverse_restores_buffer() {
        // Apply an edit, then apply the inverse implied by the AppliedEdit, and
        // verify the buffer returns to its original content. This is the
        // contract the Document layer relies on for undo.
        let original = "abcdef";
        let mut b = Buffer::from_text(original);
        let range = Range::new(Position::new(0, 1), Position::new(0, 4));
        let applied = b.apply_edit(&Edit::replace(range, "X")).expect("replace");
        // Now apply: replace inserted_range with replaced_text.
        b.apply_edit(&Edit::replace(
            applied.inserted_range,
            applied.replaced_text,
        ))
        .expect("invert");
        assert_eq!(b.as_string(), original);
    }

    // ---- Slice B.1: edit delta plumbing -------------------------
    //
    // `AppliedEdit::delta` carries the six tree-sitter-shaped
    // fields the syntax worker needs to drive incremental
    // reparse via `Tree::edit`. These tests pin the field
    // semantics across the four edit shapes (insert, delete,
    // replace, multi-line) plus invariants that catch field
    // drift at the construction site.

    #[test]
    fn delta_shape_for_simple_insert() {
        // Insert "hello" at the start of "world" -- pure insert,
        // no bytes deleted. old_end == start; new_end ==
        // start + len(text).
        let mut b = Buffer::from_text("world");
        let applied = b
            .apply_edit(&Edit::insert(Position::new(0, 0), "hello"))
            .expect("insert");
        let d = applied.delta;
        assert_eq!(d.start_byte, 0);
        assert_eq!(d.old_end_byte, 0);
        assert_eq!(d.new_end_byte, 5);
        assert_eq!(d.start_position, Position::new(0, 0));
        assert_eq!(d.old_end_position, Position::new(0, 0));
        assert_eq!(d.new_end_position, Position::new(0, 5));
    }

    #[test]
    fn delta_shape_for_pure_delete() {
        // Delete "bcd" from "abcdef" -- pure delete, no bytes
        // inserted. new_end == start; old_end captures the
        // deleted span's end.
        let mut b = Buffer::from_text("abcdef");
        let range = Range::new(Position::new(0, 1), Position::new(0, 4));
        let applied = b.apply_edit(&Edit::delete(range)).expect("delete");
        let d = applied.delta;
        assert_eq!(d.start_byte, 1);
        assert_eq!(d.old_end_byte, 4);
        assert_eq!(d.new_end_byte, 1);
        assert_eq!(d.start_position, Position::new(0, 1));
        assert_eq!(d.old_end_position, Position::new(0, 4));
        assert_eq!(d.new_end_position, Position::new(0, 1));
    }

    #[test]
    fn delta_shape_for_multiline_replace() {
        // Replace `world\nbar` (spans lines 1-2) with a single
        // `Y`. The range starts at (1,0) -- line 1's first byte
        // -- and ends at (2,3), the end of "bar". The result is
        // `hello\nY\nfoo`. new_end_byte=7 lands at line 1 byte 1
        // (cursor right after the 'Y', before the trailing \n);
        // line 0 is unchanged by byte_to_position's mapping.
        let mut b = Buffer::from_text("hello\nworld\nbar\nfoo");
        let range = Range::new(Position::new(1, 0), Position::new(2, 3));
        let applied = b.apply_edit(&Edit::replace(range, "Y")).expect("replace");
        assert_eq!(b.as_string(), "hello\nY\nfoo");
        let d = applied.delta;
        assert_eq!(d.start_byte, 6);
        assert_eq!(d.old_end_byte, 15); // "hello\n" + "world\nbar" = 6+9
        assert_eq!(d.new_end_byte, 7); // "hello\n" + "Y"
        assert_eq!(d.start_position, Position::new(1, 0));
        assert_eq!(d.old_end_position, Position::new(2, 3));
        assert_eq!(d.new_end_position, Position::new(1, 1));
    }

    #[test]
    fn delta_byte_invariants_hold_for_replace() {
        // The two key invariants tree-sitter relies on:
        //   new_end_byte - start_byte == inserted_text.len()
        //   old_end_byte - start_byte == replaced_text.len()
        // Catches any future field drift at the construction
        // site without naming specific values.
        let mut b = Buffer::from_text("aaa\nbbb\nccc");
        let range = Range::new(Position::new(0, 1), Position::new(1, 2));
        let applied = b.apply_edit(&Edit::replace(range, "XYZ")).expect("replace");
        let d = applied.delta;
        assert_eq!(
            (d.new_end_byte - d.start_byte) as usize,
            applied.inserted_text.len(),
        );
        assert_eq!(
            (d.old_end_byte - d.start_byte) as usize,
            applied.replaced_text.len(),
        );
    }

    #[test]
    fn delta_positions_match_inserted_and_original_ranges() {
        // start_position == original_range.start; old_end_position
        // == original_range.end; new_end_position ==
        // inserted_range.end. Pins the AppliedEdit's existing
        // range fields and the new delta to a consistent shape.
        let mut b = Buffer::from_text("line0\nline1\nline2");
        let range = Range::new(Position::new(0, 2), Position::new(1, 3));
        let applied = b.apply_edit(&Edit::replace(range, "AB")).expect("replace");
        assert_eq!(applied.delta.start_position, applied.original_range.start);
        assert_eq!(applied.delta.old_end_position, applied.original_range.end);
        assert_eq!(applied.delta.new_end_position, applied.inserted_range.end);
    }

    #[test]
    fn delta_for_inverse_edit_swaps_old_and_new() {
        // Apply an insert, then apply its inverse (delete what
        // was inserted). The inverse's delta has start_byte
        // unchanged but old_end and new_end swapped relative to
        // the original. Pins undo/redo correctness without
        // exercising the Document layer.
        let mut b = Buffer::from_text("abc");
        let forward = b
            .apply_edit(&Edit::insert(Position::new(0, 1), "XY"))
            .expect("forward");
        // After forward: "aXYbc". Inverse: delete the "XY" we
        // just inserted -- range [(0,1), (0,3)).
        let inverse = b
            .apply_edit(&Edit::delete(Range::new(
                Position::new(0, 1),
                Position::new(0, 3),
            )))
            .expect("inverse");
        // Forward: start=1, old_end=1, new_end=3 (insert 2 bytes).
        // Inverse: start=1, old_end=3, new_end=1 (delete 2 bytes).
        assert_eq!(forward.delta.start_byte, 1);
        assert_eq!(forward.delta.old_end_byte, 1);
        assert_eq!(forward.delta.new_end_byte, 3);
        assert_eq!(inverse.delta.start_byte, 1);
        assert_eq!(inverse.delta.old_end_byte, 3);
        assert_eq!(inverse.delta.new_end_byte, 1);
    }

    // ---- owner-write-caret.md §8: transform_position tests ----

    #[test]
    fn transform_pos_before_is_unchanged() {
        let edit = AppliedEdit {
            original_range: Range::new(Position::new(1, 0), Position::new(1, 5)),
            inserted_range: Range::new(Position::new(1, 0), Position::new(1, 3)),
            replaced_text: "hello".into(),
            inserted_text: "hi".into(),
            // delta is irrelevant for transform
            delta: EditDelta {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 0,
                start_position: Position::ZERO,
                old_end_position: Position::ZERO,
                new_end_position: Position::ZERO,
            },
        };
        assert_eq!(
            transform_position(Position::new(0, 10), &edit),
            Position::new(0, 10)
        );
    }

    #[test]
    fn transform_pos_at_or_after_end_shifts_by_delta() {
        // Insert at (1, 0) with delta +2 lines +0 byte
        let edit = AppliedEdit {
            original_range: Range::new(Position::new(1, 0), Position::new(1, 0)),
            inserted_range: Range::new(Position::new(1, 0), Position::new(3, 0)),
            replaced_text: String::new(),
            inserted_text: "a\nb\nc".into(),
            delta: EditDelta {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 0,
                start_position: Position::ZERO,
                old_end_position: Position::ZERO,
                new_end_position: Position::ZERO,
            },
        };
        // Caret at (5, 3) → shifted by +2 lines → (7, 3)
        assert_eq!(
            transform_position(Position::new(5, 3), &edit),
            Position::new(7, 3)
        );
    }

    #[test]
    fn transform_pos_at_or_after_end_shifts_byte_on_same_line() {
        let edit = AppliedEdit {
            original_range: Range::new(Position::new(0, 2), Position::new(0, 2)),
            inserted_range: Range::new(Position::new(0, 2), Position::new(0, 5)),
            replaced_text: String::new(),
            inserted_text: "abc".into(),
            delta: EditDelta {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 0,
                start_position: Position::ZERO,
                old_end_position: Position::ZERO,
                new_end_position: Position::ZERO,
            },
        };
        // Insert "abc" at byte 2. Caret at byte 4 → shifted to byte 7
        assert_eq!(
            transform_position(Position::new(0, 4), &edit),
            Position::new(0, 7)
        );
    }

    #[test]
    fn transform_pos_strictly_inside_clamps_to_end() {
        let edit = AppliedEdit {
            original_range: Range::new(Position::new(0, 1), Position::new(0, 5)),
            inserted_range: Range::new(Position::new(0, 1), Position::new(0, 2)),
            replaced_text: "ello".into(),
            inserted_text: "x".into(),
            delta: EditDelta {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 0,
                start_position: Position::ZERO,
                old_end_position: Position::ZERO,
                new_end_position: Position::ZERO,
            },
        };
        // Caret inside "ello" → clamped to end of "x" = (0, 2)
        assert_eq!(
            transform_position(Position::new(0, 3), &edit),
            Position::new(0, 2)
        );
    }

    #[test]
    fn transform_pos_at_start_of_non_empty_range_stays() {
        let edit = AppliedEdit {
            original_range: Range::new(Position::new(0, 1), Position::new(0, 5)),
            inserted_range: Range::new(Position::new(0, 1), Position::new(0, 2)),
            replaced_text: "ello".into(),
            inserted_text: "x".into(),
            delta: EditDelta {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 0,
                start_position: Position::ZERO,
                old_end_position: Position::ZERO,
                new_end_position: Position::ZERO,
            },
        };
        // Caret at start of "ello" → stays at start of "x" = (0, 1)
        assert_eq!(
            transform_position(Position::new(0, 1), &edit),
            Position::new(0, 1)
        );
    }

    #[test]
    fn transform_pos_insertion_at_cursor_rides_forward() {
        // Insert at the caret position (empty range, pos == original.start == original.end)
        let edit = AppliedEdit {
            original_range: Range::new(Position::new(0, 2), Position::new(0, 2)),
            inserted_range: Range::new(Position::new(0, 2), Position::new(0, 5)),
            replaced_text: String::new(),
            inserted_text: "XYZ".into(),
            delta: EditDelta {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 0,
                start_position: Position::ZERO,
                old_end_position: Position::ZERO,
                new_end_position: Position::ZERO,
            },
        };
        // Caret at (0, 2) — the insertion point — rides forward to (0, 5)
        assert_eq!(
            transform_position(Position::new(0, 2), &edit),
            Position::new(0, 5)
        );
    }

    #[test]
    fn transform_pos_deletion_spanning_caret_clamps_to_end() {
        let edit = AppliedEdit {
            original_range: Range::new(Position::new(0, 1), Position::new(0, 10)),
            inserted_range: Range::new(Position::new(0, 1), Position::new(0, 1)),
            replaced_text: "bcdefghij".into(),
            inserted_text: String::new(),
            delta: EditDelta {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 0,
                start_position: Position::ZERO,
                old_end_position: Position::ZERO,
                new_end_position: Position::ZERO,
            },
        };
        // Caret at (0, 5) inside deleted range → clamped to (0, 1)
        assert_eq!(
            transform_position(Position::new(0, 5), &edit),
            Position::new(0, 1)
        );
    }

    /// An offset past the end is an error, not a panic: callers convert
    /// offsets that another writer may have left behind. The end itself is a
    /// position.
    #[test]
    fn a_byte_past_the_end_is_an_error() {
        let buf = Buffer::from_text("ab\ncd");
        assert_eq!(buf.byte_to_position(5).unwrap(), Position::new(1, 2));
        let err = buf.byte_to_position(6).unwrap_err().to_string();
        assert!(err.contains('6') && err.contains('5'), "{err}");
        assert_eq!(
            Buffer::from_text("").byte_to_position(0).unwrap(),
            Position::ZERO
        );
        assert!(Buffer::from_text("").byte_to_position(1).is_err());
    }

    #[test]
    fn transform_pos_batch_applies_left_to_right() {
        let edit1 = AppliedEdit {
            original_range: Range::new(Position::new(0, 5), Position::new(0, 5)),
            inserted_range: Range::new(Position::new(0, 5), Position::new(0, 8)),
            replaced_text: String::new(),
            inserted_text: "abc".into(),
            delta: EditDelta {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 0,
                start_position: Position::ZERO,
                old_end_position: Position::ZERO,
                new_end_position: Position::ZERO,
            },
        };
        let edit2 = AppliedEdit {
            original_range: Range::new(Position::new(0, 0), Position::new(0, 0)),
            inserted_range: Range::new(Position::new(0, 0), Position::new(0, 2)),
            replaced_text: String::new(),
            inserted_text: "XY".into(),
            delta: EditDelta {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 0,
                start_position: Position::ZERO,
                old_end_position: Position::ZERO,
                new_end_position: Position::ZERO,
            },
        };
        // Caret at (0, 3) before batch.
        // After edit1 (insert "abc" at byte 5 → pos unaffected since pos < 5).
        // After edit2 (insert "XY" at byte 0 → pos shifts by +2 bytes).
        let pos = transform_position(Position::new(0, 3), &edit1);
        let pos = transform_position(pos, &edit2);
        assert_eq!(pos, Position::new(0, 5));
    }
}
