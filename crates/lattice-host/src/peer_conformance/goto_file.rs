//! `gf`, `gF`, `<C-w>f` and `gx` scenarios: the file or URL named in the
//! text opens, in lattice or with the system's handler.
//!
//! Every scenario puts a recorder in place of the system's handler, so what
//! would have opened is asserted and nothing opens on the machine running
//! the tests.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::completion::{settle_woken, temp_dir};
use super::{PeerUnderTest, boot, press};
use crate::action::EchoLevel;
use crate::external_opener::ExternalOpener;
use lattice_protocol::position::Position;

/// A project (marked by `.git`) holding `files`, with `src/main.rs` holding
/// `main` and open in a peer. Returns the peer, the project root and what
/// the system's handler was asked to open.
fn project<P: PeerUnderTest>(
    tag: &str,
    main: &str,
    files: &[(&str, &[u8])],
) -> (P, PathBuf, Arc<Mutex<Vec<String>>>) {
    let root = temp_dir(tag);
    std::fs::create_dir_all(root.join(".git")).expect("the marker");
    for (name, bytes) in files
        .iter()
        .copied()
        .chain([("src/main.rs", main.as_bytes())])
    {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("its directory");
        std::fs::write(&path, bytes).expect("written");
    }
    let mut peer = boot::<P>("");
    let opened = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&opened);
    peer.editor_mut().external_opener = ExternalOpener::new(move |target| {
        recorded
            .lock()
            .expect("the record")
            .push(target.to_string());
        true
    });
    press(
        &mut peer,
        &format!(":e {}<CR>", root.join("src/main.rs").display()),
    );
    assert_eq!(
        path_of(&peer).as_deref(),
        Some(root.join("src/main.rs").as_path()),
        "precondition: main.rs is open"
    );
    (peer, root, opened)
}

fn path_of<P: PeerUnderTest>(peer: &P) -> Option<PathBuf> {
    peer.editor().document.path()
}

fn cursor<P: PeerUnderTest>(peer: &P) -> Position {
    peer.editor().cursor
}

fn message<P: PeerUnderTest>(peer: &P) -> Option<(EchoLevel, String)> {
    peer.editor()
        .last_message
        .as_ref()
        .map(|m| (m.level, m.text.clone()))
}

fn panes<P: PeerUnderTest>(peer: &P) -> usize {
    peer.editor().pane_tree.leaves().len()
}

fn opened(record: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    record.lock().expect("the record").clone()
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `gf` opens a name found beside the current file, and one found in the
/// project; `<C-o>` comes back from each.
pub fn gf_opens_the_file_named_under_the_cursor<P: PeerUnderTest>() {
    let (mut peer, root, _) = project::<P>(
        "gf-opens",
        "beside.rs\ndocs/guide.md\n",
        &[
            ("src/beside.rs", b"beside\n"),
            ("docs/guide.md", b"# Guide\n"),
        ],
    );

    press(&mut peer, "gf");
    assert_eq!(
        path_of(&peer),
        Some(root.join("src/beside.rs")),
        "beside the file"
    );
    press(&mut peer, "<C-o>");
    assert_eq!(
        path_of(&peer),
        Some(root.join("src/main.rs")),
        "<C-o> comes back"
    );
    assert_eq!(cursor(&peer).line, 0);

    press(&mut peer, "jgf");
    assert_eq!(
        path_of(&peer),
        Some(root.join("docs/guide.md")),
        "in the project"
    );
}

/// `gF` lands on the line and column written after the name; `gf` on the
/// same text opens the file at its top.
pub fn gf_with_a_line_lands_on_it<P: PeerUnderTest>() {
    let (mut peer, root, _) = project::<P>(
        "gf-line",
        "beside.rs:3:5\n",
        &[("src/beside.rs", b"one\ntwo\n    three = 3;\nfour\n")],
    );

    press(&mut peer, "gf");
    assert_eq!(path_of(&peer), Some(root.join("src/beside.rs")));
    assert_eq!(cursor(&peer).line, 0, "`gf` does not follow the line");

    press(&mut peer, "<C-o>gF");
    assert_eq!(path_of(&peer), Some(root.join("src/beside.rs")));
    assert_eq!(cursor(&peer), Position::new(2, 4), "line 3, column 5");
}

/// `gF` within the file already open moves the cursor; it does not reload
/// the file, which would refuse while it has changes.
pub fn gf_with_a_line_in_the_same_file_only_moves<P: PeerUnderTest>() {
    let (mut peer, root, _) = project::<P>("gf-same", "main.rs:3\nb\nc\n", &[]);

    press(&mut peer, "Ax<Esc>0gF");
    assert_eq!(path_of(&peer), Some(root.join("src/main.rs")));
    assert_eq!(cursor(&peer).line, 2);
    assert!(peer.editor().document.dirty(), "the change is still there");
}

/// `<C-w>f` opens the file in a new split, and the first pane keeps its own.
pub fn ctrl_w_f_opens_the_file_in_a_split<P: PeerUnderTest>() {
    let (mut peer, root, _) =
        project::<P>("gf-split", "beside.rs\n", &[("src/beside.rs", b"beside\n")]);

    press(&mut peer, "<C-w>f");
    assert_eq!(panes(&peer), 2);
    assert_eq!(path_of(&peer), Some(root.join("src/beside.rs")));
    press(&mut peer, "<C-w>w");
    assert_eq!(path_of(&peer), Some(root.join("src/main.rs")));
}

/// A name that is not found is an error and opens nothing: no new file, no
/// split, no jump to come back from.
pub fn gf_on_a_missing_name_opens_nothing<P: PeerUnderTest>() {
    let (mut peer, root, opened_externally) = project::<P>("gf-missing", "nowhere.rs\n", &[]);
    let jumps = peer.editor().jump_list.lock().len();

    for keys in ["gf", "gF", "<C-w>f"] {
        press(&mut peer, keys);
        assert_eq!(path_of(&peer), Some(root.join("src/main.rs")), "{keys}");
        assert_eq!(panes(&peer), 1, "{keys} leaves no split");
        assert_eq!(
            peer.editor().jump_list.lock().len(),
            jumps,
            "{keys} records no jump"
        );
        let (level, text) = message(&peer).expect("a message");
        assert_eq!(level, EchoLevel::Error, "{keys}");
        assert!(
            text.contains("can't find file \"nowhere.rs\""),
            "{keys}: {text}"
        );
    }
    assert!(opened(&opened_externally).is_empty());
}

/// A file that exists but is not text goes to the system's handler, and
/// lattice stays where it was, without the split `<C-w>f` made for it.
pub fn gf_hands_a_file_lattice_cannot_show_to_the_system<P: PeerUnderTest>() {
    let (mut peer, root, opened_externally) = project::<P>(
        "gf-binary",
        "../bundle.zip\n",
        &[("bundle.zip", &[0x50, 0x4b, 0x03, 0x04, 0xff, 0xfe, 0x00])],
    );
    let archive = shown(&root.join("bundle.zip"));

    press(&mut peer, "gf");
    assert_eq!(opened(&opened_externally), std::slice::from_ref(&archive));
    assert_eq!(path_of(&peer), Some(root.join("src/main.rs")));
    let (level, text) = message(&peer).expect("a message");
    assert_eq!(level, EchoLevel::Info);
    assert!(text.contains("system's handler"), "{text}");

    press(&mut peer, "<C-w>f");
    assert_eq!(opened(&opened_externally), [archive.clone(), archive]);
    assert_eq!(panes(&peer), 1, "the split is closed again");
    assert_eq!(path_of(&peer), Some(root.join("src/main.rs")));
}

/// `gx` hands a URL, or a file found as `gf` finds it, to the system's
/// handler; `gf` on a URL does the same.
pub fn gx_opens_the_url_or_file_under_the_cursor_with_the_system<P: PeerUnderTest>() {
    let (mut peer, root, opened_externally) = project::<P>(
        "gx",
        "https://example.com/page?q=1 beside.rs\n",
        &[("src/beside.rs", b"beside\n")],
    );

    press(&mut peer, "gx");
    press(&mut peer, "$gx");
    press(&mut peer, "0gf");
    assert_eq!(
        opened(&opened_externally),
        [
            "https://example.com/page?q=1".to_string(),
            // Joined a part at a time: compared as text, `join("src/beside.rs")`
            // keeps its `/` on Windows, where the found path has `\`.
            shown(&root.join("src").join("beside.rs")),
            "https://example.com/page?q=1".to_string(),
        ]
    );
    assert_eq!(
        path_of(&peer),
        Some(root.join("src/main.rs")),
        "lattice stays put"
    );
}

/// In Visual, the selection is the name, so a name with a space in it opens;
/// `gf` then leaves Visual, as in vim.
pub fn visual_gf_opens_the_selected_name<P: PeerUnderTest>() {
    let (mut peer, root, _) = project::<P>(
        "gf-visual",
        "my notes.md\nsee my notes.md:2\n",
        &[("src/my notes.md", b"one\ntwo\n")],
    );

    press(&mut peer, "v$gf");
    assert_eq!(
        path_of(&peer),
        Some(root.join("src/my notes.md")),
        "charwise"
    );
    assert!(
        !matches!(peer.editor().modal, lattice_grammar::ModalState::Visual(_)),
        "Visual is left"
    );

    press(&mut peer, "<C-o>Vgf");
    assert_eq!(
        path_of(&peer),
        Some(root.join("src/my notes.md")),
        "linewise"
    );

    press(&mut peer, "<C-o>j04lv$gF");
    assert_eq!(path_of(&peer), Some(root.join("src/my notes.md")));
    assert_eq!(cursor(&peer).line, 1, "a selected `:2` is the line");
}

/// A mode that means something else by `gx` keeps it: in an image's
/// viewer, `gx` opens the image, not a name in the (empty) text.
pub fn a_modes_own_gx_wins<P: PeerUnderTest>() {
    let (mut peer, root, opened_externally) =
        project::<P>("gx-viewer", "", &[("pic.png", b"\x89PNG\r\n\x1a\n")]);

    press(
        &mut peer,
        &format!(":e {}<CR>", root.join("pic.png").display()),
    );
    let viewer = lattice_mode::modes::viewer::ViewerMode::mode_id();
    assert!(
        settle_woken(&mut peer, |p| {
            let id = p.editor().active_pane_buffer_id();
            p.editor()
                .active_modes
                .get(&id)
                .is_some_and(|m| m.has_minor(viewer))
        }),
        "precondition: the image is in its viewer"
    );

    press(&mut peer, "gx");
    assert_eq!(opened(&opened_externally), [shown(&root.join("pic.png"))]);
}
