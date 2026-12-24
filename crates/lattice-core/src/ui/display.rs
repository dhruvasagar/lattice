//! Buffer display preferences (DESIGN.md §5.9).
//!
//! When an ex-command produces a buffer (`:lsp-status`, `:help foo`,
//! `:diagnostics`, picker accept, hover, ...) it doesn't open the
//! buffer directly -- it asks the App to *display* it under a
//! [`BufferDisplayCategory`]. The App resolves the category to a
//! concrete [`BufferDisplay`] (built-in default today; user-
//! overridable via typed options in a follow-up) and dispatches to
//! the matching surface: popup overlay, active pane replacement,
//! or a fresh split.
//!
//! Decoupling the *what* (the buffer) from the *where* (the
//! display) means a single user preference -- "I want LSP logs in
//! a horizontal split, not a popup" -- is one toggle, not a patch
//! to every command that produces an LSP log buffer.
//!
//! The taxonomy is by *intent*, not by command: adding a new
//! `:describe-symbol` falls under the existing
//! [`BufferDisplayCategory::HelpDescribe`] knob without a new
//! category; adding a whole new feature (say `git.log`) is one
//! new variant.

use crate::ui::pane::SplitOrientation;
use crate::ui::popup::PopupPlacement;

/// Where to put a buffer the App is about to display.
///
/// Renderer-agnostic: a future GPUI / web renderer maps these
/// variants to its own surfaces. The TUI maps `Popup` to the
/// existing centred-or-anchored overlay, `FloatingPopup` to the
/// hover-style overlay (popup floats; the doc keeps focus),
/// `ActivePane` to the `:lsp-log`-style swap-active-pane path,
/// and `Split` to a horizontal / vertical split via the pane
/// tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferDisplay {
    /// Focused overlay -- the popup gains focus, the underlying
    /// document is paused. Used by `:lsp-status` /
    /// `:describe-*` / `:apropos` / etc. Carries its own
    /// placement (cursor-anchored vs centred).
    Popup(PopupPlacement),
    /// Floating overlay -- the popup paints on top, but the
    /// document keeps focus. Cursor motion in the doc
    /// auto-dismisses (via the `hover-mode` minor contract).
    /// Used by hover (`K`) and signature help.
    FloatingPopup(PopupPlacement),
    /// Replace the active pane's buffer with this one. The
    /// previous buffer stays in the registry; pane history /
    /// `<C-^>` (post v1) returns to it.
    ActivePane,
    /// Split the active pane (orientation-dependent) and open
    /// the buffer in the new pane. The new pane gains focus,
    /// matching vim's `:help` / `:vert help`.
    Split(SplitOrientation),
}

impl BufferDisplay {
    /// Focused popup centred in the frame.
    pub const POPUP_CENTERED: Self = Self::Popup(PopupPlacement::Centered);
    /// Focused popup anchored at the cursor.
    pub const POPUP_CURSOR: Self = Self::Popup(PopupPlacement::CursorAnchored);
    /// Unfocused hover-style popup anchored at the cursor.
    pub const FLOATING_CURSOR: Self = Self::FloatingPopup(PopupPlacement::CursorAnchored);
    /// New pane below the active one (vim `:split`).
    pub const SPLIT_HORIZONTAL: Self = Self::Split(SplitOrientation::Horizontal);
    /// New pane beside the active one (vim `:vsplit`).
    pub const SPLIT_VERTICAL: Self = Self::Split(SplitOrientation::Vertical);
}

/// Per-feature display preference. Each command that produces a
/// buffer carries its category; the App resolves the category to
/// a [`BufferDisplay`] via [`default_display`] (today) or a
/// user-supplied override (follow-up).
///
/// Granularity rationale: per-command is too narrow (six
/// `:describe-*` variants would need six knobs); per-`BufferKind`
/// is too coarse (every help-flavoured surface is `Help`, but
/// hover and `:lsp-log` have wildly different display intents).
/// Per-category groups commands that share *intent*, which is
/// what users actually configure.
///
/// Multiple-choice surfaces (`:diagnostics`, `:references`,
/// `:symbol`, `:Files`, `:buffers`) are *picker-shaped by
/// design* -- the user picks one of N candidates -- and don't
/// have a category here. Their picker UI is a fixed surface;
/// where the *selected* result lands is governed by
/// [`Self::PickerResult`]. The categories below all describe
/// dedicated single-buffer outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferDisplayCategory {
    // ---- LSP feature group ----
    /// `:lsp-status` -- one-shot read of the supervisor state.
    LspStatus,
    /// `:lsp-log` / `:lsp-trace-log` -- live-tailed log views
    /// the user wants to keep around. (`:lsp-server-log` is a
    /// picker; it routes through [`Self::PickerResult`] once the
    /// user picks a server, then the chosen log opens under
    /// `LspLog`.)
    LspLog,
    /// `:messages` -- chronological transcript of every echo
    /// area message (analogue of emacs's `*Messages*`).
    /// Live-tailed via the `MessagesRing`; opens in the
    /// active pane by default.
    Messages,

    // ---- Help feature group ----
    /// `:help <topic>` -- free-form help docs.
    HelpTopic,
    /// `:describe-command/-buffer/-key/-option/-mode/-event` --
    /// introspection-driven help.
    HelpDescribe,
    /// `:apropos <pattern>` -- search command names + docs.
    HelpApropos,
    /// `:ls`, `:keymap`, `:marks`, `:registers`, `:options` --
    /// state-listing help views.
    HelpList,

    // ---- Cursor-adjacent overlays ----
    /// `K` -- inline hover / quick-info popup. Auto-dismisses on
    /// cursor motion.
    Hover,
    /// Signature help -- argument-list popup that follows the
    /// cursor as the user types args.
    Signature,

    // ---- Picker accept destination ----
    /// Where the *selected* buffer / location lands after the
    /// user accepts a picker entry. Used by `:diagnostics` /
    /// `:references` / `:symbol` / `:Files` / `:buffers` /
    /// `:lsp-server-log` -- their picker UI is fixed; this knob
    /// controls the post-accept buffer placement.
    PickerResult,
}

crate::labeled_enum! {
    /// User-facing override for a [`BufferDisplay`]. Each
    /// [`BufferDisplayCategory`] gets a typed option keyed
    /// `<category>.display` whose value is one of these variants;
    /// the App's resolver maps the variant to the matching
    /// `BufferDisplay`. `Default` means "use the built-in default
    /// for this category" — the fallback when the user hasn't
    /// set the option explicitly.
    ///
    /// Flat (non-parametric) shape so the typed-options system
    /// can store + parse it as one scalar; the parametric
    /// `BufferDisplay` variants (`Popup(PopupPlacement)`,
    /// `Split(SplitOrientation)`) are flattened here as
    /// `PopupCentered` / `PopupCursor` / `SplitHorizontal` /
    /// `SplitVertical`.
    ///
    /// Slice `3c.unify.option-docs-builtin` migrated this enum
    /// to `labeled_enum!` — adding a new display preference is
    /// now one line; `label` / `parse_label` / `doc` / `all` are
    /// derived automatically.
    pub enum BufferDisplayPreference {
        /// The implicit value when no override has been set.
        #[default]
        Default = "default"
            => "Use the category's built-in default",
        /// Centred focused popup (focus moves into the popup).
        /// Accepts `popup` as an alias of `popup-centered`.
        PopupCentered = "popup-centered" | "popup"
            => "Centred focused popup (focus moves into the popup)",
        /// Focused popup anchored at the cursor.
        PopupCursor = "popup-cursor"
            => "Cursor-anchored focused popup",
        /// Doc keeps focus, popup auto-dismisses on cursor
        /// motion (the hover shape). `floating` is the canonical
        /// short alias.
        FloatingCursor = "floating-cursor" | "floating"
            => "Cursor-anchored floating popup (auto-dismisses on cursor motion)",
        /// Swap the buffer into the active pane. Alias `pane`.
        ActivePane = "active-pane" | "pane"
            => "Replace the active pane's buffer",
        /// Horizontal split (new pane below). Aliases `split`,
        /// `split-horizontal`.
        SplitHorizontal = "split-h" | "split" | "split-horizontal"
            => "Horizontal split alongside the active pane",
        /// Vertical split (new pane beside). Alias `split-vertical`.
        SplitVertical = "split-v" | "split-vertical"
            => "Vertical split alongside the active pane",
    }
}

impl BufferDisplayPreference {
    /// Map to the concrete [`BufferDisplay`] for the given
    /// `category`. `Default` falls through to
    /// [`default_display`]; any explicit variant returns its
    /// fixed shape.
    ///
    /// # Examples
    ///
    /// ```
    /// use lattice_core::ui::display::{
    ///     BufferDisplay, BufferDisplayCategory, BufferDisplayPreference,
    /// };
    ///
    /// // No override: hover keeps its built-in floating popup.
    /// assert_eq!(
    ///     BufferDisplayPreference::Default.resolve(BufferDisplayCategory::Hover),
    ///     BufferDisplay::FLOATING_CURSOR,
    /// );
    /// // `:set lsp.log.display=split` — the alias parses, then resolves.
    /// let pref = BufferDisplayPreference::parse_label("split")
    ///     .unwrap_or_default();
    /// assert_eq!(
    ///     pref.resolve(BufferDisplayCategory::LspLog),
    ///     BufferDisplay::SPLIT_HORIZONTAL,
    /// );
    /// ```
    pub fn resolve(self, category: BufferDisplayCategory) -> BufferDisplay {
        match self {
            Self::Default => default_display(category),
            Self::PopupCentered => BufferDisplay::POPUP_CENTERED,
            Self::PopupCursor => BufferDisplay::POPUP_CURSOR,
            Self::FloatingCursor => BufferDisplay::FLOATING_CURSOR,
            Self::ActivePane => BufferDisplay::ActivePane,
            Self::SplitHorizontal => BufferDisplay::SPLIT_HORIZONTAL,
            Self::SplitVertical => BufferDisplay::SPLIT_VERTICAL,
        }
    }
}

/// Built-in default for each category. Matches today's
/// hard-coded behaviour so the dispatch refactor lands without
/// observable behaviour changes; user overrides layer on top
/// in a follow-up slice.
pub const fn default_display(category: BufferDisplayCategory) -> BufferDisplay {
    use BufferDisplayCategory as C;
    match category {
        C::LspStatus => BufferDisplay::POPUP_CENTERED,
        C::LspLog => BufferDisplay::ActivePane,
        C::Messages => BufferDisplay::ActivePane,
        C::HelpTopic => BufferDisplay::POPUP_CENTERED,
        C::HelpDescribe => BufferDisplay::POPUP_CENTERED,
        C::HelpApropos => BufferDisplay::POPUP_CENTERED,
        C::HelpList => BufferDisplay::POPUP_CENTERED,
        C::Hover => BufferDisplay::FLOATING_CURSOR,
        C::Signature => BufferDisplay::FLOATING_CURSOR,
        C::PickerResult => BufferDisplay::ActivePane,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_legacy_hardcoded_behaviour() {
        // `:lsp-status` was `open_popup(centered)` -- preserved.
        assert_eq!(
            default_display(BufferDisplayCategory::LspStatus),
            BufferDisplay::POPUP_CENTERED
        );
        // `:lsp-log` family was `open_help_in_pane` -- preserved.
        assert_eq!(
            default_display(BufferDisplayCategory::LspLog),
            BufferDisplay::ActivePane
        );
        // Hover routes to the floating-popup variant (M.4
        // follow-up): popup floats, doc keeps focus; the
        // hover-mode minor's auto-dismiss-on-cursor-motion
        // contract makes State A semantics observable here.
        assert_eq!(
            default_display(BufferDisplayCategory::Hover),
            BufferDisplay::FLOATING_CURSOR
        );
    }

    #[test]
    fn buffer_display_constants_match_variants() {
        assert_eq!(
            BufferDisplay::POPUP_CENTERED,
            BufferDisplay::Popup(PopupPlacement::Centered)
        );
        assert_eq!(
            BufferDisplay::SPLIT_HORIZONTAL,
            BufferDisplay::Split(SplitOrientation::Horizontal)
        );
    }
}

// ---------------------------------------------------------------------------
// One placement mechanism.
//
// Where a buffer goes when the host, not the user, picks the pane: one
// vocabulary (`Placement`), one request (`DisplayRequest`) and one rule shape
// (`PlacementRule`) for every host-chosen open. The host resolves a request in
// one order (a pane already showing the buffer, then the first matching rule,
// then the request's own fallback), so no caller places a buffer by a route
// the rules cannot see. The types are plain data, so they cross the plugin
// boundary and the rule files as they stand; matching, with its compiled
// globs, lives with the rule table in the host. The category types above are
// what this replaces. Design: `docs/dev/architecture/layout.md` §8.
// ---------------------------------------------------------------------------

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

/// What a display request shows.
#[derive(Debug, Clone, PartialEq)]
pub enum DisplayContent {
    /// A file, opened as `:e` opens it (or found, when already open).
    File(std::path::PathBuf),
    /// A named synthetic buffer. `content` seeds a fresh buffer only,
    /// `cursor` places a fresh buffer's caret, and `activate_minor` joins the
    /// major.
    Synthetic {
        /// Buffer name; an existing buffer of that name is shown, not made.
        name: String,
        /// Major mode id; must be registered at boot.
        mode_id: String,
        /// Seed text for a fresh buffer.
        content: Option<String>,
        /// Where a fresh buffer's caret starts.
        cursor: Option<lattice_protocol::position::Position>,
        /// A minor activated beside the major.
        activate_minor: Option<String>,
    },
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

/// A request to show something where the host chooses.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayRequest {
    /// What to show.
    pub content: DisplayContent,
    /// What kind of output it is.
    pub source: DisplaySource,
    /// Where the producer would put it, used when no rule places it.
    pub fallback: Placement,
    /// Whether focus moves to it. A rule may say otherwise.
    pub focus: bool,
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
    /// A glob over the buffer's file path (`**/*_test.go`).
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
}

/// Who published a rule set, in the order the sets are consulted: a
/// project's rules first, the host's own defaults last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RuleTier {
    /// From the project's `.lattice/` directory.
    Project,
    /// From the user's configuration directory.
    User,
    /// From the user's `init.rs`.
    Init,
    /// The host's defaults.
    Host,
}
