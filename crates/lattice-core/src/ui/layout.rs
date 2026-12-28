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
    MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneId, PaneNode, PaneRect, PaneTree, SplitChild,
    SplitOrientation, SplitSize,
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
    /// `Horizontal` one). It lowers to a [`SplitSize::Pinned`] split, so the
    /// child keeps its cells when the window resizes.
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
    /// A command run with this pane focused (`terminal cargo watch`,
    /// `Tree`). Whatever buffer it opens is the pane's. This is what
    /// keeps layouts free of buffer kinds: any command that opens a buffer
    /// can fill a pane.
    ///
    /// A command NAME and its arguments, split by [`command_parts`], not a
    /// whole `:` line: no range, no `!cmd` (that is `shell-command cmd`).
    /// The command that runs is the one the name names, which is what lets
    /// a plugin's layout be checked by that name.
    Command(String),
    /// A named buffer a mode owns, made (and seeded) if it is not there, as
    /// a display request's synthetic buffer is: a mode's own view in a pane
    /// of its choosing.
    Synthetic(crate::ui::display::SyntheticBuffer),
    /// The scratch buffer.
    Empty,
}

/// A [`PaneContent::Command`] line as its command name and the arguments
/// after it. One leading `:` is allowed, as a user writes it. Every reader
/// of a command pane splits it here, so the name a plugin's command is
/// checked under is the name that runs.
pub fn command_parts(line: &str) -> (&str, &str) {
    let line = line.trim();
    let line = line.strip_prefix(':').unwrap_or(line).trim_start();
    match line.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (line, ""),
    }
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

/// Where an applied layout goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyTarget {
    /// The spec's first tab replaces the current tab's panes; any further
    /// tabs open after it.
    CurrentTab,
    /// Every tab of the spec opens as a new tab after the current one.
    NewTab,
}

/// What applying a layout could not do. Each pane that could not show what
/// the spec asked for shows an empty buffer instead, and is listed here; the
/// rest of the layout applies regardless.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    /// One entry per pane that fell back to an empty buffer.
    pub problems: Vec<LeafProblem>,
    /// The `Command` panes, each showing an empty buffer, with the command
    /// still to run in it. They are not run by the apply: most commands open
    /// their buffer through effects a renderer completes after the host
    /// returns, so a command run inside the apply would land in whichever
    /// pane had focus by then. The caller runs each one with its pane
    /// focused, after the layout is on screen.
    pub commands: Vec<PaneCommand>,
}

/// A `Command` pane's command, still to be run in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneCommand {
    /// The pane to focus before running it.
    pub pane: PaneId,
    /// The ex-command line, as the spec gave it.
    pub line: String,
}

/// One pane that did not come up as the spec asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeafProblem {
    /// The spec's tab, from 0.
    pub tab: usize,
    /// The pane within that tab, in depth-first order from 0.
    pub pane: usize,
    /// Why, in words for the user.
    pub reason: String,
}

/// Every tab's layout as it stands, with what each pane shows: what
/// capture, presets and layout history start from.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutSnapshot {
    /// The tabs in order.
    pub tabs: Vec<TabSnapshot>,
    /// The index of the active tab.
    pub active_tab: usize,
    /// The size in cells the tabs are laid out in.
    pub area: PaneRect,
}

/// One tab of a [`LayoutSnapshot`].
#[derive(Debug, Clone, PartialEq)]
pub struct TabSnapshot {
    /// The tab's id, stable while the tab lives and the one
    /// `layout-changed` names, so a consumer keeps state per tab across
    /// moves and closes.
    pub id: crate::ui::tab::TabId,
    /// The tab's tree's [`shape_stamp`](crate::ui::pane::PaneTree::shape_stamp):
    /// with `id`, the [`TabVersion`] a layout computed from this snapshot
    /// asks to apply over.
    pub shape: u64,
    /// The tab's own label, `None` when the tabline derives one.
    pub label: Option<String>,
    /// The tab's tree, its panes [`PaneContent::Existing`], the active one
    /// focused.
    pub root: NodeSpec,
    /// What each pane shows, in pane-tree order.
    pub panes: Vec<PaneInfo>,
}

/// A tab as a snapshot saw it: which tab, and its tree's shape stamp.
///
/// A layout computed from a snapshot names the panes the snapshot held. If
/// the tab has changed since, a pane split off after it would be left out of
/// the layout and dropped. A layout that carries the version it was computed
/// against is refused instead, whole, when the current tab no longer matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabVersion {
    /// The tab.
    pub tab: crate::ui::tab::TabId,
    /// Its tree's shape stamp.
    pub shape: u64,
}

/// What one pane of a [`TabSnapshot`] shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneInfo {
    /// The pane.
    pub id: PaneId,
    /// The buffer in it.
    pub buffer: BufferId,
    /// The buffer's synthetic name, for a buffer that has one.
    pub name: Option<String>,
    /// The buffer's file, for a buffer that has one.
    pub path: Option<PathBuf>,
    /// The buffer's major mode, once one is active.
    pub major: Option<String>,
    /// Whether this is the tab's active pane.
    pub active: bool,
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
/// `area` is the space the spec is laid out in, which decides how the panes
/// under a split share it. A [`Size::Cells`] child becomes a pinned split;
/// one larger than the window does not fail, it shrinks as any pin does
/// ([`SplitSize::first_share`]), so a layout written for a wide screen still
/// opens on a narrow one with every pane visible.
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

/// Fold `children` into nested binary splits. `[a, b, c]` becomes
/// `split(a, split(b, c))`, each ratio the first child's share of what
/// remains. `width` x `height` is the space these children share.
///
/// A `Cells` child becomes a pinned split against everything after it. A
/// pinned last child is split off first instead, `split(split(a, b), c)`, so
/// that the flexible children before it share one ratio and stay in
/// proportion to each other when the window resizes; nested the other way,
/// the pin would sit inside one of them and only that one would give way.
fn fold(
    orientation: SplitOrientation,
    children: &[SizedNode],
    shares: &[f32],
    width: u16,
    height: u16,
    panes: &mut Vec<PaneSpec>,
) -> PaneNode {
    if let [only] = children {
        return lower_node(&only.node, width, height, panes);
    }
    let last = children.len() - 1;
    let extent = along(orientation, width, height);
    let cells = |child: &SizedNode| match child.size {
        Some(Size::Cells(n)) => Some(n),
        _ => None,
    };
    if let (None, Some(n)) = (cells(&children[0]), cells(&children[last])) {
        let size = SplitSize::Pinned {
            child: SplitChild::Second,
            cells: n,
        };
        let ((rest_w, rest_h), (pin_w, pin_h)) = divide(orientation, width, height, size, extent);
        let rest = fold(
            orientation,
            &children[..last],
            &shares[..last],
            rest_w,
            rest_h,
            panes,
        );
        let pinned = lower_node(&children[last].node, pin_w, pin_h, panes);
        return join(orientation, rest, pinned, size);
    }
    let size = match cells(&children[0]) {
        Some(n) => SplitSize::Pinned {
            child: SplitChild::First,
            cells: n,
        },
        None => {
            let remaining: f32 = shares.iter().sum();
            let share = shares[0] / remaining.max(f32::EPSILON);
            SplitSize::Ratio(share.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO))
        }
    };
    let ((first_w, first_h), (rest_w, rest_h)) = divide(orientation, width, height, size, extent);
    let first = lower_node(&children[0].node, first_w, first_h, panes);
    let rest = fold(
        orientation,
        &children[1..],
        &shares[1..],
        rest_w,
        rest_h,
        panes,
    );
    join(orientation, first, rest, size)
}

/// The sizes of a split's two children, as `compute_rects` will draw them.
fn divide(
    orientation: SplitOrientation,
    width: u16,
    height: u16,
    size: SplitSize,
    extent: u16,
) -> ((u16, u16), (u16, u16)) {
    let total = f32::from(extent);
    let first = (total * size.first_share(total, 1.0)).round() as u16;
    let second = extent.saturating_sub(first);
    match orientation {
        SplitOrientation::Vertical => ((first, height), (second, height)),
        SplitOrientation::Horizontal => ((width, first), (width, second)),
    }
}

fn join(
    orientation: SplitOrientation,
    first: PaneNode,
    second: PaneNode,
    size: SplitSize,
) -> PaneNode {
    let (first, second) = (Box::new(first), Box::new(second));
    match orientation {
        SplitOrientation::Vertical => PaneNode::VerticalSplit {
            left: first,
            right: second,
            size,
        },
        SplitOrientation::Horizontal => PaneNode::HorizontalSplit {
            top: first,
            bottom: second,
            size,
        },
    }
}

/// Read a pane tree back as a spec whose panes are
/// [`PaneContent::Existing`], with the active pane marked as focused.
///
/// Every chain of same-orientation splits, nested on either side, becomes
/// one n-ary split whose children carry their exact [`Size::Fraction`] of
/// it. A pinned split becomes a split of its pinned child, sized in
/// [`Size::Cells`], and the rest, unsized; the rest is not merged into the
/// split around it, because its children's shares are of what the pin
/// leaves, not of the whole. The result lowers back to the same geometry.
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
    let (orientation, first, second, size) = match node {
        PaneNode::Leaf(idx) => return pane(*idx),
        PaneNode::VerticalSplit { left, right, size } => {
            (SplitOrientation::Vertical, left, right, *size)
        }
        PaneNode::HorizontalSplit { top, bottom, size } => {
            (SplitOrientation::Horizontal, top, bottom, *size)
        }
    };
    let children = match size {
        SplitSize::Ratio(_) => {
            let mut children = Vec::new();
            flatten(node, orientation, 1.0, pane, &mut children);
            children
        }
        SplitSize::Pinned { child, cells } => {
            let child_spec = |node: &PaneNode, size| SizedNode {
                size,
                node: capture_node(node, pane),
            };
            let pinned = Some(Size::Cells(cells));
            match child {
                SplitChild::First => vec![child_spec(first, pinned), child_spec(second, None)],
                SplitChild::Second => vec![child_spec(first, None), child_spec(second, pinned)],
            }
        }
    };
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
        (
            PaneNode::VerticalSplit {
                left,
                right,
                size: SplitSize::Ratio(ratio),
            },
            SplitOrientation::Vertical,
        ) => Some((left, right, *ratio)),
        (
            PaneNode::HorizontalSplit {
                top,
                bottom,
                size: SplitSize::Ratio(ratio),
            },
            SplitOrientation::Horizontal,
        ) => Some((top, bottom, *ratio)),
        // A pinned split stays one child here: see `capture`.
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

#[cfg(test)]
mod command_parts_tests {
    use super::command_parts;

    #[test]
    fn a_command_line_splits_into_its_name_and_arguments() {
        assert_eq!(
            command_parts("terminal cargo watch"),
            ("terminal", "cargo watch")
        );
        assert_eq!(command_parts("  :file-tree  "), ("file-tree", ""));
        assert_eq!(command_parts(": e  src/main.rs "), ("e", "src/main.rs"));
        assert_eq!(command_parts("%!rm"), ("%!rm", ""));
        assert_eq!(command_parts(""), ("", ""));
    }
}
