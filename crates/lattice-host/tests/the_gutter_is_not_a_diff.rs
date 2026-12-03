//! A tracked file's comparison against HEAD draws its gutter. It is not a
//! diff the user opened, so nothing that ends, edits or joins a diff
//! touches it, and a file gets it back when it leaves a diff.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use lattice_core::BufferId;
use lattice_core::Document as CoreDocument;
use lattice_core::ui::pane::SplitOrientation;
use lattice_host::diff::filler::{Side, diff_filler_provider_id};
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
    /// `a.txt`, open with its gutter on screen.
    a: BufferId,
}

/// Four tracked files. Each has three lines, and each differs from HEAD on
/// its third: `one`, `two`, then the file's own name.
async fn fixture() -> Fixture {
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
    let names = ["a.txt", "b.txt", "c.txt", "d.txt"];
    for name in names {
        std::fs::write(repo.join(name), "one\ntwo\nthree\n").unwrap();
        git(&repo, &["add", "-f", name]);
    }
    git(&repo, &["commit", "-q", "-m", "base"]);
    for name in names {
        std::fs::write(repo.join(name), format!("one\ntwo\n{name}\n")).unwrap();
    }

    let mut editor = Editor::boot(CoreDocument::open(repo.join("a.txt")).unwrap());
    let a = editor.document_buffer_id;
    editor.publish_document_opened_for_active();
    until_gutter(&mut editor, a).await;
    Fixture {
        _dir: dir,
        repo,
        editor,
        a,
    }
}

fn ex(editor: &mut Editor, line: &str) {
    let mut out = lattice_host::dispatch::DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
}

fn message(editor: &Editor) -> String {
    format!("{:?}", editor.last_message)
}

/// Run the editor as its actor does, only when woken, until `done`.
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
    assert!(
        finished.is_ok(),
        "never happened: {what}\n{}",
        state(editor)
    );
}

/// What a failed wait needs to say: each open file's sessions, modes and
/// signs.
fn state(editor: &Editor) -> String {
    let render = editor.render_state.load();
    let head = |id| {
        editor
            .vcs_subscription_guard
            .as_ref()
            .is_some_and(|g| g.subsystem().holds_head_diff(id))
    };
    let mut ids: Vec<BufferId> = editor.active_modes.keys().copied().collect();
    ids.sort();
    ids.iter()
        .map(|&id| {
            let session = editor.diff_subsystem.lookup_session_for(id);
            format!(
                "{id:?}: session {:?}, hunks {:?}, head {}, signs {:?}, row providers {}, \
                 modes {:?}\n",
                session.as_ref().map(|s| s.buffer_id()),
                session.as_ref().map(|s| s.current_hunks().len()),
                head(id),
                render.diff.sign_maps.get(&id).map(|m| m.entries().len()),
                editor.virtual_row_providers.snapshot(id).len(),
                editor.active_modes[&id].minors(),
            )
        })
        .collect()
}

fn has_mode(editor: &Editor, buffer: BufferId, mode: &str) -> bool {
    editor
        .active_modes
        .get(&buffer)
        .is_some_and(|m| m.minors().iter().any(|id| id.as_str() == mode))
}

/// `buffer` has its gutter: its sign against HEAD is on screen, with the
/// gutter's mode and not the diff's.
fn gutter_shows(editor: &Editor, buffer: BufferId) -> bool {
    let state = editor.render_state.load();
    let signs: Vec<u32> = state
        .diff
        .sign_maps
        .get(&buffer)
        .map(|m| m.entries().iter().map(|(line, _)| *line).collect())
        .unwrap_or_default();
    let head = editor
        .vcs_subscription_guard
        .as_ref()
        .is_some_and(|g| g.subsystem().holds_head_diff(buffer));
    head && signs == [2]
        && has_mode(editor, buffer, "diff-gutter-mode")
        && !has_mode(editor, buffer, "diff-mode")
}

/// How many fillers `buffer` has from the diff keyed by `key`.
fn fillers(editor: &Editor, buffer: BufferId, key: BufferId) -> usize {
    let ids = [Side::Baseline, Side::Current, Side::Remote]
        .map(|side| diff_filler_provider_id(key, side));
    let providers = editor.virtual_row_providers.snapshot(buffer);
    providers.iter().filter(|p| ids.contains(&p.id())).count()
}

async fn until_gutter(editor: &mut Editor, buffer: BufferId) {
    until(editor, "the gutter", |e| gutter_shows(e, buffer)).await;
}

impl Fixture {
    /// Open `name` in a new pane, wait for its gutter, and stay there.
    async fn open(&mut self, name: &str) -> BufferId {
        let pane = self
            .editor
            .pane_tree
            .split_active(SplitOrientation::Vertical);
        self.editor.activate_pane(pane);
        self.edit(name).await
    }

    /// Open `name` in this pane and wait for its gutter.
    async fn edit(&mut self, name: &str) -> BufferId {
        let path = self.repo.join(name);
        self.editor.do_edit(Some(path.clone()), false);
        assert_eq!(self.editor.document.path().as_deref(), Some(path.as_path()));
        let buffer = self.editor.document_buffer_id;
        until_gutter(&mut self.editor, buffer).await;
        buffer
    }

    fn focus(&mut self, buffer: BufferId) {
        let leaves = self.editor.pane_tree.leaves();
        let pane = leaves.iter().position(|l| l.buffer_id == buffer).unwrap();
        self.editor.activate_pane(pane);
        assert_eq!(self.editor.document_buffer_id, buffer);
    }

    /// `a` and each of `names`, in that order, in one `:diffthis` group.
    async fn diffthis_with(&mut self, names: &[&str]) -> Vec<BufferId> {
        let mut buffers = vec![self.a];
        for name in names {
            buffers.push(self.open(name).await);
        }
        for buffer in &buffers {
            self.focus(*buffer);
            ex(&mut self.editor, "diffthis");
        }
        assert_eq!(
            self.editor.diffthis_members.len(),
            buffers.len(),
            "precondition: all joined: {}",
            message(&self.editor)
        );
        buffers
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ending_a_diff_outside_one_keeps_the_gutter() {
    let mut f = fixture().await;
    for command in ["diffoff", "diffoff!", "diff-accept", "diff-reject"] {
        f.editor.last_message = None;
        ex(&mut f.editor, command);
        f.editor.publish_render_state();
        assert!(gutter_shows(&f.editor, f.a), "{command} took the gutter");
        assert!(
            message(&f.editor).contains("No active diff session"),
            "{command}: {}",
            message(&f.editor)
        );
    }
}

/// The other side of the gutter's comparison is HEAD, so getting from it
/// would undo the change under the cursor.
#[tokio::test(flavor = "multi_thread")]
async fn get_and_put_outside_a_diff_change_nothing() {
    let mut f = fixture().await;
    f.editor.cursor.line = 2;
    for command in ["diffget", "diffput"] {
        f.editor.last_message = None;
        ex(&mut f.editor, command);
        assert_eq!(f.editor.document.text(), "one\ntwo\na.txt\n", "{command}");
        assert!(
            message(&f.editor).contains(&format!("{command}: this buffer is not in a diff")),
            "{command}: {}",
            message(&f.editor)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tracked_files_join_a_diffthis_and_get_their_gutters_back() {
    let mut f = fixture().await;
    let files = f.diffthis_with(&["b.txt"]).await;
    let (a, b) = (files[0], files[1]);
    until(&mut f.editor, "both in the diff", |e| {
        has_mode(e, a, "diff-mode") && has_mode(e, b, "diff-mode")
    })
    .await;

    f.focus(b);
    ex(&mut f.editor, "diffoff");
    until_gutter(&mut f.editor, b).await;
    assert!(has_mode(&f.editor, a, "diff-mode"), "a is still marked");

    f.focus(a);
    ex(&mut f.editor, "diffoff");
    until_gutter(&mut f.editor, a).await;
    assert!(f.editor.diffthis_group.is_none());
}

/// The group is kept under its first file's id, and that file can leave
/// like any other. The rest stay a diff, and it is no part of it.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_file_can_leave_a_diffthis() {
    let mut f = fixture().await;
    let files = f.diffthis_with(&["b.txt", "c.txt"]).await;
    let (a, b, c) = (files[0], files[1], files[2]);

    f.focus(a);
    ex(&mut f.editor, "diffoff");
    until_gutter(&mut f.editor, a).await;

    // b and c are a diff of their own, with one filler each: none is left
    // over from the three-way.
    let still_diffed = |e: &Editor| {
        let session = e.diff_subsystem.lookup_diff_for(b);
        let descriptor = e.diff_subsystem.lookup_descriptor(b);
        session.is_some_and(|s| s.current_hunks().len() == 1)
            && descriptor.is_some_and(|d| d.participants == [b, c])
            && [b, c].iter().all(|x| {
                has_mode(e, *x, "diff-mode") && fillers(e, *x, b) == 1 && fillers(e, *x, a) == 0
            })
    };
    until(&mut f.editor, "b and c still diffed", still_diffed).await;
    assert_eq!(f.editor.diffthis_group, Some(b));
    assert_eq!(f.editor.pane_groups.len(), 1);
    assert_eq!(fillers(&f.editor, a, a), 0, "a keeps no filler");
    assert_eq!(fillers(&f.editor, a, b), 0, "a gets no filler");

    // Nothing that ends a diff reaches theirs from a.
    for command in ["diffoff", "diffoff!", "diff-close"] {
        ex(&mut f.editor, command);
        assert!(still_diffed(&f.editor), "{command} in a reached b and c");
        assert!(gutter_shows(&f.editor, a), "{command} took a's gutter");
    }

    f.focus(c);
    ex(&mut f.editor, "diff-close");
    assert!(f.editor.pane_tree.leaves().iter().all(|l| l.buffer_id != c));
    assert_eq!(f.editor.document_buffer_id, b, "the first file left in it");
    until_gutter(&mut f.editor, b).await;
}

/// The first file's gutter takes the id the group had. `:diffthis` does not
/// mistake it for the group.
#[tokio::test(flavor = "multi_thread")]
async fn a_diffthis_after_diffoff_bang_starts_a_new_group() {
    let mut f = fixture().await;
    let files = f.diffthis_with(&["b.txt"]).await;
    let (a, b) = (files[0], files[1]);

    ex(&mut f.editor, "diffoff!");
    until_gutter(&mut f.editor, a).await;
    until_gutter(&mut f.editor, b).await;
    assert!(f.editor.diffthis_group.is_none());
    assert!(f.editor.diffthis_members.is_empty());

    f.focus(b);
    ex(&mut f.editor, "diffthis");
    assert_eq!(f.editor.diffthis_group, Some(b));
    assert!(gutter_shows(&f.editor, a), "a was not joined");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_refused_by_a_full_diffthis_keeps_its_gutter() {
    let mut f = fixture().await;
    f.diffthis_with(&["b.txt", "c.txt"]).await;
    let d = f.open("d.txt").await;

    ex(&mut f.editor, "diffthis");
    assert!(
        message(&f.editor).contains("up to 3 participants"),
        "precondition: refused: {}",
        message(&f.editor)
    );
    until_gutter(&mut f.editor, d).await;
}

/// A second open event for a file finds the file's own HEAD comparison,
/// which is no reason to step aside for a diff.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_announced_twice_keeps_its_gutter() {
    let mut f = fixture().await;
    f.editor.publish_document_opened_for_active();
    // Open events are handled in order, so once b has its gutter, a's
    // second one has been handled.
    f.open("b.txt").await;
    assert!(gutter_shows(&f.editor, f.a), "{}", state(&f.editor));
}

/// Every file in the `:diffthis` group is linked through a pane that shows
/// it, in the order they joined, and has its filler.
fn assert_linked(editor: &Editor, files: &[BufferId]) {
    let [group] = &editor.pane_groups[..] else {
        panic!("{} pane groups, want one", editor.pane_groups.len());
    };
    let linked: Vec<BufferId> = group.members.iter().map(|m| m.buffer).collect();
    assert_eq!(linked, files);
    let leaves = editor.pane_tree.leaves();
    for m in &group.members {
        let shown = leaves.iter().find(|l| l.id == m.pane).map(|l| l.buffer_id);
        assert_eq!(shown, Some(m.buffer), "linked through a pane showing it");
        assert_eq!(fillers(editor, m.buffer, files[0]), 1);
    }
}

/// A split leaves you in the pane you were in, so `:edit` there moves the
/// file you marked to the new pane. It is still in the group: linked with
/// the others, and able to leave without ending their diff.
#[tokio::test(flavor = "multi_thread")]
async fn a_marked_file_that_changes_panes_stays_in_the_group() {
    let mut f = fixture().await;
    let mut files = vec![f.a];
    ex(&mut f.editor, "diffthis");
    for name in ["b.txt", "c.txt"] {
        f.editor.do_split_pane(SplitOrientation::Vertical);
        let buffer = f.edit(name).await;
        ex(&mut f.editor, "diffthis");
        files.push(buffer);
        assert_linked(&f.editor, &files);
    }

    let (a, b, c) = (files[0], files[1], files[2]);
    f.focus(a);
    ex(&mut f.editor, "diffoff");
    assert_eq!(f.editor.diffthis_group, Some(b), "{}", message(&f.editor));
    assert_linked(&f.editor, &[b, c]);
    until_gutter(&mut f.editor, a).await;
    assert!(has_mode(&f.editor, b, "diff-mode") && has_mode(&f.editor, c, "diff-mode"));
}

/// The same when no pane shows it any more.
#[tokio::test(flavor = "multi_thread")]
async fn a_marked_file_out_of_sight_stays_in_the_group() {
    let mut f = fixture().await;
    ex(&mut f.editor, "diffthis");
    let b = f.edit("b.txt").await;
    ex(&mut f.editor, "diffthis");

    f.editor.do_edit(Some(f.repo.join("a.txt")), false);
    assert_eq!(f.editor.document_buffer_id, f.a, "precondition: back in a");
    ex(&mut f.editor, "diffoff");

    assert_eq!(f.editor.diffthis_group, Some(b), "{}", message(&f.editor));
    until_gutter(&mut f.editor, f.a).await;
}

/// Only a file git tracks is compared with HEAD. An ignored file, and a new
/// one not yet added, have no HEAD side: compared with nothing, every line
/// was marked added.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_git_does_not_track_has_no_gutter() {
    let mut f = fixture().await;
    std::fs::write(f.repo.join(".gitignore"), "*.log\n").unwrap();
    let mut untracked = Vec::new();
    for name in ["build.log", "new.txt"] {
        std::fs::write(f.repo.join(name), "one\ntwo\n").unwrap();
        f.editor.do_edit(Some(f.repo.join(name)), false);
        untracked.push((name, f.editor.document_buffer_id));
    }

    // The gutter takes open files one at a time, in the order they opened,
    // so by the time this one has its gutter it has passed the two above.
    f.edit("b.txt").await;

    for (name, buffer) in untracked {
        let head = f
            .editor
            .vcs_subscription_guard
            .as_ref()
            .is_some_and(|g| g.subsystem().holds_head_diff(buffer));
        assert!(!head, "{name} is compared with HEAD");
        assert!(
            f.editor.diff_subsystem.lookup(buffer).is_none(),
            "{name} has a diff session\n{}",
            state(&f.editor)
        );
        assert!(
            !f.editor
                .render_state
                .load()
                .diff
                .sign_maps
                .contains_key(&buffer),
            "{name} has signs"
        );
    }
}
