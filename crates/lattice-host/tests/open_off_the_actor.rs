//! An open that outlasts its grace period shows a loading buffer, which its
//! read fills later, without a keypress. Design:
//! `docs/dev/architecture/async-open.md` §6.
//!
//! The slow reads are named pipes: reading one blocks until the test writes
//! to it, so "the read has not landed yet" is a state the test holds, not
//! a race it hopes to win.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use lattice_core::BufferId;
use lattice_core::Document as CoreDocument;
use lattice_host::dispatch::DoEditOutcome;
use lattice_host::editor::Editor;

/// Ends the run if a test is still going after a minute. An open that reads
/// one of these pipes on the editor's own thread waits for a writer the
/// test has not started yet, so the bug this file guards against shows as a
/// hang, and a hang would otherwise stall the run instead of failing it.
struct Watchdog(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Watchdog {
    fn start(test: &'static str) -> Self {
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = done.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(60));
            if !seen.load(std::sync::atomic::Ordering::SeqCst) {
                eprintln!("{test} hung: an open read a pipe on the editor's thread");
                std::process::exit(1);
            }
        });
        Self(done)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

fn editor() -> Editor {
    let mut editor = Editor::boot(CoreDocument::from_text("scratch\n"));
    editor.viewport_height = 20;
    // Autoread reads a file the watcher saw change, and a pipe the watcher
    // saw appear would be read by its check as well as by the open, the two
    // racing for what the test writes. The tests about autoread turn it on
    // and stop the watcher.
    editor
        .config
        .set_typed::<lattice_config::core_options::Autoread>(false)
        .unwrap();
    editor
}

/// A named pipe at `dir/name`: a read of it waits until something writes.
fn pipe(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let status = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success(), "mkfifo failed");
    path
}

/// Let the read waiting on `path` finish with `bytes`.
fn feed(path: &Path, bytes: &'static [u8]) {
    let path = path.to_path_buf();
    std::thread::spawn(move || std::fs::write(path, bytes).unwrap());
}

fn press(editor: &mut Editor, keys: &str) {
    let chords = lattice_protocol::parse_chord_sequence(keys).unwrap();
    let mut partial = Vec::new();
    for chord in chords {
        let _ = editor.dispatch_chord(chord, &mut partial);
    }
}

/// Wait for `buffer`'s read to land, the way the editor actor does: on its
/// wake, then a tick. No key is pressed. An autoread check of its file is a
/// read too.
async fn landed(editor: &mut Editor, buffer: BufferId) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while editor.is_loading(buffer) || editor.is_checking(buffer) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the read never filled the buffer"
        );
        let _ =
            tokio::time::timeout(Duration::from_millis(200), editor.async_landed.notified()).await;
        editor.run_tick_pending();
    }
}

fn read_only(editor: &Editor, buffer: BufferId) -> bool {
    *editor.resolved_option::<lattice_config::ReadOnly>(buffer)
}

/// The text of every virtual row on `buffer`. Other modes may add rows of
/// their own, so the tests look for the loading headerline by what it says.
fn rows(editor: &Editor, buffer: BufferId) -> Vec<String> {
    editor
        .virtual_row_providers
        .snapshot(buffer)
        .iter()
        .flat_map(|p| p.collect())
        .map(|row| {
            row.cells
                .iter()
                .filter_map(|c| char::from_u32(c.codepoint).filter(|_| c.codepoint != 0))
                .collect::<String>()
        })
        .collect()
}

fn says(editor: &Editor, buffer: BufferId, text: &str) -> bool {
    rows(editor, buffer).iter().any(|row| row.contains(text))
}

fn major(editor: &Editor, buffer: BufferId) -> Option<String> {
    editor
        .active_modes
        .get(&buffer)
        .and_then(|m| m.major())
        .map(|m| m.as_str().to_string())
}

#[tokio::test]
async fn a_slow_open_shows_its_buffer_at_once_and_fills_it_without_a_keypress() {
    let _watchdog =
        Watchdog::start("a_slow_open_shows_its_buffer_at_once_and_fills_it_without_a_keypress");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.rs");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let (tx, mut changes) = tokio::sync::mpsc::unbounded_channel();
    editor.event_bus.subscribe(
        lattice_runtime::EventFilter::kinds(vec![
            lattice_protocol::event::EventKind::DocumentChanged,
        ]),
        lattice_runtime::SubscriptionTarget::Channel(tx),
    );

    let outcome = editor.do_edit(Some(path.clone()), false);
    assert!(matches!(outcome, DoEditOutcome::Opened(_)));
    let id = editor.active_pane_buffer_id();
    assert!(editor.is_loading(id));
    assert_eq!(
        editor.document.path().as_deref(),
        Some(path.as_path()),
        "the pane shows the file's own buffer, by its path"
    );
    assert_eq!(editor.document.text(), "");
    assert!(read_only(&editor, id), "nothing may be typed into it yet");
    assert!(
        says(&editor, id, "loading slow.rs"),
        "its headerline says it is loading: {:?}",
        rows(&editor, id)
    );
    assert_eq!(major(&editor, id), None, "no major reads empty text");

    feed(&path, b"fn main() {}\n");
    landed(&mut editor, id).await;

    assert_eq!(
        editor.active_pane_buffer_id(),
        id,
        "the same buffer, filled"
    );
    assert_eq!(editor.document.text(), "fn main() {}\n");
    assert!(!editor.document.dirty(), "a read is not an edit");
    assert!(!read_only(&editor, id));
    assert!(!says(&editor, id, "loading"), "{:?}", rows(&editor, id));
    assert_eq!(major(&editor, id).as_deref(), Some("rust-mode"));
    // What follows the buffer's text is told it changed, as by any edit.
    let mut filled = false;
    while let Ok(event) = changes.try_recv() {
        if let lattice_protocol::Event::DocumentChanged { path: p, edits, .. } = event {
            filled |= p.as_deref() == Some(path.as_path())
                && edits.iter().any(|e| e.inserted_text == "fn main() {}\n");
        }
    }
    assert!(
        filled,
        "the fill is announced as a change to the buffer's text"
    );
}

#[tokio::test]
async fn a_loading_buffer_refuses_typing_operators_and_a_write() {
    let _watchdog = Watchdog::start("a_loading_buffer_refuses_typing_operators_and_a_write");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.txt");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();

    press(&mut editor, "ityped<Esc>");
    press(&mut editor, "p");
    assert_eq!(editor.document.text(), "", "the read would replace it");
    // A write of the empty text would truncate the file the read is reading.
    editor.do_write(None);
    let echo = editor.last_message.as_ref().map(|m| m.text.clone());
    assert!(
        echo.as_deref().is_some_and(|t| t.contains("not been read")),
        "{echo:?}"
    );
    // Nor to a path named: naming the file's own would truncate it the same.
    editor.do_write(Some(path.clone()));
    let echo = editor.last_message.as_ref().map(|m| m.text.clone());
    assert!(
        echo.as_deref().is_some_and(|t| t.contains("not been read")),
        "{echo:?}"
    );

    feed(&path, b"from disk\n");
    landed(&mut editor, id).await;
    assert_eq!(editor.document.text(), "from disk\n");
    press(&mut editor, "ix<Esc>");
    assert_eq!(
        editor.document.text(),
        "xfrom disk\n",
        "editable once filled"
    );
}

#[tokio::test]
async fn a_read_landing_after_the_user_moved_on_fills_the_buffer_where_it_is() {
    let _watchdog =
        Watchdog::start("a_read_landing_after_the_user_moved_on_fills_the_buffer_where_it_is");
    let dir = tempfile::tempdir().unwrap();
    let slow = pipe(dir.path(), "slow.rs");
    let other = dir.path().join("other.txt");
    std::fs::write(&other, "other\n").unwrap();
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(Some(slow.clone()), false);
    let loading = editor.active_pane_buffer_id();

    // Opened while the first read is still out; a regular file lands at once
    // under any grace in this test build only if it is waited for.
    editor.set_open_grace(Duration::from_secs(5));
    let _ = editor.do_edit(Some(other.clone()), false);
    let shown = editor.active_pane_buffer_id();
    assert_ne!(shown, loading);

    feed(&slow, b"late\n");
    landed(&mut editor, loading).await;
    assert_eq!(
        editor.active_pane_buffer_id(),
        shown,
        "the late read does not take the pane back"
    );
    assert_eq!(editor.document.text(), "other\n");
    let filled = editor.buffers.document_handle(loading).map(|h| h.text());
    assert_eq!(filled.as_deref(), Some("late\n"));
    assert_eq!(
        major(&editor, loading).as_deref(),
        Some("rust-mode"),
        "its major comes with its text, not with being shown again"
    );

    // Shown again, it has its text and its major.
    let _ = editor.do_edit(Some(slow.clone()), false);
    assert_eq!(editor.active_pane_buffer_id(), loading);
    assert_eq!(editor.document.text(), "late\n");
    assert!(!read_only(&editor, loading));
}

#[tokio::test]
async fn opening_a_loading_file_again_reads_nothing_new() {
    let _watchdog = Watchdog::start("opening_a_loading_file_again_reads_nothing_new");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.txt");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();
    let outcome = editor.do_edit(Some(path.clone()), false);
    assert!(matches!(outcome, DoEditOutcome::Activated(_)));
    assert_eq!(
        editor.active_pane_buffer_id(),
        id,
        "the buffer it already has"
    );
    // Nor does a reload: the read in flight is already the newest text.
    let outcome = editor.do_edit(Some(path.clone()), true);
    assert!(matches!(outcome, DoEditOutcome::Activated(_)));
    assert_eq!(editor.active_pane_buffer_id(), id);
    feed(&path, b"once\n");
    landed(&mut editor, id).await;
    assert_eq!(editor.document.text(), "once\n");
}

#[tokio::test]
async fn a_read_that_fails_leaves_the_buffer_read_only_saying_why() {
    let _watchdog = Watchdog::start("a_read_that_fails_leaves_the_buffer_read_only_saying_why");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "binary.txt");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();

    feed(&path, b"\xff\xfe not utf-8");
    landed(&mut editor, id).await;

    assert_eq!(editor.document.text(), "");
    assert!(
        read_only(&editor, id),
        "an empty writable buffer would let `:w` overwrite the unread file"
    );
    assert!(
        says(&editor, id, "could not read binary.txt"),
        "the headerline says why it is empty: {:?}",
        rows(&editor, id)
    );
    assert!(!says(&editor, id, "loading"), "{:?}", rows(&editor, id));
    let echo = editor.last_message.as_ref().map(|m| m.text.clone());
    assert!(
        echo.as_deref().is_some_and(|t| t.starts_with("open error")),
        "{echo:?}"
    );
}

#[tokio::test]
async fn an_open_that_lands_within_its_grace_is_finished_when_it_returns() {
    let _watchdog =
        Watchdog::start("an_open_that_lands_within_its_grace_is_finished_when_it_returns");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quick.rs");
    std::fs::write(&path, "fn quick() {}\n").unwrap();
    let mut editor = editor();
    // Long enough for any loaded machine, so the test does not race.
    editor.set_open_grace(Duration::from_secs(5));
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();
    assert!(!editor.is_loading(id));
    assert_eq!(editor.document.text(), "fn quick() {}\n");
    assert!(!says(&editor, id, "loading"), "never shown as loading");
    assert_eq!(major(&editor, id).as_deref(), Some("rust-mode"));
}

#[tokio::test]
async fn a_read_landing_behind_the_command_line_has_its_major_when_it_closes() {
    let _watchdog =
        Watchdog::start("a_read_landing_behind_the_command_line_has_its_major_when_it_closes");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.rs");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();

    press(&mut editor, ":");
    feed(&path, b"fn main() {}\n");
    landed(&mut editor, id).await;
    press(&mut editor, "<Esc>");

    assert_eq!(editor.active_pane_buffer_id(), id);
    assert_eq!(editor.document.text(), "fn main() {}\n");
    assert_eq!(major(&editor, id).as_deref(), Some("rust-mode"));
    assert!(!read_only(&editor, id));
}

#[tokio::test]
async fn a_buffer_whose_read_failed_gets_no_major_when_shown_again() {
    let _watchdog = Watchdog::start("a_buffer_whose_read_failed_gets_no_major_when_shown_again");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "binary.rs");
    let other = dir.path().join("other.txt");
    std::fs::write(&other, "other\n").unwrap();
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();
    feed(&path, b"\xff\xfe not utf-8");
    landed(&mut editor, id).await;

    editor.set_open_grace(Duration::from_secs(5));
    let _ = editor.do_edit(Some(other.clone()), false);
    let outcome = editor.do_edit(Some(path.clone()), false);
    assert!(matches!(outcome, DoEditOutcome::Activated(_)));
    assert_eq!(editor.active_pane_buffer_id(), id);
    assert_eq!(
        major(&editor, id),
        None,
        "no major reads text it does not have"
    );
    assert!(read_only(&editor, id));
}

#[tokio::test]
async fn a_workspace_edit_leaves_a_loading_file_alone() {
    let _watchdog = Watchdog::start("a_workspace_edit_leaves_a_loading_file_alone");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.rs");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();

    // A rename that also adds an import at the top: positioned in text the
    // buffer does not hold yet. Landed, it would be lost to the read; saved,
    // it would be written over the file in its place.
    let edit = lattice_lsp::lsp_types::TextEdit {
        range: lattice_lsp::lsp_types::Range::default(),
        new_text: "use std::fmt;\n".to_string(),
    };
    let uri = lattice_lsp::actor::uri_from_path(&path);
    let report = editor.apply_workspace_edit(vec![(uri, vec![edit])]);
    assert_eq!(report.files, 0, "{report:?}");
    assert!(
        report.failed.iter().any(|f| f.contains("not read yet")),
        "{report:?}"
    );

    feed(&path, b"fn main() {}\n");
    landed(&mut editor, id).await;
    assert_eq!(editor.document.text(), "fn main() {}\n");
}

fn active(editor: &Editor, buffer: BufferId, mode: &str) -> bool {
    editor
        .active_modes
        .get(&buffer)
        .is_some_and(|m| m.is_active(lattice_mode::ModeId::new(mode)))
}

fn lines(n: usize) -> &'static [u8] {
    let text: String = (0..n).map(|i| format!("line {i}\n")).collect();
    Box::leak(text.into_bytes().into_boxed_slice())
}

#[tokio::test]
async fn a_jump_into_a_slow_file_lands_when_its_text_does() {
    let _watchdog = Watchdog::start("a_jump_into_a_slow_file_lands_when_its_text_does");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.rs");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let target = lattice_protocol::position::Position::new(30, 2);
    let _ = editor.open_buffer_at(
        Some(path.clone()),
        target,
        false,
        None,
        Some("read-only-mode"),
    );
    let id = editor.active_pane_buffer_id();
    assert!(editor.is_loading(id));
    assert_eq!(editor.cursor, lattice_protocol::position::Position::ZERO);
    assert!(
        !active(&editor, id, "read-only-mode"),
        "a minor waits for the text it activates on"
    );

    feed(&path, lines(40));
    landed(&mut editor, id).await;
    assert_eq!(
        editor.cursor, target,
        "where the jump asked, without a keypress"
    );
    assert!(
        editor.scroll > 0,
        "and scrolled to it: line 30 is below a 20-row view"
    );
    assert!(active(&editor, id, "read-only-mode"));
    assert_eq!(major(&editor, id).as_deref(), Some("rust-mode"));
}

#[tokio::test]
async fn a_language_server_jump_counts_its_column_in_the_text_that_arrives() {
    let _watchdog =
        Watchdog::start("a_language_server_jump_counts_its_column_in_the_text_that_arrives");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.rs");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    // `ü` is one UTF-16 unit and two bytes: UTF-16 column 6 is byte 7.
    let location = lattice_lsp::lsp_types::Location {
        uri: lattice_lsp::actor::uri_from_path(&path),
        range: lattice_lsp::lsp_types::Range {
            start: lattice_lsp::lsp_types::Position {
                line: 1,
                character: 6,
            },
            end: lattice_lsp::lsp_types::Position {
                line: 1,
                character: 7,
            },
        },
    };
    let _ = editor.jump_to_lsp_location(&location);
    let id = editor.active_pane_buffer_id();
    assert!(editor.is_loading(id));

    feed(&path, "fn a() {}\nlet ü = b;\n".as_bytes());
    landed(&mut editor, id).await;
    assert_eq!(
        editor.cursor,
        lattice_protocol::position::Position::new(1, 7)
    );
}

#[tokio::test]
async fn a_jump_lands_in_every_pane_still_showing_the_buffer() {
    let _watchdog = Watchdog::start("a_jump_lands_in_every_pane_still_showing_the_buffer");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.rs");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let target = lattice_protocol::position::Position::new(30, 0);
    let _ = editor.open_buffer_at(Some(path.clone()), target, false, None, None);
    let id = editor.active_pane_buffer_id();
    press(&mut editor, "<C-w>v");
    let focused = editor.pane_tree.active().id;
    assert_eq!(
        editor
            .pane_tree
            .leaves()
            .iter()
            .filter(|l| l.buffer_id == id)
            .count(),
        2
    );

    feed(&path, lines(40));
    landed(&mut editor, id).await;
    assert_eq!(editor.cursor, target, "the focused pane");
    let other = editor
        .pane_tree
        .leaves()
        .iter()
        .find(|l| l.buffer_id == id && l.id != focused)
        .unwrap();
    assert_eq!(other.cursor, target, "and the one beside it");
    assert!(other.scroll > 0, "scrolled to it");
}

#[tokio::test]
async fn a_jump_is_left_behind_by_a_pane_that_moved_on() {
    let _watchdog = Watchdog::start("a_jump_is_left_behind_by_a_pane_that_moved_on");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.rs");
    let other = dir.path().join("other.txt");
    std::fs::write(&other, "other\n").unwrap();
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.open_buffer_at(
        Some(path.clone()),
        lattice_protocol::position::Position::new(30, 0),
        false,
        None,
        None,
    );
    let id = editor.active_pane_buffer_id();
    editor.set_open_grace(Duration::from_secs(5));
    let _ = editor.do_edit(Some(other.clone()), false);

    feed(&path, lines(40));
    landed(&mut editor, id).await;
    assert_eq!(
        editor.document.text(),
        "other\n",
        "the pane stays where it went"
    );
    let _ = editor.do_edit(Some(path.clone()), false);
    assert_eq!(editor.active_pane_buffer_id(), id);
    assert_eq!(
        editor.cursor,
        lattice_protocol::position::Position::ZERO,
        "the jump was left behind with the pane"
    );
}

#[test]
fn a_cursor_target_is_worked_out_against_the_text() {
    use lattice_host::dispatch::CursorTarget;
    use lattice_protocol::position::Position;
    let buffer = lattice_core::Buffer::from_text("  ab\nü x\n");
    assert_eq!(
        CursorTarget::Byte(Position::new(9, 9)).resolve(&buffer),
        Position::new(1, 4)
    );
    assert_eq!(
        CursorTarget::Char {
            line: 0,
            column: None
        }
        .resolve(&buffer),
        Position::new(0, 2),
        "the first non-blank"
    );
    assert_eq!(
        CursorTarget::Char {
            line: 1,
            column: Some(2)
        }
        .resolve(&buffer),
        Position::new(1, 2),
        "the second character, after a two-byte one"
    );
    assert_eq!(
        CursorTarget::Utf16 {
            line: 1,
            character: 2
        }
        .resolve(&buffer),
        Position::new(1, 3)
    );
}

#[tokio::test]
async fn a_jump_lands_behind_the_command_line_and_stays_when_it_closes() {
    let _watchdog =
        Watchdog::start("a_jump_lands_behind_the_command_line_and_stays_when_it_closes");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.rs");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let target = lattice_protocol::position::Position::new(30, 0);
    let _ = editor.open_buffer_at(Some(path.clone()), target, false, None, None);
    let id = editor.active_pane_buffer_id();

    press(&mut editor, ":");
    feed(&path, lines(40));
    landed(&mut editor, id).await;
    press(&mut editor, "<Esc>");
    assert_eq!(editor.active_pane_buffer_id(), id);
    assert_eq!(
        editor.cursor, target,
        "closing the `:` line restores the jump"
    );
    assert!(editor.scroll > 0);
}

#[tokio::test]
async fn a_jump_lands_in_a_pane_on_another_tab() {
    let _watchdog = Watchdog::start("a_jump_lands_in_a_pane_on_another_tab");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.rs");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let target = lattice_protocol::position::Position::new(30, 0);
    let _ = editor.open_buffer_at(Some(path.clone()), target, false, None, None);
    let id = editor.active_pane_buffer_id();
    press(&mut editor, ":tabnew<CR>");
    assert_ne!(
        editor.active_pane_buffer_id(),
        id,
        "a new tab, on another buffer"
    );

    feed(&path, lines(40));
    landed(&mut editor, id).await;
    press(&mut editor, "gT");
    assert_eq!(editor.active_pane_buffer_id(), id);
    assert_eq!(editor.cursor, target);
}

#[tokio::test]
async fn a_jump_that_opens_nothing_leaves_a_loading_buffer_alone() {
    let _watchdog = Watchdog::start("a_jump_that_opens_nothing_leaves_a_loading_buffer_alone");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.rs");
    let binary = dir.path().join("binary.rs");
    std::fs::write(&binary, b"\xff\xfe not utf-8").unwrap();
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();

    // Read within its grace and found not to be text: nothing opens.
    editor.set_open_grace(Duration::from_secs(5));
    let _ = editor.jump_to_file_line_col(&binary, 30, 0);
    assert_eq!(editor.active_pane_buffer_id(), id);

    feed(&path, lines(40));
    landed(&mut editor, id).await;
    assert_eq!(
        editor.cursor,
        lattice_protocol::position::Position::ZERO,
        "the line was the other file's"
    );
}

/// Open `path`, a pipe, for writing without waiting for a reader: `None`
/// until something has it open to read.
fn writer_if_read(path: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(target_os = "linux")]
    const O_NONBLOCK: i32 = 0o4000;
    #[cfg(not(target_os = "linux"))]
    const O_NONBLOCK: i32 = 0x0004;
    std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
        .ok()
}

#[tokio::test]
async fn a_layout_reads_its_files_together_under_one_grace() {
    use lattice_core::ui::layout::{
        ApplyTarget, LayoutSpec, NodeSpec, PaneContent, PaneSpec, SizedNode, TabSpec,
    };
    let _watchdog = Watchdog::start("a_layout_reads_its_files_together_under_one_grace");
    let dir = tempfile::tempdir().unwrap();
    let first = pipe(dir.path(), "first.txt");
    let second = pipe(dir.path(), "second.txt");
    let mut editor = editor();
    // Generous, so a starved feeder thread cannot run past it: what is
    // tested is the order the reads start in, not how long they take.
    editor.set_open_grace(Duration::from_secs(10));

    // The second file answers only once something is reading it, and the
    // first only after the second. Read one open at a time, the first would
    // wait out its whole grace for an answer that comes after the second's
    // read starts, and show loading. Read together, both answer at once.
    let feeder = {
        let (first, second) = (first.clone(), second.clone());
        std::thread::spawn(move || {
            for (path, text) in [(second, "second\n"), (first, "first\n")] {
                let deadline = std::time::Instant::now() + Duration::from_secs(20);
                let mut file = loop {
                    if let Some(file) = writer_if_read(&path) {
                        break file;
                    }
                    assert!(std::time::Instant::now() < deadline, "no reader came");
                    std::thread::sleep(Duration::from_millis(5));
                };
                std::io::Write::write_all(&mut file, text.as_bytes()).unwrap();
            }
        })
    };
    let leaf = |path: &PathBuf| SizedNode {
        size: None,
        node: NodeSpec::Pane(PaneSpec::new(PaneContent::File(path.clone()))),
    };
    let spec = LayoutSpec {
        tabs: vec![TabSpec {
            label: None,
            root: NodeSpec::Split {
                orientation: lattice_core::ui::pane::SplitOrientation::Vertical,
                children: vec![leaf(&first), leaf(&second)],
            },
        }],
    };
    let report = editor.apply_layout(&spec, ApplyTarget::CurrentTab).unwrap();
    feeder.join().unwrap();
    assert!(report.problems.is_empty(), "{:?}", report.problems);

    let shown: Vec<BufferId> = editor
        .pane_tree
        .leaves()
        .iter()
        .map(|l| l.buffer_id)
        .collect();
    for (buffer, text) in shown.iter().zip(["first\n", "second\n"]) {
        assert!(!editor.is_loading(*buffer), "read within the one grace");
        let filled = editor.buffers.document_handle(*buffer).map(|h| h.text());
        assert_eq!(filled.as_deref(), Some(text));
    }
}

#[tokio::test]
async fn a_file_a_placement_rule_opens_is_read_off_the_actor_too() {
    use lattice_core::ui::display::{DisplayContent, DisplaySource, Placement};
    let _watchdog = Watchdog::start("a_file_a_placement_rule_opens_is_read_off_the_actor_too");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "exported.txt");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.display(lattice_host::placement::DisplayRequest {
        content: DisplayContent::File(path.clone()).into(),
        source: DisplaySource::new("test"),
        fallback: Placement::Split {
            orientation: lattice_core::ui::pane::SplitOrientation::Vertical,
        },
        focus: true,
    });
    let id = editor.active_pane_buffer_id();
    assert_eq!(
        editor.pane_tree.leaves().len(),
        2,
        "in the split the request asked for"
    );
    assert!(editor.is_loading(id), "opened as `:e` opens, off the actor");

    feed(&path, b"exported\n");
    landed(&mut editor, id).await;
    assert_eq!(editor.document.text(), "exported\n");
}

/// Open `path`, a regular file holding `text`, then put a pipe where it was,
/// so the next read of the path waits for [`feed`].
fn open_then_slow(editor: &mut Editor, path: &Path, text: &str) -> BufferId {
    std::fs::write(path, text).unwrap();
    let _ = editor.do_edit(Some(path.to_path_buf()), false);
    let id = editor.active_pane_buffer_id();
    assert!(!editor.is_loading(id));
    std::fs::remove_file(path).unwrap();
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "mkfifo failed");
    id
}

#[tokio::test]
async fn a_slow_reload_keeps_the_buffer_and_its_text_until_the_file_arrives() {
    let _watchdog =
        Watchdog::start("a_slow_reload_keeps_the_buffer_and_its_text_until_the_file_arrives");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    let mut editor = editor();
    let id = open_then_slow(&mut editor, &path, "a\nb\nc\nd\n");
    editor.cursor = lattice_protocol::position::Position::new(2, 0);
    editor.set_open_grace(Duration::ZERO);

    let outcome = editor.do_edit(None, true);
    assert!(matches!(outcome, DoEditOutcome::Reloaded(_)));
    assert_eq!(editor.active_pane_buffer_id(), id, "the buffer it was in");
    assert_eq!(
        editor.document.text(),
        "a\nb\nc\nd\n",
        "the earlier text stays up"
    );
    assert!(
        read_only(&editor, id),
        "an edit now would be lost to the read"
    );
    assert!(
        says(&editor, id, "reading lib.rs again"),
        "{:?}",
        rows(&editor, id)
    );
    assert_eq!(major(&editor, id).as_deref(), Some("rust-mode"));

    feed(&path, b"w\nx\ny\nz\nq\n");
    landed(&mut editor, id).await;

    assert_eq!(editor.active_pane_buffer_id(), id);
    assert_eq!(editor.document.text(), "w\nx\ny\nz\nq\n");
    assert!(!editor.document.dirty(), "a read is not an edit");
    assert!(!read_only(&editor, id));
    assert!(!says(&editor, id, "again"), "{:?}", rows(&editor, id));
    assert_eq!(major(&editor, id).as_deref(), Some("rust-mode"));
    assert_eq!(editor.cursor.line, 2, "a reload is not a jump");
    let echo = editor.last_message.as_ref().map(|m| m.text.clone());
    assert!(
        echo.as_deref().is_some_and(|t| t.ends_with("reloaded")),
        "{echo:?}"
    );
}

#[tokio::test]
async fn a_reload_is_announced_as_a_change_not_as_a_second_open() {
    let _watchdog = Watchdog::start("a_reload_is_announced_as_a_change_not_as_a_second_open");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, "before\n").unwrap();
    let mut editor = editor();
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();
    let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
    editor.event_bus.subscribe(
        lattice_runtime::EventFilter::kinds(vec![
            lattice_protocol::event::EventKind::DocumentChanged,
            lattice_protocol::event::EventKind::DocumentOpened,
        ]),
        lattice_runtime::SubscriptionTarget::Channel(tx),
    );

    std::fs::write(&path, "after\n").unwrap();
    // Read within its grace: finished when it returns.
    let outcome = editor.do_edit(None, true);
    assert!(matches!(outcome, DoEditOutcome::Reloaded(_)));
    assert_eq!(editor.active_pane_buffer_id(), id, "the buffer it was in");
    assert_eq!(editor.document.text(), "after\n");

    let (mut changed, mut opened) = (false, false);
    while let Ok(event) = events.try_recv() {
        match event {
            lattice_protocol::Event::DocumentChanged { edits, .. } => {
                changed |= edits
                    .iter()
                    .any(|e| e.replaced_text == "before\n" && e.inserted_text == "after\n");
            }
            lattice_protocol::Event::DocumentOpened { .. } => opened = true,
            _ => {}
        }
    }
    assert!(changed, "the whole text is replaced by the file's");
    assert!(!opened, "the buffer was not opened again");
}

#[tokio::test]
async fn a_reload_whose_read_fails_goes_back_to_the_text_it_had() {
    let _watchdog = Watchdog::start("a_reload_whose_read_fails_goes_back_to_the_text_it_had");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    let mut editor = editor();
    let id = open_then_slow(&mut editor, &path, "kept\n");
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(None, true);
    assert!(editor.is_loading(id));

    feed(&path, b"\xff\xfe not utf-8");
    landed(&mut editor, id).await;

    assert_eq!(editor.document.text(), "kept\n");
    assert!(
        !read_only(&editor, id),
        "the text is the file's as last read, so it may be edited"
    );
    assert!(!says(&editor, id, "again"), "{:?}", rows(&editor, id));
    let echo = editor.last_message.as_ref().map(|m| m.text.clone());
    assert!(
        echo.as_deref().is_some_and(|t| t.starts_with("open error")),
        "{echo:?}"
    );
}

#[tokio::test]
async fn reading_again_a_file_that_could_not_be_read_opens_it_or_stays_read_only() {
    let _watchdog =
        Watchdog::start("reading_again_a_file_that_could_not_be_read_opens_it_or_stays_read_only");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "lib.rs");
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();
    feed(&path, b"\xff\xfe not utf-8");
    landed(&mut editor, id).await;
    assert!(read_only(&editor, id));

    // Read again and failed again: still nothing of the file's to write.
    let _ = editor.do_edit(None, true);
    feed(&path, b"\xff\xfe still not");
    landed(&mut editor, id).await;
    assert_eq!(editor.document.text(), "");
    assert!(
        read_only(&editor, id),
        "a `:w` now would overwrite the file with nothing"
    );
    assert!(
        says(&editor, id, "could not read lib.rs"),
        "{:?}",
        rows(&editor, id)
    );

    // Read again and it works: opened, as the first read would have been.
    let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
    editor.event_bus.subscribe(
        lattice_runtime::EventFilter::kinds(vec![
            lattice_protocol::event::EventKind::DocumentOpened,
        ]),
        lattice_runtime::SubscriptionTarget::Channel(tx),
    );
    let _ = editor.do_edit(None, true);
    assert!(
        says(&editor, id, "loading lib.rs"),
        "{:?}",
        rows(&editor, id)
    );
    feed(&path, b"fn main() {}\n");
    landed(&mut editor, id).await;
    assert_eq!(editor.active_pane_buffer_id(), id);
    assert_eq!(editor.document.text(), "fn main() {}\n");
    assert!(!read_only(&editor, id));
    assert_eq!(major(&editor, id).as_deref(), Some("rust-mode"));
    assert!(
        matches!(
            events.try_recv(),
            Ok(lattice_protocol::Event::DocumentOpened { .. })
        ),
        "what follows open files is told this one opened"
    );
}

#[tokio::test]
async fn a_forced_reload_drops_unsaved_edits_in_the_same_buffer() {
    let _watchdog = Watchdog::start("a_forced_reload_drops_unsaved_edits_in_the_same_buffer");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, "on disk\n").unwrap();
    let mut editor = editor();
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();
    press(&mut editor, "Ochanged<Esc>");
    assert!(editor.document.dirty());

    assert!(matches!(editor.do_edit(None, false), DoEditOutcome::Failed));
    assert!(matches!(
        editor.do_edit(None, true),
        DoEditOutcome::Reloaded(_)
    ));
    assert_eq!(editor.active_pane_buffer_id(), id);
    assert_eq!(editor.document.text(), "on disk\n");
    assert!(!editor.document.dirty(), "the buffer is the file again");
}

#[tokio::test]
async fn a_jump_into_a_file_being_read_again_lands_at_once() {
    let _watchdog = Watchdog::start("a_jump_into_a_file_being_read_again_lands_at_once");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    let mut editor = editor();
    let text: String = (0..10).map(|i| format!("line {i}\n")).collect();
    let id = open_then_slow(&mut editor, &path, &text);
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(None, true);
    assert!(editor.is_loading(id));

    let _ = editor.jump_to_file_line_col(&path, 4, 0);
    assert_eq!(editor.cursor.line, 4, "the text it lands in is there");

    feed(&path, lines(40));
    landed(&mut editor, id).await;
    assert_eq!(editor.cursor.line, 4, "and the read keeps it");
}

#[tokio::test]
async fn autoread_waits_for_a_read_that_is_out() {
    let _watchdog = Watchdog::start("autoread_waits_for_a_read_that_is_out");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    let mut editor = editor();
    editor
        .config
        .set_typed::<lattice_config::core_options::Autoread>(true)
        .unwrap();
    let id = open_then_slow(&mut editor, &path, "before\n");
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(None, true);

    // The change a watcher would report while the read is out. Acting on it
    // now would read the slow file on the editor's thread.
    editor.autoread_pending.insert(
        id,
        lattice_host::autoread::AutoreadChange {
            path: path.clone(),
            kind: lattice_host::autoread::AutoreadChangeKind::Modified,
        },
    );
    let _ = editor.drain_autoread_changes();
    assert!(
        editor.autoread_pending.contains_key(&id),
        "the change waits for the read"
    );

    // The read gets "after", and the file is written again once it has:
    // the change autoread holds is that later write. The watcher is stopped
    // first, so nothing reports the write again and the held change is the
    // only word of it.
    if let Some(watcher) = editor.autoread_watcher.take() {
        watcher.shutdown();
    }
    editor.autoread_changes = None;
    let fifo = path.clone();
    std::thread::spawn(move || std::fs::write(fifo, b"after\n").unwrap())
        .join()
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, "later\n").unwrap();
    landed(&mut editor, id).await;
    // The fill stored what it read; the held change, weighed against that,
    // reads the file again.
    landed(&mut editor, id).await;
    assert_eq!(
        editor.document.text(),
        "later\n",
        "a write made while the read was out is not lost"
    );
}

/// `editor` with autoread on and its watcher stopped: the test says what
/// changed, so nothing else reports it.
fn autoread_by_hand(editor: &mut Editor) {
    editor
        .config
        .set_typed::<lattice_config::core_options::Autoread>(true)
        .unwrap();
}

fn report_change(editor: &mut Editor, buffer: BufferId, path: &Path) {
    if let Some(watcher) = editor.autoread_watcher.take() {
        watcher.shutdown();
    }
    editor.autoread_changes = None;
    editor.autoread_pending.insert(
        buffer,
        lattice_host::autoread::AutoreadChange {
            path: path.to_path_buf(),
            kind: lattice_host::autoread::AutoreadChangeKind::Modified,
        },
    );
}

#[tokio::test]
async fn autoread_reads_a_changed_file_off_the_actor() {
    let _watchdog = Watchdog::start("autoread_reads_a_changed_file_off_the_actor");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    let mut editor = editor();
    autoread_by_hand(&mut editor);
    let id = open_then_slow(&mut editor, &path, "before\n");
    editor.set_open_grace(Duration::ZERO);
    report_change(&mut editor, id, &path);

    let _ = editor.drain_autoread_changes();
    assert!(editor.is_checking(id), "the read is out, the editor is not");
    assert_eq!(editor.document.text(), "before\n");
    assert!(!read_only(&editor, id), "a check does not stop typing");

    feed(&path, b"after\n");
    landed(&mut editor, id).await;
    assert_eq!(editor.active_pane_buffer_id(), id);
    assert_eq!(editor.document.text(), "after\n");
    assert!(!editor.document.dirty());
    let echo = editor.last_message.as_ref().map(|m| m.text.clone());
    assert!(
        echo.as_deref().is_some_and(|t| t.ends_with("reloaded")),
        "{echo:?}"
    );
}

#[tokio::test]
async fn autoread_weighs_a_slow_change_against_edits_made_meanwhile() {
    let _watchdog = Watchdog::start("autoread_weighs_a_slow_change_against_edits_made_meanwhile");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    let mut editor = editor();
    autoread_by_hand(&mut editor);
    let id = open_then_slow(&mut editor, &path, "before\n");
    editor.set_open_grace(Duration::ZERO);
    report_change(&mut editor, id, &path);
    let _ = editor.drain_autoread_changes();
    assert!(editor.is_checking(id));

    press(&mut editor, "Oours<Esc>");
    assert!(editor.document.dirty(), "typed while the read was out");

    feed(&path, b"theirs\n");
    landed(&mut editor, id).await;
    assert!(
        editor.autoread_conflict_open.contains(&id),
        "unsaved edits and a changed file: a resolver, not a reload"
    );
    let ours = editor.buffers.document_handle(id).map(|h| h.text());
    assert_eq!(
        ours.as_deref(),
        Some("ours\nbefore\n"),
        "the edits are kept"
    );
}

fn ex(editor: &mut Editor, line: &str) {
    let mut out = lattice_host::dispatch::DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
}

#[tokio::test]
async fn a_save_made_while_autoread_reads_is_not_undone_by_the_read() {
    let _watchdog = Watchdog::start("a_save_made_while_autoread_reads_is_not_undone_by_the_read");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    let held = dir.path().join("held");
    let mut editor = editor();
    autoread_by_hand(&mut editor);
    let id = open_then_slow(&mut editor, &path, "before\n");
    std::fs::hard_link(&path, &held).unwrap();
    editor.set_open_grace(Duration::ZERO);
    report_change(&mut editor, id, &path);
    let _ = editor.drain_autoread_changes();
    assert!(editor.is_checking(id));

    // Once the check is reading the pipe, the path becomes a plain file
    // again and the user saves over it.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut writer = loop {
        if let Some(file) = writer_if_read(&held) {
            break file;
        }
        assert!(std::time::Instant::now() < deadline, "the check never read");
        std::thread::sleep(Duration::from_millis(5));
    };
    std::fs::remove_file(&path).unwrap();
    press(&mut editor, "Oours<Esc>");
    ex(&mut editor, "w");
    assert!(!editor.document.dirty(), "saved");

    // The check's read then gets what the file held before the save.
    std::io::Write::write_all(&mut writer, b"external\n").unwrap();
    drop(writer);
    landed(&mut editor, id).await;
    assert_eq!(
        editor.document.text(),
        "ours\nbefore\n",
        "the buffer is what was saved"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "ours\nbefore\n",
        "and so is the file"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_read_fingerprints_the_file_as_it_was_before_the_read() {
    let _watchdog = Watchdog::start("a_read_fingerprints_the_file_as_it_was_before_the_read");
    let dir = tempfile::tempdir().unwrap();
    let path = pipe(dir.path(), "slow.txt");
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let mut editor = editor();
    editor.set_open_grace(Duration::ZERO);
    let _ = editor.do_edit(Some(path.clone()), false);
    let id = editor.active_pane_buffer_id();

    // Writing a pipe moves its mtime, as a write landing during a read of
    // a file would. The fingerprint must carry the stat from before, so
    // autoread's pre-gate sees that write as a change, not as what was read.
    feed(&path, b"text\n");
    landed(&mut editor, id).await;
    assert!(
        std::fs::metadata(&path).unwrap().modified().unwrap() > before,
        "the write moved the mtime"
    );
    assert_eq!(
        editor.on_disk_fingerprints.get(&id).and_then(|fp| fp.mtime),
        Some(before)
    );
}
