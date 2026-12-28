//! `Editor::apply_layout` and `Editor::layout_snapshot`: a layout spec
//! becomes the window in one publish, closes nothing, degrades one pane at
//! a time, and a snapshot of the window applies back to the same window.
//!
//! See `docs/dev/architecture/layout.md` §5.1, §5.4 and §14.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};

use lattice_core::Document as CoreDocument;
use lattice_core::ui::layout::{
    ApplyTarget, BufferRef, LayoutSpec, NodeSpec, PaneContent, PaneSpec, SizedNode, TabSpec,
};
use lattice_core::ui::pane::SplitOrientation;
use lattice_host::editor::Editor;
use lattice_protocol::position::Position;

fn editor() -> Editor {
    Editor::boot(CoreDocument::from_text(""))
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn pane(content: PaneContent) -> NodeSpec {
    NodeSpec::Pane(PaneSpec::new(content))
}

fn focused(content: PaneContent) -> NodeSpec {
    let mut spec = PaneSpec::new(content);
    spec.focus = true;
    NodeSpec::Pane(spec)
}

fn split(orientation: SplitOrientation, nodes: Vec<NodeSpec>) -> NodeSpec {
    NodeSpec::Split {
        orientation,
        children: nodes
            .into_iter()
            .map(|node| SizedNode { size: None, node })
            .collect(),
    }
}

fn one_tab(root: NodeSpec) -> LayoutSpec {
    LayoutSpec {
        tabs: vec![TabSpec { label: None, root }],
    }
}

fn published(e: &Editor) -> u64 {
    e.publish_cache.lock().unwrap().published
}

/// The file each pane of the current tab shows, in pane order.
fn pane_paths(e: &Editor) -> Vec<Option<PathBuf>> {
    e.layout_snapshot().tabs[e.active_tab]
        .panes
        .iter()
        .map(|p| p.path.clone())
        .collect()
}

#[test]
fn three_files_open_as_columns_in_one_publish() {
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<PathBuf> = ["a.rs", "b.rs", "c.rs"]
        .iter()
        .map(|n| write(dir.path(), n, "fn f() {}\n"))
        .collect();
    let mut e = editor();
    let before = published(&e);

    let spec = one_tab(split(
        SplitOrientation::Vertical,
        files
            .iter()
            .map(|f| pane(PaneContent::File(f.clone())))
            .collect(),
    ));
    let report = e.apply_layout(&spec, ApplyTarget::CurrentTab).unwrap();

    assert!(report.problems.is_empty(), "{report:?}");
    assert_eq!(
        published(&e) - before,
        1,
        "every split, file and focus change lands in one frame"
    );
    assert_eq!(
        pane_paths(&e),
        files.iter().cloned().map(Some).collect::<Vec<_>>()
    );
    assert_eq!(
        e.pane_tree.active_index(),
        0,
        "focus defaults to the first pane"
    );
    assert_eq!(
        e.document.path().as_deref(),
        Some(files[0].as_path()),
        "the focused pane's file is the live document"
    );
}

#[test]
fn focus_ends_on_the_marked_pane() {
    let dir = tempfile::tempdir().unwrap();
    let a = write(dir.path(), "a.txt", "a\n");
    let b = write(dir.path(), "b.txt", "b\n");
    let mut e = editor();
    let spec = one_tab(split(
        SplitOrientation::Horizontal,
        vec![
            pane(PaneContent::File(a)),
            focused(PaneContent::File(b.clone())),
        ],
    ));
    e.apply_layout(&spec, ApplyTarget::CurrentTab).unwrap();
    assert_eq!(e.pane_tree.active_index(), 1);
    assert_eq!(e.document.path().as_deref(), Some(b.as_path()));
    assert_eq!(e.document.snapshot().text(), "b\n");
}

/// A buffer that loses its pane stays open, listed and still modified:
/// applying a layout never costs the user work.
#[test]
fn a_dirty_buffer_that_loses_its_pane_stays_open_and_dirty() {
    let dir = tempfile::tempdir().unwrap();
    let old = write(dir.path(), "old.txt", "old\n");
    let new = write(dir.path(), "new.txt", "new\n");
    let mut e = editor();
    e.do_edit(Some(old.clone()), false);
    let old_id = e.active_pane_buffer_id();
    let _ = e.dispatch(lattice_host::action::Action::Insert("x".to_string()));
    assert!(e.document.dirty(), "setup: the buffer has an unsaved edit");

    e.apply_layout(
        &one_tab(pane(PaneContent::File(new))),
        ApplyTarget::CurrentTab,
    )
    .unwrap();

    assert_ne!(
        e.active_pane_buffer_id(),
        old_id,
        "the pane shows the new file"
    );
    assert_eq!(
        e.find_document_by_path(&old),
        Some(old_id),
        "the displaced buffer is still open"
    );
    let handle = e.buffers.document_handle(old_id).unwrap();
    assert!(handle.snapshot().dirty, "and still holds its unsaved edit");
    assert!(
        e.buffers.flags_of(old_id).is_some_and(|f| f.listed),
        "and is still listed"
    );
}

/// Each pane that cannot be had falls back to an empty buffer and is
/// reported; the panes that can still come up.
#[test]
fn a_pane_that_cannot_be_filled_degrades_alone() {
    let dir = tempfile::tempdir().unwrap();
    let good = write(dir.path(), "good.txt", "good\n");
    let mut e = editor();
    let spec = one_tab(split(
        SplitOrientation::Vertical,
        vec![
            pane(PaneContent::Buffer(BufferRef::Name("*no-such*".into()))),
            pane(PaneContent::File(good.clone())),
            pane(PaneContent::Buffer(BufferRef::Id(
                lattice_core::BufferId::next(),
            ))),
        ],
    ));
    let report = e.apply_layout(&spec, ApplyTarget::CurrentTab).unwrap();

    let failed: Vec<usize> = report.problems.iter().map(|p| p.pane).collect();
    assert_eq!(failed, vec![0, 2], "{report:?}");
    assert!(
        report.problems[0].reason.contains("*no-such*"),
        "{report:?}"
    );
    let snapshot = e.layout_snapshot();
    let panes = &snapshot.tabs[0].panes;
    assert_eq!(panes.len(), 3, "every pane of the layout is there");
    assert_eq!(panes[1].path.as_deref(), Some(good.as_path()));
    for i in [0, 2] {
        assert_eq!(panes[i].path, None, "pane {i} shows an empty buffer");
        assert_ne!(panes[i].buffer, panes[1].buffer);
    }
    assert_ne!(
        panes[0].buffer, panes[2].buffer,
        "each empty pane has a buffer of its own, as :new gives"
    );
}

/// A file that does not exist yet opens as a new file, as `:e` opens it:
/// that is not a failure.
#[test]
fn a_new_file_opens_as_e_would() {
    let dir = tempfile::tempdir().unwrap();
    let fresh = dir.path().join("fresh.txt");
    let mut e = editor();
    let report = e
        .apply_layout(
            &one_tab(pane(PaneContent::File(fresh.clone()))),
            ApplyTarget::CurrentTab,
        )
        .unwrap();
    assert!(report.problems.is_empty(), "{report:?}");
    assert_eq!(pane_paths(&e), vec![Some(fresh)]);
}

/// A command pane starts on an empty buffer and comes back in the report
/// with its pane, for the caller to run once the layout is on screen; the
/// apply itself runs nothing.
#[test]
fn a_command_pane_starts_empty_and_is_handed_back() {
    let dir = tempfile::tempdir().unwrap();
    let a = write(dir.path(), "a.txt", "a\n");
    let mut e = editor();
    let spec = one_tab(split(
        SplitOrientation::Vertical,
        vec![
            pane(PaneContent::File(a.clone())),
            pane(PaneContent::Command("terminal".into())),
        ],
    ));
    let report = e.apply_layout(&spec, ApplyTarget::CurrentTab).unwrap();
    assert!(report.problems.is_empty(), "{report:?}");
    assert_eq!(pane_paths(&e), vec![Some(a), None]);
    let command_pane = e.pane_tree.leaves()[1].id;
    assert_eq!(report.commands.len(), 1, "{report:?}");
    assert_eq!(report.commands[0].pane, command_pane);
    assert_eq!(report.commands[0].line, "terminal");
}

/// A snapshot of the window, applied back with its panes moved from
/// columns to rows, keeps every pane: its id, its cursor, its buffer and its
/// pane-buffer history.
#[test]
fn existing_panes_keep_their_cursor_buffer_and_history() {
    let dir = tempfile::tempdir().unwrap();
    let a = write(dir.path(), "a.txt", "one\ntwo\nthree\n");
    let b = write(dir.path(), "b.txt", "b\n");
    let mut e = editor();
    e.do_edit(Some(a.clone()), false);
    e.cursor = Position { line: 2, byte: 1 };
    e.do_split_pane(SplitOrientation::Vertical);
    e.do_edit(Some(b), false);
    let before = e.layout_snapshot();
    let ids: Vec<_> = before.tabs[0].panes.iter().map(|p| p.id).collect();
    let buffers: Vec<_> = before.tabs[0].panes.iter().map(|p| p.buffer).collect();
    let a_id = before.tabs[0]
        .panes
        .iter()
        .find(|p| p.path.as_deref() == Some(a.as_path()))
        .unwrap()
        .id;
    let histories = ids
        .iter()
        .filter(|id| e.pane_buffer_history.contains_key(id))
        .count();

    let spec = one_tab(split(
        SplitOrientation::Horizontal,
        ids.iter()
            .map(|id| pane(PaneContent::Existing(*id)))
            .collect(),
    ));
    let report = e.apply_layout(&spec, ApplyTarget::CurrentTab).unwrap();

    assert!(report.problems.is_empty(), "{report:?}");
    let after = e.layout_snapshot();
    let NodeSpec::Split { orientation, .. } = &after.tabs[0].root else {
        panic!("expected a split");
    };
    assert_eq!(*orientation, SplitOrientation::Horizontal, "now rows");
    assert_eq!(
        after.tabs[0].panes.iter().map(|p| p.id).collect::<Vec<_>>(),
        ids
    );
    assert_eq!(
        after.tabs[0]
            .panes
            .iter()
            .map(|p| p.buffer)
            .collect::<Vec<_>>(),
        buffers
    );
    let a_pane = e
        .pane_tree
        .leaves()
        .iter()
        .find(|p| p.id == a_id)
        .copied()
        .unwrap();
    assert_eq!(
        a_pane.cursor,
        Position { line: 2, byte: 1 },
        "the first file's pane keeps its cursor"
    );
    assert_eq!(
        ids.iter()
            .filter(|id| e.pane_buffer_history.contains_key(id))
            .count(),
        histories,
        "pane-buffer history survives with its panes"
    );
}

#[test]
fn new_tabs_open_after_the_current_one_with_their_labels() {
    let dir = tempfile::tempdir().unwrap();
    let a = write(dir.path(), "a.txt", "a\n");
    let b = write(dir.path(), "b.txt", "b\n");
    let mut e = editor();
    let spec = LayoutSpec {
        tabs: vec![
            TabSpec {
                label: Some("code".into()),
                root: pane(PaneContent::File(a.clone())),
            },
            TabSpec {
                label: Some("notes".into()),
                root: pane(PaneContent::File(b.clone())),
            },
        ],
    };
    e.apply_layout(&spec, ApplyTarget::NewTab).unwrap();

    let snapshot = e.layout_snapshot();
    let labels: Vec<_> = snapshot.tabs.iter().map(|t| t.label.clone()).collect();
    assert_eq!(
        labels,
        vec![None, Some("code".into()), Some("notes".into())]
    );
    assert_eq!(e.active_tab, 1, "the layout's first tab is focused");
    assert_eq!(e.document.path().as_deref(), Some(a.as_path()));
    assert_eq!(snapshot.tabs[2].panes[0].path.as_deref(), Some(b.as_path()));
}

#[test]
fn applying_clears_zoom() {
    let mut e = editor();
    e.do_split_pane(SplitOrientation::Vertical);
    e.do_toggle_zoom_pane();
    assert!(e.pane_tree.is_zoomed());
    e.apply_layout(
        &one_tab(split(
            SplitOrientation::Vertical,
            vec![pane(PaneContent::Empty), pane(PaneContent::Empty)],
        )),
        ApplyTarget::CurrentTab,
    )
    .unwrap();
    assert!(!e.pane_tree.is_zoomed());
}

/// An invalid spec changes nothing at all.
#[test]
fn an_invalid_spec_is_refused_before_anything_changes() {
    let mut e = editor();
    e.do_split_pane(SplitOrientation::Vertical);
    let before = e.layout_snapshot();
    let published_before = published(&e);
    let two_focused = one_tab(split(
        SplitOrientation::Vertical,
        vec![focused(PaneContent::Empty), focused(PaneContent::Empty)],
    ));
    assert!(
        e.apply_layout(&two_focused, ApplyTarget::CurrentTab)
            .is_err()
    );
    assert_eq!(e.layout_snapshot(), before);
    assert_eq!(published(&e), published_before, "nothing was published");
}

/// A pane id that is not in the current tab degrades to an empty pane.
#[test]
fn an_unknown_pane_id_degrades_to_an_empty_pane() {
    let mut e = editor();
    let foreign = editor().pane_tree.active().id;
    let report = e
        .apply_layout(
            &one_tab(pane(PaneContent::Existing(foreign))),
            ApplyTarget::CurrentTab,
        )
        .unwrap();
    assert_eq!(report.problems.len(), 1, "{report:?}");
    assert_eq!(report.problems[0].pane, 0);
}
