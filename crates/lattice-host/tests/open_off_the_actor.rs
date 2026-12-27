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
/// wake, then a tick. No key is pressed.
async fn landed(editor: &mut Editor, buffer: BufferId) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while editor.is_loading(buffer) {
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
