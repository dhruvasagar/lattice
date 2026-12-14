//! Turn-label styles: the `you:` and model labels a conversation projects,
//! styled by role, each on a full-width band.
//!
//! The labels come from the projection frame the drain publishes with the
//! text, so the styles cannot name a line the text does not have. A label is
//! styled only while its line still reads as the label: between the drain's
//! write and the next frame, a line that moved is left plain for that window
//! rather than painted as a turn it no longer opens.

use std::ops::Range;

use lattice_mode::{LineStyle, StyleContext, StyleSource, StyleSpan};
use lattice_theme::{ElementId, ElementName, ThemeRegistry};

use crate::conversation::model::Role;
use crate::conversation::tool_fold::FrameCell;

/// The elements a label takes, by role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabelElements {
    pub user: ElementId,
    pub assistant: ElementId,
    pub user_band: ElementId,
    pub assistant_band: ElementId,
}

impl LabelElements {
    /// The four `chat.turn.*` elements from the theme registry, which
    /// registers them at boot. `None` if any is missing.
    pub fn from_registry(theme: &dyn ThemeRegistry) -> Option<Self> {
        let id = |name: &'static str| theme.id(&ElementName::from_static(name));
        Some(Self {
            user: id("chat.turn.user")?,
            assistant: id("chat.turn.assistant")?,
            user_band: id("chat.turn.user.band")?,
            assistant_band: id("chat.turn.assistant.band")?,
        })
    }
}

/// Styles the turn labels of one conversation buffer.
#[derive(Debug)]
pub struct TurnLabelStyles {
    frames: FrameCell,
    elements: LabelElements,
}

impl TurnLabelStyles {
    pub fn new(frames: FrameCell, elements: LabelElements) -> Self {
        Self { frames, elements }
    }
}

impl StyleSource for TurnLabelStyles {
    fn version(&self) -> u64 {
        self.frames.generation()
    }

    fn styles(&self, cx: &StyleContext<'_>, lines: Range<u32>) -> Vec<LineStyle> {
        let Some(frame) = self.frames.latest() else {
            return Vec::new();
        };
        // Labels are in line order: start at the first one inside the window.
        let from = frame.labels.partition_point(|l| l.line < lines.start);
        frame.labels[from..]
            .iter()
            .take_while(|label| label.line < lines.end)
            .filter(|label| {
                cx.snapshot
                    .buffer
                    .line(label.line)
                    .is_some_and(|text| text.trim_end_matches(['\n', '\r']) == label.text)
            })
            .map(|label| {
                let (element, band) = match label.role {
                    Role::User => (self.elements.user, self.elements.user_band),
                    Role::Assistant => (self.elements.assistant, self.elements.assistant_band),
                };
                LineStyle {
                    line: label.line,
                    spans: vec![StyleSpan {
                        bytes: 0..label.text.len() as u32,
                        element,
                    }],
                    row: Some(band),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use crate::conversation::model::{Block, Conversation, Turn};
    use crate::conversation::projection::{ProjectionOptions, project_conversation_labelled};
    use crate::conversation::tool_fold::ProjectionFrame;
    use lattice_runtime::DocumentSnapshot;

    fn elements() -> LabelElements {
        LabelElements {
            user: ElementId(1),
            assistant: ElementId(2),
            user_band: ElementId(3),
            assistant_band: ElementId(4),
        }
    }

    fn turn(role: Role, text: &str) -> Turn {
        Turn {
            role,
            blocks: vec![Block::Text(text.to_string())],
        }
    }

    fn snapshot(text: &str) -> DocumentSnapshot {
        DocumentSnapshot::__bench_from_document(&lattice_core::Document::from_text(text))
    }

    fn cx(snapshot: &DocumentSnapshot) -> StyleContext<'_> {
        StyleContext {
            snapshot,
            code_block_lines: &[],
        }
    }

    /// A conversation projected and published, as the drain does it.
    fn published(conv: &Conversation) -> (FrameCell, String) {
        let frames = FrameCell::default();
        let projection = project_conversation_labelled(conv, &ProjectionOptions::default());
        frames.publish(ProjectionFrame {
            options: ProjectionOptions::default(),
            folds: projection.folds,
            labels: projection.labels,
        });
        (frames, projection.text)
    }

    fn conversation() -> Conversation {
        Conversation {
            turns: vec![
                turn(Role::User, "a question"),
                turn(Role::Assistant, "an answer\nover two lines"),
            ],
            assistant_label: Some("claude-x".to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn each_label_takes_its_roles_element_and_band() {
        let (frames, text) = published(&conversation());
        let styles = TurnLabelStyles::new(frames, elements());
        let snap = snapshot(&text);
        let got = styles.styles(&cx(&snap), 0..snap.buffer.rope_line_count());
        assert_eq!(got.len(), 2, "two turns, two labels: {got:?}");
        let user = &got[0];
        assert_eq!(snap.buffer.line(user.line).unwrap().trim_end(), "you:");
        assert_eq!(
            user.spans,
            vec![StyleSpan {
                bytes: 0..4,
                element: ElementId(1)
            }]
        );
        assert_eq!(user.row, Some(ElementId(3)));
        let model = &got[1];
        assert_eq!(
            snap.buffer.line(model.line).unwrap().trim_end(),
            "claude-x:"
        );
        assert_eq!(model.spans[0].bytes, 0.."claude-x:".len() as u32);
        assert_eq!(model.spans[0].element, ElementId(2));
        assert_eq!(model.row, Some(ElementId(4)));
    }

    #[test]
    fn only_the_labels_inside_the_window_are_answered() {
        let (frames, text) = published(&conversation());
        let styles = TurnLabelStyles::new(frames, elements());
        let snap = snapshot(&text);
        let model_line = styles.styles(&cx(&snap), 0..100)[1].line;
        let got = styles.styles(&cx(&snap), 1..model_line);
        assert!(got.is_empty(), "the body lines hold no label: {got:?}");
        assert_eq!(
            styles.styles(&cx(&snap), model_line..model_line + 1).len(),
            1
        );
    }

    #[test]
    fn a_line_that_no_longer_reads_as_its_label_is_left_plain() {
        let (frames, text) = published(&conversation());
        let styles = TurnLabelStyles::new(frames, elements());
        // The text moved on and the frame has not caught up: line 0 is now a
        // body line, so styling it as `you:` would paint the wrong row.
        let moved = format!("inserted\n{text}");
        let snap = snapshot(&moved);
        let got = styles.styles(&cx(&snap), 0..100);
        assert!(got.iter().all(|s| s.line != 0), "{got:?}");
    }

    #[test]
    fn a_new_frame_moves_the_version() {
        let (frames, _) = published(&conversation());
        let styles = TurnLabelStyles::new(frames.clone(), elements());
        let before = styles.version();
        frames.publish(ProjectionFrame::default());
        assert_ne!(
            styles.version(),
            before,
            "the worker must rebuild the styled rows"
        );
    }

    #[test]
    fn a_queued_prompt_is_labelled_as_the_users() {
        let mut conv = conversation();
        conv.queued.push("next".to_string());
        let (frames, text) = published(&conv);
        let styles = TurnLabelStyles::new(frames, elements());
        let snap = snapshot(&text);
        let queued = styles
            .styles(&cx(&snap), 0..100)
            .into_iter()
            .find(|s| snap.buffer.line(s.line).unwrap().trim_end() == "you (queued):")
            .expect("the queued label is styled");
        assert_eq!(queued.spans[0].element, ElementId(1));
        assert_eq!(queued.row, Some(ElementId(3)));
    }
}
