//! A buffer with hunks always has its signs. Its text is coloured by them
//! only under `diff-highlight-mode`, which a diff turns on and a tracked
//! file does not have until the user asks.
//!
//! "Coloured" is two things drawn by different paths, the rows
//! (`DiffRenderState::line_tints`) and the changed words (each pane's
//! `extra_refine`), so every test here looks at both.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use lattice_core::BufferId;
use lattice_core::Document as CoreDocument;
use lattice_host::editor::Editor;

fn git(repo: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn ex(editor: &mut Editor, line: &str) {
    let mut out = lattice_host::dispatch::DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
    editor.publish_render_state();
}

/// What `:<mode>` does. The command's effect is applied by the renderers,
/// through this, so a bare editor has to call it. That the typed command
/// gets here is `a_tracked_files_text_is_plain_until_asked`, on each peer.
fn toggle(editor: &mut Editor, mode: &str) {
    let _ = editor.toggle_mode_by_name(mode);
}

fn has_mode(editor: &Editor, buffer: BufferId, mode: &str) -> bool {
    editor
        .active_modes
        .get(&buffer)
        .is_some_and(|m| m.minors().iter().any(|id| id.as_str() == mode))
}

/// What both renderers are given for a buffer, as lines.
#[derive(Debug, PartialEq)]
struct Shown {
    signs: Vec<u32>,
    rows: Vec<u32>,
    words: Vec<u32>,
}

fn shown(editor: &Editor, buffer: BufferId) -> Shown {
    let state = editor.render_state.load();
    let lines = |maps: &std::collections::HashMap<
        BufferId,
        std::sync::Arc<lattice_diff::overlay::DiffSignMap>,
    >| {
        maps.get(&buffer)
            .map(|m| m.entries().iter().map(|(line, _)| *line).collect())
            .unwrap_or_default()
    };
    let cells = state.cells.load();
    let pane = cells.panes.iter().find(|p| p.buffer_id == buffer);
    Shown {
        signs: lines(&state.diff.sign_maps),
        rows: lines(&state.diff.line_tints),
        words: pane
            .unwrap_or_else(|| panic!("no pane shows {buffer:?}"))
            .extra_refine
            .iter()
            .enumerate()
            .filter(|(_, spans)| !spans.is_empty())
            .map(|(line, _)| line as u32)
            .collect(),
    }
}

/// Signs on `line` and plain text.
fn plain(line: u32) -> Shown {
    Shown {
        signs: vec![line],
        rows: vec![],
        words: vec![],
    }
}

/// Signs on `line`, and the row and its changed words coloured.
fn highlighted(line: u32) -> Shown {
    Shown {
        signs: vec![line],
        rows: vec![line],
        words: vec![line],
    }
}

/// Run the editor as its actor does, only when woken, until `buffer`
/// shows `want`.
async fn until_shown(editor: &mut Editor, buffer: BufferId, want: &Shown) {
    let landed = editor.async_landed.clone();
    let settled = async {
        editor.publish_render_state();
        while shown(editor, buffer) != *want {
            landed.notified().await;
            editor.run_tick_pending();
            editor.publish_render_state();
        }
    };
    if tokio::time::timeout(Duration::from_secs(10), settled)
        .await
        .is_err()
    {
        panic!("want {want:?}, shows {:?}", shown(editor, buffer));
    }
}

/// An editor on a tracked file with one word of its second line changed
/// since HEAD, its sign on screen.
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
    std::fs::write(&file, "top\nalpha beta delta\nend\n").unwrap();
    git(&repo, &["add", "-f", "notes.txt"]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    std::fs::write(&file, "top\nalpha gamma delta\nend\n").unwrap();

    let mut editor = Editor::boot(CoreDocument::open(&file).unwrap());
    let buffer = editor.document_buffer_id;
    editor.publish_document_opened_for_active();
    until_shown(&mut editor, buffer, &plain(1)).await;
    (dir, repo, editor, buffer)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tracked_file_is_coloured_only_while_asked() {
    let (_dir, _repo, mut editor, buffer) = editing_a_tracked_file().await;
    assert!(has_mode(&editor, buffer, "diff-gutter-mode"));
    assert!(!has_mode(&editor, buffer, "diff-highlight-mode"));

    for _ in 0..2 {
        let cells = |e: &Editor| {
            let state = e.render_state.load();
            let cells = state.cells.load();
            let pane = cells.panes.iter().find(|p| p.buffer_id == buffer);
            pane.unwrap().version
        };
        let before = cells(&editor);
        toggle(&mut editor, "diff-highlight-mode");
        assert_eq!(shown(&editor, buffer), highlighted(1));
        let during = cells(&editor);
        assert!(before != during, "the changed words need a rebuild");

        toggle(&mut editor, "diff-highlight-mode");
        assert_eq!(shown(&editor, buffer), plain(1));
        assert!(during != cells(&editor), "and so does removing them");
    }
}

/// Each mode turns off its own half. The signs the renderers are given
/// stay put either way: drawing them is `diff-gutter-mode`'s.
#[tokio::test(flavor = "multi_thread")]
async fn the_gutter_and_the_highlight_do_not_switch_each_other() {
    let (_dir, _repo, mut editor, buffer) = editing_a_tracked_file().await;

    toggle(&mut editor, "diff-highlight-mode");
    toggle(&mut editor, "diff-gutter-mode");
    assert!(!has_mode(&editor, buffer, "diff-gutter-mode"));
    assert_eq!(shown(&editor, buffer), highlighted(1));

    toggle(&mut editor, "diff-gutter-mode");
    toggle(&mut editor, "diff-highlight-mode");
    assert!(has_mode(&editor, buffer, "diff-gutter-mode"));
    assert_eq!(shown(&editor, buffer), plain(1));
}

/// A diff opens with both its files highlighted. Turning that off in one
/// leaves the diff and the other file as they were, and when the diff
/// ends the tracked file's text is plain again.
#[tokio::test(flavor = "multi_thread")]
async fn a_diff_is_highlighted_until_told_otherwise() {
    let (_dir, repo, mut editor, buffer) = editing_a_tracked_file().await;
    let base = repo.join("base.txt");
    std::fs::write(&base, "added\ntop\nalpha beta delta\nend\n").unwrap();
    editor.do_diffsplit(base, None);
    let leaves = editor.pane_tree.leaves();
    let other = leaves.iter().find(|l| l.buffer_id != buffer);
    let other = other.unwrap().buffer_id;

    // The extra line is the other file's, so its change is a line lower.
    let of_other = Shown {
        signs: vec![0, 2],
        rows: vec![0, 2],
        words: vec![2],
    };
    until_shown(&mut editor, other, &of_other).await;
    until_shown(&mut editor, buffer, &highlighted(1)).await;

    let leaves = editor.pane_tree.leaves();
    let pane = leaves.iter().position(|l| l.buffer_id == buffer).unwrap();
    editor.activate_pane(pane);
    toggle(&mut editor, "diff-highlight-mode");
    assert_eq!(shown(&editor, buffer), plain(1));
    assert_eq!(shown(&editor, other), of_other);
    assert!(has_mode(&editor, buffer, "diff-mode"), "still a diff");

    toggle(&mut editor, "diff-highlight-mode");
    assert_eq!(shown(&editor, buffer), highlighted(1));

    ex(&mut editor, "diffoff");
    assert!(!has_mode(&editor, buffer, "diff-mode"));
    assert!(!has_mode(&editor, buffer, "diff-highlight-mode"));
    until_shown(&mut editor, buffer, &plain(1)).await;
}

/// `ui.diff.line-backgrounds` covers a highlighted file as it does magit's
/// diffs: without it the changed words stay and the row behind them goes.
/// The signs do not move, so the change of colour alone asks for a paint.
#[tokio::test(flavor = "multi_thread")]
async fn line_backgrounds_off_keeps_only_the_changed_words() {
    let (_dir, _repo, mut editor, buffer) = editing_a_tracked_file().await;
    toggle(&mut editor, "diff-highlight-mode");
    assert_eq!(shown(&editor, buffer), highlighted(1));
    editor.publish_render_state();
    assert!(!editor.publish_render_state(), "precondition: settled");

    editor
        .config
        .set_typed::<lattice_diff::options::UiDiffLineBackgrounds>(false)
        .unwrap();
    editor.recompute_options_for_buffer(buffer);
    assert!(editor.publish_render_state(), "the change never painted");
    let words_only = Shown {
        rows: vec![],
        ..highlighted(1)
    };
    assert_eq!(shown(&editor, buffer), words_only);
}
