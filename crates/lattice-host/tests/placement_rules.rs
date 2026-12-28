//! Placement rules decide where a host-chosen open goes, ahead of the
//! request's own fallback: matched on the request's source, the buffer's
//! major, its name or its path, consulted project first and host defaults
//! last, and refused whole when a rule could not mean anything.
//!
//! The unruled behaviour (reuse, focus staying, background tabs) is pinned by
//! `display_buffer.rs`; this file covers what the rules and the new
//! placements add.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_core::ui::display::{
    DisplayContent, DisplaySource, Edge, Placement, PlacementRule, RuleMatch, RuleTier,
};
use lattice_core::ui::layout::Size;
use lattice_core::ui::pane::{PaneNode, SplitChild, SplitOrientation, SplitSize};
use lattice_host::editor::Editor;
use lattice_host::placement::{DisplayRequest, PlacementRules, RuleQuery};
use lattice_protocol::position::Position;

const MODE: &str = "plugin-output-mode";

const VSPLIT: Placement = Placement::Split {
    orientation: SplitOrientation::Vertical,
};

fn working_editor() -> Editor {
    let mut editor = Editor::boot(CoreDocument::from_text("fn main() {\n    work();\n}\n"));
    editor.set_cursor_clamped(Position::new(1, 4));
    editor
}

fn answer(name: &str) -> DisplayContent {
    DisplayContent::Synthetic(lattice_core::ui::display::SyntheticBuffer {
        name: name.to_string(),
        mode_id: MODE.to_string(),
        content: Some(format!("{name} body\n")),
        cursor: None,
        activate_minor: None,
    })
}

fn request(content: DisplayContent, source: &str) -> DisplayRequest {
    DisplayRequest {
        content: content.into(),
        source: DisplaySource::new(source),
        fallback: VSPLIT,
        focus: false,
    }
}

fn rule(matches: RuleMatch, place: Placement) -> PlacementRule {
    PlacementRule {
        matches,
        place,
        focus: None,
        reuse: false,
    }
}

fn by_source(source: &str) -> RuleMatch {
    RuleMatch {
        source: Some(source.to_string()),
        ..RuleMatch::default()
    }
}

fn active_name(editor: &Editor) -> String {
    editor
        .buffers
        .name_of(editor.active_buffer_id())
        .unwrap_or_default()
}

/// A rule naming the request's source places it, over the fallback: a side
/// pane at the left edge, pinned to its cells, wrapping the tab's splits.
#[tokio::test]
async fn a_rule_for_the_source_places_it_at_a_side() {
    let mut editor = working_editor();
    editor.do_split_pane(SplitOrientation::Horizontal);
    let buffer = editor.active_buffer_id();
    let cursor = editor.cursor;
    editor
        .placement_rules
        .publish(
            RuleTier::User,
            "user",
            vec![rule(
                by_source("llm.chat"),
                Placement::Side {
                    edge: Edge::Left,
                    size: Some(Size::Cells(40)),
                },
            )],
        )
        .unwrap();

    editor.display(request(answer("*chat*"), "llm.chat"));

    let PaneNode::VerticalSplit { left, right, size } = editor.pane_tree.root() else {
        panic!("expected a side split, got {:?}", editor.pane_tree.root());
    };
    let PaneNode::Leaf(side) = **left else {
        panic!("the side pane is the left child: {left:?}");
    };
    assert_eq!(
        editor
            .buffers
            .name_of(editor.pane_tree.leaves()[side].buffer_id)
            .as_deref(),
        Some("*chat*")
    );
    assert!(
        matches!(**right, PaneNode::HorizontalSplit { .. }),
        "the user's split is kept whole on the other side: {right:?}"
    );
    assert_eq!(
        *size,
        SplitSize::Pinned {
            child: SplitChild::First,
            cells: 40
        }
    );
    assert_eq!(editor.active_buffer_id(), buffer, "focus stays");
    assert_eq!(editor.cursor, cursor, "caret unmoved");
}

/// A rule for another source leaves the request to its fallback.
#[tokio::test]
async fn a_rule_for_another_source_does_not_apply() {
    let mut editor = working_editor();
    editor
        .placement_rules
        .publish(
            RuleTier::User,
            "user",
            vec![rule(by_source("org.export"), Placement::Tab)],
        )
        .unwrap();

    editor.display(request(answer("*chat*"), "llm.chat"));

    assert_eq!(editor.tabs.len(), 1, "no tab");
    assert_eq!(editor.pane_tree.leaves().len(), 2, "the fallback split");
}

/// A rule can give focus the request did not ask for, and a file matched by
/// a path glob goes where its rule says.
#[tokio::test]
async fn a_path_rule_places_a_file_and_can_take_focus() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plan_test.go");
    std::fs::write(&path, "package plan\n").unwrap();
    let mut editor = working_editor();
    editor
        .placement_rules
        .publish(
            RuleTier::User,
            "user",
            vec![PlacementRule {
                matches: RuleMatch {
                    path: Some("**/*_test.go".to_string()),
                    ..RuleMatch::default()
                },
                place: Placement::Split {
                    orientation: SplitOrientation::Horizontal,
                },
                focus: Some(true),
                reuse: false,
            }],
        )
        .unwrap();

    editor.display(request(DisplayContent::File(path.clone()), "test"));

    assert!(
        matches!(editor.pane_tree.root(), PaneNode::HorizontalSplit { .. }),
        "the rule's split, not the vertical fallback: {:?}",
        editor.pane_tree.root()
    );
    assert_eq!(editor.pane_tree.leaves().len(), 2);
    let shown = editor
        .path_for_buffer(editor.active_buffer_id())
        .map(|p| p.canonicalize().unwrap());
    assert_eq!(shown, Some(path.canonicalize().unwrap()), "focus moved");
}

/// A focusing display of a buffer another pane already shows moves to that
/// pane rather than opening it twice.
#[tokio::test]
async fn focus_goes_to_the_pane_already_showing_it() {
    let mut editor = working_editor();
    editor.display(request(answer("*chat*"), "llm.chat"));
    assert_eq!(editor.pane_tree.leaves().len(), 2);
    assert_ne!(active_name(&editor), "*chat*");

    let mut again = request(answer("*chat*"), "llm.chat");
    again.focus = true;
    editor.display(again);

    assert_eq!(editor.pane_tree.leaves().len(), 2, "not opened twice");
    assert_eq!(active_name(&editor), "*chat*");
}

/// The active-pane placement shows the buffer where the user is, as `:b`.
#[tokio::test]
async fn the_active_pane_placement_replaces_the_active_buffer() {
    let mut editor = working_editor();
    let mut req = request(answer("*chat*"), "llm.chat");
    req.fallback = Placement::ActivePane;

    editor.display(req);

    assert_eq!(editor.pane_tree.leaves().len(), 1, "no split");
    assert_eq!(active_name(&editor), "*chat*");
}

/// A focusing tab placement switches to the tab it adds.
#[tokio::test]
async fn a_focusing_tab_placement_switches_to_it() {
    let mut editor = working_editor();
    let mut req = request(answer("*chat*"), "llm.chat");
    req.fallback = Placement::Tab;
    req.focus = true;

    editor.display(req);

    assert_eq!(editor.tabs.len(), 2);
    assert_eq!(editor.active_tab, 1);
    assert_eq!(active_name(&editor), "*chat*");
}

/// A buffer is always shown in a pane: a rule placing matches in an overlay
/// is passed over and the request's fallback applies.
#[tokio::test]
async fn an_overlay_rule_is_passed_over_for_a_buffer() {
    let mut editor = working_editor();
    editor
        .placement_rules
        .publish(
            RuleTier::User,
            "user",
            vec![rule(
                by_source("llm.chat"),
                Placement::Popup(lattice_core::ui::popup::PopupPlacement::Centered),
            )],
        )
        .unwrap();

    editor.display(request(answer("*chat*"), "llm.chat"));

    assert!(
        matches!(editor.pane_tree.root(), PaneNode::VerticalSplit { .. }),
        "the fallback split: {:?}",
        editor.pane_tree.root()
    );
}

/// The project the queries open in.
const REPO: &str = "/work/repo";

fn query(source: &str) -> RuleQuery<'_> {
    RuleQuery {
        source,
        major: Some(MODE),
        name: Some("*compilation*"),
        path: None,
        project: Some(std::path::Path::new(REPO)),
    }
}

/// Tiers are consulted project, user, `init.rs`, host, whatever order they
/// were published in; within the first tier that matches, the first rule.
#[test]
fn the_first_match_in_tier_order_wins() {
    let mut rules = PlacementRules::empty();
    rules
        .publish(
            RuleTier::Host,
            "host",
            vec![rule(by_source("build"), Placement::ActivePane)],
        )
        .unwrap();
    rules
        .publish(
            RuleTier::Project(REPO.into()),
            "layout",
            vec![
                rule(
                    RuleMatch {
                        name: Some("*compil*".to_string()),
                        ..RuleMatch::default()
                    },
                    Placement::Tab,
                ),
                rule(by_source("build"), VSPLIT),
            ],
        )
        .unwrap();
    rules
        .publish(
            RuleTier::User,
            "layout",
            vec![rule(by_source("build"), VSPLIT)],
        )
        .unwrap();

    assert_eq!(rules.find(&query("build")).unwrap().place, Placement::Tab);
    assert_eq!(rules.find(&query("other")).unwrap().place, Placement::Tab);

    rules.withdraw("layout");
    assert_eq!(
        rules.find(&query("build")).unwrap().place,
        Placement::ActivePane,
        "a withdrawn publisher's rules go, at every tier"
    );
    assert!(rules.find(&query("other")).is_none());
}

/// Every field a rule gives must match: a major rule does not catch a buffer
/// of another major, and a name glob needs a name.
#[test]
fn every_given_field_must_match() {
    let mut rules = PlacementRules::empty();
    rules
        .publish(
            RuleTier::User,
            "user",
            vec![rule(
                RuleMatch {
                    source: Some("build".to_string()),
                    major: Some("compilation-mode".to_string()),
                    ..RuleMatch::default()
                },
                Placement::Tab,
            )],
        )
        .unwrap();
    assert!(rules.find(&query("build")).is_none(), "major differs");

    let mut rules = PlacementRules::empty();
    rules
        .publish(
            RuleTier::User,
            "user",
            vec![rule(
                RuleMatch {
                    name: Some("*compilation*".to_string()),
                    ..RuleMatch::default()
                },
                Placement::Tab,
            )],
        )
        .unwrap();
    let unnamed = RuleQuery {
        name: None,
        ..query("build")
    };
    assert!(rules.find(&unnamed).is_none(), "no name to match");
}

/// `*` in a path glob stays in one directory; `**` crosses them.
#[test]
fn a_path_star_stays_in_one_directory() {
    let mut rules = PlacementRules::empty();
    rules
        .publish(
            RuleTier::User,
            "user",
            vec![rule(
                RuleMatch {
                    path: Some("/src/*.rs".to_string()),
                    ..RuleMatch::default()
                },
                Placement::Tab,
            )],
        )
        .unwrap();
    let at = |path: &'static str| RuleQuery {
        source: "test",
        major: None,
        name: None,
        path: Some(std::path::Path::new(path)),
        project: None,
    };
    assert!(rules.find(&at("/src/main.rs")).is_some());
    assert!(rules.find(&at("/src/deep/main.rs")).is_none());
}

/// A path glob reads as a `.gitignore` line: no `/` matches a file name in
/// any directory, a relative one matches the path's trailing components.
#[test]
fn a_relative_path_glob_matches_the_end_of_the_path() {
    let at = |path: &'static str| RuleQuery {
        source: "test",
        major: None,
        name: None,
        path: Some(std::path::Path::new(path)),
        project: None,
    };
    let only = |glob: &str| {
        let mut rules = PlacementRules::empty();
        rules
            .publish(
                RuleTier::User,
                "user",
                vec![rule(
                    RuleMatch {
                        path: Some(glob.to_string()),
                        ..RuleMatch::default()
                    },
                    Placement::Tab,
                )],
            )
            .unwrap();
        rules
    };

    let names = only("*_test.go");
    assert!(names.find(&at("/home/me/plan/plan_test.go")).is_some());
    assert!(names.find(&at("/home/me/plan/plan.go")).is_none());

    let trailing = only("src/*.rs");
    assert!(trailing.find(&at("/home/me/app/src/main.rs")).is_some());
    assert!(
        trailing
            .find(&at("/home/me/app/src/deep/main.rs"))
            .is_none()
    );
    assert!(trailing.find(&at("/home/me/app/lib/main.rs")).is_none());
}

/// A set published again keeps its place among the tier's publishers, so
/// the order does not depend on which one reloaded last.
#[test]
fn a_republished_set_keeps_its_place() {
    let mut rules = PlacementRules::empty();
    rules
        .publish(
            RuleTier::User,
            "first",
            vec![rule(by_source("build"), Placement::Tab)],
        )
        .unwrap();
    rules
        .publish(
            RuleTier::User,
            "second",
            vec![rule(by_source("build"), VSPLIT)],
        )
        .unwrap();
    rules
        .publish(
            RuleTier::User,
            "first",
            vec![rule(by_source("build"), Placement::ActivePane)],
        )
        .unwrap();

    assert_eq!(
        rules.find(&query("build")).unwrap().place,
        Placement::ActivePane,
        "still ahead of `second`"
    );
}

/// No publisher can withdraw the host's defaults, whatever it is called.
#[test]
fn the_host_defaults_cannot_be_withdrawn() {
    let mut rules = PlacementRules::default();
    rules.withdraw(lattice_host::placement::HOST_PUBLISHER);
    assert!(
        rules
            .find(&query(lattice_host::placement::source::HOVER))
            .is_some()
    );
}

/// A side pane with no room is refused when the rule is published, not
/// when it is first used.
#[test]
fn a_side_pane_with_no_size_is_refused() {
    for size in [Size::Cells(0), Size::Fraction(0.0), Size::Fraction(1.0)] {
        let mut rules = PlacementRules::empty();
        let err = rules.publish(
            RuleTier::User,
            "user",
            vec![rule(
                by_source("tree"),
                Placement::Side {
                    edge: Edge::Left,
                    size: Some(size),
                },
            )],
        );
        assert!(err.is_err(), "{size:?} accepted");
    }
}

/// A set with a rule that matches nothing, or a glob that does not parse, is
/// refused whole, naming the rule, and the publisher's previous set stays.
#[test]
fn a_bad_rule_set_is_refused_whole() {
    let mut rules = PlacementRules::empty();
    rules
        .publish(
            RuleTier::User,
            "user",
            vec![rule(by_source("build"), Placement::Tab)],
        )
        .unwrap();

    let err = rules
        .publish(
            RuleTier::User,
            "user",
            vec![
                rule(by_source("build"), VSPLIT),
                rule(RuleMatch::default(), VSPLIT),
            ],
        )
        .unwrap_err();
    assert_eq!(err.index, 1);
    assert!(err.to_string().contains("rule 2"), "{err}");
    assert!(err.reason.contains("matches nothing"), "{err}");

    let err = rules
        .publish(
            RuleTier::User,
            "user",
            vec![rule(
                RuleMatch {
                    name: Some("*[".to_string()),
                    ..RuleMatch::default()
                },
                VSPLIT,
            )],
        )
        .unwrap_err();
    assert!(err.reason.contains("bad name glob"), "{err}");

    assert_eq!(
        rules.find(&query("build")).unwrap().place,
        Placement::Tab,
        "the old set stays"
    );
}

fn user_rule(editor: &mut Editor, source: &str, place: Placement) {
    editor
        .placement_rules
        .publish(RuleTier::User, "user", vec![rule(by_source(source), place)])
        .unwrap();
}

/// A user's rule beats the host's default for the same source: a describe
/// view goes to a side pane at the right edge, focused, and no popup opens.
#[tokio::test]
async fn a_rule_moves_help_out_of_its_popup() {
    let mut editor = working_editor();
    user_rule(
        &mut editor,
        lattice_host::placement::source::HELP_DESCRIBE,
        Placement::Side {
            edge: Edge::Right,
            size: None,
        },
    );
    let mut out = lattice_host::dispatch::DispatchOutcome::default();
    editor.execute_ex_line("describe-buffer", &mut out);
    let _ = editor.absorb_async_display_signals(out.renderer_signals);

    assert!(!editor.popup_focused, "no popup took focus");
    let PaneNode::VerticalSplit { right, .. } = editor.pane_tree.root() else {
        panic!("expected a side split, got {:?}", editor.pane_tree.root());
    };
    let PaneNode::Leaf(side) = **right else {
        panic!("the side pane is the right child: {right:?}");
    };
    assert_eq!(editor.pane_tree.active_index(), side, "help is focused");
    assert_eq!(
        editor.pane_tree.active().buffer,
        lattice_core::BufferKind::Help
    );
}

/// A rule for `picker.result` readies a split before the picked file opens.
#[tokio::test]
async fn a_rule_splits_for_a_picker_result() {
    let mut editor = working_editor();
    user_rule(
        &mut editor,
        lattice_host::placement::source::PICKER_RESULT,
        Placement::Split {
            orientation: SplitOrientation::Horizontal,
        },
    );
    let origin = editor.pane_tree.active().id;

    editor.prepare_pane_for_picker_result();

    assert_eq!(editor.pane_tree.leaves().len(), 2);
    assert_ne!(
        editor.pane_tree.active().id,
        origin,
        "the new pane is ready"
    );
}

/// For a buffer, an overlay rule is passed over and the next matching rule
/// applies, rather than the overlay rule shadowing it.
#[tokio::test]
async fn an_overlay_rule_does_not_shadow_a_later_pane_rule() {
    let mut editor = working_editor();
    user_rule(
        &mut editor,
        "llm.chat",
        Placement::Floating(lattice_core::ui::popup::PopupPlacement::CursorAnchored),
    );
    editor
        .placement_rules
        .publish(
            RuleTier::Init,
            "init",
            vec![rule(by_source("llm.chat"), Placement::Tab)],
        )
        .unwrap();

    editor.display(request(answer("*chat*"), "llm.chat"));

    assert_eq!(editor.tabs.len(), 2, "the later rule's tab");
}

/// Every way of naming a retired option says it is retired and what
/// replaced it, never that it is unknown.
#[tokio::test]
async fn a_retired_option_is_named_retired_everywhere() {
    let mut editor = working_editor();
    for line in [
        "setlocal hover.display?",
        "setlocal hover.display&",
        "setglobal hover.display?",
        "describe-option hover.display",
    ] {
        let mut out = lattice_host::dispatch::DispatchOutcome::default();
        editor.execute_ex_line(line, &mut out);
        let said = editor.last_message.as_ref().map(|m| m.text.clone());
        assert!(
            said.as_deref().is_some_and(|t| t.contains("is retired")),
            "{line}: {said:?}"
        );
    }
}

fn side_rule(matches: RuleMatch, reuse: bool) -> PlacementRule {
    PlacementRule {
        matches,
        place: Placement::Side {
            edge: Edge::Right,
            size: None,
        },
        focus: None,
        reuse,
    }
}

fn two_files() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a_test.go");
    let b = dir.path().join("b_test.go");
    std::fs::write(&a, "package a\n").unwrap();
    std::fs::write(&b, "package b\n").unwrap();
    (dir, a, b)
}

/// A `reuse` rule shows each buffer it places in the pane it last placed
/// one in, so repeated opens replace each other; without it they stack.
#[tokio::test]
async fn a_reuse_rule_shows_its_buffers_in_one_pane() {
    for (reuse, panes) in [(true, 2), (false, 3)] {
        let (_dir, a, b) = two_files();
        let mut editor = working_editor();
        editor
            .placement_rules
            .publish(
                RuleTier::User,
                "user",
                vec![side_rule(
                    RuleMatch {
                        path: Some("*_test.go".to_string()),
                        ..RuleMatch::default()
                    },
                    reuse,
                )],
            )
            .unwrap();
        editor.display(request(DisplayContent::File(a), "test"));
        editor.display(request(DisplayContent::File(b.clone()), "test"));
        assert_eq!(
            editor.pane_tree.leaves().len(),
            panes,
            "reuse = {reuse}: {:?}",
            editor.pane_tree.root()
        );
        let shows_b = editor
            .pane_tree
            .leaves()
            .iter()
            .any(|p| editor.path_for_buffer(p.buffer_id).as_deref() == Some(b.as_path()));
        assert!(shows_b, "reuse = {reuse}: the second file is shown");
    }
}

/// A `reuse` rule whose pane has gone makes a new one rather than losing
/// the buffer.
#[tokio::test]
async fn a_reuse_rule_whose_pane_closed_makes_another() {
    let (_dir, a, b) = two_files();
    let mut editor = working_editor();
    editor
        .placement_rules
        .publish(
            RuleTier::User,
            "user",
            vec![side_rule(
                RuleMatch {
                    path: Some("*_test.go".to_string()),
                    ..RuleMatch::default()
                },
                true,
            )],
        )
        .unwrap();
    editor.display(request(DisplayContent::File(a), "test"));
    assert_eq!(editor.pane_tree.leaves().len(), 2);
    // Focus the side pane and close it, as `<C-w>c` there would.
    editor.snapshot_active_pane();
    let side = editor
        .pane_tree
        .leaves()
        .iter()
        .position(|p| editor.path_for_buffer(p.buffer_id).is_some())
        .unwrap();
    editor.pane_tree.set_active(side);
    editor.pane_tree.close_active();
    editor.load_active_pane();
    assert_eq!(editor.pane_tree.leaves().len(), 1);

    editor.display(request(DisplayContent::File(b), "test"));
    assert_eq!(editor.pane_tree.leaves().len(), 2, "a new side pane");
}

/// A buffer sent to the active pane is shown there even when another pane
/// shows it already, as `:b` would: with no rule, an open lands where it
/// always has.
#[tokio::test]
async fn the_active_pane_shows_a_buffer_another_pane_has() {
    let mut editor = working_editor();
    editor.display(request(answer("*out*"), "test"));
    assert_eq!(editor.pane_tree.leaves().len(), 2);
    assert_ne!(active_name(&editor), "*out*");

    let mut here = request(answer("*out*"), "test");
    here.fallback = Placement::ActivePane;
    here.focus = true;
    editor.display(here);

    assert_eq!(editor.pane_tree.leaves().len(), 2, "no new pane");
    assert_eq!(active_name(&editor), "*out*", "and in this one too");
}

/// A file tree a rule puts in a side pane is a tree there: the pane keeps
/// the buffer's own kind, so focusing it reads it as a tree.
#[tokio::test]
async fn a_tree_in_a_side_pane_is_still_a_tree() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
    let mut editor = working_editor();
    editor
        .placement_rules
        .publish(
            RuleTier::User,
            "user",
            vec![PlacementRule {
                matches: RuleMatch {
                    source: Some(lattice_host::placement::source::FILE_TREE.to_string()),
                    ..RuleMatch::default()
                },
                place: Placement::Side {
                    edge: Edge::Left,
                    size: Some(Size::Cells(30)),
                },
                focus: None,
                reuse: true,
            }],
        )
        .unwrap();
    let _ = editor.do_open_file_tree(Some(dir.path().to_path_buf()));

    assert_eq!(editor.pane_tree.leaves().len(), 2, "beside the code");
    assert!(
        editor
            .buffers
            .contains_file_tree(editor.active_pane_buffer_id()),
        "focused"
    );
    assert_eq!(
        editor.active_buffer,
        lattice_host::buffers::BufferKind::FileTree
    );
    assert!(matches!(
        editor.pane_tree.root(),
        PaneNode::VerticalSplit {
            size: SplitSize::Pinned {
                child: SplitChild::First,
                cells: 30
            },
            ..
        }
    ));
}

/// A changed set published forgets the panes its old rules placed: its
/// indices name other rules now.
#[tokio::test]
async fn a_republished_set_forgets_its_panes() {
    let (_dir, a, b) = two_files();
    let mut editor = working_editor();
    let publish = |editor: &mut Editor, first: Option<PlacementRule>| {
        let tests = side_rule(
            RuleMatch {
                path: Some("*_test.go".to_string()),
                ..RuleMatch::default()
            },
            true,
        );
        editor
            .placement_rules
            .publish(
                RuleTier::User,
                "user",
                first.into_iter().chain([tests]).collect(),
            )
            .unwrap();
    };
    publish(&mut editor, None);
    editor.display(request(DisplayContent::File(a), "test"));
    publish(&mut editor, Some(rule(by_source("other"), Placement::Tab)));
    editor.display(request(DisplayContent::File(b), "test"));
    assert_eq!(editor.pane_tree.leaves().len(), 3, "a fresh pane");
}

/// A project's rules place only what opens in that project, and each
/// project's set is its own: publishing one leaves another's in force, and
/// an open in neither falls to the user's.
#[test]
fn a_projects_rules_place_only_what_opens_in_it() {
    let mut rules = PlacementRules::empty();
    let one = || RuleTier::Project("/work/one".into());
    let two = || RuleTier::Project("/work/two".into());
    rules
        .publish(
            one(),
            "layout",
            vec![rule(by_source("build"), Placement::Tab)],
        )
        .unwrap();
    rules
        .publish(two(), "layout", vec![rule(by_source("build"), VSPLIT)])
        .unwrap();
    rules
        .publish(
            RuleTier::User,
            "layout",
            vec![rule(by_source("build"), Placement::ActivePane)],
        )
        .unwrap();
    let r#in = |project: Option<&'static str>| RuleQuery {
        source: "build",
        major: None,
        name: None,
        path: None,
        project: project.map(std::path::Path::new),
    };
    let place = |rules: &PlacementRules, project| rules.find(&r#in(project)).unwrap().place;

    assert_eq!(place(&rules, Some("/work/one")), Placement::Tab);
    assert_eq!(place(&rules, Some("/work/two")), VSPLIT);
    assert_eq!(place(&rules, Some("/work/three")), Placement::ActivePane);
    assert_eq!(place(&rules, None), Placement::ActivePane);
    assert!(rules.has_project_rules());

    // Publishing one project's rules again leaves the other's.
    rules.publish(one(), "layout", Vec::new()).unwrap();
    assert_eq!(place(&rules, Some("/work/one")), Placement::ActivePane);
    assert_eq!(place(&rules, Some("/work/two")), VSPLIT);

    // An empty set is none: once no project has rules, none is in force.
    rules.publish(two(), "layout", Vec::new()).unwrap();
    assert!(!rules.has_project_rules());
    rules
        .publish(two(), "layout", vec![rule(by_source("build"), VSPLIT)])
        .unwrap();

    rules.withdraw("layout");
    assert!(!rules.has_project_rules());
}

/// End to end: a file opens under its own project's rules, found by the
/// project's marker, and a file in another project does not see them.
#[tokio::test]
async fn a_file_opens_under_its_own_projects_rules() {
    let dirs = tempfile::tempdir().unwrap();
    let make = |name: &str| {
        let root = dirs.path().join(name);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let file = root.join("main.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();
        file
    };
    let (mine, theirs) = (make("mine"), make("theirs"));
    let mut editor = working_editor();
    let root = editor
        .services
        .get::<lattice_core::ProjectResolverHandle>()
        .expect("the editor resolves projects")
        .for_path(&mine)
        .root;
    editor
        .placement_rules
        .publish(
            RuleTier::Project(root),
            "layout",
            vec![rule(
                RuleMatch {
                    path: Some("*.rs".to_string()),
                    ..RuleMatch::default()
                },
                Placement::Tab,
            )],
        )
        .unwrap();

    let open = |file: &std::path::Path| DisplayRequest {
        content: DisplayContent::File(file.to_path_buf()).into(),
        source: DisplaySource::new("test"),
        fallback: VSPLIT,
        focus: false,
    };
    editor.display(open(&theirs));
    assert_eq!(editor.tabs.len(), 1, "another project's file is not ruled");
    assert!(
        matches!(editor.pane_tree.root(), PaneNode::VerticalSplit { .. }),
        "it takes its fallback: {:?}",
        editor.pane_tree.root()
    );

    editor.display(open(&mine));
    assert_eq!(
        editor.tabs.len(),
        2,
        "its own project's rule opens it in a tab"
    );
}

/// The same set published again keeps the panes its `reuse` rules placed:
/// a listing that republishes what it read must not make the next open
/// stack a second side pane.
#[tokio::test]
async fn the_same_set_again_keeps_its_reused_panes() {
    let (_dir, a, b) = two_files();
    let mut editor = working_editor();
    let publish = |editor: &mut Editor| {
        editor
            .placement_rules
            .publish(
                RuleTier::User,
                "user",
                vec![side_rule(
                    RuleMatch {
                        path: Some("*_test.go".to_string()),
                        ..RuleMatch::default()
                    },
                    true,
                )],
            )
            .unwrap();
    };
    publish(&mut editor);
    editor.display(request(DisplayContent::File(a), "test"));
    publish(&mut editor);
    editor.display(request(DisplayContent::File(b), "test"));
    assert_eq!(
        editor.pane_tree.leaves().len(),
        2,
        "the second file reuses the pane: {:?}",
        editor.pane_tree.root()
    );
}
