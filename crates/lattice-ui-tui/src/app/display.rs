//! Showing output where the host chooses.
//!
//! Every host-chosen display (help, `:lsp-status`, hover, a producer's
//! buffer) reaches the host's one entry point, `Editor::display`, which
//! places it by the placement rules; [`App::display`] is the peer's door to
//! it, applying the mode cascade the display produces. See
//! `docs/dev/architecture/layout.md` §8.

use lattice_core::ui::pane::SplitOrientation;
use lattice_host::placement::DisplayRequest;

use crate::buffers::BufferId;
use crate::help::HelpContent;

use super::App;

impl App {
    /// Show what `request` names where the placement rules say.
    pub(crate) fn display(&mut self, request: DisplayRequest) {
        let signals = self.mutate_editor_with(move |e| e.display(request));
        for s in signals {
            self.handle_renderer_signal(s);
        }
    }

    /// Open `content` in a fresh split alongside the active pane.
    /// Mirrors vim's `:help` (horizontal) and `:vert help`
    /// (vertical) -- the new pane gains focus, the original
    /// stays put with its content.
    pub(crate) fn open_help_in_split(
        &mut self,
        content: HelpContent,
        orientation: SplitOrientation,
    ) -> BufferId {
        let (id, signals) =
            self.mutate_editor_with(move |e| e.open_help_in_split(content, orientation));
        for s in signals {
            self.handle_renderer_signal(s);
        }
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_helpers::app_with;
    use crate::buffers::BufferKind;
    use crate::popup::PopupPlacement;
    use lattice_core::ui::display::{Placement, PlacementRule, RuleMatch, RuleTier};
    use lattice_host::placement::source;

    #[test]
    fn lsp_status_routes_to_centered_popup() {
        let mut a = app_with("hi", 5);
        let content = HelpContent::from_lines("status", vec!["server: rust-analyzer".into()]);
        a.display(DisplayRequest::help(content, source::LSP_STATUS));
        assert_eq!(a.active_popup_placement(), Some(PopupPlacement::Centered));
        assert!(a.editor.popup_buffer.is_some());
    }

    #[test]
    fn hover_routes_to_cursor_anchored_popup() {
        let mut a = app_with("hi", 5);
        let content = HelpContent::from_lines("hover", vec!["doc string".into()]);
        a.display(DisplayRequest::help(content, source::HOVER));
        assert_eq!(
            a.active_popup_placement(),
            Some(PopupPlacement::CursorAnchored)
        );
    }

    /// A user's rule beats the host's default for the same source: help
    /// placed in the active pane swaps the pane to the help buffer.
    #[test]
    fn a_rule_puts_help_in_the_active_pane() {
        let mut a = app_with("hi", 5);
        a.mutate_editor(|e: &mut lattice_host::editor::Editor| {
            e.placement_rules
                .publish(
                    RuleTier::User,
                    "user",
                    vec![PlacementRule {
                        matches: RuleMatch {
                            source: Some(source::LSP_STATUS.to_string()),
                            ..RuleMatch::default()
                        },
                        place: Placement::ActivePane,
                        focus: None,
                        reuse: false,
                    }],
                )
                .expect("a rule matching a source is accepted");
        });
        let content = HelpContent::from_lines("lsp-status", vec!["...".into()]);
        a.display(DisplayRequest::help(content, source::LSP_STATUS));
        assert_eq!(a.editor.active_buffer, BufferKind::Help);
        assert_eq!(a.editor.pane_tree.active().buffer, BufferKind::Help);
        assert_eq!(a.editor.pane_tree.len(), 1, "no split");
    }

    /// The `*.display` options are retired: setting one says what replaced
    /// it, and changes nothing.
    #[test]
    fn a_retired_display_option_is_refused() {
        let mut a = app_with("hi", 5);
        a.do_set("hover.display=popup-cursor");
        let said = a.editor.last_message.as_ref().map(|m| m.text.clone());
        assert!(
            said.as_deref()
                .is_some_and(|t| t.contains("retired") && t.contains("source = \"hover\"")),
            "{said:?}"
        );
        let content = HelpContent::from_lines("hover", vec!["doc string".into()]);
        a.display(DisplayRequest::help(content, source::HOVER));
        assert_eq!(
            a.active_popup_placement(),
            Some(PopupPlacement::CursorAnchored)
        );
    }

    #[test]
    fn picker_result_active_pane_default_is_noop() {
        let mut a = app_with("hi", 5);
        let initial = a.editor.pane_tree.len();
        a.mutate_editor(|e: &mut lattice_host::editor::Editor| e.prepare_pane_for_picker_result());
        assert_eq!(a.editor.pane_tree.len(), initial);
    }

    #[test]
    fn split_horizontal_creates_second_pane_focused_on_help() {
        let mut a = app_with("hi", 5);
        let initial_pane_count = a.editor.pane_tree.len();
        let content = HelpContent::from_lines("help-split", vec!["x".into()]);
        let id = a.open_help_in_split(content, SplitOrientation::Horizontal);
        assert_eq!(a.editor.pane_tree.len(), initial_pane_count + 1);
        // The active pane after the split holds the help buffer.
        assert_eq!(a.editor.pane_tree.active().buffer_id, id);
        assert_eq!(a.editor.active_buffer, BufferKind::Help);
    }
}
