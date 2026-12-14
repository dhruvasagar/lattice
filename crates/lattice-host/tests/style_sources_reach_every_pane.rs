//! A mode's style source styles its buffer in every pane that shows it, and a
//! restyle reaches the screen without an edit.
//!
//! The style layer exists because the range-highlight path paints only the
//! active pane: a turn label or a table styled there would go plain the moment
//! focus moved. Building the styles into the display rows, from the same
//! snapshot as the text, is what puts them in every pane. These tests hold the
//! layer to that, and to the version contract: a source whose answer changes
//! moves its version, and the rows rebuild with no keystroke.

#![allow(clippy::unwrap_used)]

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use lattice_core::Document as CoreDocument;
use lattice_core::ui::pane::{PaneId, SplitOrientation};
use lattice_host::display_matrix::DisplayMatrix;
use lattice_host::editor::Editor;
use lattice_mode::{LineStyle, ModeId, StyleContext, StyleSource, StyleSourcesHandle, StyleSpan};
use lattice_theme::ElementId;

const LABEL: ElementId = ElementId(9001);
const BAND: ElementId = ElementId(9002);
const OTHER_BAND: ElementId = ElementId(9003);

/// Styles each line ending in `:` with `LABEL` on a row tint of `band`.
#[derive(Debug)]
struct Labels {
    band: AtomicU32,
    version: AtomicU64,
}

impl StyleSource for Labels {
    fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    fn styles(&self, cx: &StyleContext<'_>, lines: Range<u32>) -> Vec<LineStyle> {
        let band = ElementId(self.band.load(Ordering::Acquire));
        lines
            .filter_map(|l| {
                let text = cx.snapshot.buffer.line(l)?;
                text.ends_with(':').then(|| LineStyle {
                    line: l,
                    spans: vec![StyleSpan {
                        bytes: 0..text.len() as u32,
                        element: LABEL,
                    }],
                    row: Some(band),
                })
            })
            .collect()
    }
}

fn editor_with_two_panes() -> (Editor, [PaneId; 2]) {
    let mut editor = Editor::boot(CoreDocument::from_text("you:\nhello\nmodel:\nhi\n"));
    editor.viewport_height = 20;
    editor.pane_tree.split_active(SplitOrientation::Vertical);
    for leaf in editor.pane_tree.leaves_mut() {
        leaf.viewport_height = 20;
        leaf.viewport_width = 40;
    }
    let ids: Vec<PaneId> = editor.pane_tree.leaves().iter().map(|l| l.id).collect();
    (editor, [ids[0], ids[1]])
}

fn matrix(editor: &Editor, pane: PaneId) -> Option<Arc<DisplayMatrix>> {
    let cells = editor.render_state.load().cells.load_full();
    cells.display_matrix_for_pane(pane).map(|c| c.load_full())
}

/// The pane's published rows once `done` holds, or whatever is published
/// when the wait gives up; the caller's assertion then says why.
async fn settled(
    editor: &mut Editor,
    pane: PaneId,
    done: impl Fn(&DisplayMatrix) -> bool,
) -> Option<Arc<DisplayMatrix>> {
    for _ in 0..500 {
        if matrix(editor, pane).is_some_and(|m| done(&m)) {
            break;
        }
        editor.run_tick_pending();
        editor.publish_render_state();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    matrix(editor, pane)
}

fn tint(m: &DisplayMatrix, line: u32) -> Option<ElementId> {
    m.row_at_source_line(line).and_then(|r| r.row_tint)
}

#[tokio::test]
async fn a_style_source_styles_its_buffer_in_every_pane() {
    let (mut editor, panes) = editor_with_two_panes();
    let source = Arc::new(Labels {
        band: AtomicU32::new(BAND.0),
        version: AtomicU64::new(0),
    });
    let sources = editor.services.get::<StyleSourcesHandle>().unwrap();
    sources.set(editor.active_buffer_id(), ModeId::new("test-mode"), source);

    for pane in panes {
        let m = settled(&mut editor, pane, |m| tint(m, 0) == Some(BAND))
            .await
            .expect("the pane publishes rows");
        assert_eq!(tint(&m, 0), Some(BAND), "pane {pane:?}: the label's band");
        assert_eq!(tint(&m, 2), Some(BAND), "pane {pane:?}: the second label");
        assert_eq!(tint(&m, 1), None, "pane {pane:?}: a body line has no band");
        let label = m.row_at_source_line(0).unwrap();
        assert_eq!(
            label.runs.first().map(|r| r.style),
            Some(lattice_syntax::Style::Element(LABEL)),
            "pane {pane:?}: the label's text takes the source's element"
        );
    }
}

#[tokio::test]
async fn a_restyle_reaches_both_panes_without_an_edit() {
    let (mut editor, panes) = editor_with_two_panes();
    let source = Arc::new(Labels {
        band: AtomicU32::new(BAND.0),
        version: AtomicU64::new(0),
    });
    let sources = editor.services.get::<StyleSourcesHandle>().unwrap();
    sources.set(
        editor.active_buffer_id(),
        ModeId::new("test-mode"),
        source.clone(),
    );
    for pane in panes {
        settled(&mut editor, pane, |m| tint(m, 0) == Some(BAND)).await;
    }

    source.band.store(OTHER_BAND.0, Ordering::Release);
    source.version.fetch_add(1, Ordering::AcqRel);
    for pane in panes {
        let m = settled(&mut editor, pane, |m| tint(m, 0) == Some(OTHER_BAND))
            .await
            .unwrap();
        assert_eq!(
            tint(&m, 0),
            Some(OTHER_BAND),
            "pane {pane:?} rebuilt with the new answer"
        );
    }
}

#[tokio::test]
async fn removing_the_source_leaves_the_rows_plain() {
    let (mut editor, panes) = editor_with_two_panes();
    let source = Arc::new(Labels {
        band: AtomicU32::new(BAND.0),
        version: AtomicU64::new(0),
    });
    let sources = editor.services.get::<StyleSourcesHandle>().unwrap();
    let buffer = editor.active_buffer_id();
    let owner = ModeId::new("test-mode");
    let stamp = sources.set(buffer, owner, source);
    settled(&mut editor, panes[0], |m| tint(m, 0) == Some(BAND)).await;

    sources.remove(buffer, owner, stamp);
    for pane in panes {
        let m = settled(&mut editor, pane, |m| tint(m, 0).is_none())
            .await
            .unwrap();
        assert_eq!(tint(&m, 0), None, "pane {pane:?}");
        let label = m.row_at_source_line(0).unwrap();
        assert!(
            label
                .runs
                .iter()
                .all(|r| r.style != lattice_syntax::Style::Element(LABEL)),
            "pane {pane:?}: the label lost the source's element"
        );
    }
}
