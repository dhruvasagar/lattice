//! `Event::LayoutChanged`: one per tab per dispatch when its panes change
//! shape or size or show other buffers, and once for a tab when it opens;
//! none when only the caret, the scroll, focus or zoom changes.
//! Design: `docs/dev/architecture/layout.md` §5.5.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_core::ui::layout::{
    ApplyTarget, LayoutSpec, NodeSpec, PaneContent, PaneSpec, SizedNode, TabSpec,
};
use lattice_core::ui::pane::SplitOrientation;
use lattice_host::editor::Editor;
use lattice_protocol::event::{Event, EventKind};
use lattice_runtime::{EventFilter, SubscriptionTarget};
use tokio::sync::mpsc::UnboundedReceiver;

fn editor() -> (Editor, UnboundedReceiver<Event>) {
    let text: String = (0..80).map(|i| format!("line {i}\n")).collect();
    let mut editor = Editor::boot(CoreDocument::from_text(&text));
    editor.viewport_height = 20;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    editor.event_bus.subscribe(
        EventFilter::kinds(vec![EventKind::LayoutChanged]),
        SubscriptionTarget::Channel(tx),
    );
    // Whatever boot did is not this test's business.
    editor.publish_render_state();
    (editor, rx)
}

fn press(editor: &mut Editor, keys: &str) {
    let chords = lattice_protocol::parse_chord_sequence(keys)
        .unwrap_or_else(|e| panic!("key sequence {keys:?} does not parse: {e:?}"));
    let mut partial = Vec::new();
    for chord in chords {
        let _ = editor.dispatch_chord(chord, &mut partial);
        // The editor actor's wrapper flushes after each keystroke; a bare
        // `dispatch_chord` leaves that flush to its caller.
        editor.publish_render_state();
    }
}

/// The tabs named by every `LayoutChanged` published since the last call.
fn changed(rx: &mut UnboundedReceiver<Event>) -> Vec<u32> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let Event::LayoutChanged { tab } = event {
            out.push(tab);
        }
    }
    out
}

fn this_tab(editor: &Editor) -> u32 {
    editor.tabs[editor.active_tab].id.0
}

#[test]
fn a_split_is_one_change() {
    let (mut e, mut rx) = editor();
    press(&mut e, "<C-w>v");
    assert_eq!(e.pane_tree.leaves().len(), 2);
    assert_eq!(changed(&mut rx), vec![this_tab(&e)]);
}

#[test]
fn a_resize_is_one_change() {
    let (mut e, mut rx) = editor();
    press(&mut e, "<C-w>v");
    changed(&mut rx);
    press(&mut e, "<C-w><gt>");
    assert_eq!(changed(&mut rx), vec![this_tab(&e)]);
}

#[test]
fn a_close_is_one_change() {
    let (mut e, mut rx) = editor();
    press(&mut e, "<C-w>v");
    changed(&mut rx);
    press(&mut e, "<C-w>c");
    assert_eq!(e.pane_tree.leaves().len(), 1);
    assert_eq!(changed(&mut rx), vec![this_tab(&e)]);
}

#[test]
fn applying_a_layout_is_one_change() {
    let (mut e, mut rx) = editor();
    let pane = |focus| {
        let mut spec = PaneSpec::new(PaneContent::Empty);
        spec.focus = focus;
        SizedNode {
            size: None,
            node: NodeSpec::Pane(spec),
        }
    };
    let spec = LayoutSpec {
        tabs: vec![TabSpec {
            label: None,
            root: NodeSpec::Split {
                orientation: SplitOrientation::Vertical,
                children: vec![pane(true), pane(false), pane(false)],
            },
        }],
    };
    e.apply_layout(&spec, ApplyTarget::CurrentTab).unwrap();
    assert_eq!(e.pane_tree.leaves().len(), 3);
    assert_eq!(
        changed(&mut rx),
        vec![this_tab(&e)],
        "three panes, one event"
    );
}

/// However many changes one dispatch makes, the tab is told once.
#[test]
fn changes_in_one_dispatch_are_one_event() {
    let (mut e, mut rx) = editor();
    e.pane_tree.split_active(SplitOrientation::Vertical);
    e.pane_tree.split_active(SplitOrientation::Horizontal);
    e.pane_tree.equalize_ratios();
    e.publish_render_state();
    assert_eq!(changed(&mut rx), vec![this_tab(&e)]);
}

/// A pane showing another buffer is a change: what each pane shows is what
/// an undone layout brings back, so its history must hear it. Opening a file
/// into the pane and switching to one already open both count.
#[test]
fn showing_another_buffer_is_a_change() {
    let (mut e, mut rx) = editor();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("other.rs");
    std::fs::write(&path, "fn other() {}\n").unwrap();
    let _ = e.do_edit(Some(path), false);
    e.publish_render_state();
    assert_eq!(changed(&mut rx), vec![this_tab(&e)], "an open");
    press(&mut e, ":bn<CR>");
    assert_eq!(changed(&mut rx), vec![this_tab(&e)], "a switch");
    press(&mut e, "j");
    assert!(changed(&mut rx).is_empty(), "the caret is not");
}

#[test]
fn scrolling_moving_and_focus_are_no_change() {
    let (mut e, mut rx) = editor();
    press(&mut e, "<C-w>v");
    changed(&mut rx);
    press(&mut e, "<C-e>");
    press(&mut e, "jjw");
    press(&mut e, "<C-w>w");
    press(&mut e, "<C-w>z");
    assert!(e.pane_tree.zoomed().is_some(), "zoomed");
    press(&mut e, "<C-w>z");
    assert!(e.pane_tree.zoomed().is_none(), "and back");
    assert!(changed(&mut rx).is_empty());
}

/// A change to a tab that is not the active one names that tab.
#[test]
fn a_change_in_another_tab_names_it() {
    let (mut e, mut rx) = editor();
    let first = this_tab(&e);
    press(&mut e, ":tabnew<CR>");
    assert_eq!(e.tabs.len(), 2);
    assert_eq!(
        changed(&mut rx),
        vec![this_tab(&e)],
        "a new tab is told, so its history starts from its first arrangement"
    );
    e.tabs[0].panes.split_active(SplitOrientation::Vertical);
    e.publish_render_state();
    assert_eq!(changed(&mut rx), vec![first]);
}

/// A handler that reads `layout.snapshot` on hearing the event sees the
/// change it announces: the snapshot is published before the event. A
/// plugin's sink runs inside the publish, so this reads at the exact moment
/// a handler on another task could first look.
#[test]
fn the_snapshot_already_has_the_change_it_announces() {
    let (mut e, _rx) = editor();
    let query = e
        .services
        .get::<lattice_mode::LayoutQueryHandle>()
        .expect("LayoutQueryHandle must be registered")
        .clone();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = seen.clone();
    e.event_bus.subscribe(
        EventFilter::kinds(vec![EventKind::LayoutChanged]),
        SubscriptionTarget::Plugin {
            plugin: 1,
            handler: 1,
            sink: std::sync::Arc::new(move |_event, _ack| {
                let panes = query
                    .snapshot()
                    .map_or(0, |s| s.tabs[s.active_tab].panes.len());
                record.lock().unwrap().push(panes);
                true
            }),
        },
    );
    press(&mut e, "<C-w>v");
    press(&mut e, "<C-w>s");
    assert_eq!(*seen.lock().unwrap(), vec![2, 3]);
}
