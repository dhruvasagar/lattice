//! Oil scenarios: `:w` in a listing applies it to the directory and lists the
//! directory again.
//!
//! The apply is oil-mode's write action; the re-list after it is an
//! `Effect::OilNavigate` each peer applies. A host test sees the first half
//! only, so the whole round trip is here, through each peer's keys.

use super::completion::temp_dir;
use super::{PeerUnderTest, boot, press, text};

/// `:w` renames on disk, lists the directory again in its order, and leaves
/// the cursor on the entry it was on, which the sort may have moved.
pub fn oil_w_applies_the_listing_and_lists_the_directory_again<P: PeerUnderTest>() {
    let dir = temp_dir("oil-write");
    std::fs::write(dir.join("a.txt"), "kept\n").expect("a.txt");
    std::fs::write(dir.join("b.txt"), "").expect("b.txt");
    let mut peer = boot::<P>("");
    press(&mut peer, &format!(":oil {}<CR>", dir.display()));
    assert_eq!(text(&peer), "a.txt\nb.txt", "the listing opened");

    // `r`, not `cc`: oil's invocation runner keeps the edit of a change but
    // drops its switch to Insert, which is a separate bug.
    press(&mut peer, "ggrc");
    assert_eq!(text(&peer), "c.txt\nb.txt", "the listing edited");
    press(&mut peer, ":w<CR>");

    let on_disk = || {
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .expect("the directory")
            .map(|e| {
                e.expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    };
    assert_eq!(
        on_disk(),
        ["b.txt", "c.txt"],
        "the rename happened; the listing reads {:?}",
        text(&peer)
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("c.txt")).expect("c.txt"),
        "kept\n",
        "a rename keeps the file's content"
    );
    assert_eq!(
        text(&peer),
        "b.txt\nc.txt",
        "listed again from the disk, in its order"
    );
    assert_eq!(
        peer.editor().cursor.line,
        1,
        "the cursor follows its entry, not its line number"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
