//! The editor's tabs and panes, answered off the editor thread.
//!
//! The pane tree sits behind `&mut Editor`, and a plugin's call runs on the
//! plugin's own task. The host answers this from the render state it last
//! published, the snapshot every renderer reads, so a call never waits on
//! the editor and the answer is as of the last publish. That is current to
//! the last keystroke, which is what its users need: a `:layout <preset>`
//! command re-tiles the panes the user was looking at when they typed it.

use std::sync::Arc;

use lattice_core::ui::layout::LayoutSnapshot;

/// Reads the published layout snapshot.
pub trait LayoutQuery: Send + Sync + std::fmt::Debug {
    /// Every tab and what each pane shows; `None` before the first publish.
    fn snapshot(&self) -> Option<Arc<LayoutSnapshot>>;
}

/// The shared form [`LayoutQuery`] is registered and looked up under.
pub type LayoutQueryHandle = Arc<dyn LayoutQuery>;
