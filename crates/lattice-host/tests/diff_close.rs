//! `:diff-close` ends a diff and leaves its main file for editing: which
//! file that is, what closes with it, and what refuses.
//!
//! `dq` through each renderer's key path is a peer scenario
//! (`dq_ends_a_conflict_and_keeps_the_working_file`).

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;

use lattice_core::BufferId;
use lattice_core::Document as CoreDocument;
use lattice_core::ui::pane::SplitOrientation;
use lattice_host::editor::Editor;
use lattice_protocol::edit::Edit;
use lattice_protocol::position::Position;

struct Fixture {
    _dir: tempfile::TempDir,
    a: PathBuf,
    b: PathBuf,
    c: PathBuf,
    editor: Editor,
}

/// An editor showing `a`, in a folder with `b` and `c` beside it.
fn fixture() -> Fixture {
    let dir = tempfile::TempDir::new().unwrap();
    let file = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let a = file("a.txt", "one\ntwo\n");
    let b = file("b.txt", "one\n2\n");
    let c = file("c.txt", "1\ntwo\n");
    let editor = Editor::boot(CoreDocument::open(&a).unwrap());
    Fixture {
        _dir: dir,
        a,
        b,
        c,
        editor,
    }
}

fn ex(editor: &mut Editor, line: &str) {
    let mut out = lattice_host::dispatch::DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
}

/// A read-only view with no file, opened in the active pane, the way
/// magit opens git's copy of a file.
fn generated(editor: &mut Editor, name: &str, text: &str) -> BufferId {
    editor.open_synthetic_buffer_seeded(
        name,
        "fundamental-mode",
        Some(text),
        None,
        Some("read-only-mode"),
    );
    editor.buffers.by_name(name).unwrap()
}

fn shown(editor: &Editor) -> Vec<BufferId> {
    editor
        .pane_tree
        .leaves()
        .iter()
        .map(|l| l.buffer_id)
        .collect()
}

fn message(editor: &Editor) -> String {
    format!("{:?}", editor.last_message)
}

/// Type into `buffer` through its handle, as `dp` does past read-only.
async fn change(editor: &Editor, buffer: BufferId) {
    let handle = editor.buffers.document_handle(buffer).unwrap();
    handle
        .apply_edit_batch(vec![Edit::insert(Position::ZERO, "changed ")])
        .await
        .unwrap();
}

/// `:diffsplit` is keyed by the file it opens and focuses it, but it was
/// run from the other one, which is the one to go back to. The opened file
/// loses its pane and nothing else: its unsaved edit is still there.
#[tokio::test(flavor = "multi_thread")]
async fn a_diffsplit_keeps_the_file_it_was_run_from() {
    let mut f = fixture();
    let a = f.editor.document_buffer_id;
    f.editor.do_diffsplit(f.b.clone(), None);
    let b = f.editor.document_buffer_id;
    assert_ne!(a, b, "precondition: the diff focuses the opened file");
    change(&f.editor, b).await;

    ex(&mut f.editor, "diff-close");

    assert_eq!(shown(&f.editor), vec![a], "{}", message(&f.editor));
    assert_eq!(f.editor.document_buffer_id, a);
    assert_eq!(f.editor.document.path().as_deref(), Some(f.a.as_path()));
    assert!(f.editor.buffers.document_dirty(b), "b keeps its edit");
    assert!(f.editor.diff_subsystem.lookup_session_for(b).is_none());
    assert!(f.editor.pane_groups.is_empty());
}

/// A three-way `:diffsplit <base> <remote>` merges into the local side,
/// the file it was run from.
#[tokio::test(flavor = "multi_thread")]
async fn a_three_way_diffsplit_keeps_the_local_side() {
    let mut f = fixture();
    let local = f.editor.document_buffer_id;
    f.editor.do_diffsplit(f.b.clone(), Some(f.c.clone()));
    assert_eq!(f.editor.pane_tree.len(), 3, "precondition: three panes");

    ex(&mut f.editor, "diff-close");

    assert_eq!(shown(&f.editor), vec![local], "{}", message(&f.editor));
}

/// magit's `dv` runs `:diffsplit` from git's copy, which is never the file
/// to keep.
#[tokio::test(flavor = "multi_thread")]
async fn a_diff_run_from_a_generated_copy_keeps_the_real_file() {
    let mut f = fixture();
    let copy = generated(&mut f.editor, "*git-copy*", "one\n2\n");
    f.editor.do_diffsplit(f.b.clone(), None);
    let b = f.editor.document_buffer_id;

    ex(&mut f.editor, "diff-close");

    assert_eq!(shown(&f.editor), vec![b], "{}", message(&f.editor));
    assert!(!f.editor.buffers.contains(copy), "the copy is deleted");
}

/// Only the diff's panes close, and the pane that stays keeps its cursor.
#[tokio::test(flavor = "multi_thread")]
async fn panes_outside_the_diff_stay() {
    let mut f = fixture();
    let a = f.editor.document_buffer_id;
    let bystander_pane = f.editor.pane_tree.active().id;
    let pane = f
        .editor
        .pane_tree
        .split_active(SplitOrientation::Horizontal);
    f.editor.activate_pane(pane);
    f.editor.do_edit(Some(f.c.clone()), false);
    let c = f.editor.document_buffer_id;
    f.editor.cursor = Position::new(1, 1);
    f.editor.do_diffsplit(f.b.clone(), None);
    assert_eq!(f.editor.pane_tree.len(), 3, "precondition: three panes");

    ex(&mut f.editor, "diff-close");

    assert_eq!(f.editor.pane_tree.len(), 2, "{}", message(&f.editor));
    let bystander = f.editor.pane_tree.index_of(bystander_pane).unwrap();
    assert_eq!(f.editor.pane_tree.leaves()[bystander].buffer_id, a);
    assert_eq!(f.editor.pane_tree.active().buffer_id, c, "main has focus");
    assert_eq!(f.editor.document_buffer_id, c);
    assert_eq!(f.editor.cursor, Position::new(1, 1), "cursor unmoved");
}

/// A changed copy is the user's change (`dp` writes past read-only), and
/// deleting the copy would lose it. Nothing moves until `!` says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_copy_refuses_until_forced() {
    let mut f = fixture();
    let copy = generated(&mut f.editor, "*git-copy*", "one\n2\n");
    f.editor.do_diffsplit(f.b.clone(), None);
    let b = f.editor.document_buffer_id;
    change(&f.editor, copy).await;

    ex(&mut f.editor, "diff-close");
    assert_eq!(f.editor.pane_tree.len(), 2, "the layout is untouched");
    assert!(f.editor.diff_subsystem.lookup_session_for(b).is_some());
    assert!(
        message(&f.editor).contains("*git-copy* has changes"),
        "{}",
        message(&f.editor)
    );

    ex(&mut f.editor, "diff-close!");
    assert_eq!(shown(&f.editor), vec![b], "{}", message(&f.editor));
    assert!(!f.editor.buffers.contains(copy));
}

/// A copy some pane outside the diff shows is in use, so it stays, and so
/// its changes are no reason to refuse.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_on_screen_elsewhere_is_kept() {
    let mut f = fixture();
    let copy = generated(&mut f.editor, "*git-copy*", "one\n2\n");
    let pane = f
        .editor
        .pane_tree
        .split_active(SplitOrientation::Horizontal);
    f.editor.activate_pane(pane);
    f.editor.do_diffsplit(f.b.clone(), None);
    let b = f.editor.document_buffer_id;
    change(&f.editor, copy).await;

    ex(&mut f.editor, "diff-close");

    assert!(f.editor.buffers.contains(copy));
    let mut left = shown(&f.editor);
    left.sort();
    let mut want = vec![copy, b];
    want.sort();
    assert_eq!(left, want, "{}", message(&f.editor));
}

/// `:diffthis` keeps the file marked first. Its group is gone afterwards,
/// so the next `:diffthis` starts a new one. A side with no file that the
/// user can type in is theirs, and is kept.
#[tokio::test(flavor = "multi_thread")]
async fn a_diffthis_keeps_the_first_file_and_never_deletes_a_scratch() {
    let mut f = fixture();
    let a = f.editor.document_buffer_id;
    f.editor.do_diffthis();
    let pane = f.editor.pane_tree.split_active(SplitOrientation::Vertical);
    f.editor.activate_pane(pane);
    f.editor
        .open_synthetic_buffer("*my-scratch*", "fundamental-mode");
    let scratch = f.editor.buffers.by_name("*my-scratch*").unwrap();
    f.editor.do_diffthis();
    assert_eq!(f.editor.diffthis_members.len(), 2, "precondition: paired");

    ex(&mut f.editor, "diff-close");

    assert_eq!(shown(&f.editor), vec![a], "{}", message(&f.editor));
    assert!(f.editor.buffers.contains(scratch), "the scratch is kept");
    assert!(f.editor.diffthis_group.is_none());
    assert!(f.editor.diffthis_members.is_empty());
}

/// An inline `:diff` has one pane: closing it ends the diff and no more.
#[tokio::test(flavor = "multi_thread")]
async fn an_inline_diff_just_ends() {
    let mut f = fixture();
    let a = f.editor.document_buffer_id;
    f.editor.do_diff_open();
    assert!(f.editor.diff_subsystem.lookup_session_for(a).is_some());

    ex(&mut f.editor, "diff-close");

    assert_eq!(shown(&f.editor), vec![a], "{}", message(&f.editor));
    assert!(f.editor.diff_subsystem.lookup_session_for(a).is_none());
}

/// A review's producer is waiting for a verdict. Closing would answer it
/// with a rejection, so it asks for one by name, `!` or not.
#[tokio::test(flavor = "multi_thread")]
async fn a_review_asks_for_a_verdict() {
    let mut f = fixture();
    f.editor.do_diffsplit(f.b.clone(), None);
    let b = f.editor.document_buffer_id;
    let session = f.editor.diff_subsystem.lookup_session_for(b).unwrap();
    let (tx, mut verdict) = tokio::sync::oneshot::channel();
    session.bind_completion(tx);

    for line in ["diff-close", "diff-close!"] {
        ex(&mut f.editor, line);
        assert!(
            message(&f.editor).contains(":diff-accept or :diff-reject"),
            "{line}: {}",
            message(&f.editor)
        );
        assert_eq!(f.editor.pane_tree.len(), 2, "{line}");
        assert!(
            matches!(
                verdict.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ),
            "{line}: the producer is still waiting"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn outside_a_diff_it_says_so() {
    let mut f = fixture();
    ex(&mut f.editor, "diff-close");
    assert!(
        message(&f.editor).contains("No active diff session"),
        "{}",
        message(&f.editor)
    );
}
