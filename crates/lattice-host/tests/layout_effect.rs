//! `Effect::ApplyLayout`: the layout a plugin or a command asks for, applied
//! host-side, with each `Command` pane's command run in its own pane.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;

use lattice_core::Document as CoreDocument;
use lattice_core::ui::display::{Edge, Placement, PlacementRule, RuleMatch, RuleTier};
use lattice_core::ui::layout::{
    ApplyTarget, BufferRef, LayoutSpec, NodeSpec, PaneContent, PaneSpec, SizedNode, TabSpec,
};
use lattice_core::ui::pane::SplitOrientation;
use lattice_grammar::Effect;
use lattice_host::buffers::BufferKind;
use lattice_host::editor::Editor;
use lattice_host::placement::source;

fn editor() -> Editor {
    Editor::boot(CoreDocument::from_text("fn main() {}\n"))
}

fn pane(content: PaneContent, focus: bool) -> SizedNode {
    SizedNode {
        size: None,
        node: NodeSpec::Pane(PaneSpec { content, focus }),
    }
}

fn columns(children: Vec<SizedNode>) -> Box<LayoutSpec> {
    Box::new(LayoutSpec {
        tabs: vec![TabSpec {
            label: None,
            root: NodeSpec::Split {
                orientation: SplitOrientation::Vertical,
                children,
            },
        }],
    })
}

fn apply(e: &mut Editor, spec: Box<LayoutSpec>) {
    e.handle_effect(Effect::ApplyLayout {
        spec,
        target: ApplyTarget::CurrentTab,
        if_unchanged: None,
    });
}

fn file(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, "text\n").unwrap();
    path
}

/// Each command fills its own pane, and focus ends on the pane the layout
/// marked, not on the last command's.
#[tokio::test]
async fn each_command_fills_its_own_pane() {
    let dir = tempfile::tempdir().unwrap();
    let notes = file(&dir, "notes.txt");
    let other = file(&dir, "other.txt");
    let mut e = editor();
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::Command("terminal sh".into()), false),
            pane(PaneContent::File(notes.clone()), true),
            pane(
                PaneContent::Command(format!("e {}", other.display())),
                false,
            ),
        ]),
    );
    let leaves: Vec<_> = e.pane_tree.leaves().to_vec();
    assert_eq!(leaves.len(), 3, "{leaves:?}");
    assert_eq!(
        e.buffers.kind_of(leaves[0].buffer_id),
        Some(BufferKind::Terminal)
    );
    assert_eq!(e.buffers.document_path(leaves[1].buffer_id), Some(notes));
    assert_eq!(e.buffers.document_path(leaves[2].buffer_id), Some(other));
    assert_eq!(e.pane_tree.active_index(), 1, "focus is the layout's");
}

/// Commands whose opens the peers used to finish, after the host returned
/// and in whichever pane had focus, now each fill their own pane.
#[tokio::test]
async fn every_kind_of_open_command_fills_its_own_pane() {
    let mut e = editor();
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::Command("messages".into()), false),
            pane(PaneContent::Command("Tree".into()), false),
            pane(PaneContent::Command("help".into()), false),
            pane(PaneContent::Empty, true),
        ]),
    );
    let leaves: Vec<_> = e.pane_tree.leaves().to_vec();
    assert_eq!(leaves.len(), 4, "{leaves:?}");
    assert_eq!(
        e.buffers.name_of(leaves[0].buffer_id).as_deref(),
        Some("*messages*")
    );
    assert_eq!(
        e.buffers.kind_of(leaves[1].buffer_id),
        Some(BufferKind::FileTree)
    );
    assert_eq!(
        e.buffers.kind_of(leaves[2].buffer_id),
        Some(BufferKind::Help)
    );
    let empty = e.buffers.kind_of(leaves[3].buffer_id);
    assert_eq!(
        empty,
        Some(BufferKind::Document),
        "the marked pane kept its own"
    );
    assert_eq!(e.pane_tree.active_index(), 3, "focus is the layout's");
}

/// A placement rule for what a command opens does not move it out of the
/// pane the layout gave it.
#[tokio::test]
async fn a_rule_does_not_move_a_commands_buffer() {
    let mut e = editor();
    e.placement_rules
        .publish(
            RuleTier::User,
            "test",
            vec![PlacementRule {
                matches: RuleMatch {
                    source: Some(source::TERMINAL.into()),
                    ..RuleMatch::default()
                },
                place: Placement::Side {
                    edge: Edge::Bottom,
                    size: None,
                },
                focus: None,
                reuse: false,
            }],
        )
        .unwrap();
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::Empty, true),
            pane(PaneContent::Command("terminal sh".into()), false),
        ]),
    );
    let leaves = e.pane_tree.leaves();
    assert_eq!(leaves.len(), 2, "no side pane was made");
    assert_eq!(
        e.buffers.kind_of(leaves[1].buffer_id),
        Some(BufferKind::Terminal)
    );
}

/// A command pane whose command opens a file shows the file.
#[tokio::test]
async fn an_edit_command_fills_its_pane() {
    let dir = tempfile::tempdir().unwrap();
    let notes = file(&dir, "notes.txt");
    let mut e = editor();
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::Empty, true),
            pane(
                PaneContent::Command(format!("e {}", notes.display())),
                false,
            ),
        ]),
    );
    let leaves = e.pane_tree.leaves();
    assert_eq!(e.buffers.document_path(leaves[1].buffer_id), Some(notes));
    assert_eq!(e.pane_tree.active_index(), 0);
}

/// A spec that does not validate changes nothing and says why.
#[tokio::test]
async fn an_invalid_layout_is_refused_and_echoed() {
    let mut e = editor();
    let before = e.pane_tree.leaves().len();
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::Empty, true),
            pane(PaneContent::Empty, true),
        ]),
    );
    assert_eq!(e.pane_tree.leaves().len(), before);
    let text = e
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default();
    assert!(text.starts_with("layout refused:"), "{text}");
}

/// A pane that could not show its content is echoed, and the rest applies.
#[tokio::test]
async fn an_empty_pane_is_reported() {
    let mut e = editor();
    apply(
        &mut e,
        columns(vec![
            pane(
                PaneContent::Buffer(lattice_core::ui::layout::BufferRef::Name("*nope*".into())),
                true,
            ),
            pane(PaneContent::Empty, false),
        ]),
    );
    assert_eq!(e.pane_tree.leaves().len(), 2);
    let text = e
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default();
    assert!(text.starts_with("layout: tab 1 pane 1:"), "{text}");
}

/// Filling the panes does not echo each buffer switch: what was said before
/// the layout is what stays.
#[tokio::test]
async fn filling_the_panes_leaves_the_echo_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor();
    e.handle_effect(Effect::Echo {
        level: lattice_grammar::EchoLevel::Warn,
        text: "held back: `Tree`".into(),
    });
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::File(file(&dir, "a.txt")), true),
            pane(PaneContent::Empty, false),
        ]),
    );
    assert_eq!(e.pane_tree.leaves().len(), 2);
    let text = e
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default();
    assert_eq!(text, "held back: `Tree`");
}

/// A pane may name the buffer that is already showing: the first pane of a
/// new tree starts on it, and showing it there is not a failure.
#[tokio::test]
async fn a_pane_may_name_the_buffer_already_showing() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor();
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::File(file(&dir, "a.txt")), true),
            pane(PaneContent::Empty, false),
        ]),
    );
    let a = e.active_pane_buffer_id();
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::Buffer(BufferRef::Id(a)), true),
            pane(PaneContent::Empty, false),
        ]),
    );
    assert_eq!(e.active_pane_buffer_id(), a, "still showing it");
    let text = e
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default();
    assert!(!text.contains("cannot show"), "{text}");
}

fn synthetic(name: &str, content: &str) -> PaneContent {
    PaneContent::Synthetic(lattice_core::ui::display::SyntheticBuffer {
        name: name.to_string(),
        mode_id: "plugin-output-mode".to_string(),
        content: Some(content.to_string()),
        cursor: Some(lattice_protocol::position::Position::new(1, 2)),
        activate_minor: None,
    })
}

fn text_of(e: &Editor, name: &str) -> String {
    let id = e.buffers.by_name(name).expect("buffer exists");
    e.buffers
        .document_handle(id)
        .expect("a document")
        .snapshot()
        .text()
        .to_string()
}

/// A synthetic pane makes its buffer, seeded and with its caret placed, in
/// the pane the layout gave it; applied again it shows the buffer it made
/// rather than a second one, and does not seed over it.
#[tokio::test]
async fn a_synthetic_pane_makes_its_buffer_once() {
    let mut e = editor();
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::Empty, false),
            pane(synthetic("*held*", "one\ntwo\n"), true),
        ]),
    );
    let id = e.buffers.by_name("*held*").expect("made");
    assert_eq!(e.active_pane_buffer_id(), id, "in its own pane");
    assert_eq!(e.pane_tree.active_index(), 1);
    assert_eq!(text_of(&e, "*held*"), "one\ntwo\n");
    assert_eq!(e.cursor, lattice_protocol::position::Position::new(1, 2));

    apply(
        &mut e,
        columns(vec![
            pane(synthetic("*held*", "other\n"), true),
            pane(PaneContent::Empty, false),
        ]),
    );
    assert_eq!(e.buffers.by_name("*held*"), Some(id), "the same buffer");
    assert_eq!(e.active_pane_buffer_id(), id);
    assert_eq!(text_of(&e, "*held*"), "one\ntwo\n", "not seeded over");
}

/// A synthetic pane naming a mode nobody registered is reported, not left
/// as a bare writable buffer.
#[tokio::test]
async fn a_synthetic_pane_in_an_unknown_mode_is_reported() {
    let mut e = editor();
    apply(
        &mut e,
        columns(vec![
            pane(
                PaneContent::Synthetic(lattice_core::ui::display::SyntheticBuffer {
                    name: "*nowhere*".to_string(),
                    mode_id: "no-such-mode".to_string(),
                    content: None,
                    cursor: None,
                    activate_minor: None,
                }),
                true,
            ),
            pane(PaneContent::Empty, false),
        ]),
    );
    let text = e
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default();
    assert!(text.contains("no mode no-such-mode"), "{text}");
}

/// A command that opens a tab moves the tab indices; focus still comes back
/// to the layout's pane, found by its id.
#[tokio::test]
async fn a_command_that_opens_a_tab_hands_focus_back() {
    let mut e = editor();
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::Command("tabnew".into()), false),
            pane(PaneContent::Empty, true),
        ]),
    );
    assert_eq!(e.tabs.len(), 2, "tabnew opened a tab");
    assert_eq!(e.pane_tree.leaves().len(), 2, "back on the layout's tab");
    assert_eq!(e.pane_tree.active_index(), 1, "on the layout's focus pane");
}

/// A layout whose command applies the layout again stops after a few
/// levels, and says so, rather than recursing until the stack runs out.
#[tokio::test]
async fn a_layout_that_applies_itself_stops() {
    const NAME: &str = "test-layout-again";
    let mut e = editor();
    let mut registry = (**e.registry.load()).clone();
    registry.register_action(
        NAME,
        "applies a layout whose command pane runs it again (test)",
        lattice_grammar::registry::ActionSpec {
            args_schema: Vec::new(),
            apply: std::sync::Arc::new(|_: &lattice_grammar::registry::ActionContext| {
                Ok(Effect::ApplyLayout {
                    spec: columns(vec![
                        pane(PaneContent::Empty, true),
                        pane(PaneContent::Command(NAME.into()), false),
                    ]),
                    target: ApplyTarget::CurrentTab,
                    if_unchanged: None,
                })
            }),
        },
    );
    e.registry.store(std::sync::Arc::new(registry));
    apply(
        &mut e,
        columns(vec![
            pane(PaneContent::Empty, true),
            pane(PaneContent::Command(NAME.into()), false),
        ]),
    );
    let text = e
        .last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default();
    assert!(text.contains("too deeply"), "{text}");
}
