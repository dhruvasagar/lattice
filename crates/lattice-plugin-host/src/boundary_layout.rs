//! The layout and placement vocabulary across the WIT boundary: `placement`
//! for `display-buffer`, placement rules, the flat node list a layout
//! crosses as, and the `layout.snapshot` answer.
//!
//! WIT has no recursive types, so a tab's tree crosses as a list of nodes,
//! root first, each split naming its children by index. Reading one back is
//! where a guest's tree is checked: every index in range, no node a child
//! twice (which is also what rules out a cycle), and every node reached. A
//! tree that fails any of these is refused whole, with the reason, since a
//! broken shape has no sensible partial reading.

use lattice_core::BufferId;
use lattice_core::ui::display::{Edge, Placement, PlacementRule, RuleMatch, RuleTier};
use lattice_core::ui::layout::{
    ApplyTarget, BufferRef, LayoutSnapshot, LayoutSpec, NodeSpec, PaneContent, PaneSpec, Size,
    SizedNode, TabSpec,
};
use lattice_core::ui::pane::{PaneId, SplitOrientation};

use crate::lattice::plugin_host::types::{
    ApplyTarget as WitApplyTarget, BufferRef as WitBufferRef, Edge as WitEdge,
    LayoutNode as WitLayoutNode, LayoutNodeKind as WitLayoutNodeKind, LayoutPane as WitLayoutPane,
    LayoutSplit as WitLayoutSplit, LayoutTab as WitLayoutTab, PaneContent as WitPaneContent,
    Placement as WitPlacement, PlacementRule as WitPlacementRule, RuleMatch as WitRuleMatch,
    RuleTier as WitRuleTier, SidePlacement as WitSidePlacement, Size as WitSize,
    SplitOrientation as WitSplitOrientation,
};

/// The most nodes one tab may cross with. A tab cannot show more panes than
/// it has cells, and a bound keeps a hostile list from costing the host a
/// deep recursion.
pub const MAX_LAYOUT_NODES: usize = 1024;

/// The deepest one tab's splits may nest. Building, checking and applying a
/// layout recurse once per level, and no screen shows splits nested this far.
pub const MAX_LAYOUT_DEPTH: usize = 32;

/// The most tabs one layout may make.
pub const MAX_LAYOUT_TABS: usize = 64;

pub(crate) fn orientation_to_wit(o: SplitOrientation) -> WitSplitOrientation {
    match o {
        SplitOrientation::Horizontal => WitSplitOrientation::Horizontal,
        SplitOrientation::Vertical => WitSplitOrientation::Vertical,
    }
}

pub(crate) fn orientation_from_wit(o: WitSplitOrientation) -> SplitOrientation {
    match o {
        WitSplitOrientation::Horizontal => SplitOrientation::Horizontal,
        WitSplitOrientation::Vertical => SplitOrientation::Vertical,
    }
}

pub(crate) fn size_to_wit(s: Size) -> WitSize {
    match s {
        Size::Fraction(f) => WitSize::Fraction(f),
        Size::Cells(c) => WitSize::Cells(c),
    }
}

pub(crate) fn size_from_wit(s: WitSize) -> Size {
    match s {
        WitSize::Fraction(f) => Size::Fraction(f),
        WitSize::Cells(c) => Size::Cells(c),
    }
}

fn edge_to_wit(e: Edge) -> WitEdge {
    match e {
        Edge::Left => WitEdge::Left,
        Edge::Right => WitEdge::Right,
        Edge::Top => WitEdge::Top,
        Edge::Bottom => WitEdge::Bottom,
    }
}

fn edge_from_wit(e: WitEdge) -> Edge {
    match e {
        WitEdge::Left => Edge::Left,
        WitEdge::Right => Edge::Right,
        WitEdge::Top => Edge::Top,
        WitEdge::Bottom => Edge::Bottom,
    }
}

/// A placement a plugin can name. The overlays are the host's help views
/// and have no mirror.
pub fn placement_to_wit(p: Placement) -> Result<WitPlacement, String> {
    Ok(match p {
        Placement::ActivePane => WitPlacement::ActivePane,
        Placement::Split { orientation } => WitPlacement::Split(orientation_to_wit(orientation)),
        Placement::Side { edge, size } => WitPlacement::Side(WitSidePlacement {
            edge: edge_to_wit(edge),
            size: size.map(size_to_wit),
        }),
        Placement::Tab => WitPlacement::Tab,
        other => {
            return Err(format!(
                "placement {other:?} has no WIT mirror (an overlay)"
            ));
        }
    })
}

pub fn placement_from_wit(p: WitPlacement) -> Placement {
    match p {
        WitPlacement::ActivePane => Placement::ActivePane,
        WitPlacement::Split(o) => Placement::Split {
            orientation: orientation_from_wit(o),
        },
        WitPlacement::Side(side) => Placement::Side {
            edge: edge_from_wit(side.edge),
            size: side.size.map(size_from_wit),
        },
        WitPlacement::Tab => Placement::Tab,
    }
}

/// The tiers a plugin may name. `init.rs`'s own and the host's are set by
/// the host, never crossed.
pub(crate) fn rule_tier_to_wit(t: &RuleTier) -> Result<WitRuleTier, String> {
    match t {
        RuleTier::Project(root) => root
            .to_str()
            .map(|root| WitRuleTier::Project(root.to_owned()))
            .ok_or_else(|| format!("project root {} is not UTF-8", root.display())),
        RuleTier::User => Ok(WitRuleTier::User),
        other => Err(format!("rule tier {other:?} has no WIT mirror")),
    }
}

/// A project's root must be absolute: it is compared with the root the
/// host resolves for an open, which always is, so a relative one would
/// name no project and its rules would never apply.
pub(crate) fn rule_tier_from_wit(t: WitRuleTier) -> Result<RuleTier, String> {
    match t {
        WitRuleTier::Project(root) => {
            let root = std::path::PathBuf::from(root);
            if root.is_absolute() {
                Ok(RuleTier::Project(root))
            } else {
                Err(format!(
                    "placement rules for project {} refused: a project's root is an absolute path",
                    root.display()
                ))
            }
        }
        WitRuleTier::User => Ok(RuleTier::User),
    }
}

pub(crate) fn rule_to_wit(rule: &PlacementRule) -> Result<WitPlacementRule, String> {
    Ok(WitPlacementRule {
        matches: WitRuleMatch {
            source: rule.matches.source.clone(),
            major: rule.matches.major.clone(),
            name: rule.matches.name.clone(),
            path: rule.matches.path.clone(),
        },
        place: placement_to_wit(rule.place)?,
        focus: rule.focus,
        reuse: rule.reuse,
    })
}

/// A guest's rule as it wrote it; the host compiles it, and refuses the set
/// with the rule's position if it does not.
pub(crate) fn rule_from_wit(rule: WitPlacementRule) -> PlacementRule {
    PlacementRule {
        matches: RuleMatch {
            source: rule.matches.source,
            major: rule.matches.major,
            name: rule.matches.name,
            path: rule.matches.path,
        },
        place: placement_from_wit(rule.place),
        focus: rule.focus,
        reuse: rule.reuse,
    }
}

pub(crate) fn apply_target_to_wit(t: ApplyTarget) -> WitApplyTarget {
    match t {
        ApplyTarget::CurrentTab => WitApplyTarget::CurrentTab,
        ApplyTarget::NewTab => WitApplyTarget::NewTab,
    }
}

pub(crate) fn apply_target_from_wit(t: WitApplyTarget) -> ApplyTarget {
    match t {
        WitApplyTarget::CurrentTab => ApplyTarget::CurrentTab,
        WitApplyTarget::NewTab => ApplyTarget::NewTab,
    }
}

fn content_to_wit(c: &PaneContent) -> Result<WitPaneContent, String> {
    Ok(match c {
        PaneContent::Existing(id) => WitPaneContent::Existing(id.0),
        PaneContent::Buffer(BufferRef::Id(id)) => WitPaneContent::Buffer(WitBufferRef::Id(id.0)),
        PaneContent::Buffer(BufferRef::Name(name)) => {
            WitPaneContent::Buffer(WitBufferRef::Name(name.clone()))
        }
        PaneContent::File(path) => WitPaneContent::File(
            path.to_str()
                .ok_or_else(|| format!("a layout file is not UTF-8: {}", path.display()))?
                .to_string(),
        ),
        PaneContent::Command(line) => WitPaneContent::Command(line.clone()),
        PaneContent::Synthetic(buffer) => {
            WitPaneContent::Synthetic(crate::boundary_effect::synthetic_to_wit(buffer))
        }
        PaneContent::Empty => WitPaneContent::Empty,
    })
}

fn content_from_wit(c: WitPaneContent) -> PaneContent {
    match c {
        WitPaneContent::Existing(id) => PaneContent::Existing(PaneId(id)),
        WitPaneContent::Buffer(WitBufferRef::Id(id)) => {
            PaneContent::Buffer(BufferRef::Id(BufferId(id)))
        }
        WitPaneContent::Buffer(WitBufferRef::Name(name)) => {
            PaneContent::Buffer(BufferRef::Name(name))
        }
        WitPaneContent::File(path) => PaneContent::File(path.into()),
        WitPaneContent::Command(line) => PaneContent::Command(line),
        WitPaneContent::Synthetic(payload) => {
            PaneContent::Synthetic(crate::boundary_effect::synthetic_from_wit(payload))
        }
        WitPaneContent::Empty => PaneContent::Empty,
    }
}

/// A layout as its WIT tabs: each tree flattened root first, a split's
/// children after it in order.
pub fn layout_to_wit(spec: &LayoutSpec) -> Result<Vec<WitLayoutTab>, String> {
    spec.tabs
        .iter()
        .map(|tab| {
            let mut nodes = Vec::new();
            flatten(&tab.root, None, &mut nodes)?;
            Ok(WitLayoutTab {
                label: tab.label.clone(),
                nodes,
            })
        })
        .collect()
}

/// The host's snapshot as the guest reads it: each tab's tree flattened as
/// `apply-layout` takes it, so a snapshot applies back unchanged.
pub fn snapshot_to_wit(
    snapshot: &LayoutSnapshot,
) -> Result<crate::lattice::plugin_host::layout::LayoutSnapshot, String> {
    use crate::lattice::plugin_host::layout::{
        LayoutSnapshot as WitLayoutSnapshot, PaneInfo as WitPaneInfo, TabSnapshot as WitTabSnapshot,
    };
    let tabs = snapshot
        .tabs
        .iter()
        .map(|tab| {
            let mut nodes = Vec::new();
            flatten(&tab.root, None, &mut nodes)?;
            Ok(WitTabSnapshot {
                id: tab.id.0,
                shape: tab.shape,
                label: tab.label.clone(),
                nodes,
                panes: tab
                    .panes
                    .iter()
                    .map(|pane| WitPaneInfo {
                        id: pane.id.0,
                        buffer: pane.buffer.0,
                        name: pane.name.clone(),
                        path: pane.path.as_ref().map(|p| p.display().to_string()),
                        major: pane.major.clone(),
                        active: pane.active,
                    })
                    .collect(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(WitLayoutSnapshot {
        tabs,
        active_tab: u32::try_from(snapshot.active_tab).unwrap_or(u32::MAX),
        width: snapshot.area.width,
        height: snapshot.area.height,
    })
}

/// Push `node` and its subtree; return its index.
fn flatten(
    node: &NodeSpec,
    size: Option<Size>,
    out: &mut Vec<WitLayoutNode>,
) -> Result<u32, String> {
    let at = out.len();
    let index = u32::try_from(at).map_err(|_| "a layout has too many nodes".to_string())?;
    match node {
        NodeSpec::Pane(pane) => out.push(WitLayoutNode {
            kind: WitLayoutNodeKind::Pane(WitLayoutPane {
                content: content_to_wit(&pane.content)?,
                focus: pane.focus,
            }),
            size: size.map(size_to_wit),
        }),
        NodeSpec::Split {
            orientation,
            children,
        } => {
            // The split's slot first, so the root stays at 0; its children
            // are filled in once their indices are known.
            out.push(WitLayoutNode {
                kind: WitLayoutNodeKind::Split(WitLayoutSplit {
                    orientation: orientation_to_wit(*orientation),
                    children: Vec::new(),
                }),
                size: size.map(size_to_wit),
            });
            let mut indices = Vec::with_capacity(children.len());
            for child in children {
                indices.push(flatten(&child.node, child.size, out)?);
            }
            if let WitLayoutNodeKind::Split(split) = &mut out[at].kind {
                split.children = indices;
            }
        }
    }
    Ok(index)
}

/// A guest's layout, checked: each tab's nodes must form exactly one tree
/// rooted at node 0. Sizes, focus and emptiness are checked later, by
/// [`LayoutSpec::validate`], which every apply runs.
pub fn layout_from_wit(tabs: Vec<WitLayoutTab>) -> Result<LayoutSpec, String> {
    if tabs.len() > MAX_LAYOUT_TABS {
        return Err(format!(
            "layout has {} tabs, more than {MAX_LAYOUT_TABS}",
            tabs.len()
        ));
    }
    let tabs = tabs
        .into_iter()
        .enumerate()
        .map(|(t, tab)| {
            tree_from_nodes(tab.nodes)
                .map(|root| TabSpec {
                    label: tab.label,
                    root,
                })
                .map_err(|reason| format!("layout tab {}: {reason}", t + 1))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(LayoutSpec { tabs })
}

fn tree_from_nodes(nodes: Vec<WitLayoutNode>) -> Result<NodeSpec, String> {
    if nodes.is_empty() {
        return Err("it has no nodes".to_string());
    }
    if nodes.len() > MAX_LAYOUT_NODES {
        return Err(format!(
            "it has {} nodes, more than {MAX_LAYOUT_NODES}",
            nodes.len()
        ));
    }
    // Every index must be some split's child exactly once, and none may be
    // the root: that makes the list a tree, so the build below cannot loop.
    let mut parent_of: Vec<Option<usize>> = vec![None; nodes.len()];
    for (at, node) in nodes.iter().enumerate() {
        if let WitLayoutNodeKind::Split(split) = &node.kind {
            for &child in &split.children {
                let child = child as usize;
                if child >= nodes.len() {
                    return Err(format!(
                        "node {at} names child {child}, but there are {} nodes",
                        nodes.len()
                    ));
                }
                if child == 0 {
                    return Err(format!("node {at} names the root as a child"));
                }
                if let Some(other) = parent_of[child] {
                    return Err(format!("node {child} is a child of both {other} and {at}"));
                }
                parent_of[child] = Some(at);
            }
        }
    }
    if let Some(orphan) = (1..nodes.len()).find(|&i| parent_of[i].is_none()) {
        return Err(format!("node {orphan} is not part of the tree"));
    }
    // One parent each and the root parentless still allows a loop detached
    // from the root (1 -> 2 -> 1); such nodes are never reached from it.
    let mut reached = vec![false; nodes.len()];
    let mut stack = vec![(0usize, 0usize)];
    while let Some((at, depth)) = stack.pop() {
        reached[at] = true;
        if let WitLayoutNodeKind::Split(split) = &nodes[at].kind {
            if depth >= MAX_LAYOUT_DEPTH {
                return Err(format!("its splits nest more than {MAX_LAYOUT_DEPTH} deep"));
            }
            stack.extend(split.children.iter().map(|&c| (c as usize, depth + 1)));
        }
    }
    if let Some(stray) = reached.iter().position(|r| !r) {
        return Err(format!("node {stray} is not reached from the root"));
    }
    let mut slots: Vec<Option<WitLayoutNode>> = nodes.into_iter().map(Some).collect();
    Ok(build(0, &mut slots))
}

/// Build node `at`, taking it out of `slots`. Only called on a checked tree,
/// where every node is taken exactly once.
fn build(at: usize, slots: &mut [Option<WitLayoutNode>]) -> NodeSpec {
    let Some(node) = slots.get_mut(at).and_then(Option::take) else {
        return NodeSpec::Pane(PaneSpec::new(PaneContent::Empty));
    };
    match node.kind {
        WitLayoutNodeKind::Pane(pane) => NodeSpec::Pane(PaneSpec {
            content: content_from_wit(pane.content),
            focus: pane.focus,
        }),
        WitLayoutNodeKind::Split(split) => NodeSpec::Split {
            orientation: orientation_from_wit(split.orientation),
            children: split
                .children
                .iter()
                .map(|&child| {
                    let size = slots
                        .get(child as usize)
                        .and_then(Option::as_ref)
                        .and_then(|n| n.size)
                        .map(size_from_wit);
                    SizedNode {
                        size,
                        node: build(child as usize, slots),
                    }
                })
                .collect(),
        },
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn pane(content: WitPaneContent, size: Option<WitSize>) -> WitLayoutNode {
        WitLayoutNode {
            kind: WitLayoutNodeKind::Pane(WitLayoutPane {
                content,
                focus: false,
            }),
            size,
        }
    }

    fn split(children: Vec<u32>) -> WitLayoutNode {
        WitLayoutNode {
            kind: WitLayoutNodeKind::Split(WitLayoutSplit {
                orientation: WitSplitOrientation::Vertical,
                children,
            }),
            size: None,
        }
    }

    fn tab(nodes: Vec<WitLayoutNode>) -> Vec<WitLayoutTab> {
        vec![WitLayoutTab { label: None, nodes }]
    }

    #[test]
    fn a_layout_round_trips_through_its_flat_form() {
        let spec = LayoutSpec {
            tabs: vec![TabSpec {
                label: Some("work".into()),
                root: NodeSpec::Split {
                    orientation: SplitOrientation::Vertical,
                    children: vec![
                        SizedNode {
                            size: Some(Size::Cells(30)),
                            node: NodeSpec::Pane(PaneSpec::new(PaneContent::Command(
                                "file-tree".into(),
                            ))),
                        },
                        SizedNode {
                            size: None,
                            node: NodeSpec::Split {
                                orientation: SplitOrientation::Horizontal,
                                children: vec![
                                    SizedNode {
                                        size: Some(Size::Fraction(0.7)),
                                        node: NodeSpec::Pane(PaneSpec {
                                            content: PaneContent::File("/w/src/main.rs".into()),
                                            focus: true,
                                        }),
                                    },
                                    SizedNode {
                                        size: None,
                                        node: NodeSpec::Pane(PaneSpec::new(PaneContent::Buffer(
                                            BufferRef::Name("*compilation*".into()),
                                        ))),
                                    },
                                ],
                            },
                        },
                        SizedNode {
                            size: None,
                            node: NodeSpec::Pane(PaneSpec::new(PaneContent::Existing(PaneId(4)))),
                        },
                        SizedNode {
                            size: None,
                            node: NodeSpec::Pane(PaneSpec::new(PaneContent::Synthetic(
                                lattice_core::ui::display::SyntheticBuffer {
                                    name: "*held*".into(),
                                    mode_id: "held-mode".into(),
                                    content: Some("text\n".into()),
                                    cursor: Some(lattice_protocol::position::Position::new(1, 0)),
                                    activate_minor: Some("minor-mode".into()),
                                },
                            ))),
                        },
                    ],
                },
            }],
        };
        let wit = layout_to_wit(&spec).unwrap();
        assert_eq!(
            wit[0].nodes.len(),
            7,
            "root, tree, inner split, two panes, existing, synthetic"
        );
        assert_eq!(layout_from_wit(wit).unwrap(), spec);
    }

    #[test]
    fn a_malformed_tree_is_refused_with_its_reason() {
        let cases: Vec<(Vec<WitLayoutNode>, &str)> = vec![
            (vec![], "no nodes"),
            (
                vec![split(vec![1, 5]), pane(WitPaneContent::Empty, None)],
                "there are 2 nodes",
            ),
            (vec![split(vec![0])], "names the root"),
            (
                vec![split(vec![1, 1]), pane(WitPaneContent::Empty, None)],
                "child of both 0 and 0",
            ),
            (
                vec![
                    pane(WitPaneContent::Empty, None),
                    pane(WitPaneContent::Empty, None),
                ],
                "node 1 is not part of the tree",
            ),
            (
                vec![
                    pane(WitPaneContent::Empty, None),
                    split(vec![2]),
                    split(vec![1]),
                ],
                "not reached from the root",
            ),
        ];
        for (nodes, expected) in cases {
            let err = layout_from_wit(tab(nodes)).unwrap_err();
            assert!(err.starts_with("layout tab 1: "), "{err}");
            assert!(err.contains(expected), "{err} should say {expected}");
        }
    }

    #[test]
    fn a_tree_past_the_node_bound_is_refused() {
        let nodes = (0..=MAX_LAYOUT_NODES)
            .map(|_| pane(WitPaneContent::Empty, None))
            .collect();
        let err = layout_from_wit(tab(nodes)).unwrap_err();
        assert!(err.contains("more than"), "{err}");
    }

    /// A chain of single-child splits: legal shape, but deeper than any
    /// screen, so refused before anything recurses over it.
    #[test]
    fn splits_nested_past_the_depth_bound_are_refused() {
        let chain = |splits: usize| -> Vec<WitLayoutNode> {
            let mut nodes: Vec<WitLayoutNode> = (0..splits)
                .map(|at| WitLayoutNode {
                    kind: WitLayoutNodeKind::Split(WitLayoutSplit {
                        orientation: WitSplitOrientation::Vertical,
                        children: vec![at as u32 + 1],
                    }),
                    size: None,
                })
                .collect();
            nodes.push(pane(WitPaneContent::Empty, None));
            nodes
        };
        assert!(layout_from_wit(tab(chain(MAX_LAYOUT_DEPTH))).is_ok());
        let err = layout_from_wit(tab(chain(MAX_LAYOUT_DEPTH + 1))).unwrap_err();
        assert!(err.contains("nest more than"), "{err}");
        let many = (0..=MAX_LAYOUT_TABS)
            .flat_map(|_| tab(vec![pane(WitPaneContent::Empty, None)]))
            .collect();
        let err = layout_from_wit(many).unwrap_err();
        assert!(err.contains("tabs, more than"), "{err}");
    }

    #[test]
    fn every_plugin_placement_round_trips_and_overlays_are_refused() {
        for p in [
            Placement::ActivePane,
            Placement::Split {
                orientation: SplitOrientation::Vertical,
            },
            Placement::Side {
                edge: Edge::Bottom,
                size: Some(Size::Fraction(0.3)),
            },
            Placement::Side {
                edge: Edge::Left,
                size: None,
            },
            Placement::Tab,
        ] {
            assert_eq!(placement_from_wit(placement_to_wit(p).unwrap()), p);
        }
        let popup = Placement::Popup(Default::default());
        assert!(placement_to_wit(popup).is_err());
    }

    /// A snapshot crosses as the nodes `apply-layout` takes, so a plugin
    /// that reads the layout can hand it straight back.
    #[test]
    fn a_snapshot_reads_back_as_a_layout() {
        use lattice_core::ui::layout::{PaneInfo, TabSnapshot};
        let focused = PaneSpec {
            focus: true,
            ..PaneSpec::new(PaneContent::Existing(PaneId(4)))
        };
        let root = NodeSpec::Split {
            orientation: SplitOrientation::Vertical,
            children: vec![
                SizedNode {
                    size: Some(Size::Cells(30)),
                    node: NodeSpec::Pane(PaneSpec::new(PaneContent::Existing(PaneId(3)))),
                },
                SizedNode {
                    size: None,
                    node: NodeSpec::Pane(focused),
                },
            ],
        };
        let info = |id: u32, active| PaneInfo {
            id: PaneId(id),
            buffer: BufferId(id + 10),
            name: None,
            path: Some(std::path::PathBuf::from(format!("/p/{id}.rs"))),
            major: Some("rust-mode".into()),
            active,
        };
        let snapshot = LayoutSnapshot {
            tabs: vec![TabSnapshot {
                id: lattice_core::ui::tab::TabId(7),
                shape: 3,
                label: Some("work".into()),
                root: root.clone(),
                panes: vec![info(3, false), info(4, true)],
            }],
            active_tab: 0,
            area: lattice_core::ui::pane::PaneRect {
                x: 0,
                y: 0,
                width: 120,
                height: 40,
            },
        };
        let wire = snapshot_to_wit(&snapshot).unwrap();
        assert_eq!((wire.width, wire.height, wire.active_tab), (120, 40, 0));
        let tab = &wire.tabs[0];
        assert_eq!((tab.id, tab.shape), (7, 3));
        assert_eq!(tab.panes.len(), 2);
        assert_eq!(tab.panes[1].id, 4);
        assert!(tab.panes[1].active);
        assert_eq!(tab.panes[0].path.as_deref(), Some("/p/3.rs"));

        let back = layout_from_wit(vec![WitLayoutTab {
            label: tab.label.clone(),
            nodes: tab.nodes.clone(),
        }])
        .unwrap();
        assert_eq!(back.tabs[0].root, root);
        assert_eq!(back.tabs[0].label.as_deref(), Some("work"));
    }

    /// A rule crosses as it was written; the tiers the host keeps for itself
    /// do not cross at all.
    #[test]
    fn a_rule_crosses_and_the_host_tiers_do_not() {
        let rule = PlacementRule {
            matches: RuleMatch {
                source: Some("compile.output".into()),
                major: None,
                name: Some("\\*compilation\\*".into()),
                path: None,
            },
            place: Placement::Side {
                edge: Edge::Bottom,
                size: Some(Size::Fraction(0.3)),
            },
            focus: Some(false),
            reuse: true,
        };
        assert_eq!(rule_from_wit(rule_to_wit(&rule).unwrap()), rule);
        let root = std::env::temp_dir().join("project");
        for tier in [RuleTier::Project(root), RuleTier::User] {
            assert_eq!(
                rule_tier_from_wit(rule_tier_to_wit(&tier).unwrap()).unwrap(),
                tier
            );
        }
        assert!(rule_tier_to_wit(&RuleTier::Init).is_err());
        assert!(rule_tier_to_wit(&RuleTier::Host).is_err());
        assert!(rule_tier_from_wit(WitRuleTier::Project("repo".to_string())).is_err());
    }
}
