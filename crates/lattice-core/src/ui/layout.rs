//! A description of a tab's panes, and its conversion to and from the pane
//! tree.
//!
//! A [`LayoutSpec`] is what a layout file, a preset or a captured arrangement
//! says: which panes, split which way, how big, holding what. Splits are
//! **n-ary** here, because three columns are one decision to the person
//! writing them, and are lowered to the binary [`PaneNode`] the tree stores.
//! [`capture`] is the inverse, folding a chain of same-orientation binary
//! splits back into one n-ary split, so capturing three columns gives three
//! children rather than two levels of nesting.
//!
//! Nothing here touches the editor. Applying a lowered layout (assigning
//! buffers, running commands, publishing) is the host's job; this module only
//! owns the shape. See `docs/dev/architecture/layout.md` §4.

use std::fmt;
use std::path::PathBuf;

use crate::BufferId;
use crate::ui::pane::{
    MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneId, PaneNode, PaneRect, PaneTree, SplitOrientation,
};

/// A layout: one or more tabs, each a tree of panes.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutSpec {
    /// The tabs, in order. Never empty in a valid spec.
    pub tabs: Vec<TabSpec>,
}

/// One tab of a [`LayoutSpec`].
#[derive(Debug, Clone, PartialEq)]
pub struct TabSpec {
    /// The tab's label. `None` leaves the tabline to derive one from the
    /// active pane's buffer, as it does for any tab.
    pub label: Option<String>,
    /// The tab's pane tree.
    pub root: NodeSpec,
}

/// A node of a layout tree: a split with any number of children, or a pane.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeSpec {
    /// Children laid out along one orientation, first child top or left.
    Split {
        /// `Vertical` puts the children side by side (`:vsplit`),
        /// `Horizontal` stacks them (`:split`).
        orientation: SplitOrientation,
        /// The children, each with an optional size.
        children: Vec<SizedNode>,
    },
    /// A single pane.
    Pane(PaneSpec),
}

/// A split's child and the share of the split it asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct SizedNode {
    /// `None` shares whatever the sized siblings leave, equally.
    pub size: Option<Size>,
    /// The child itself.
    pub node: NodeSpec,
}

/// How much of its parent split a child takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    /// A share of the parent, strictly between 0 and 1. A layout file
    /// writes it as a percentage (`"35%"`); capture and history keep the
    /// exact ratio, which a whole percent would round.
    Fraction(f32),
    /// A fixed number of columns (in a `Vertical` split) or rows (in a
    /// `Horizontal` one).
    Cells(u16),
}

/// A pane and what it shows.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneSpec {
    /// What fills the pane.
    pub content: PaneContent,
    /// Whether focus ends here once the layout is applied. At most one pane
    /// in a tab may set it; with none, focus goes to the first pane.
    pub focus: bool,
}

impl PaneSpec {
    /// An unfocused pane holding `content`.
    pub fn new(content: PaneContent) -> Self {
        Self {
            content,
            focus: false,
        }
    }
}

/// What a pane in a layout holds.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneContent {
    /// A pane that exists now, kept with its cursor, scroll and history.
    /// Presets and layout history use it; a layout file cannot name one,
    /// because pane ids do not outlive the process.
    Existing(PaneId),
    /// An open buffer.
    Buffer(BufferRef),
    /// A file, opened as `:e` opens it.
    File(PathBuf),
    /// An ex-command run with this pane focused (`terminal cargo watch`,
    /// `file-tree`). Whatever buffer it opens is the pane's. This is what
    /// keeps layouts free of buffer kinds: any command that opens a buffer
    /// can fill a pane.
    Command(String),
    /// The scratch buffer.
    Empty,
}

/// A buffer named in a layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BufferRef {
    /// By id, as a snapshot names it.
    Id(BufferId),
    /// By name, as a layout file names it (`*compilation*`).
    Name(String),
}

/// Why a spec could not be lowered.
#[derive(Debug, Clone, PartialEq)]
pub enum LayoutError {
    /// A layout with no tabs.
    NoTabs,
    /// A split with no children.
    EmptySplit,
    /// A [`Size::Fraction`] outside `0 < f < 1`.
    FractionOutOfRange(f32),
    /// A [`Size::Cells`] of zero.
    ZeroCells,
    /// The fractions of one split's children add up to more than the
    /// whole split.
    FractionsExceedWhole(f32),
    /// More than one pane in a tab asks for focus.
    MultipleFocus,
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTabs => write!(f, "a layout needs at least one tab"),
            Self::EmptySplit => write!(f, "a split needs at least one child"),
            Self::FractionOutOfRange(v) => {
                write!(f, "a size of {:.0}% is outside 1% to 99%", v * 100.0)
            }
            Self::ZeroCells => write!(f, "a fixed size must be at least one cell"),
            Self::FractionsExceedWhole(v) => write!(
                f,
                "a split's sizes add up to {:.0}%, more than the whole split",
                v * 100.0
            ),
            Self::MultipleFocus => write!(f, "only one pane in a tab can take focus"),
        }
    }
}

impl std::error::Error for LayoutError {}

impl LayoutSpec {
    /// Check every tab without lowering, so a layout file can be refused
    /// with a reason when it is read rather than when it is applied.
    pub fn validate(&self) -> Result<(), LayoutError> {
        if self.tabs.is_empty() {
            return Err(LayoutError::NoTabs);
        }
        for tab in &self.tabs {
            validate_tree(&tab.root)?;
        }
        Ok(())
    }
}

/// A tab's tree lowered to the binary form the pane tree stores.
#[derive(Debug, Clone, PartialEq)]
pub struct Lowered {
    /// The geometry. `PaneNode::Leaf(i)` indexes [`Self::panes`].
    pub root: PaneNode,
    /// The panes in depth-first order, first child first.
    pub panes: Vec<PaneSpec>,
    /// The index in [`Self::panes`] that takes focus.
    pub focus: usize,
}

/// Validate one tab's tree: every split non-empty, sizes in range, fractions
/// within the whole, at most one focused pane.
pub fn validate_tree(root: &NodeSpec) -> Result<(), LayoutError> {
    let mut focused = 0usize;
    validate_node(root, &mut focused)?;
    if focused > 1 {
        return Err(LayoutError::MultipleFocus);
    }
    Ok(())
}

fn validate_node(node: &NodeSpec, focused: &mut usize) -> Result<(), LayoutError> {
    match node {
        NodeSpec::Pane(pane) => {
            if pane.focus {
                *focused += 1;
            }
            Ok(())
        }
        NodeSpec::Split { children, .. } => {
            if children.is_empty() {
                return Err(LayoutError::EmptySplit);
            }
            let mut fractions = 0.0f32;
            for child in children {
                match child.size {
                    Some(Size::Fraction(v)) => {
                        if !(v > 0.0 && v < 1.0) {
                            return Err(LayoutError::FractionOutOfRange(v));
                        }
                        fractions += v;
                    }
                    Some(Size::Cells(0)) => return Err(LayoutError::ZeroCells),
                    Some(Size::Cells(_)) | None => {}
                }
                validate_node(&child.node, focused)?;
            }
            // A hair of slack: captured fractions are products of ratios and
            // can sum to 1.0000001 for a split that fills its parent exactly.
            if fractions > 1.0 + 1e-4 {
                return Err(LayoutError::FractionsExceedWhole(fractions));
            }
            Ok(())
        }
    }
}

/// Lower one tab's tree into `area`, the tab's size in cells.
///
/// `area` is needed because a [`Size::Cells`] child becomes a ratio of its
/// parent's extent. A fixed size larger than the window does not fail: it is
/// clamped like any ratio, so a layout written for a wide screen still opens
/// on a narrow one with every pane visible.
pub fn lower(root: &NodeSpec, area: PaneRect) -> Result<Lowered, LayoutError> {
    validate_tree(root)?;
    let mut panes = Vec::new();
    let root = lower_node(root, area.width, area.height, &mut panes);
    let focus = panes.iter().position(|p| p.focus).unwrap_or(0);
    Ok(Lowered { root, panes, focus })
}

fn lower_node(node: &NodeSpec, width: u16, height: u16, panes: &mut Vec<PaneSpec>) -> PaneNode {
    match node {
        NodeSpec::Pane(pane) => {
            panes.push(pane.clone());
            PaneNode::Leaf(panes.len() - 1)
        }
        NodeSpec::Split {
            orientation,
            children,
        } => {
            let extent = along(*orientation, width, height);
            let shares = shares(children, extent);
            fold(*orientation, children, &shares, width, height, panes)
        }
    }
}

/// The extent of `width` x `height` along `orientation`'s cut.
fn along(orientation: SplitOrientation, width: u16, height: u16) -> u16 {
    match orientation {
        SplitOrientation::Vertical => width,
        SplitOrientation::Horizontal => height,
    }
}

/// Each child's share of its split, summing to 1.
///
/// Sized children take theirs (a `Cells` size as a share of `extent`);
/// flexible ones split what is left equally. When the sized children leave
/// nothing, or overflow (fixed cells on a small window), every share is
/// scaled to fit and flexible children keep a minimum share, so no child
/// collapses to nothing.
fn shares(children: &[SizedNode], extent: u16) -> Vec<f32> {
    let extent = f32::from(extent.max(1));
    let sized: Vec<Option<f32>> = children
        .iter()
        .map(|c| match c.size {
            Some(Size::Fraction(v)) => Some(v),
            Some(Size::Cells(n)) => Some(f32::from(n) / extent),
            None => None,
        })
        .collect();
    let sized_total: f32 = sized.iter().flatten().sum();
    let flexible = sized.iter().filter(|s| s.is_none()).count();
    let each = if flexible == 0 {
        0.0
    } else {
        ((1.0 - sized_total) / flexible as f32).max(MIN_SPLIT_RATIO)
    };
    let raw: Vec<f32> = sized.into_iter().map(|s| s.unwrap_or(each)).collect();
    let total: f32 = raw.iter().sum();
    if total <= 0.0 {
        return vec![1.0 / children.len() as f32; children.len()];
    }
    raw.into_iter().map(|s| s / total).collect()
}

/// Fold `children` into right-nested binary splits: `[a, b, c]` becomes
/// `split(a, split(b, c))`, each ratio the first child's share of what
/// remains. `width` x `height` is the space these children share.
fn fold(
    orientation: SplitOrientation,
    children: &[SizedNode],
    shares: &[f32],
    width: u16,
    height: u16,
    panes: &mut Vec<PaneSpec>,
) -> PaneNode {
    let remaining: f32 = shares.iter().sum();
    let first_share = shares[0] / remaining.max(f32::EPSILON);
    let first_extent = (f32::from(along(orientation, width, height)) * first_share).round() as u16;
    let (first_w, first_h, rest_w, rest_h) = match orientation {
        SplitOrientation::Vertical => (
            first_extent,
            height,
            width.saturating_sub(first_extent),
            height,
        ),
        SplitOrientation::Horizontal => (
            width,
            first_extent,
            width,
            height.saturating_sub(first_extent),
        ),
    };
    let first = lower_node(&children[0].node, first_w, first_h, panes);
    if children.len() == 1 {
        return first;
    }
    let ratio = first_share.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
    let rest = fold(
        orientation,
        &children[1..],
        &shares[1..],
        rest_w,
        rest_h,
        panes,
    );
    match orientation {
        SplitOrientation::Vertical => PaneNode::VerticalSplit {
            left: Box::new(first),
            right: Box::new(rest),
            ratio,
        },
        SplitOrientation::Horizontal => PaneNode::HorizontalSplit {
            top: Box::new(first),
            bottom: Box::new(rest),
            ratio,
        },
    }
}

/// Read a pane tree back as a spec whose panes are
/// [`PaneContent::Existing`], with the active pane marked as focused.
///
/// Every chain of same-orientation splits, nested on either side, becomes
/// one n-ary split whose children carry their exact [`Size::Fraction`] of
/// it. The result lowers back to the same geometry.
pub fn capture(tree: &PaneTree) -> NodeSpec {
    let active = tree.active_index();
    let pane = |idx: usize| {
        NodeSpec::Pane(PaneSpec {
            content: PaneContent::Existing(tree.leaves()[idx].id),
            focus: idx == active,
        })
    };
    capture_node(tree.root(), &pane)
}

fn capture_node(node: &PaneNode, pane: &impl Fn(usize) -> NodeSpec) -> NodeSpec {
    let orientation = match node {
        PaneNode::Leaf(idx) => return pane(*idx),
        PaneNode::VerticalSplit { .. } => SplitOrientation::Vertical,
        PaneNode::HorizontalSplit { .. } => SplitOrientation::Horizontal,
    };
    let mut children = Vec::new();
    flatten(node, orientation, 1.0, pane, &mut children);
    NodeSpec::Split {
        orientation,
        children,
    }
}

/// Collect the children of every same-orientation split under `node`, each
/// with its share of the outermost split (`scale` is `node`'s own share).
fn flatten(
    node: &PaneNode,
    orientation: SplitOrientation,
    scale: f32,
    pane: &impl Fn(usize) -> NodeSpec,
    out: &mut Vec<SizedNode>,
) {
    let parts = match (node, orientation) {
        (PaneNode::VerticalSplit { left, right, ratio }, SplitOrientation::Vertical) => {
            Some((left, right, *ratio))
        }
        (PaneNode::HorizontalSplit { top, bottom, ratio }, SplitOrientation::Horizontal) => {
            Some((top, bottom, *ratio))
        }
        _ => None,
    };
    match parts {
        Some((first, second, ratio)) => {
            flatten(first, orientation, scale * ratio, pane, out);
            flatten(second, orientation, scale * (1.0 - ratio), pane, out);
        }
        None => out.push(SizedNode {
            size: Some(Size::Fraction(scale)),
            node: capture_node(node, pane),
        }),
    }
}
