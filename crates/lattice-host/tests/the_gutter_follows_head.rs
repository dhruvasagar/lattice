//! A tracked file's gutter compares it with HEAD, so it follows HEAD: a
//! commit or a pull, made in magit, a terminal or anywhere else, redraws it
//! without the user typing.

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

struct Fixture {
    _dir: tempfile::TempDir,
    repo: PathBuf,
    editor: Editor,
    /// `a.txt`, open, its third line changed since HEAD.
    a: BufferId,
}

async fn fixture() -> Fixture {
    let dir = tempfile::TempDir::new().unwrap();
    let repo = std::fs::canonicalize(dir.path()).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["config", "commit.gpgsign", "false"],
        &["config", "core.autocrlf", "false"],
    ] {
        git(&repo, args);
    }
    std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    git(&repo, &["add", "-f", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    std::fs::write(repo.join("a.txt"), "one\ntwo\nchanged\n").unwrap();

    let mut editor = Editor::boot(CoreDocument::open(repo.join("a.txt")).unwrap());
    let a = editor.document_buffer_id;
    editor.publish_document_opened_for_active();
    until(&mut editor, "the first sign", |e| signs(e, a) == [2]).await;
    Fixture {
        _dir: dir,
        repo,
        editor,
        a,
    }
}

/// The lines `buffer`'s gutter marks, as on screen.
fn signs(editor: &Editor, buffer: BufferId) -> Vec<u32> {
    editor
        .render_state
        .load()
        .diff
        .sign_maps
        .get(&buffer)
        .map(|m| m.entries().iter().map(|(line, _)| *line).collect())
        .unwrap_or_default()
}

/// Run the editor as its actor does, only when woken, until `done`. Nothing
/// here presses a key, so a change that needs one to show never does.
async fn until(editor: &mut Editor, what: &str, done: impl Fn(&Editor) -> bool) {
    let landed = editor.async_landed.clone();
    let run = async {
        editor.publish_render_state();
        while !done(editor) {
            landed.notified().await;
            editor.run_tick_pending();
            editor.publish_render_state();
        }
    };
    let finished = tokio::time::timeout(Duration::from_secs(10), run).await;
    assert!(finished.is_ok(), "never happened: {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_made_outside_the_editor_clears_what_it_committed() {
    let mut f = fixture().await;

    git(&f.repo, &["commit", "-q", "-a", "-m", "the change"]);

    let a = f.a;
    until(&mut f.editor, "the sign to clear", |e| {
        signs(e, a).is_empty()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_of_other_work_leaves_the_file_alone() {
    let mut f = fixture().await;
    let a = f.a;
    std::fs::write(f.repo.join("b.txt"), "b\n").unwrap();
    git(&f.repo, &["add", "-f", "b.txt"]);
    git(&f.repo, &["commit", "-q", "-m", "add b"]);
    std::fs::write(f.repo.join("b.txt"), "B\n").unwrap();
    f.editor.do_edit(Some(f.repo.join("b.txt")), false);
    let b = f.editor.document_buffer_id;
    until(&mut f.editor, "b's sign", |e| signs(e, b) == [0]).await;
    let session = f.editor.diff_subsystem.lookup_session_for(a).unwrap();
    let before = session.current_hunks();

    // Commits b.txt alone: HEAD moves, a.txt's content at HEAD does not.
    git(&f.repo, &["commit", "-q", "-m", "b's change", "b.txt"]);

    // b clearing proves the move was read, a.txt with it: one read of HEAD
    // decides both.
    until(&mut f.editor, "b's sign to clear", |e| {
        signs(e, b).is_empty()
    })
    .await;
    assert!(
        std::sync::Arc::ptr_eq(&session.current_hunks(), &before),
        "a.txt was recomputed though HEAD's a.txt did not change"
    );
    assert_eq!(
        session.current_hunks().len(),
        1,
        "its own change still marked"
    );
}

/// Run `git` with `index` as its index, returning what it prints.
fn git_out(repo: &Path, index: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .env("GIT_INDEX_FILE", index)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn head_moving_to_where_the_file_already_is_clears_the_gutter() {
    let mut f = fixture().await;
    // A commit holding what the buffer holds, made on a scratch index so
    // nothing in the working tree is touched: what a pull that brought
    // this very change would leave HEAD at.
    // Relative to the repository `git` runs in: on Windows the canonical
    // repository path carries a `\\?\` prefix that `GIT_INDEX_FILE` rejects.
    let index = Path::new(".git").join("scratch-index");
    git_out(&f.repo, &index, &["read-tree", "HEAD"]);
    let blob = git_out(&f.repo, &index, &["hash-object", "-w", "a.txt"]);
    git_out(
        &f.repo,
        &index,
        &[
            "update-index",
            "--cacheinfo",
            &format!("100644,{blob},a.txt"),
        ],
    );
    let tree = git_out(&f.repo, &index, &["write-tree"]);
    let commit = git_out(
        &f.repo,
        &index,
        &["commit-tree", &tree, "-p", "HEAD", "-m", "upstream"],
    );

    // Only HEAD moves.
    git(&f.repo, &["reset", "-q", "--soft", &commit]);

    let a = f.a;
    until(&mut f.editor, "the sign to clear", |e| {
        signs(e, a).is_empty()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repositorys_first_commit_clears_the_gutter() {
    // Added but never committed: HEAD names a branch that does not exist
    // yet, so every line is new. The first commit creates that branch.
    let dir = tempfile::TempDir::new().unwrap();
    let repo = std::fs::canonicalize(dir.path()).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["config", "commit.gpgsign", "false"],
    ] {
        git(&repo, args);
    }
    std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
    git(&repo, &["add", "-f", "a.txt"]);
    let mut editor = Editor::boot(CoreDocument::open(repo.join("a.txt")).unwrap());
    let a = editor.document_buffer_id;
    editor.publish_document_opened_for_active();
    until(&mut editor, "every line marked new", |e| {
        signs(e, a) == [0, 1]
    })
    .await;

    git(&repo, &["commit", "-q", "-m", "first"]);

    until(&mut editor, "the signs to clear", |e| {
        signs(e, a).is_empty()
    })
    .await;
}
