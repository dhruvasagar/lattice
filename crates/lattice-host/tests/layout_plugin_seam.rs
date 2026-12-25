//! What the `layout` plugin reaches the host through: the published layout
//! snapshot its presets and capture read, and the placement-rule effects its
//! `rules.toml` files become.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_core::ui::display::{
    DisplayContent, DisplaySource, Edge, Placement, PlacementRule, RuleMatch, RuleTier,
};
use lattice_core::ui::pane::SplitOrientation;
use lattice_grammar::Effect;
use lattice_host::editor::Editor;

fn editor() -> Editor {
    Editor::boot(CoreDocument::from_text("fn main() {}\n"))
}

/// A synthetic buffer shown under `source`, asking for the active pane, so
/// only a rule can put it anywhere else.
fn show(e: &mut Editor, name: &str, source: &str) {
    e.handle_effect(Effect::DisplayBuffer {
        content: Box::new(DisplayContent::Synthetic(
            lattice_core::ui::display::SyntheticBuffer {
                name: name.to_string(),
                mode_id: "text-mode".to_string(),
                content: Some(format!("{name}\n")),
                cursor: None,
                activate_minor: None,
            },
        )),
        source: DisplaySource::new(source),
        placement: Placement::ActivePane,
    });
}

fn at_the_bottom(source: &str) -> PlacementRule {
    PlacementRule {
        matches: RuleMatch {
            source: Some(source.to_string()),
            ..RuleMatch::default()
        },
        place: Placement::Side {
            edge: Edge::Bottom,
            size: None,
        },
        focus: None,
        reuse: false,
    }
}

fn set(e: &mut Editor, publisher: &str, rules: Vec<PlacementRule>) {
    e.handle_effect(Effect::SetPlacementRules {
        publisher: publisher.to_string(),
        tier: RuleTier::User,
        rules,
    });
}

fn message(e: &Editor) -> String {
    e.last_message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

/// The query answers from the publish, the same state the renderers draw,
/// and the publish reuses the snapshot until something it reads changes.
#[tokio::test]
async fn the_layout_query_answers_from_the_published_state() {
    let mut e = editor();
    let query = e
        .services
        .get::<lattice_mode::LayoutQueryHandle>()
        .expect("LayoutQueryHandle must be registered");
    e.publish_render_state();
    let one = query.snapshot().expect("published");
    assert_eq!(one.tabs.len(), 1);
    assert_eq!(one.tabs[0].panes.len(), 1);

    e.publish_render_state();
    let again = query.snapshot().unwrap();
    assert!(
        std::sync::Arc::ptr_eq(&one, &again),
        "nothing changed, so the publish kept the snapshot it had"
    );

    e.do_split_pane(SplitOrientation::Vertical);
    assert_eq!(
        query.snapshot().unwrap().tabs[0].panes.len(),
        1,
        "the query is as of the last publish"
    );
    e.publish_render_state();
    let split = query.snapshot().unwrap();
    assert_eq!(split.tabs[0].panes.len(), 2, "a split is a new snapshot");
    assert_eq!(
        split.tabs[0].panes.iter().filter(|p| p.active).count(),
        1,
        "with one active pane"
    );
}

/// A plugin's rules place what they match, and go when it unloads.
#[tokio::test]
async fn rules_publish_and_withdraw() {
    let mut e = editor();
    set(&mut e, "layout", vec![at_the_bottom("test.out")]);
    show(&mut e, "*one*", "test.out");
    assert_eq!(e.pane_tree.leaves().len(), 2, "the rule made a bottom pane");

    e.handle_effect(Effect::WithdrawPlacementRules {
        publisher: "layout".to_string(),
    });
    let before = e.pane_tree.leaves().len();
    show(&mut e, "*two*", "test.out");
    assert_eq!(
        e.pane_tree.leaves().len(),
        before,
        "withdrawn, the request's own placement holds"
    );
}

/// A set with a rule that does not compile is refused whole, with the rule
/// named; the set before it stays in force.
#[tokio::test]
async fn a_bad_set_is_refused_and_the_last_good_one_kept() {
    let mut e = editor();
    set(&mut e, "layout", vec![at_the_bottom("test.out")]);
    let matches_everything = PlacementRule {
        matches: RuleMatch::default(),
        ..at_the_bottom("unused")
    };
    set(
        &mut e,
        "layout",
        vec![at_the_bottom("test.out"), matches_everything],
    );
    let text = message(&e);
    assert!(
        text.starts_with(
            "placement rules of yours from layout refused, the ones before stay: placement rule 2"
        ),
        "{text}"
    );
    show(&mut e, "*one*", "test.out");
    assert_eq!(
        e.pane_tree.leaves().len(),
        2,
        "the earlier set still places"
    );
}

/// A set nobody could withdraw is not taken.
#[tokio::test]
async fn a_set_with_no_publisher_is_refused() {
    let mut e = editor();
    set(&mut e, "", vec![at_the_bottom("test.out")]);
    show(&mut e, "*one*", "test.out");
    assert_eq!(e.pane_tree.leaves().len(), 1, "no rule placed it");
}

/// A path changes on the document, not in the registry, so the publish must
/// notice it some other way: writing an unnamed buffer to a file names the
/// pane's file in the next snapshot, which is what a capture saves.
#[test]
fn naming_a_buffer_by_writing_it_reaches_the_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("new.rs");
    let mut e = editor();
    let query = e
        .services
        .get::<lattice_mode::LayoutQueryHandle>()
        .expect("registered");
    e.publish_render_state();
    assert_eq!(query.snapshot().unwrap().tabs[0].panes[0].path, None);

    e.do_write(Some(out.clone()));
    e.publish_render_state();
    let path = query.snapshot().unwrap().tabs[0].panes[0].path.clone();
    assert_eq!(
        path.map(|p| std::fs::canonicalize(p).unwrap()),
        Some(std::fs::canonicalize(&out).unwrap())
    );
}

/// A tab keeps its id when a tab before it closes, so per-tab state a
/// plugin keys on it follows the tab, not its position.
#[tokio::test]
async fn a_tab_keeps_its_id_when_one_before_it_closes() {
    let mut e = editor();
    let query = e
        .services
        .get::<lattice_mode::LayoutQueryHandle>()
        .expect("registered");
    e.do_new_tab();
    e.publish_render_state();
    let ids: Vec<_> = query
        .snapshot()
        .unwrap()
        .tabs
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);

    e.do_goto_tab(1);
    e.do_close_tab();
    e.publish_render_state();
    let after = query.snapshot().unwrap();
    assert_eq!(after.tabs.len(), 1);
    assert_eq!(after.tabs[0].id, ids[1], "the second tab, now first");
}

/// A layout worked out from a snapshot names the panes it held. Once the
/// tab has changed (a split since), applying it would drop the new pane,
/// so it is refused whole; worked out again, it applies.
#[tokio::test]
async fn a_layout_over_a_tab_that_changed_since_is_refused() {
    use lattice_core::ui::layout::{
        ApplyTarget, LayoutSpec, NodeSpec, PaneContent, PaneSpec, SizedNode, TabSpec, TabVersion,
    };
    let mut e = editor();
    let query = e
        .services
        .get::<lattice_mode::LayoutQueryHandle>()
        .expect("registered");
    e.do_split_pane(SplitOrientation::Vertical);
    e.publish_render_state();
    // Both panes, stacked: what a preset hands back.
    let stacked = |snapshot: &lattice_core::ui::layout::LayoutSnapshot| {
        let tab = &snapshot.tabs[snapshot.active_tab];
        let spec = LayoutSpec {
            tabs: vec![TabSpec {
                label: None,
                root: NodeSpec::Split {
                    orientation: SplitOrientation::Horizontal,
                    children: tab
                        .panes
                        .iter()
                        .map(|p| SizedNode {
                            size: None,
                            node: NodeSpec::Pane(PaneSpec::new(PaneContent::Existing(p.id))),
                        })
                        .collect(),
                },
            }],
        };
        Effect::ApplyLayout {
            spec: Box::new(spec),
            target: ApplyTarget::CurrentTab,
            if_unchanged: Some(TabVersion {
                tab: tab.id,
                shape: tab.shape,
            }),
        }
    };
    let stale = stacked(&query.snapshot().unwrap());
    e.do_split_pane(SplitOrientation::Vertical);
    e.handle_effect(stale);
    assert_eq!(e.pane_tree.leaves().len(), 3, "no pane was dropped");
    assert!(
        message(&e).starts_with("layout not applied: the tab's panes changed"),
        "{}",
        message(&e)
    );

    e.publish_render_state();
    let fresh = stacked(&query.snapshot().unwrap());
    e.handle_effect(fresh);
    assert_eq!(e.pane_tree.leaves().len(), 3);
    let rects = e.pane_tree.compute_rects(e.buffer_area_rect());
    assert!(
        rects.windows(2).all(|w| w[0].1.x == w[1].1.x),
        "worked out again, the three panes stack: {rects:?}"
    );
}
