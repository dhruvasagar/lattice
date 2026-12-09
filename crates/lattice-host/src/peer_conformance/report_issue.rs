//! `:report-issue` scenarios: the draft opens with the `:version` page, and
//! writing it opens GitHub's new-issue page pre-filled from the draft.
//!
//! Every scenario puts a recorder in place of the system's handler, so what
//! would have opened is asserted and no browser starts on the machine
//! running the tests.

use std::sync::{Arc, Mutex};

use super::{PeerUnderTest, boot, press, text};
use crate::action::EchoLevel;
use crate::external_opener::ExternalOpener;
use lattice_mode::BufferStore;
use lattice_mode::modes::report_issue::DRAFT_NAME;
use lattice_mode::modes::report_issue::browser::{PASTE_NOTE, URL_BUDGET, percent_encode};
use lattice_mode::modes::report_issue::draft::ENVIRONMENT_MARKER;

/// A peer whose system handler records what it was asked to open.
fn recording<P: PeerUnderTest>() -> (P, Arc<Mutex<Vec<String>>>) {
    let mut peer = boot::<P>("scratch\n");
    let opened = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&opened);
    peer.editor_mut().external_opener = ExternalOpener::new(move |target| {
        recorded
            .lock()
            .expect("the record")
            .push(target.to_string());
        true
    });
    (peer, opened)
}

fn opened(record: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    record.lock().expect("the record").clone()
}

fn in_the_draft<P: PeerUnderTest>(peer: &P) -> bool {
    let draft = peer.editor().buffers.find_by_name(DRAFT_NAME);
    draft.is_some() && draft == Some(peer.editor().active_pane_buffer_id())
}

fn message<P: PeerUnderTest>(peer: &P) -> (EchoLevel, String) {
    let m = peer
        .editor()
        .last_message
        .as_ref()
        .expect("something was said");
    (m.level, m.text.clone())
}

/// `:report-issue <text>` opens the draft with the text where the caret
/// waits, and the `:version` page folded in below it.
pub fn report_issue_opens_a_draft_with_the_text_and_the_version_page<P: PeerUnderTest>() {
    let (mut peer, _) = recording::<P>();

    press(&mut peer, ":report-issue Folding crashes<CR>");

    assert!(in_the_draft(&peer), "the draft is the active buffer");
    let draft = text(&peer);
    assert!(draft.contains(ENVIRONMENT_MARKER), "{draft}");
    assert!(draft.contains("### Lattice "), "the page, demoted: {draft}");
    let caret = peer.editor().cursor.line as usize;
    assert_eq!(draft.lines().nth(caret), Some("Folding crashes"));
}

/// `:w` opens the new-issue page with the title and body in its address,
/// and keeps the draft: whether the page was submitted is the browser's to
/// know.
pub fn w_in_the_draft_opens_the_prefilled_page_and_keeps_it<P: PeerUnderTest>() {
    let (mut peer, record) = recording::<P>();
    press(&mut peer, ":report-issue Crash on za<CR>");

    press(&mut peer, ":w<CR>");

    let urls = opened(&record);
    assert_eq!(urls.len(), 1, "one page opened: {urls:?}");
    assert!(
        urls[0].starts_with(
            "https://github.com/dhruvasagar/lattice/issues/new?title=Crash%20on%20za&body="
        ),
        "{}",
        urls[0]
    );
    assert!(urls[0].contains(&percent_encode(ENVIRONMENT_MARKER)));
    assert!(in_the_draft(&peer), "the draft stays open");
    assert_eq!(message(&peer).0, EchoLevel::Info);
}

/// Where nothing can open the page, the echo line says so rather than
/// claiming it opened, and the draft stays.
pub fn a_page_nothing_can_open_is_said_and_the_draft_kept<P: PeerUnderTest>() {
    let (mut peer, _) = recording::<P>();
    peer.editor_mut().external_opener = ExternalOpener::new(|_| false);
    press(&mut peer, ":report-issue Crash on za<CR>");

    press(&mut peer, ":w<CR>");

    let (level, said) = message(&peer);
    assert_eq!(level, EchoLevel::Warn);
    assert!(
        said.starts_with("could not open https://github.com/"),
        "{said}"
    );
    assert!(in_the_draft(&peer), "the draft stays");
}

/// A report too long for the address goes on the clipboard, and the page
/// opens with a note asking for it to be pasted.
pub fn a_report_over_the_budget_goes_on_the_clipboard<P: PeerUnderTest>() {
    let (mut peer, record) = recording::<P>();
    press(&mut peer, ":report-issue Crash<CR>");
    let long = "x".repeat(URL_BUDGET);
    press(&mut peer, &format!("jo{long}<Esc>"));

    press(&mut peer, ":w<CR>");

    let urls = opened(&record);
    assert_eq!(urls.len(), 1);
    assert!(
        urls[0].ends_with(&percent_encode(PASTE_NOTE)),
        "{}",
        urls[0]
    );
    let clipboard = peer
        .editor()
        .services
        .get::<lattice_core::ClipboardHandle>()
        .expect("boot registers a clipboard")
        .read()
        .unwrap_or_default();
    assert!(
        clipboard.contains(&long),
        "the whole body is on the clipboard"
    );
    assert!(message(&peer).1.contains("clipboard"));
}

/// A draft with nothing written is refused and kept, and `:wq` neither
/// closes it nor quits.
pub fn an_empty_report_is_refused_and_kept<P: PeerUnderTest>() {
    let (mut peer, record) = recording::<P>();
    press(&mut peer, ":report-issue<CR>");

    press(&mut peer, ":wq<CR>");

    assert!(opened(&record).is_empty(), "nothing opened");
    assert_eq!(
        message(&peer),
        (
            EchoLevel::Error,
            "report-issue: write what went wrong first".to_string()
        )
    );
    assert!(in_the_draft(&peer), "the draft is kept");
    assert!(!peer.editor().should_quit, "`:wq` did not quit");
}

/// A second `:report-issue` shows the draft already open and keeps what it
/// holds; text given to it is not silently dropped.
pub fn a_second_report_issue_shows_the_open_draft_and_says_so<P: PeerUnderTest>() {
    let (mut peer, _) = recording::<P>();
    press(&mut peer, ":report-issue First<CR>");
    let first = text(&peer);
    let elsewhere = super::temp_path("report-issue-elsewhere");
    press(&mut peer, &format!(":e {}<CR>", elsewhere.display()));
    assert!(!in_the_draft(&peer), "precondition: elsewhere");

    press(&mut peer, ":report-issue Second<CR>");

    assert!(in_the_draft(&peer));
    assert_eq!(text(&peer), first, "not seeded again");
    let (level, said) = message(&peer);
    assert_eq!(level, EchoLevel::Warn);
    assert!(said.contains("not added"), "{said}");
}

/// `:report-issue-in-browser` outside the draft says where to run it.
pub fn report_issue_in_browser_outside_the_draft_is_an_error<P: PeerUnderTest>() {
    let (mut peer, record) = recording::<P>();

    press(&mut peer, ":report-issue-in-browser<CR>");

    assert!(opened(&record).is_empty());
    let (level, said) = message(&peer);
    assert_eq!(level, EchoLevel::Error);
    assert!(said.contains(":report-issue opens it"), "{said}");
}

/// The draft is markdown, so `C-c C-c` on a table realigns it, and
/// anywhere else submits.
///
/// The table is put from a register: typed in Insert, table-mode would
/// align each row as it went, and there would be nothing left to realign.
pub fn ctrl_c_ctrl_c_in_a_drafts_table_realigns_it_and_elsewhere_submits<P: PeerUnderTest>() {
    let (mut peer, record) = recording::<P>();
    press(&mut peer, ":report-issue Table trouble<CR>");
    peer.editor_mut().registers.insert(
        lattice_grammar::Register::Named('t'),
        crate::state::UnnamedRegister {
            content: "\n| a | bb |\n|---|---|\n| ccc | d |\n".to_string(),
            kind: lattice_grammar::YankKind::Linewise,
        },
    );
    peer.republish();
    press(&mut peer, "\"tpj");
    assert!(
        text(&peer).contains("\n| a | bb |\n"),
        "precondition: put as it was"
    );

    press(&mut peer, "<C-c><C-c>");

    assert!(opened(&record).is_empty(), "a table chord submits nothing");
    assert!(
        text(&peer).contains("| ccc | d  |"),
        "realigned: {}",
        text(&peer)
    );

    press(&mut peer, "gg<C-c><C-c>");

    assert_eq!(opened(&record).len(), 1, "outside the table it submits");
    assert!(in_the_draft(&peer));
}
