//! Diff signs reach the screen when they are ready, not at the next key.
//!
//! Each test does what the editor actor does with no key pressed: wait to
//! be woken, tick, publish, and paint only if the publish says something
//! changed. Nothing here ticks on a timer, which would stand in for the
//! missing wake.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use lattice_core::BufferId;
use lattice_core::Document as CoreDocument;
use lattice_host::diff::overlay::DiffSignKind;
use lattice_host::editor::Editor;

fn git(repo: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// `buffer`'s published signs.
fn painted_kinds(editor: &Editor, buffer: BufferId) -> Vec<(u32, DiffSignKind)> {
    let state = editor.render_state.load();
    state
        .diff
        .sign_maps
        .get(&buffer)
        .map(|m| m.entries().to_vec())
        .unwrap_or_default()
}

/// The lines `buffer`'s published signs mark.
fn painted_signs(editor: &Editor, buffer: BufferId) -> Vec<u32> {
    painted_kinds(editor, buffer)
        .into_iter()
        .map(|(line, _)| line)
        .collect()
}

/// Wait, pressing nothing, for a paint whose signs are `want`.
async fn paints_kinds(editor: &mut Editor, buffer: BufferId, want: &[(u32, DiffSignKind)]) {
    let landed = editor.async_landed.clone();
    let painted = async {
        loop {
            landed.notified().await;
            editor.run_tick_pending();
            let repaint = editor.publish_render_state();
            if painted_kinds(editor, buffer) == want {
                assert!(repaint, "the signs were published but never painted");
                return;
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(10), painted)
        .await
        .is_err()
    {
        panic!(
            "signs {want:?} never came; the screen shows {:?}",
            painted_kinds(editor, buffer)
        );
    }
}

/// Wait, pressing nothing, for a paint that shows signs on `want`.
async fn paints(editor: &mut Editor, buffer: BufferId, want: &[u32]) {
    let landed = editor.async_landed.clone();
    let painted = async {
        loop {
            landed.notified().await;
            editor.run_tick_pending();
            let repaint = editor.publish_render_state();
            if painted_signs(editor, buffer) == want {
                assert!(repaint, "the signs were published but never painted");
                return;
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(10), painted)
        .await
        .is_err()
    {
        panic!(
            "signs on {want:?} never came; the screen shows {:?}",
            painted_signs(editor, buffer)
        );
    }
}

/// An editor on a tracked file whose third line differs from HEAD, with
/// its sign on screen.
async fn editing_a_tracked_file() -> (tempfile::TempDir, PathBuf, Editor, BufferId) {
    let dir = tempfile::TempDir::new().unwrap();
    let repo = std::fs::canonicalize(dir.path()).unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["config", "commit.gpgsign", "false"],
        &["config", "core.autocrlf", "false"],
    ] {
        git(&repo, args);
    }
    let file = repo.join("notes.txt");
    std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
    git(&repo, &["add", "-f", "notes.txt"]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    std::fs::write(&file, "one\ntwo\nEDITED\n").unwrap();
    std::fs::write(repo.join("other.txt"), "one\n2\nthree\n").unwrap();

    let mut editor = Editor::boot(CoreDocument::open(&file).unwrap());
    let buffer = editor.document_buffer_id;
    editor.publish_document_opened_for_active();
    editor.publish_render_state();
    paints(&mut editor, buffer, &[2]).await;
    (dir, repo, editor, buffer)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gutter_comes_back_when_a_diff_ends() {
    let (_dir, repo, mut editor, buffer) = editing_a_tracked_file().await;
    editor.do_diffsplit(repo.join("other.txt"), None);
    paints(&mut editor, buffer, &[1, 2]).await;

    editor.do_diff_close(false);
    editor.publish_render_state();
    assert_eq!(painted_signs(&editor, buffer), Vec::<u32>::new());
    paints(&mut editor, buffer, &[2]).await;
}

/// The signs alone ask for the paint. The result is published by hand, so
/// no edit or tick moves anything else, and it changes one line as the
/// last one did, so the modeline's counts stay put.
#[tokio::test(flavor = "multi_thread")]
async fn a_moved_sign_paints_when_nothing_else_changed() {
    let (_dir, _repo, mut editor, buffer) = editing_a_tracked_file().await;
    editor.publish_render_state();
    assert!(!editor.publish_render_state(), "precondition: settled");

    let session = editor.diff_subsystem.lookup(buffer).unwrap();
    let published = session.recompute_blocking(&[
        ropey::Rope::from_str("one\ntwo\nthree\n"),
        ropey::Rope::from_str("ONE\ntwo\nthree\n"),
    ]);
    assert!(published.is_some(), "precondition: a new result");

    assert!(
        editor.publish_render_state(),
        "the moved sign never painted"
    );
    assert_eq!(painted_signs(&editor, buffer), vec![0]);
}

/// The whole path, from an edit to its sign on the new line.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_moves_lines_moves_its_sign() {
    let (_dir, _repo, mut editor, buffer) = editing_a_tracked_file().await;
    let mut out = lattice_host::dispatch::DispatchOutcome::default();
    editor.execute_ex_line("3s/EDITED/three/", &mut out);
    editor.execute_ex_line("1s/one/ONE/", &mut out);
    assert_eq!(editor.document.text(), "ONE\ntwo\nthree\n", "precondition");
    editor.publish_render_state();
    paints(&mut editor, buffer, &[0]).await;
}

/// The other half of the paint gate: a publish that moves nothing must not
/// ask for a paint, or the paint's own publish would ask for the next.
#[tokio::test(flavor = "multi_thread")]
async fn signs_that_did_not_change_do_not_paint_again() {
    let (_dir, _repo, mut editor, buffer) = editing_a_tracked_file().await;
    editor.publish_render_state();
    for _ in 0..3 {
        assert!(!editor.publish_render_state());
    }
    assert_eq!(painted_signs(&editor, buffer), vec![2]);
}

/// Deleting lines from a tracked file marks where they were: on the line
/// before them, or on the first line once the top is gone. The lines
/// themselves are not there to carry a sign.
#[tokio::test(flavor = "multi_thread")]
async fn deleted_lines_are_marked_beside_the_gap() {
    let (_dir, _repo, mut editor, buffer) = editing_a_tracked_file().await;
    let mut out = lattice_host::dispatch::DispatchOutcome::default();
    editor.execute_ex_line("3s/EDITED/three/", &mut out);
    editor.execute_ex_line("2d", &mut out);
    assert_eq!(editor.document.text(), "one\nthree\n", "precondition");
    editor.publish_render_state();
    paints_kinds(&mut editor, buffer, &[(0, DiffSignKind::RemovedBelow)]).await;

    editor.execute_ex_line("1d", &mut out);
    assert_eq!(editor.document.text(), "three\n", "precondition");
    editor.publish_render_state();
    paints_kinds(&mut editor, buffer, &[(0, DiffSignKind::RemovedAbove)]).await;
}
