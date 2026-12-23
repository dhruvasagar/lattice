//! A layout spec lowers to the pane tree, and a pane tree captures back to a
//! spec that lowers to the same geometry.
//!
//! Geometry is compared through `compute_rects`, keyed by pane id, because
//! that is what a user sees: a captured layout that came back with the same
//! nesting but different column widths would be a failure, and one that came
//! back with different nesting but the same rectangles would not.
//!
//! See `docs/dev/architecture/layout.md` §4.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;

use lattice_core::ui::layout::{
    LayoutError, LayoutSpec, NodeSpec, PaneContent, PaneSpec, Size, SizedNode, capture, lower,
};
use lattice_core::ui::pane::{
    MAX_SPLIT_RATIO, PaneId, PaneNode, PaneRect, PaneState, PaneTree, SplitChild, SplitOrientation,
    SplitSize,
};

fn area() -> PaneRect {
    PaneRect {
        x: 0,
        y: 0,
        width: 120,
        height: 40,
    }
}

fn file(name: &str) -> NodeSpec {
    NodeSpec::Pane(PaneSpec::new(PaneContent::File(name.into())))
}

fn flex(node: NodeSpec) -> SizedNode {
    SizedNode { size: None, node }
}

fn sized(size: Size, node: NodeSpec) -> SizedNode {
    SizedNode {
        size: Some(size),
        node,
    }
}

fn columns(children: Vec<SizedNode>) -> NodeSpec {
    NodeSpec::Split {
        orientation: SplitOrientation::Vertical,
        children,
    }
}

fn size_of(node: &PaneNode) -> SplitSize {
    match node {
        PaneNode::VerticalSplit { size, .. } | PaneNode::HorizontalSplit { size, .. } => *size,
        PaneNode::Leaf(_) => panic!("expected a split, got a leaf"),
    }
}

fn ratio_of(node: &PaneNode) -> f32 {
    match size_of(node) {
        SplitSize::Ratio(ratio) => ratio,
        pinned => panic!("expected a ratio split, got {pinned:?}"),
    }
}

fn sized_area(width: u16, height: u16) -> PaneRect {
    PaneRect {
        x: 0,
        y: 0,
        width,
        height,
    }
}

/// The width of every pane in `tree` laid out `width` wide, by pane index.
fn widths(tree: &PaneTree, width: u16) -> Vec<u16> {
    let mut rects = tree.compute_rects(sized_area(width, 40));
    rects.sort_by_key(|(idx, _)| *idx);
    rects.into_iter().map(|(_, r)| r.width).collect()
}

/// A tree whose geometry is `lowered`, with fresh panes.
fn tree_of(spec: &NodeSpec, width: u16) -> PaneTree {
    let lowered = lower(spec, sized_area(width, 40)).unwrap();
    let panes = lowered.panes.iter().map(|_| first_pane()).collect();
    PaneTree::from_parts(lowered.root, panes, lowered.focus).unwrap()
}

fn rects_by_id(tree: &PaneTree) -> HashMap<PaneId, PaneRect> {
    tree.compute_rects(area())
        .into_iter()
        .map(|(idx, rect)| (tree.leaves()[idx].id, rect))
        .collect()
}

/// Capture `tree`, lower the capture, and rebuild a tree from it whose panes
/// are the original ones (found by the `Existing` ids the capture recorded).
fn relower(tree: &PaneTree) -> PaneTree {
    let lowered = lower(&capture(tree), area()).unwrap();
    let states = lowered
        .panes
        .iter()
        .map(|pane| match pane.content {
            PaneContent::Existing(id) => tree.leaves()[tree.index_of(id).unwrap()],
            ref other => panic!("capture produced a non-existing pane: {other:?}"),
        })
        .collect();
    PaneTree::from_parts(lowered.root, states, lowered.focus).unwrap()
}

fn assert_same_geometry(a: &PaneTree, b: &PaneTree) {
    let (ra, rb) = (rects_by_id(a), rects_by_id(b));
    assert_eq!(ra.len(), rb.len(), "pane count differs");
    for (id, rect) in &ra {
        let other = rb[id];
        let close = |x: u16, y: u16| x.abs_diff(y) <= 1;
        assert!(
            close(rect.x, other.x)
                && close(rect.y, other.y)
                && close(rect.width, other.width)
                && close(rect.height, other.height),
            "pane {id:?}: {rect:?} became {other:?}"
        );
    }
}

fn first_pane() -> PaneState {
    PaneState {
        id: PaneId::next(),
        ..PaneState::default()
    }
}

/// A tree of `n` panes built by splitting, alternating orientation, each new
/// pane made active so the splits nest rather than fan out.
fn tree_with(n: usize) -> PaneTree {
    let mut t = PaneTree::single(first_pane());
    for i in 1..n {
        let orientation = if i % 2 == 0 {
            SplitOrientation::Horizontal
        } else {
            SplitOrientation::Vertical
        };
        let idx = t.split_active(orientation);
        t.set_active(idx);
    }
    t
}

#[test]
fn three_unsized_columns_lower_to_thirds() {
    let spec = columns(vec![flex(file("a")), flex(file("b")), flex(file("c"))]);
    let lowered = lower(&spec, area()).unwrap();
    assert_eq!(lowered.panes.len(), 3);
    let PaneNode::VerticalSplit {
        right,
        size: SplitSize::Ratio(ratio),
        ..
    } = &lowered.root
    else {
        panic!("expected columns, got {:?}", lowered.root);
    };
    assert!((ratio - 1.0 / 3.0).abs() < 1e-5, "{ratio}");
    assert!((ratio_of(right) - 0.5).abs() < 1e-5);
}

#[test]
fn sized_children_take_theirs_and_the_rest_share() {
    let spec = columns(vec![
        sized(Size::Fraction(0.5), file("a")),
        flex(file("b")),
        flex(file("c")),
    ]);
    let lowered = lower(&spec, area()).unwrap();
    let PaneNode::VerticalSplit {
        right,
        size: SplitSize::Ratio(ratio),
        ..
    } = &lowered.root
    else {
        panic!("expected columns");
    };
    assert!((ratio - 0.5).abs() < 1e-5);
    assert!((ratio_of(right) - 0.5).abs() < 1e-5);
}

#[test]
fn cells_lower_to_a_pinned_split() {
    let spec = columns(vec![
        sized(Size::Cells(30), file("tree")),
        flex(file("main")),
    ]);
    let lowered = lower(&spec, area()).unwrap();
    assert_eq!(
        size_of(&lowered.root),
        SplitSize::Pinned {
            child: SplitChild::First,
            cells: 30
        }
    );
}

/// A sidebar keeps its 30 columns however wide the window gets, and the
/// other pane takes the difference: vim's `winfixwidth`.
#[test]
fn a_pinned_pane_keeps_its_cells_across_window_resizes() {
    let spec = columns(vec![
        sized(Size::Cells(30), file("tree")),
        flex(file("main")),
    ]);
    let tree = tree_of(&spec, 80);
    for width in [80, 200, 60, 35] {
        assert_eq!(widths(&tree, width), vec![30, width - 30], "at {width}");
    }
}

/// With the pin on the last pane, the panes before it share one ratio, so
/// they stay equal to each other as the window grows, rather than one of
/// them absorbing the whole change.
#[test]
fn a_pinned_last_pane_leaves_the_others_in_proportion() {
    let spec = columns(vec![
        flex(file("a")),
        flex(file("b")),
        sized(Size::Cells(20), file("tests")),
    ]);
    let tree = tree_of(&spec, 120);
    for width in [120, 220] {
        let w = widths(&tree, width);
        assert_eq!(w[2], 20, "at {width}: {w:?}");
        assert!(w[0].abs_diff(w[1]) <= 1, "at {width}: {w:?}");
    }
}

/// A window too narrow for the pin shrinks it rather than squeezing the
/// other pane out of sight.
#[test]
fn a_window_too_small_for_the_pin_shrinks_it_and_keeps_both_panes() {
    let spec = columns(vec![
        sized(Size::Cells(500), file("tree")),
        flex(file("main")),
    ]);
    let tree = tree_of(&spec, 120);
    let w = widths(&tree, 120);
    assert!(w[0] < 120 && w[1] >= 6, "{w:?}");
    assert!(f32::from(w[0]) / 120.0 <= MAX_SPLIT_RATIO + 0.01, "{w:?}");
}

#[test]
fn nested_cells_are_measured_against_their_own_parent() {
    // The right column is 60 wide; 15 cells of it are pinned.
    let spec = columns(vec![
        flex(file("left")),
        flex(columns(vec![
            sized(Size::Cells(15), file("narrow")),
            flex(file("wide")),
        ])),
    ]);
    let tree = tree_of(&spec, 120);
    assert_eq!(widths(&tree, 120), vec![60, 15, 45]);
}

/// `<C-w>>` on a pinned split moves the pin by one cell per press, and
/// `<C-w>=` leaves it alone.
#[test]
fn resize_moves_a_pin_by_cells_and_equalize_keeps_it() {
    let spec = columns(vec![
        sized(Size::Cells(30), file("tree")),
        flex(file("main")),
    ]);
    let mut tree = tree_of(&spec, 120);
    tree.set_active(0);
    assert!(tree.resize_active_split(SplitOrientation::Vertical, 0.05 * 3.0));
    assert_eq!(widths(&tree, 120), vec![33, 87]);
    tree.set_active(1);
    assert!(tree.resize_active_split(SplitOrientation::Vertical, 0.05));
    assert_eq!(
        widths(&tree, 120),
        vec![32, 88],
        "growing the other side shrinks the pin"
    );
    assert!(!tree.equalize_ratios(), "a pin is not equalised");
    assert_eq!(widths(&tree, 120), vec![32, 88]);
}

#[test]
fn capture_reads_a_pin_back_as_cells() {
    let spec = columns(vec![
        flex(file("a")),
        flex(file("b")),
        sized(Size::Cells(20), file("tests")),
    ]);
    let tree = tree_of(&spec, 120);
    let NodeSpec::Split { children, .. } = capture(&tree) else {
        panic!("expected a split");
    };
    assert_eq!(children.last().unwrap().size, Some(Size::Cells(20)));
    assert_same_geometry(&tree, &relower(&tree));
}

#[test]
fn a_single_child_split_lowers_to_the_child() {
    let spec = columns(vec![flex(file("only"))]);
    assert_eq!(lower(&spec, area()).unwrap().root, PaneNode::Leaf(0));
}

#[test]
fn focus_names_the_marked_pane_and_defaults_to_the_first() {
    let mut focused = PaneSpec::new(PaneContent::Empty);
    focused.focus = true;
    let spec = columns(vec![flex(file("a")), flex(NodeSpec::Pane(focused))]);
    assert_eq!(lower(&spec, area()).unwrap().focus, 1);
    let plain = columns(vec![flex(file("a")), flex(file("b"))]);
    assert_eq!(lower(&plain, area()).unwrap().focus, 0);
}

#[test]
fn invalid_specs_are_refused_with_a_reason() {
    let cases = [
        (columns(vec![]), LayoutError::EmptySplit),
        (
            columns(vec![sized(Size::Fraction(0.0), file("a"))]),
            LayoutError::FractionOutOfRange(0.0),
        ),
        (
            columns(vec![sized(Size::Fraction(1.0), file("a"))]),
            LayoutError::FractionOutOfRange(1.0),
        ),
        (
            columns(vec![sized(Size::Cells(0), file("a"))]),
            LayoutError::ZeroCells,
        ),
    ];
    for (spec, err) in cases {
        assert_eq!(lower(&spec, area()), Err(err.clone()));
        assert!(!err.to_string().is_empty());
    }

    let over = columns(vec![
        sized(Size::Fraction(0.7), file("a")),
        sized(Size::Fraction(0.6), file("b")),
    ]);
    let err = lower(&over, area()).unwrap_err();
    assert!(
        matches!(err, LayoutError::FractionsExceedWhole(_)),
        "{err:?}"
    );
    assert!(err.to_string().contains("130%"), "{err}");

    let mut focused = PaneSpec::new(PaneContent::Empty);
    focused.focus = true;
    let two = columns(vec![
        flex(NodeSpec::Pane(focused.clone())),
        flex(NodeSpec::Pane(focused)),
    ]);
    assert_eq!(lower(&two, area()), Err(LayoutError::MultipleFocus));

    assert_eq!(
        LayoutSpec { tabs: vec![] }.validate(),
        Err(LayoutError::NoTabs)
    );
}

#[test]
fn capturing_three_columns_gives_three_children_not_two_levels() {
    // Splitting the same pane twice nests on the LEFT: V(V(a, c), b).
    let mut t = PaneTree::single(first_pane());
    t.split_active(SplitOrientation::Vertical);
    t.split_active(SplitOrientation::Vertical);
    let NodeSpec::Split {
        orientation,
        children,
    } = capture(&t)
    else {
        panic!("expected a split");
    };
    assert_eq!(orientation, SplitOrientation::Vertical);
    let fractions: Vec<f32> = children
        .iter()
        .map(|c| match c.size {
            Some(Size::Fraction(f)) => f,
            other => panic!("capture should record a fraction, got {other:?}"),
        })
        .collect();
    assert_eq!(fractions.len(), 3);
    for (got, want) in fractions.iter().zip([0.25, 0.25, 0.5]) {
        assert!((got - want).abs() < 1e-5, "{fractions:?}");
    }
    assert_same_geometry(&t, &relower(&t));
}

#[test]
fn capture_round_trips_geometry_for_one_to_six_panes() {
    for n in 1..=6 {
        let t = tree_with(n);
        assert_same_geometry(&t, &relower(&t));
    }
}

#[test]
fn capture_round_trips_resized_splits() {
    let mut t = tree_with(4);
    t.set_active(0);
    t.resize_active_split(SplitOrientation::Vertical, 0.2);
    t.set_active(2);
    t.resize_active_split(SplitOrientation::Horizontal, -0.15);
    assert_same_geometry(&t, &relower(&t));
}

#[test]
fn capture_marks_the_active_pane_as_focused() {
    let mut t = tree_with(3);
    t.set_active(1);
    let active = t.active().id;
    assert_eq!(relower(&t).active().id, active);
}

#[test]
fn from_parts_refuses_a_tree_that_does_not_match_its_leaves() {
    let two = || vec![PaneState::default(), PaneState::default()];
    let pair = |a, b| PaneNode::VerticalSplit {
        left: Box::new(PaneNode::Leaf(a)),
        right: Box::new(PaneNode::Leaf(b)),
        size: SplitSize::Ratio(0.5),
    };
    assert!(PaneTree::from_parts(pair(0, 1), two(), 1).is_some());
    assert!(
        PaneTree::from_parts(pair(0, 0), two(), 0).is_none(),
        "leaf drawn twice"
    );
    assert!(
        PaneTree::from_parts(pair(0, 2), two(), 0).is_none(),
        "leaf out of range"
    );
    assert!(
        PaneTree::from_parts(PaneNode::Leaf(0), two(), 0).is_none(),
        "leaf never drawn"
    );
    assert!(
        PaneTree::from_parts(pair(0, 1), two(), 2).is_none(),
        "active out of range"
    );
}
