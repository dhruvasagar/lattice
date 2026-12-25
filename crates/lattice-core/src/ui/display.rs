//! Where a buffer or a help view goes when the host, not the user, picks
//! where: one vocabulary ([`Placement`]) and one rule shape
//! ([`PlacementRule`]) for every host-chosen open: help pages, hover, an LLM
//! answer, a file a producer shows, a picker's result.
//!
//! The host resolves each one the same way (a pane already showing the
//! buffer, then the first matching rule, then the producer's own fallback),
//! so no caller places output by a route the rules do not see. A request
//! names the kind of output it is with a [`DisplaySource`] id, which is what
//! rules match when the output has no buffer name or major of its own (help
//! and hover are overlays).
//!
//! The types are plain data, so they cross the plugin boundary and the rule
//! files as they stand; matching, with its compiled globs, lives with the
//! rule table in the host. Design: `docs/dev/architecture/layout.md` §8.

use crate::ui::pane::SplitOrientation;
use crate::ui::popup::PopupPlacement;

/// An edge of the whole tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// The left edge.
    Left,
    /// The right edge.
    Right,
    /// The top edge.
    Top,
    /// The bottom edge.
    Bottom,
}

impl Edge {
    /// The orientation of the split that puts a pane at this edge.
    pub fn orientation(self) -> SplitOrientation {
        match self {
            Self::Left | Self::Right => SplitOrientation::Vertical,
            Self::Top | Self::Bottom => SplitOrientation::Horizontal,
        }
    }

    /// Whether the edge pane is the split's first child (top or left).
    pub fn is_first(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }
}

/// Where a buffer is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Placement {
    /// In the active pane, as `:b` shows it.
    ActivePane,
    /// In a new pane beside the active one, as `<C-w>s` (`Horizontal`) and
    /// `<C-w>v` (`Vertical`) make it.
    Split {
        /// How the active pane is split.
        orientation: SplitOrientation,
    },
    /// In a new pane along an edge of the whole tab, however the rest of the
    /// tab is split: a side panel. `size` is the pane's share of the tab, or
    /// its cells, which it then keeps as the window resizes; with none it
    /// takes [`DEFAULT_SIDE_SHARE`].
    Side {
        /// The edge.
        edge: Edge,
        /// The side pane's size across the edge.
        size: Option<crate::ui::layout::Size>,
    },
    /// In a new tab after the current one.
    Tab,
    /// In an overlay that takes focus.
    Popup(PopupPlacement),
    /// In an overlay that leaves focus where it is.
    Floating(PopupPlacement),
}

/// The share of the tab a [`Placement::Side`] pane with no size takes.
pub const DEFAULT_SIDE_SHARE: f32 = 0.3;

impl Placement {
    /// Whether this places an overlay rather than a pane. A buffer is always
    /// shown in a pane; overlays are for help-style content.
    pub fn is_overlay(self) -> bool {
        matches!(self, Self::Popup(_) | Self::Floating(_))
    }
}

/// What a display request shows, when it is a buffer.
#[derive(Debug, Clone, PartialEq)]
pub enum DisplayContent {
    /// A file, opened as `:e` opens it (or found, when already open).
    File(std::path::PathBuf),
    /// A named synthetic buffer.
    Synthetic(SyntheticBuffer),
}

/// A named buffer a mode owns, shown wherever it is asked for: a display
/// request's or a layout pane's. `content` seeds a fresh buffer only,
/// `cursor` places a fresh buffer's caret, and `activate_minor` joins the
/// major.
#[derive(Debug, Clone, PartialEq)]
pub struct SyntheticBuffer {
    /// Buffer name; an existing buffer of that name is shown, not made.
    pub name: String,
    /// Major mode id; must be registered at boot.
    pub mode_id: String,
    /// Seed text for a fresh buffer.
    pub content: Option<String>,
    /// Where a fresh buffer's caret starts.
    pub cursor: Option<lattice_protocol::position::Position>,
    /// A minor activated beside the major.
    pub activate_minor: Option<String>,
}

/// What kind of output a display request is, for rules to match on:
/// `help.describe`, `lsp.log`, `llm.answer`, `org.export`.
///
/// A string id rather than an enum, so a plugin naming its own output is not
/// a host change. It is the one thing that tells apart outputs that share a
/// major or have no buffer name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DisplaySource(String);

impl DisplaySource {
    /// The source called `id`.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What a rule matches. Every field given must match; a rule must give at
/// least one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleMatch {
    /// The request's [`DisplaySource`] id, exactly.
    pub source: Option<String>,
    /// The buffer's major mode id, exactly.
    pub major: Option<String>,
    /// A glob over the buffer's name (`*compilation*`).
    pub name: Option<String>,
    /// A glob over the buffer's file path, read as a `.gitignore` line: no
    /// `/` matches a file name anywhere (`*_test.go`), a leading `/` anchors
    /// it at the root, otherwise it matches trailing components (`src/*.rs`).
    pub path: Option<String>,
}

impl RuleMatch {
    /// Whether no field is given, which would match every request.
    pub fn is_empty(&self) -> bool {
        self.source.is_none() && self.major.is_none() && self.name.is_none() && self.path.is_none()
    }
}

/// One placement rule: where the buffers it matches go.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacementRule {
    /// Which requests it applies to.
    pub matches: RuleMatch,
    /// Where they go.
    pub place: Placement,
    /// Whether focus moves to them, overriding the request; `None` keeps the
    /// request's choice.
    pub focus: Option<bool>,
    /// Show them in the pane this rule last placed one in, while that pane
    /// is still in the tab, so repeated opens replace each other instead of
    /// stacking panes.
    pub reuse: bool,
}

/// Who published a rule set, in the order the sets are consulted: a
/// project's rules first, the host's own defaults last.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RuleTier {
    /// From a project's `.lattice/` directory, by the project's root. A
    /// project's set places only what opens in that project, so two
    /// repositories open at once each keep their own rules.
    Project(std::path::PathBuf),
    /// From the user's configuration directory.
    User,
    /// From the user's `init.rs`.
    Init,
    /// The host's defaults.
    Host,
}
