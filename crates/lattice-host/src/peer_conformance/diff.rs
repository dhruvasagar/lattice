//! Diff scenarios: the keys a diff session's modes bind, through each
//! peer's key path.

use super::completion::{settle, temp_dir};
use super::llm::runtime;
use super::{PeerUnderTest, boot, press, temp_path};

fn git(repo: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

/// A repository whose `notes.md` is committed with three headings, then
/// edited on one line, so the file has a change against HEAD.
fn tracked_markdown(tag: &str) -> std::path::PathBuf {
    let repo = temp_dir(tag);
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["config", "commit.gpgsign", "false"],
        &["config", "core.autocrlf", "false"],
    ] {
        git(&repo, args);
    }
    let committed = "# A\n\nintro\n\n## B\n\nbody\n\n## C\n\nend\n";
    std::fs::write(repo.join("notes.md"), committed).expect("writes notes.md");
    // `-f`: a global ignore rule on the machine running the test must not
    // keep the file out.
    git(&repo, &["add", "-f", "notes.md"]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    std::fs::write(repo.join("notes.md"), committed.replace("body", "edited"))
        .expect("edits notes.md");
    repo
}

/// A tracked file is not in a diff. Its comparison against HEAD, which
/// draws the gutter, gives it `diff-gutter-mode`: the signs and `]c` /
/// `[c`. It must not give it `diff-mode`, whose `foldmethod=diff` would
/// replace the file's own folds with the diff's.
///
/// Opened with `:e` after boot, the way a user opens a file, so the HEAD
/// comparison attaches. The edit it already carries shows without a
/// keystroke in the buffer, and `]c` reaches it. Then a real diff of the same file: `diff-mode`
/// comes on, and `:diffoff` gives the file its own folds back.
pub fn a_tracked_file_keeps_its_own_folds<P: PeerUnderTest>() {
    // The HEAD comparison and its hunk compute run as tasks.
    let _rt = runtime();
    let mut peer = boot::<P>("x\n");
    let repo = tracked_markdown("tracked-folds");
    let file = repo.join("notes.md");
    std::fs::write(repo.join("other.md"), "# A\n\nintro\n").expect("writes other.md");

    // Folds that need no parse, so the scenario is about which method
    // applies and not about when a tree lands.
    press(&mut peer, ":set foldmethod=markdown<CR>");
    press(&mut peer, &format!(":e {}<CR>", file.display()));
    let buffer = peer.editor().document_buffer_id;
    let gutter = crate::diff::mode::DiffGutterMode::mode_id();
    let diff = crate::diff::mode::DiffMode::mode_id();
    let has = |p: &P, mode: &lattice_mode::ModeId| {
        p.editor()
            .active_modes
            .get(&buffer)
            .is_some_and(|m| m.has_minor(*mode))
    };
    assert!(
        settle(&mut peer, |p| has(p, &gutter)),
        "precondition: the file is compared against HEAD"
    );

    assert!(!has(&peer, &diff), "a tracked file is not in a diff");
    let heading_folds = |p: &P| {
        p.editor()
            .folds
            .iter()
            .map(|f| f.start_line)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        heading_folds(&peer),
        vec![0, 4, 8],
        "the file folds by its own method, one fold per heading"
    );
    // `]c` needs the hunks, which the comparison computes as a task, and
    // the gutter mode's key layer, which a peer syncs on publish.
    assert!(
        settle(&mut peer, |p| {
            p.editor()
                .diff_signs_for_active()
                .is_some_and(|s| !s.entries().is_empty())
                && p.editor()
                    .render_state
                    .load()
                    .translator
                    .active_minor_modes
                    .contains(&gutter)
        }),
        "the edit shows in the gutter without a keystroke; signs {:?}, layers {:?}, hunks {:?}",
        peer.editor()
            .diff_signs_for_active()
            .map(|s| s.entries().len()),
        peer.editor()
            .render_state
            .load()
            .translator
            .active_minor_modes,
        peer.editor()
            .diff_subsystem
            .lookup(buffer)
            .map(|s| s.current_hunks().hunks.len()),
    );
    press(&mut peer, "gg]c");
    assert_eq!(peer.editor().cursor.line, 6, "`]c` reaches the edited line");

    press(
        &mut peer,
        &format!(":diffsplit {}<CR>", repo.join("other.md").display()),
    );
    peer.editor_mut().activate_buffer(buffer);
    peer.republish();
    assert!(
        settle(&mut peer, |p| has(p, &diff)),
        "a real diff of the file turns diff-mode on"
    );
    assert!(has(&peer, &gutter), "and the gutter's mode with it");

    press(&mut peer, ":diffoff<CR>");
    assert!(
        settle(&mut peer, |p| !has(p, &diff) && has(p, &gutter)),
        "`:diffoff` ends the diff and hands the file back to the gutter"
    );
    assert!(
        settle(&mut peer, |p| heading_folds(p) == vec![0, 4, 8]),
        "and its own folds come back; got {:?}",
        heading_folds(&peer)
    );

    // The comparison against HEAD is not a diff `:diff-close` can end.
    press(&mut peer, ":diff-close<CR>");
    assert!(
        peer.editor().diff_subsystem.lookup(buffer).is_some(),
        "`:diff-close` outside a diff leaves the gutter alone"
    );

    let _ = std::fs::remove_dir_all(&repo);
}

/// A tracked file's changes show in the gutter and leave its text alone.
/// `:diff-highlight-mode` colours the changed rows in what this peer paints
/// from, and typing it again takes the colours away.
pub fn a_tracked_files_text_is_plain_until_asked<P: PeerUnderTest>() {
    let _rt = runtime();
    let mut peer = boot::<P>("x\n");
    let repo = tracked_markdown("tracked-plain");
    press(
        &mut peer,
        &format!(":e {}<CR>", repo.join("notes.md").display()),
    );
    let buffer = peer.editor().document_buffer_id;
    let lines = |p: &P, coloured: bool| -> Vec<u32> {
        let state = p.editor().render_state.load();
        let maps = if coloured {
            &state.diff.line_tints
        } else {
            &state.diff.sign_maps
        };
        maps.get(&buffer)
            .map(|m| m.entries().iter().map(|(line, _)| *line).collect())
            .unwrap_or_default()
    };
    assert!(
        settle(&mut peer, |p| lines(p, false) == [6]),
        "precondition: the edited line has its sign; signs {:?}",
        lines(&peer, false)
    );
    assert_eq!(lines(&peer, true), Vec::<u32>::new(), "its text is plain");

    for want in [vec![6], vec![]] {
        press(&mut peer, ":diff-highlight-mode<CR>");
        assert_eq!(lines(&peer, true), want);
        assert_eq!(lines(&peer, false), [6], "the sign stays");
    }

    let _ = std::fs::remove_dir_all(&repo);
}

/// `]n` / `[n` walk a conflict session's conflicts and pass over the region
/// git merged cleanly; `]c` still stops there.
///
/// The keys live on `diff-conflict-mode`'s layer, which a peer only reaches
/// once the session's conflict mode is active and its keymap overlays are
/// synced, so this is the peer's layer wiring as much as the motion.
pub fn conflict_keys_walk_conflicts_only<P: PeerUnderTest>() {
    // The session's hunk compute and its publish forwarder run as tasks.
    let _rt = runtime();
    let mut peer = boot::<P>("x\n");
    let working = temp_path("conflict-walk");
    std::fs::write(
        &working,
        "a\nmerged cleanly\nb\n\
         <<<<<<< HEAD\no1\n=======\nt1\n>>>>>>> x\n\
         c\n\
         <<<<<<< HEAD\no2\n=======\nt2\n>>>>>>> x\n\
         d\n",
    )
    .expect("writes the working file");
    for (name, text) in [
        ("*ours*", "a\nb\no1\nc\no2\nd\n"),
        ("*theirs*", "a\nmerged cleanly\nb\nt1\nc\nt2\nd\n"),
    ] {
        let id = peer.editor_mut().ensure_named_synthetic_document(
            name,
            lattice_mode::ModeId::new("fundamental-mode"),
            crate::synthetic_buffers::SYNTHETIC_BUFFER_FLAGS,
        );
        peer.editor_mut().replace_owned_buffer(id, text);
    }
    peer.editor_mut()
        .do_diff_resolve("*ours*", working.clone(), "*theirs*");
    peer.republish();

    let conflict_mode = crate::diff::mode::DiffConflictMode::mode_id();
    assert!(
        settle(&mut peer, |p| {
            p.editor()
                .render_state
                .load()
                .translator
                .active_minor_modes
                .contains(&conflict_mode)
        }),
        "precondition: diff-conflict-mode is an active layer, or `]n` has \
         nothing to resolve against"
    );
    let line = |p: &P| p.editor().cursor.line;
    assert_eq!(line(&peer), 3, "opens on the first conflict");

    press(&mut peer, "]n");
    assert_eq!(line(&peer), 9, "`]n` to the second conflict");
    press(&mut peer, "]n");
    assert_eq!(line(&peer), 3, "`]n` wraps to the first");
    press(&mut peer, "[n");
    assert_eq!(line(&peer), 9, "`[n` wraps to the last");
    press(&mut peer, "[n");
    assert_eq!(line(&peer), 3, "`[n` to the previous conflict");

    press(&mut peer, "gg]c");
    assert_eq!(line(&peer), 1, "`]c` still stops at the clean merge");

    let _ = std::fs::remove_file(&working);
}

/// `dq` ends a conflict and leaves the working file, from whichever pane it
/// is pressed in: here *theirs*, so the pane that stays is not the focused
/// one. Git's two copies go with the diff.
pub fn dq_ends_a_conflict_and_keeps_the_working_file<P: PeerUnderTest>() {
    let _rt = runtime();
    let mut peer = boot::<P>("x\n");
    let working = temp_path("conflict-dq");
    std::fs::write(&working, "a\n<<<<<<< HEAD\no\n=======\nt\n>>>>>>> x\nb\n")
        .expect("writes the working file");
    for (name, text) in [("*dq-ours*", "a\no\nb\n"), ("*dq-theirs*", "a\nt\nb\n")] {
        peer.editor_mut().open_synthetic_buffer_seeded(
            name,
            "fundamental-mode",
            Some(text),
            None,
            Some("read-only-mode"),
        );
    }
    peer.editor_mut()
        .do_diff_resolve("*dq-ours*", working.clone(), "*dq-theirs*");
    let file = peer.editor().document_buffer_id;
    let copies: Vec<_> = ["*dq-ours*", "*dq-theirs*"]
        .iter()
        .filter_map(|n| peer.editor().buffers.by_name(n))
        .collect();
    assert_eq!(copies.len(), 2, "precondition: both copies are open");
    assert_eq!(
        peer.editor().pane_tree.len(),
        3,
        "precondition: three panes"
    );

    let theirs = peer
        .editor()
        .pane_tree
        .leaves()
        .iter()
        .position(|l| l.buffer_id == copies[1])
        .expect("theirs is in a pane");
    peer.editor_mut().activate_pane(theirs);
    peer.republish();
    let diff = crate::diff::mode::DiffMode::mode_id();
    assert!(
        settle(&mut peer, |p| {
            p.editor()
                .render_state
                .load()
                .translator
                .active_minor_modes
                .contains(&diff)
        }),
        "precondition: diff-mode is a layer on theirs"
    );

    press(&mut peer, "dq");
    assert_eq!(
        peer.editor().pane_tree.len(),
        1,
        "the other panes closed; message {:?}",
        peer.editor().last_message
    );
    assert_eq!(peer.editor().document_buffer_id, file);
    assert_eq!(peer.editor().pane_tree.active().buffer_id, file);
    for copy in copies {
        assert!(!peer.editor().buffers.contains(copy), "the copy is deleted");
    }
    assert!(
        settle(&mut peer, |p| {
            p.editor()
                .active_modes
                .get(&file)
                .is_some_and(|m| !m.has_minor(diff))
        }),
        "the file is out of diff-mode"
    );

    let _ = std::fs::remove_file(&working);
}
