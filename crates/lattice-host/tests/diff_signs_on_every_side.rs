//! Every file in a diff is marked on its own changed lines, whichever of
//! its files the diff is stored under.
//!
//! The texts put the changes on different lines in each file, so a file
//! marked with another file's line numbers fails.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;
use std::time::Duration;

use lattice_core::BufferId;
use lattice_core::Document as CoreDocument;
use lattice_core::ui::pane::SplitOrientation;
use lattice_diff::overlay::DiffSignKind::{self, Add, Change, Conflict, Remove};
use lattice_host::editor::Editor;
use lattice_host::synthetic_buffers::SYNTHETIC_BUFFER_FLAGS;
use lattice_mode::ModeId;

type Signs = Vec<(u32, DiffSignKind)>;

fn ex(editor: &mut Editor, line: &str) {
    let mut out = lattice_host::dispatch::DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
}

/// The signs both renderers draw for `buffer`.
fn painted(editor: &Editor, buffer: BufferId) -> Signs {
    let state = editor.render_state.load();
    state
        .diff
        .sign_maps
        .get(&buffer)
        .map(|m| m.entries().to_vec())
        .unwrap_or_default()
}

/// Wait, pressing nothing, until every buffer shows the signs wanted of it.
async fn paints(editor: &mut Editor, want: &[(BufferId, Signs)]) {
    let landed = editor.async_landed.clone();
    let shown = |e: &Editor| want.iter().all(|(b, signs)| painted(e, *b) == *signs);
    let settled = async {
        loop {
            editor.publish_render_state();
            if shown(editor) {
                return;
            }
            landed.notified().await;
            editor.run_tick_pending();
        }
    };
    if tokio::time::timeout(Duration::from_secs(10), settled)
        .await
        .is_err()
    {
        for (buffer, signs) in want {
            eprintln!(
                "{buffer:?}: want {signs:?}, shows {:?}",
                painted(editor, *buffer)
            );
        }
        panic!("the signs never came");
    }
}

/// Each text in its own file and pane, every one added with `:diffthis` in
/// order. The last file has focus.
fn diffthis(texts: &[&str]) -> (tempfile::TempDir, Editor, Vec<BufferId>) {
    let dir = tempfile::TempDir::new().unwrap();
    let paths: Vec<PathBuf> = texts
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let path = dir.path().join(format!("{i}.txt"));
            std::fs::write(&path, text).unwrap();
            path
        })
        .collect();
    let mut editor = Editor::boot(CoreDocument::open(&paths[0]).unwrap());
    let mut buffers = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        if i > 0 {
            let pane = editor.pane_tree.split_active(SplitOrientation::Vertical);
            editor.activate_pane(pane);
            editor.do_edit(Some(path.clone()), false);
        }
        ex(&mut editor, "diffthis");
        assert!(
            !buffers.contains(&editor.document_buffer_id),
            "precondition: a file of its own"
        );
        buffers.push(editor.document_buffer_id);
    }
    assert_eq!(
        editor.diffthis_members.len(),
        texts.len(),
        "precondition: every file joined"
    );
    (dir, editor, buffers)
}

#[tokio::test(flavor = "multi_thread")]
async fn both_files_of_a_diffthis_are_marked() {
    let (_dir, mut editor, b) = diffthis(&["gone\none\nold\ntwo\n", "one\nnew\ntwo\nextra\n"]);
    paints(
        &mut editor,
        &[
            (b[0], vec![(0, Remove), (2, Change)]),
            (b[1], vec![(1, Change), (3, Add)]),
        ],
    )
    .await;
    // The modeline's count follows the focused file, the second one here.
    assert_eq!(
        editor.diff_signs_for_active().map(|s| s.entries().to_vec()),
        Some(vec![(1, Change), (3, Add)])
    );
}

/// Each side's change is next to the same line of the first file, so it is
/// marked on a different line in each. When the middle file leaves, the
/// last one takes its slot and keeps its own line.
#[tokio::test(flavor = "multi_thread")]
async fn all_three_files_of_a_diffthis_are_marked() {
    let (_dir, mut editor, b) = diffthis(&[
        "top\na\nmid\nb\nend\n",
        "new\ntop\nA\nmid\nb\nend\n",
        "top\na\nmid\nB\nend\nmore\n",
    ]);
    paints(
        &mut editor,
        &[
            (b[0], vec![(1, Change), (3, Change)]),
            (b[1], vec![(0, Add), (2, Change), (4, Change)]),
            (b[2], vec![(1, Change), (3, Change), (5, Add)]),
        ],
    )
    .await;

    editor.activate_pane(1);
    assert_eq!(
        editor.document_buffer_id, b[1],
        "precondition: the middle file"
    );
    ex(&mut editor, "diffoff");
    editor.publish_render_state();
    assert_eq!(painted(&editor, b[1]), vec![], "the file that left");
    assert_eq!(
        painted(&editor, b[2]),
        vec![(1, Change), (3, Change), (5, Add)],
        "until the new result lands, the last file keeps its own signs"
    );
    paints(
        &mut editor,
        &[
            (b[0], vec![(3, Change)]),
            (b[1], vec![]),
            (b[2], vec![(3, Change), (5, Add)]),
        ],
    )
    .await;
}

fn git_copy(editor: &mut Editor, name: &str, text: &str) -> BufferId {
    let id = editor.ensure_named_synthetic_document(
        name,
        ModeId::new("fundamental-mode"),
        SYNTHETIC_BUFFER_FLAGS,
    );
    editor.replace_owned_buffer(id, text);
    id
}

fn resolving(
    working: &str,
    ours: &str,
    theirs: &str,
) -> (tempfile::TempDir, Editor, [BufferId; 3]) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, working).unwrap();
    let mut editor = Editor::boot(CoreDocument::from_text("x\n"));
    let ours = git_copy(&mut editor, "*ours*", ours);
    let theirs = git_copy(&mut editor, "*theirs*", theirs);
    editor.do_diff_resolve("*ours*", path, "*theirs*");
    let working = editor.document_buffer_id;
    (dir, editor, [working, ours, theirs])
}

/// In a git conflict the working file is the newer side: a line that only
/// it and theirs have came in with the merge, and is added in the working
/// file, not removed from it.
#[tokio::test(flavor = "multi_thread")]
async fn every_pane_of_a_conflict_is_marked() {
    let (_dir, mut editor, [working, ours, theirs]) = resolving(
        "merged\nkeep\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> other\nkeep too\n",
        "keep\nours\nkeep too\n",
        "merged\nkeep\ntheirs\nkeep too\n",
    );
    paints(
        &mut editor,
        &[
            (
                working,
                vec![
                    (0, Add),
                    (2, Conflict),
                    (3, Conflict),
                    (4, Conflict),
                    (5, Conflict),
                    (6, Conflict),
                ],
            ),
            (ours, vec![(1, Conflict)]),
            (theirs, vec![(2, Conflict)]),
        ],
    )
    .await;
}

/// Ours deleted what theirs changed, so ours has no conflict line to mark.
/// It is still a conflict, and the working file gets the keys that resolve
/// it.
#[tokio::test(flavor = "multi_thread")]
async fn a_conflict_with_nothing_on_our_side_can_be_resolved() {
    let (_dir, mut editor, [working, ours, _]) = resolving(
        "keep\n<<<<<<< HEAD\n=======\ntheirs\n>>>>>>> other\nkeep too\n",
        "keep\nkeep too\n",
        "keep\ntheirs\nkeep too\n",
    );
    paints(
        &mut editor,
        &[
            (working, (1..5).map(|line| (line, Conflict)).collect()),
            (ours, vec![]),
        ],
    )
    .await;

    let conflict = ModeId::new("diff-conflict-mode");
    let on = |e: &Editor| {
        e.active_modes
            .get(&working)
            .is_some_and(|m| m.has_minor(conflict))
    };
    let landed = editor.async_landed.clone();
    let settled = async {
        while !on(&editor) {
            landed.notified().await;
            editor.run_tick_pending();
            editor.publish_render_state();
        }
    };
    let settled = tokio::time::timeout(Duration::from_secs(10), settled).await;
    assert!(settled.is_ok(), "diff-conflict-mode never came on");
}
