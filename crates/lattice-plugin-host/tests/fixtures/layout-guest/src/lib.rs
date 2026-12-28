//! Layout fixture guest.
//!
//! A minimal `wasm32-wasip2` component implementing the base `plugin`
//! lifecycle world. From `activate` it reads the editor's tabs and panes
//! through `layout.snapshot` and reports what it saw through `logging.log`,
//! which the host test reads back out of the `PluginTracer`. The point is to
//! prove a real component reaches the import and reads the snapshot the host
//! published, which a host-side test of the conversion cannot.

#![allow(clippy::all)]

wit_bindgen::generate!({
    world: "plugin",
    path: "../../../../lattice-wit/wit",
});

use lattice::plugin_host::layout;
use lattice::plugin_host::logging::{self, Level};
use lattice::plugin_host::types::LayoutNodeKind;

// @example layout.snapshot: Find the file in the focused pane, and count the active tab's splits
/// `tabs|active|WxH|splits|focused-path`, or `none` before the first publish.
fn describe() -> String {
    let Some(snapshot) = layout::snapshot() else {
        return "none".to_string();
    };
    let Some(tab) = snapshot.tabs.get(snapshot.active_tab as usize) else {
        return "no-active-tab".to_string();
    };
    // Each tab's tree crosses as a flat node list, root first.
    let splits = tab
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, LayoutNodeKind::Split(_)))
        .count();
    let focused = tab
        .panes
        .iter()
        .find(|pane| pane.active)
        .and_then(|pane| pane.path.clone())
        .unwrap_or_default();
    format!(
        "{}|{}|{}x{}|{}|{}",
        snapshot.tabs.len(),
        snapshot.active_tab,
        snapshot.width,
        snapshot.height,
        splits,
        focused
    )
}
// @end-example

struct Component;

impl Guest for Component {
    fn activate() {
        logging::log(Level::Info, "layout", &format!("layout|{}", describe()));
    }

    fn deactivate() {}
}

export!(Component);
