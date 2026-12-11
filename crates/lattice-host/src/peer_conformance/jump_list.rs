//! `<C-o>` / `<C-i>` / `<Tab>`: the jump list, through each peer's own input
//! loop. The count in `2<C-o>` is carried by the peer's loop, and `<Tab>` is
//! the key a terminal sends for `<C-i>`, so the walk is tested here as typed.

use std::path::PathBuf;

use super::completion::temp_dir;
use super::{PeerUnderTest, boot, press};

/// `name` with `text`, opened in a peer the way a user opens it, so it enters
/// a major mode and the minors that ride on it activate.
fn open<P: PeerUnderTest>(tag: &str, name: &str, text: &str) -> (P, PathBuf) {
    let dir = temp_dir(tag);
    let path = dir.join(name);
    std::fs::write(&path, text).expect("written");
    let mut peer = boot::<P>("");
    press(&mut peer, &format!(":e {}<CR>", path.display()));
    (peer, path)
}

fn ten_lines() -> String {
    (0..10).map(|i| format!("line {i}\n")).collect()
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

/// `<C-o>` goes back through the jumps, `<Tab>` forward, and a count steps
/// that many, stopping at the oldest.
pub fn ctrl_o_and_tab_walk_the_jumps_and_take_a_count<P: PeerUnderTest>() {
    let (mut peer, _path) = open::<P>("jl-walk", "notes.txt", &ten_lines());
    // Jumps from lines 0, 9 and 3.
    press(&mut peer, "G4Ggg");
    assert_eq!(line(&peer), 0, "precondition: back at the top");

    press(&mut peer, "<C-o>");
    assert_eq!(line(&peer), 3, "the first <C-o> goes where gg jumped from");
    press(&mut peer, "<C-o>");
    assert_eq!(line(&peer), 9);
    press(&mut peer, "<Tab>");
    assert_eq!(line(&peer), 3, "<Tab> walks forward");

    press(&mut peer, "2<C-o>");
    assert_eq!(line(&peer), 0, "2<C-o> steps two");
    press(&mut peer, "<C-o>");
    assert_eq!(line(&peer), 0);
    assert!(
        echo(&peer).contains("at start of jump list"),
        "got {:?}",
        echo(&peer)
    );
}

/// The jump list's `<Tab>` is a default: in a markdown table, table-mode's
/// `<Tab>` goes to the next cell instead.
pub fn tab_in_a_table_moves_to_the_next_cell_not_the_jump_list<P: PeerUnderTest>() {
    let (mut peer, _path) = open::<P>(
        "jl-table",
        "notes.md",
        "| a | b |\n|---|---|\n| 1 | 2 |\n\nline\n",
    );
    // A jump, then back, so a forward walk would have somewhere to go.
    press(&mut peer, "G<C-o>");
    assert_eq!(line(&peer), 0, "precondition: in the table's first row");
    let column = peer.editor().cursor.byte;

    press(&mut peer, "<Tab>");

    assert_eq!(line(&peer), 0, "still in the table, not at the jump");
    assert!(
        peer.editor().cursor.byte > column,
        "the cursor moved to the next cell: {:?}",
        echo(&peer)
    );
}

/// `<C-o>` from a help popup returns to the document spot it was opened from:
/// the keys work in buffers of every kind.
pub fn ctrl_o_from_help_returns_to_the_document<P: PeerUnderTest>() {
    let (mut peer, path) = open::<P>("jl-help", "notes.txt", &ten_lines());
    press(&mut peer, "5j:help buffers<CR>");
    assert!(
        peer.editor().popup_focused,
        "precondition: the help popup is focused"
    );

    press(&mut peer, "<C-o>");

    assert_eq!(peer.editor().document.path(), Some(path));
    assert_eq!(line(&peer), 5, "{:?}", echo(&peer));
}
