//! The `layout` guest→host seam, through a real guest.
//!
//! Instantiates the `layout-guest` fixture (a base `plugin`-world component)
//! against a host wired with a fixed [`lattice_mode::LayoutQuery`], calls
//! `activate`, and reads the guest's report back out of the `PluginTracer`.
//! What is under test is that a real component reaches the import, that both
//! linkers satisfy it, and that the snapshot crosses as the host holds it.
//!
//! Skips when the fixture wasn't built (no `wasm32-wasip2` target).

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;

use lattice_core::BufferId;
use lattice_core::ui::layout::{
    LayoutSnapshot, NodeSpec, PaneContent, PaneInfo, PaneSpec, SizedNode, TabSnapshot,
};
use lattice_core::ui::pane::{PaneId, PaneRect, SplitOrientation};
use lattice_plugin_host::{PluginHost, PluginTracer, PluginTracerHandle, TraceLevel};

fn guest_wasm() -> Option<&'static str> {
    let path = env!("LAYOUT_GUEST_WASM");
    (!path.is_empty()).then_some(path)
}

/// Answers with the one snapshot it was built with.
#[derive(Debug)]
struct Fixed(Arc<LayoutSnapshot>);

impl lattice_mode::LayoutQuery for Fixed {
    fn snapshot(&self) -> Option<Arc<LayoutSnapshot>> {
        Some(self.0.clone())
    }
}

/// Two tabs; the second, active, split in two with the right pane focused.
fn two_tabs() -> LayoutSnapshot {
    let leaf = |id| SizedNode {
        size: None,
        node: NodeSpec::Pane(PaneSpec::new(PaneContent::Existing(PaneId(id)))),
    };
    let info = |id: u32, path: &str, active| PaneInfo {
        id: PaneId(id),
        buffer: BufferId(id),
        name: None,
        path: Some(PathBuf::from(path)),
        major: Some("rust-mode".into()),
        active,
    };
    LayoutSnapshot {
        tabs: vec![
            TabSnapshot {
                id: lattice_core::ui::tab::TabId(1),
                shape: 0,
                label: None,
                root: NodeSpec::Pane(PaneSpec::new(PaneContent::Existing(PaneId(1)))),
                panes: vec![info(1, "/w/one.rs", true)],
            },
            TabSnapshot {
                id: lattice_core::ui::tab::TabId(2),
                shape: 5,
                label: Some("work".into()),
                root: NodeSpec::Split {
                    orientation: SplitOrientation::Vertical,
                    children: vec![leaf(2), leaf(3)],
                },
                panes: vec![info(2, "/w/left.rs", false), info(3, "/w/right.rs", true)],
            },
        ],
        active_tab: 1,
        area: PaneRect {
            x: 0,
            y: 0,
            width: 160,
            height: 48,
        },
    }
}

/// Run the guest against `query` (or none) and return its report.
async fn run_guest(query: Option<lattice_mode::LayoutQueryHandle>) -> String {
    let dirs = tempfile::tempdir().unwrap();
    let host = PluginHost::with_dirs(dirs.path().join("cache"), dirs.path().join("data")).unwrap();
    let tracer: PluginTracerHandle = Arc::new(PluginTracer::new(TraceLevel::Info, 100));
    host.set_tracer(tracer.clone());
    if let Some(query) = query {
        host.set_layout_query(query);
    }
    let component = host
        .compile(&std::fs::read(guest_wasm().unwrap()).unwrap())
        .unwrap();
    let mut plugin = host.instantiate(&component).await.unwrap();
    let id = plugin.id().0;
    plugin.activate().await.unwrap();
    tracer
        .snapshot_plugin(id)
        .into_iter()
        .filter_map(|r| r.detail.clone())
        .find_map(|line| line.strip_prefix("layout|").map(str::to_string))
        .expect("the guest reported")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_guest_reads_the_tabs_and_panes_across_the_boundary() {
    if guest_wasm().is_none() {
        eprintln!("SKIP: layout fixture guest not built");
        return;
    }
    let got = run_guest(Some(Arc::new(Fixed(Arc::new(two_tabs()))))).await;
    assert_eq!(
        got, "2|1|160x48|1|/w/right.rs",
        "two tabs, the second active, one split, the focused pane's file"
    );
}

/// Unwired, as in a harness with no editor, a snapshot is `none`, never an
/// empty layout the guest might act on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_editor_wired_a_snapshot_is_none() {
    if guest_wasm().is_none() {
        eprintln!("SKIP: layout fixture guest not built");
        return;
    }
    assert_eq!(run_guest(None).await, "none");
}
