//! Host-side [`lattice_mode::LayoutQuery`]: the tabs and panes as the last
//! publish left them, for a plugin's `layout.snapshot`.
//!
//! Read from the published [`RenderState`]'s `layout`, which the publish
//! rebuilds only when something a snapshot reads has changed, so a call is
//! one `ArcSwap::load` and an `Arc` clone.

use std::sync::Arc;

use arc_swap::ArcSwap;
use lattice_core::ui::layout::LayoutSnapshot;

use crate::render_state::RenderState;

#[derive(Debug)]
pub(crate) struct HostLayoutQuery {
    render_state: Arc<ArcSwap<RenderState>>,
}

impl HostLayoutQuery {
    pub(crate) fn new(render_state: Arc<ArcSwap<RenderState>>) -> Self {
        Self { render_state }
    }
}

impl lattice_mode::LayoutQuery for HostLayoutQuery {
    fn snapshot(&self) -> Option<Arc<LayoutSnapshot>> {
        self.render_state.load().layout.clone()
    }
}
