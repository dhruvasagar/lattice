//! A file named on the command line gets its change gutter, however the
//! path is spelled.
//!
//! `:e` makes the path absolute before opening. The command line hands
//! `Editor::boot` the path as typed, and the comparison against HEAD finds
//! the repository from the file's directory, which a bare `notes.md` does
//! not name.
//!
//! One test in its own binary: it changes the process's working directory,
//! which is what a relative path is relative to.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use lattice_core::Document as CoreDocument;
use lattice_diff::HunkKind;
use lattice_host::editor::Editor;

fn git(repo: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// Boot on `path` the way both renderers do, and wait for the file's
/// changes against HEAD.
async fn hunks_at_boot(path: &Path) -> (Editor, usize) {
    let (document, _new) = CoreDocument::open_or_new(path).unwrap();
    let mut editor = Editor::boot(document);
    editor.publish_document_opened_for_active();
    let buffer = editor.document_buffer_id;
    let count = |e: &Editor| {
        e.diff_subsystem
            .lookup(buffer)
            .map_or(0, |s| s.current_hunks().hunks.len())
    };
    let landed = editor.async_landed.clone();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while count(&editor) == 0 && tokio::time::Instant::now() < deadline {
        let _ = tokio::time::timeout(Duration::from_millis(50), landed.notified()).await;
        editor.run_tick_pending();
    }
    let hunks = count(&editor);
    (editor, hunks)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_named_on_the_command_line_gets_its_gutter() {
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
    std::fs::create_dir(repo.join("sub")).unwrap();
    for file in ["notes.md", "sub/inner.md"] {
        std::fs::write(repo.join(file), "one\ntwo\n").unwrap();
    }
    git(&repo, &["add", "-f", "notes.md", "sub/inner.md"]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    for file in ["notes.md", "sub/inner.md"] {
        std::fs::write(repo.join(file), "one\nedited\n").unwrap();
    }

    std::env::set_current_dir(&repo).unwrap();
    let spellings: Vec<PathBuf> = vec![
        "notes.md".into(),
        "./notes.md".into(),
        "sub/inner.md".into(),
        "sub/../notes.md".into(),
        repo.join("notes.md"),
    ];
    for path in &spellings {
        let (editor, hunks) = hunks_at_boot(path).await;
        let shown = path.display();
        assert_eq!(hunks, 1, "`lattice {shown}` shows its change");
        // Compared with an empty file, the whole file is one addition. That
        // is what git not finding the file at HEAD looks like.
        let session = editor
            .diff_subsystem
            .lookup(editor.document_buffer_id)
            .expect("a gutter session");
        let kind = session.current_hunks().hunks[0].kind;
        assert_eq!(
            kind,
            HunkKind::Change,
            "`lattice {shown}` found HEAD's file"
        );
        let opened = editor.document.path().unwrap();
        assert!(
            opened.is_absolute(),
            "{} opened as {}, which a later `:cd` would move",
            path.display(),
            opened.display()
        );
    }
}
