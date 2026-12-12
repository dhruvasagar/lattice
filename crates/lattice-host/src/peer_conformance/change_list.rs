//! `g;` / `g,` and `:history edits`: the change list, through each peer's
//! own input loop. The count in `3g;` is carried by the peer's loop, not by
//! the host, so this is the only place a counted walk can be tested.

use std::path::PathBuf;

use super::completion::temp_dir;
use super::{PeerUnderTest, boot, press};

/// `notes.txt` with ten lines, opened in a peer the way a user opens it, so
/// it enters a major mode and `change-list-mode` activates on it. Lines 0,
/// 4 and 8 are then changed with `x`, and the cursor goes back to the top.
fn three_changes<P: PeerUnderTest>(tag: &str) -> (P, PathBuf) {
    let dir = temp_dir(tag);
    let path = dir.join("notes.txt");
    let text: String = (0..10).map(|i| format!("line {i}\n")).collect();
    std::fs::write(&path, text).expect("written");
    let mut peer = boot::<P>("");
    press(&mut peer, &format!(":e {}<CR>", path.display()));
    press(&mut peer, "x4jx4jxgg");
    assert_eq!(line(&peer), 0, "precondition: back at the top");
    (peer, path)
}

fn line<P: PeerUnderTest>(peer: &P) -> u32 {
    peer.editor().cursor.line
}

fn echo<P: PeerUnderTest>(peer: &P) -> String {
    peer.editor()
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

/// `g;` goes to the newest change and on to older ones, `g,` comes back,
/// and a count steps that many, stopping at the oldest.
pub fn g_semicolon_walks_the_changes_and_takes_a_count<P: PeerUnderTest>() {
    let (mut peer, _path) = three_changes::<P>("cl-walk");

    press(&mut peer, "g;");
    assert_eq!(line(&peer), 8, "the first g; lands on the newest change");
    press(&mut peer, "g;");
    assert_eq!(line(&peer), 4);
    press(&mut peer, "g,");
    assert_eq!(line(&peer), 8);

    press(&mut peer, "2g;");
    assert_eq!(line(&peer), 0, "2g; steps two");
    press(&mut peer, "g;");
    assert_eq!(line(&peer), 0);
    assert!(
        echo(&peer).contains("at start of change list"),
        "got {:?}",
        echo(&peer)
    );
    press(&mut peer, "9g,");
    assert_eq!(line(&peer), 8, "a count past the newest stops there");
}

/// `x` on a line's last character records the column after the text it
/// left, where a Normal-mode cursor cannot rest. The cursor the `x` leaves on
/// the new last character is on that change, so the first `g;` goes past it
/// to the change before, rather than landing where the cursor already is.
pub fn a_change_at_the_end_of_a_line_is_where_the_cursor_rests<P: PeerUnderTest>() {
    let (mut peer, _path) = three_changes::<P>("cl-eol");
    // A fourth change: `x` on the last character of line 2, `line 2`.
    press(&mut peer, "2j$x");
    assert_eq!(
        (line(&peer), peer.editor().cursor.byte),
        (2, 4),
        "precondition: resting on the new last character"
    );

    press(&mut peer, "g;");
    assert_eq!(line(&peer), 8, "the first g; goes to the change before");
    press(&mut peer, "g,");
    assert_eq!(
        (line(&peer), peer.editor().cursor.byte),
        (2, 4),
        "g, comes back to rest on the line's last character: {:?}",
        echo(&peer)
    );
}

/// `:history edits` lists the changes newest first, and `<CR>` jumps to the
/// one picked.
pub fn history_edits_lists_the_changes_and_enter_jumps<P: PeerUnderTest>() {
    let (mut peer, path) = three_changes::<P>("cl-picker");

    press(&mut peer, ":history edits<CR>");
    let picker = peer
        .editor()
        .picker
        .as_ref()
        .unwrap_or_else(|| panic!("`:history edits` opens a picker: {:?}", echo(&peer)));
    assert_eq!(picker.candidates.len(), 3, "one row per change");

    // Newest first: the second row is the change on line 4.
    press(&mut peer, "<C-n><CR>");
    assert!(
        peer.editor().picker.is_none(),
        "accepting closes the picker"
    );
    assert_eq!(peer.editor().document.path(), Some(path));
    assert_eq!(line(&peer), 4);
}
