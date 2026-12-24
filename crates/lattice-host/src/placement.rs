//! Where the host shows a buffer or a help view when it, not the user,
//! picks where.
//!
//! One entry point, [`Editor::display`], and one rule table,
//! [`PlacementRules`]. Every host-chosen open resolves the same way: a pane
//! already showing the buffer is left as it is; else the first placement
//! rule that matches places it; else the request's own fallback does. The
//! order lives in this one function, so no caller can place output by a
//! route the rules do not see. The host's own defaults (help in a centred
//! popup, hover floating at the cursor, ...) are rules too, the last ones
//! consulted, so a user's rule for the same source always wins.
//!
//! Rules are matched natively, never by calling a plugin: a publisher (the
//! layout plugin reading rule files, `init.rs`, the host's own defaults)
//! hands its whole list over once, and an open only walks it. Design:
//! `docs/dev/architecture/layout.md` §8.

use std::path::Path;

use globset::{Glob, GlobBuilder, GlobMatcher};
use lattice_core::BufferId;
use lattice_core::ui::display::{
    DisplayContent, DisplaySource, Placement, PlacementRule, RuleMatch, RuleTier,
};
use lattice_core::ui::pane::{PaneId, PaneState, SplitOrientation};
use lattice_core::ui::tab::TabSlot;
use lattice_mode::ModeId;
use lattice_protocol::position::Position;

use crate::action::EchoLevel;
use crate::buffers::BufferKind;
use crate::dispatch::{DoEditOutcome, RendererSignal, normalize_user_path_with_cwd};
use crate::editor::Editor;

/// The [`DisplaySource`] ids of the host's own output.
pub mod source {
    /// `:help` pages.
    pub const HELP_TOPIC: &str = "help.topic";
    /// `:describe-*` views.
    pub const HELP_DESCRIBE: &str = "help.describe";
    /// `:apropos`.
    pub const HELP_APROPOS: &str = "help.apropos";
    /// State listings: `:keymap`, `:options`, `:marks`, `:registers`, ...
    pub const HELP_LIST: &str = "help.list";
    /// `:lsp-status`.
    pub const LSP_STATUS: &str = "lsp.status";
    /// Hover (`K`).
    pub const HOVER: &str = "hover";
    /// Signature help.
    pub const SIGNATURE: &str = "signature";
    /// The diagnostics on the cursor's line (`gl`).
    pub const DIAGNOSTICS_LINE: &str = "diagnostics.line";
    /// The buffer a picker's `<CR>` opens.
    pub const PICKER_RESULT: &str = "picker.result";
}

/// The publisher the host's default rules are filed under.
pub const HOST_PUBLISHER: &str = "host";

/// Where the host's own output goes when no rule of a user's places it.
///
/// Help and `:lsp-status` are read and dismissed, so they take focus in a
/// popup over the buffers; hover, signature help and `gl` describe the code
/// under the caret while the user keeps typing, so they float beside it and
/// leave focus there; a picker's result is where the user asked to go.
pub fn host_default_rules() -> Vec<PlacementRule> {
    use lattice_core::ui::popup::PopupPlacement;
    let centred = Placement::Popup(PopupPlacement::Centered);
    let floating = Placement::Floating(PopupPlacement::CursorAnchored);
    [
        (source::HELP_TOPIC, centred),
        (source::HELP_DESCRIBE, centred),
        (source::HELP_APROPOS, centred),
        (source::HELP_LIST, centred),
        (source::LSP_STATUS, centred),
        (source::HOVER, floating),
        (source::SIGNATURE, floating),
        (source::DIAGNOSTICS_LINE, floating),
        (source::PICKER_RESULT, Placement::ActivePane),
    ]
    .into_iter()
    .map(|(id, place)| PlacementRule {
        matches: RuleMatch {
            source: Some(id.to_owned()),
            ..RuleMatch::default()
        },
        place,
        focus: None,
    })
    .collect()
}

/// What a display request shows.
#[derive(Debug, Clone)]
pub enum Displayed {
    /// A buffer: a file or a named synthetic buffer.
    Buffer(DisplayContent),
    /// A help view, which has no buffer until it is shown. Boxed: help
    /// content carries its parsed highlight cache.
    Help(Box<lattice_help::HelpContent>),
}

impl From<DisplayContent> for Displayed {
    fn from(content: DisplayContent) -> Self {
        Self::Buffer(content)
    }
}

/// A request to show something where the host chooses.
#[derive(Debug, Clone)]
pub struct DisplayRequest {
    /// What to show.
    pub content: Displayed,
    /// What kind of output it is, for rules to match on.
    pub source: DisplaySource,
    /// Where the producer would put it, used when no rule places it.
    pub fallback: Placement,
    /// Whether focus moves to a buffer shown in a pane. A rule may say
    /// otherwise. A help view's focus follows its placement instead: a popup
    /// and a pane take it, a floating overlay leaves it.
    pub focus: bool,
}

impl DisplayRequest {
    /// A request to show help `content` as `source`. The host's default rule
    /// for each of its sources places it; a centred popup otherwise.
    pub fn help(content: lattice_help::HelpContent, source: &str) -> Self {
        Self {
            content: Displayed::Help(Box::new(content)),
            source: DisplaySource::new(source),
            fallback: Placement::Popup(lattice_core::ui::popup::PopupPlacement::Centered),
            focus: true,
        }
    }
}

/// The placement rules every publisher has handed over, in the order they
/// are consulted.
#[derive(Debug)]
pub struct PlacementRules {
    /// Sorted by tier; within a tier, in the order they were published.
    sets: Vec<RuleSet>,
}

impl Default for PlacementRules {
    /// A table holding the host's defaults, which every editor starts with.
    fn default() -> Self {
        let mut rules = Self::empty();
        rules
            .publish(RuleTier::Host, HOST_PUBLISHER, host_default_rules())
            .expect("the host's default rules each match a source");
        rules
    }
}

#[derive(Debug)]
struct RuleSet {
    tier: RuleTier,
    publisher: String,
    rules: Vec<CompiledRule>,
}

#[derive(Debug)]
struct CompiledRule {
    rule: PlacementRule,
    name: Option<GlobMatcher>,
    path: Option<PathGlob>,
}

/// A rule's path glob, read as a `.gitignore` line is: with no `/` it
/// matches a file name in any directory (`*_test.go`); starting with `/` it
/// is anchored at the filesystem root; otherwise it matches the trailing
/// components of the path (`src/*.rs` matches `/any/where/src/main.rs`).
/// `*` stays within one component and `**` crosses them.
#[derive(Debug)]
enum PathGlob {
    FileName(GlobMatcher),
    Path(GlobMatcher),
}

impl PathGlob {
    fn compile(glob: &str) -> Result<Self, String> {
        let build = |pattern: &str| {
            GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()
                .map(|g| g.compile_matcher())
                .map_err(|e| format!("bad path glob {glob:?}: {e}"))
        };
        if !glob.contains('/') {
            return build(glob).map(Self::FileName);
        }
        if glob.starts_with('/') || glob.starts_with("**/") {
            return build(glob).map(Self::Path);
        }
        build(&format!("**/{glob}")).map(Self::Path)
    }

    fn is_match(&self, path: &Path) -> bool {
        match self {
            Self::FileName(g) => path.file_name().is_some_and(|n| g.is_match(n)),
            Self::Path(g) => g.is_match(path),
        }
    }
}

/// What a request is matched on.
#[derive(Debug, Clone, Copy)]
pub struct RuleQuery<'a> {
    /// The request's source id.
    pub source: &'a str,
    /// The buffer's major mode, when it has one yet.
    pub major: Option<&'a str>,
    /// The buffer's name, for a buffer that has one.
    pub name: Option<&'a str>,
    /// The buffer's file, for a buffer that has one.
    pub path: Option<&'a Path>,
}

/// A rule set refused whole, with the rule that made it fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleError {
    /// The rule's position in the set, from 0.
    pub index: usize,
    /// Why, in words for the user.
    pub reason: String,
}

impl std::fmt::Display for RuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "placement rule {}: {}", self.index + 1, self.reason)
    }
}

impl std::error::Error for RuleError {}

impl PlacementRules {
    /// A table with no rules, not even the host's.
    pub fn empty() -> Self {
        Self { sets: Vec::new() }
    }

    /// Replace what `publisher` has published at `tier` with `rules`.
    ///
    /// The set is refused whole if any rule matches nothing or carries a bad
    /// glob, and the publisher's previous set stays: half a rule file
    /// placing buffers would be harder to understand than the old one.
    pub fn publish(
        &mut self,
        tier: RuleTier,
        publisher: &str,
        rules: Vec<PlacementRule>,
    ) -> Result<(), RuleError> {
        let rules = rules
            .into_iter()
            .enumerate()
            .map(|(index, rule)| compile(rule).map_err(|reason| RuleError { index, reason }))
            .collect::<Result<Vec<_>, _>>()?;
        // A set published again keeps its place in its tier, so the order
        // between two publishers does not depend on which reloaded last.
        if let Some(set) = self
            .sets
            .iter_mut()
            .find(|set| set.tier == tier && set.publisher == publisher)
        {
            set.rules = rules;
            return Ok(());
        }
        let at = self.sets.partition_point(|set| set.tier <= tier);
        self.sets.insert(
            at,
            RuleSet {
                tier,
                publisher: publisher.to_owned(),
                rules,
            },
        );
        Ok(())
    }

    /// Drop every set `publisher` published, at any tier but the host's: a
    /// plugin that unloads takes its rules with it, and none can take the
    /// host's defaults, whatever it is called.
    pub fn withdraw(&mut self, publisher: &str) {
        self.sets
            .retain(|set| set.publisher != publisher || set.tier == RuleTier::Host);
    }

    /// The first rule that matches `query`.
    pub fn find(&self, query: &RuleQuery<'_>) -> Option<&PlacementRule> {
        self.find_where(query, |_| true)
    }

    /// The first rule that matches `query` and passes `usable`, so a rule
    /// that cannot apply to this content does not shadow a later one that
    /// can.
    fn find_where(
        &self,
        query: &RuleQuery<'_>,
        usable: impl Fn(&PlacementRule) -> bool,
    ) -> Option<&PlacementRule> {
        self.sets
            .iter()
            .flat_map(|set| &set.rules)
            .filter(|rule| rule.matches(query))
            .map(|rule| &rule.rule)
            .find(|rule| usable(rule))
    }
}

fn compile(rule: PlacementRule) -> Result<CompiledRule, String> {
    if rule.matches.is_empty() {
        return Err("it matches nothing: give source, major, name or path".to_owned());
    }
    let name = rule
        .matches
        .name
        .as_deref()
        .map(|glob| {
            Glob::new(glob)
                .map(|g| g.compile_matcher())
                .map_err(|e| format!("bad name glob {glob:?}: {e}"))
        })
        .transpose()?;
    let path = rule
        .matches
        .path
        .as_deref()
        .map(PathGlob::compile)
        .transpose()?;
    if let Placement::Side {
        size: Some(size), ..
    } = rule.place
    {
        let fits = match size {
            lattice_core::ui::layout::Size::Cells(cells) => cells > 0,
            lattice_core::ui::layout::Size::Fraction(f) => f > 0.0 && f < 1.0,
        };
        if !fits {
            return Err(format!(
                "a side pane's size must be at least one cell, or a share between 0 and 1: {size:?}"
            ));
        }
    }
    Ok(CompiledRule { rule, name, path })
}

impl CompiledRule {
    fn matches(&self, query: &RuleQuery<'_>) -> bool {
        let m = &self.rule.matches;
        m.source.as_deref().is_none_or(|s| s == query.source)
            && m.major.as_deref().is_none_or(|w| query.major == Some(w))
            && self
                .name
                .as_ref()
                .is_none_or(|g| query.name.is_some_and(|n| g.is_match(n)))
            && self
                .path
                .as_ref()
                .is_none_or(|g| query.path.is_some_and(|p| g.is_match(p)))
    }
}

impl Editor {
    /// Show what `request` names where the host chooses, and return the
    /// renderer signals the open produced.
    ///
    /// A pane already showing the buffer, in this tab or another, is left as
    /// it is (focused, if the request or its rule asks for focus). Else the
    /// first placement rule that matches the request's source and the buffer
    /// decides where it goes and whether focus follows; else the request's
    /// fallback and focus do. A synthetic buffer going to a new pane reuses
    /// a non-active pane of this tab whose major is its own, so repeated
    /// output replaces itself rather than stacking panes.
    pub fn display(&mut self, request: DisplayRequest) -> Vec<RendererSignal> {
        let DisplayRequest {
            content,
            source,
            fallback,
            focus,
        } = request;
        let content = match content {
            Displayed::Buffer(content) => content,
            Displayed::Help(content) => return self.display_help(*content, &source, fallback),
        };
        let mut signals = Vec::new();
        match content {
            DisplayContent::Synthetic {
                name,
                mode_id,
                content,
                cursor,
                activate_minor,
            } => {
                let reused = self.buffers.by_name(&name).is_some();
                let mode = ModeId::new(&mode_id);
                let id = self.ensure_named_synthetic_document(
                    &name,
                    mode,
                    crate::synthetic_buffers::SYNTHETIC_BUFFER_FLAGS,
                );
                if let Some(text) = content
                    && !reused
                {
                    self.replace_owned_buffer(id, &text);
                }
                if let Some(minor) = activate_minor {
                    signals.extend(self.activate_mode_by_id(id, ModeId::new(&minor)));
                }
                let query = RuleQuery {
                    source: source.as_str(),
                    major: Some(&mode_id),
                    name: Some(&name),
                    path: None,
                };
                let (place, focus) = self.resolve_placement(&query, fallback, focus);
                let fresh_cursor = cursor.filter(|_| !reused);
                self.place_buffer(id, Some(mode), fresh_cursor, place, focus);
                if reused {
                    self.refresh_reopened_view(id);
                }
            }
            DisplayContent::File(path) => {
                let path = normalize_user_path_with_cwd(&path, self.current_dir.as_deref());
                match self.find_document_by_path(&path) {
                    Some(id) => {
                        let major = self
                            .active_modes
                            .get(&id)
                            .and_then(|m| m.major())
                            .map(|m| m.as_str().to_owned());
                        let name = self.buffers.name_of(id);
                        let query = RuleQuery {
                            source: source.as_str(),
                            major: major.as_deref(),
                            name: name.as_deref(),
                            path: Some(&path),
                        };
                        let (place, focus) = self.resolve_placement(&query, fallback, focus);
                        self.place_buffer(id, None, None, place, focus);
                        self.refresh_reopened_view(id);
                    }
                    None => {
                        let query = RuleQuery {
                            source: source.as_str(),
                            major: None,
                            name: None,
                            path: Some(&path),
                        };
                        let (place, focus) = self.resolve_placement(&query, fallback, focus);
                        signals.extend(self.place_unopened_file(path, place, focus));
                    }
                }
            }
        }
        signals
    }

    /// Show help `content` where its source's rule, or `fallback`, says.
    /// Help is shown fresh each time, so there is no pane already showing it
    /// to find first.
    fn display_help(
        &mut self,
        content: lattice_help::HelpContent,
        source: &DisplaySource,
        fallback: Placement,
    ) -> Vec<RendererSignal> {
        let query = RuleQuery {
            source: source.as_str(),
            major: None,
            name: None,
            path: None,
        };
        let place = self
            .placement_rules
            .find(&query)
            .map_or(fallback, |rule| rule.place);
        match place {
            Placement::Popup(at) => self.open_popup(content, at),
            Placement::Floating(at) => self.open_floating_popup(content, at),
            Placement::ActivePane => self.open_help_in_pane(content).1,
            Placement::Split { orientation } => self.open_help_in_split(content, orientation).1,
            Placement::Side { edge, size } => self.open_help_at_edge(content, edge, size).1,
            Placement::Tab => {
                self.do_new_tab();
                self.open_help_in_pane(content).1
            }
        }
    }

    /// Ready the pane a picker's result opens in, before the open: split for
    /// it, add it at an edge or a tab, or leave the active pane to take it,
    /// as the `picker.result` rule says. The user chose the result, so focus
    /// goes with it. An overlay cannot hold a file and is passed over.
    pub fn prepare_pane_for_picker_result(&mut self) {
        let query = RuleQuery {
            source: source::PICKER_RESULT,
            major: None,
            name: None,
            path: None,
        };
        let (place, _) = self.resolve_placement(&query, Placement::ActivePane, true);
        match place {
            Placement::Split { orientation } => {
                // No preview-origin restore: the active pane is committed to
                // its own buffer (the preview was cleared at accept), so the
                // split already shows committed | candidate.
                self.snapshot_active_pane();
                let made = self.pane_tree.split_active(orientation);
                self.pane_tree.set_active(made);
                self.load_active_pane();
            }
            Placement::Side { edge, size } => {
                self.snapshot_active_pane();
                let made = self.pane_tree.add_at_edge(edge, size);
                self.pane_tree.set_active(made);
                self.load_active_pane();
            }
            Placement::Tab => self.do_new_tab(),
            Placement::ActivePane | Placement::Popup(_) | Placement::Floating(_) => {}
        }
    }

    /// The placement and focus for `query`: the first matching rule's, else
    /// the request's own. A buffer is always shown in a pane, so an overlay
    /// placement (a rule written for help content, say) is passed over.
    fn resolve_placement(
        &self,
        query: &RuleQuery<'_>,
        fallback: Placement,
        focus: bool,
    ) -> (Placement, bool) {
        let ruled = self
            .placement_rules
            .find_where(query, |rule| !rule.place.is_overlay())
            .map(|rule| (rule.place, rule.focus.unwrap_or(focus)));
        let (place, focus) = ruled.unwrap_or((fallback, focus));
        if place.is_overlay() {
            tracing::warn!(
                source = query.source,
                "an overlay placement was asked for a buffer; showing it in a split"
            );
            return (
                Placement::Split {
                    orientation: SplitOrientation::Vertical,
                },
                focus,
            );
        }
        (place, focus)
    }

    /// Place buffer `id`, which exists. `reuse_major` names the major whose
    /// non-active pane a new pane would reuse; `cursor` is where a pane given
    /// the buffer puts its caret.
    fn place_buffer(
        &mut self,
        id: BufferId,
        reuse_major: Option<ModeId>,
        cursor: Option<Position>,
        place: Placement,
        focus: bool,
    ) {
        let active = self.pane_tree.active_index();
        if self.pane_tree.active().buffer_id == id {
            return;
        }
        if let Some(idx) = self
            .pane_tree
            .leaves()
            .iter()
            .enumerate()
            .find_map(|(i, p)| (i != active && p.buffer_id == id).then_some(i))
        {
            // Under zoom only the active pane is drawn, so the pane showing
            // it would stay hidden.
            self.pane_tree.clear_zoom();
            if focus {
                self.activate_pane(idx);
            }
            return;
        }
        let in_tab = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != self.active_tab)
            .find_map(|(i, tab)| {
                tab.panes
                    .leaves()
                    .iter()
                    .position(|p| p.buffer_id == id)
                    .map(|pane| (i, pane))
            });
        if let Some((tab, pane)) = in_tab {
            if focus {
                self.do_switch_to_tab(tab);
                self.activate_pane(pane);
            }
            return;
        }
        if place == Placement::ActivePane {
            self.activate_buffer(id);
            if let Some(pos) = cursor {
                self.set_cursor_clamped(pos);
            }
            return;
        }
        let same_major = reuse_major.and_then(|mode| {
            self.pane_tree
                .leaves()
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != active)
                .find_map(|(i, p)| {
                    self.active_modes
                        .get(&p.buffer_id)
                        .is_some_and(|m| m.is_active_major(mode))
                        .then_some(i)
                })
        });
        let pane = match (same_major, place) {
            (Some(idx), _) => {
                self.pane_tree.clear_zoom();
                idx
            }
            // Both keep the active pane active, and clear zoom.
            (None, Placement::Split { orientation }) => self.pane_tree.split_active(orientation),
            (None, Placement::Side { edge, size }) => self.pane_tree.add_at_edge(edge, size),
            (None, Placement::Tab) => {
                self.add_background_tab(id, cursor);
                if focus {
                    self.do_switch_to_tab(self.active_tab + 1);
                }
                return;
            }
            // Handled above, and overlays never reach here.
            (None, Placement::ActivePane | Placement::Popup(_) | Placement::Floating(_)) => {
                return;
            }
        };
        let leaf = &mut self.pane_tree.leaves_mut()[pane];
        leaf.buffer = BufferKind::Document;
        leaf.buffer_id = id;
        leaf.cursor = cursor.unwrap_or_default();
        leaf.scroll = 0;
        leaf.leftcol = 0;
        if focus {
            self.activate_pane(pane);
        }
    }

    /// A tab after the current one holding buffer `id`, not switched to.
    fn add_background_tab(&mut self, id: BufferId, cursor: Option<Position>) {
        let pane = PaneState {
            id: PaneId::next(),
            buffer: BufferKind::Document,
            buffer_id: id,
            cursor: cursor.unwrap_or_default(),
            scroll: 0,
            leftcol: 0,
            viewport_height: self.viewport_height,
            viewport_width: 0,
            committed_buffer_id: None,
            scroll_lines: None,
        };
        let mut tab = TabSlot::new();
        tab.panes = lattice_core::ui::pane::PaneTree::single(pane);
        self.tabs.insert(self.active_tab + 1, tab);
    }

    /// Open `path`, which no buffer holds yet, at `place`. A file can only be
    /// loaded into the active pane, so the pane made for it is focused, the
    /// file opened there as `:e` opens it, and focus returned unless `focus`
    /// keeps it there, all before this returns, so nothing is drawn in
    /// between. When the open fails, the pane made for it goes again.
    fn place_unopened_file(
        &mut self,
        path: std::path::PathBuf,
        place: Placement,
        focus: bool,
    ) -> Vec<RendererSignal> {
        if path.is_dir() {
            self.set_message(
                EchoLevel::Error,
                format!("{} is a directory, not a file to show", path.display()),
            );
            return Vec::new();
        }
        let origin_tab = self.active_tab;
        let origin_pane = self.pane_tree.active().id;
        let in_new_tab = match place {
            Placement::ActivePane => return open_outcome(self.do_edit(Some(path), false)).1,
            Placement::Split { orientation } => {
                self.snapshot_active_pane();
                let made = self.pane_tree.split_active(orientation);
                self.pane_tree.set_active(made);
                self.load_active_pane();
                false
            }
            Placement::Side { edge, size } => {
                self.snapshot_active_pane();
                let made = self.pane_tree.add_at_edge(edge, size);
                self.pane_tree.set_active(made);
                self.load_active_pane();
                false
            }
            Placement::Tab => {
                self.do_new_tab();
                true
            }
            // `resolve_placement` never hands an overlay on.
            Placement::Popup(_) | Placement::Floating(_) => return Vec::new(),
        };
        let (opened, signals) = open_outcome(self.do_edit(Some(path), false));
        if in_new_tab {
            if !opened {
                self.do_close_tab();
            }
            if !(opened && focus) && self.active_tab != origin_tab && origin_tab < self.tabs.len() {
                self.do_switch_to_tab(origin_tab);
            }
        } else {
            self.snapshot_active_pane();
            if !opened {
                self.pane_tree.close_active();
            }
            if !(opened && focus)
                && let Some(back) = self.pane_tree.index_of(origin_pane)
            {
                self.pane_tree.set_active(back);
            }
            self.load_active_pane();
        }
        signals
    }
}

/// Whether an open succeeded, and its signals.
fn open_outcome(outcome: DoEditOutcome) -> (bool, Vec<RendererSignal>) {
    match outcome {
        DoEditOutcome::Opened(s) | DoEditOutcome::Activated(s) | DoEditOutcome::Reloaded(s) => {
            (true, s)
        }
        DoEditOutcome::Directory(_)
        | DoEditOutcome::Failed
        | DoEditOutcome::NotText(_)
        | DoEditOutcome::NoFileName => (false, Vec::new()),
    }
}
