//! Where the host shows a buffer or a help view when it, not the user,
//! picks where.
//!
//! One entry point, [`Editor::display`], and one rule table,
//! [`PlacementRules`]. Every host-chosen open resolves the same way: the
//! first placement rule that matches picks where, else the request's own
//! fallback does; a buffer going anywhere but the active pane is left where
//! a pane already shows it. The order lives in this one function, so no
//! caller can place output by a route the rules do not see. An open the user
//! aimed at a pane (inside [`Editor::in_explicit_pane`]) never consults a
//! rule: it lands in the active pane. The host's own defaults (help in a centred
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
    DisplayContent, DisplaySource, Placement, PlacementRule, RuleMatch, RuleTier, SyntheticBuffer,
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
    /// A buffer a mode's command opens by name (`Effect::OpenSyntheticBuffer`):
    /// magit's views, `*plugins*`, a plugin's own buffers. Rules tell them
    /// apart by `major` and `name`.
    pub const COMMAND: &str = "command";
    /// `:messages`.
    pub const MESSAGES: &str = "messages";
    /// `:lsp-log`.
    pub const LSP_LOG: &str = "lsp.log";
    /// `:lsp-trace-log`.
    pub const LSP_TRACE_LOG: &str = "lsp.trace-log";
    /// `:ai-log`.
    pub const AI_LOG: &str = "ai.log";
    /// `:compile` and `:recompile`.
    pub const COMPILATION: &str = "compilation";
    /// `:!cmd`'s output buffer.
    pub const SHELL_COMMAND: &str = "shell-command";
    /// `:Tree`.
    pub const FILE_TREE: &str = "file-tree";
    /// `:terminal`.
    pub const TERMINAL: &str = "terminal";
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
        reuse: false,
    })
    .collect()
}

/// What a display request shows.
#[derive(Debug, Clone)]
pub enum Displayed {
    /// A buffer: a file or a named synthetic buffer.
    Buffer(DisplayContent),
    /// A buffer its producer has already made, by id: `*compilation*`, a
    /// file tree, a log.
    Existing(BufferId),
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
    /// A request to show the buffer `id`, which exists, as `source`: in the
    /// active pane and focused unless a rule says otherwise.
    pub fn existing(id: BufferId, source: &str) -> Self {
        Self {
            content: Displayed::Existing(id),
            source: DisplaySource::new(source),
            fallback: Placement::ActivePane,
            focus: true,
        }
    }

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
    /// The pane each `reuse` rule last placed a buffer in.
    last_pane: std::collections::HashMap<RuleKey, PaneId>,
}

/// One rule, by its set and its place in it. A set published again forgets
/// the panes its old rules placed, since its indices name other rules now.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RuleKey {
    tier: RuleTier,
    publisher: String,
    index: usize,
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
    /// The root of the project the open is in, found by its marker: the
    /// file's project, or the active buffer's for an open with no file.
    /// Only that project's rules are consulted; `None` consults none.
    pub project: Option<&'a Path>,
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
        Self {
            sets: Vec::new(),
            last_pane: std::collections::HashMap::new(),
        }
    }

    /// Replace what `publisher` has published at `tier` with `rules`; an
    /// empty list removes the set.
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
        // The same set again (a listing that republishes what it read, a
        // file saved unchanged) changes nothing, so the panes its `reuse`
        // rules placed are still theirs.
        if let Some(set) = self
            .sets
            .iter()
            .find(|set| set.tier == tier && set.publisher == publisher)
            && set.rules.len() == rules.len()
            && set
                .rules
                .iter()
                .zip(&rules)
                .all(|(have, new)| have.rule == *new)
        {
            return Ok(());
        }
        let rules = rules
            .into_iter()
            .enumerate()
            .map(|(index, rule)| compile(rule).map_err(|reason| RuleError { index, reason }))
            .collect::<Result<Vec<_>, _>>()?;
        self.last_pane
            .retain(|key, _| !(key.tier == tier && key.publisher == publisher));
        // An empty set is no set: it leaves nothing to consult, and a
        // project with none in force costs an open nothing.
        if rules.is_empty() {
            self.sets
                .retain(|set| !(set.tier == tier && set.publisher == publisher));
            return Ok(());
        }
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
        let keep = |tier: &RuleTier, by: &str| by != publisher || *tier == RuleTier::Host;
        self.sets.retain(|set| keep(&set.tier, &set.publisher));
        self.last_pane
            .retain(|key, _| keep(&key.tier, &key.publisher));
    }

    /// Whether any project's rules are in force, so an open need not find
    /// its project when none could match.
    pub fn has_project_rules(&self) -> bool {
        self.sets
            .iter()
            .any(|set| matches!(set.tier, RuleTier::Project(_)))
    }

    /// The first rule that matches `query`.
    pub fn find(&self, query: &RuleQuery<'_>) -> Option<&PlacementRule> {
        self.find_where(query, |_| true).map(|(rule, _)| rule)
    }

    /// The first rule that matches `query` and passes `usable`, so a rule
    /// that cannot apply to this content does not shadow a later one that
    /// can, with its key when it is a `reuse` rule (only those need one, and
    /// a key costs a copy of the publisher's name).
    fn find_where(
        &self,
        query: &RuleQuery<'_>,
        usable: impl Fn(&PlacementRule) -> bool,
    ) -> Option<(&PlacementRule, Option<RuleKey>)> {
        self.sets.iter().find_map(|set| {
            if let RuleTier::Project(root) = &set.tier
                && query.project != Some(root.as_path())
            {
                return None;
            }
            set.rules.iter().enumerate().find_map(|(index, rule)| {
                (rule.matches(query) && usable(&rule.rule)).then(|| {
                    let key = rule.rule.reuse.then(|| RuleKey {
                        tier: set.tier.clone(),
                        publisher: set.publisher.clone(),
                        index,
                    });
                    (&rule.rule, key)
                })
            })
        })
    }

    /// The pane `key`'s rule last placed a buffer in.
    fn reused_pane(&self, key: &RuleKey) -> Option<PaneId> {
        self.last_pane.get(key).copied()
    }

    fn remember(&mut self, key: RuleKey, pane: PaneId) {
        self.last_pane.insert(key, pane);
    }
}

/// Where a request goes, once rules and its fallback are weighed.
#[derive(Debug, Clone)]
struct Resolved {
    place: Placement,
    focus: bool,
    /// The `reuse` rule that placed it, whose last pane it goes back to.
    reuse: Option<RuleKey>,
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
    /// The first placement rule that matches the request's source and the
    /// buffer decides where it goes and whether focus follows; else the
    /// request's fallback and focus do. Going to the active pane, the buffer
    /// is shown there, as `:b` would show it. Going anywhere else, a pane
    /// already showing it, in this tab or another, is left as it is (focused
    /// if asked); else a `reuse` rule's last pane takes it, while that pane
    /// is in this tab; else a synthetic buffer reuses a non-active pane of
    /// this tab whose major is its own, so repeated output replaces itself
    /// rather than stacking panes; else a new pane or tab is made.
    ///
    /// Inside [`Self::in_explicit_pane`] no rule is consulted: the open
    /// lands in the active pane, which the user already chose.
    pub fn display(&mut self, request: DisplayRequest) -> Vec<RendererSignal> {
        let DisplayRequest {
            content,
            source,
            fallback,
            focus,
        } = request;
        let content = match content {
            Displayed::Buffer(content) => content,
            Displayed::Existing(id) => {
                return self.display_existing(id, &source, fallback, focus);
            }
            Displayed::Help(content) => return self.display_help(*content, &source, fallback),
        };
        let mut signals = Vec::new();
        match content {
            DisplayContent::Synthetic(buffer) => {
                let (id, reused) = self.ensure_synthetic(&buffer, &mut signals);
                let SyntheticBuffer {
                    name,
                    mode_id,
                    cursor,
                    ..
                } = buffer;
                let mode = ModeId::new(&mode_id);
                let project = self.rule_project(None);
                let query = RuleQuery {
                    source: source.as_str(),
                    major: Some(&mode_id),
                    name: Some(&name),
                    path: None,
                    project: project.as_deref(),
                };
                let resolved = self.resolve_placement(&query, fallback, focus);
                let fresh_cursor = cursor.filter(|_| !reused);
                self.place_buffer(id, Some(mode), fresh_cursor, resolved);
                if reused {
                    self.refresh_reopened_view(id);
                }
            }
            DisplayContent::File(path) => {
                let path = normalize_user_path_with_cwd(&path, self.current_dir.as_deref());
                let project = self.rule_project(Some(&path));
                match self.find_document_by_path(&path) {
                    Some(id) => {
                        let major = self.major_of(id);
                        let name = self.buffers.name_of(id);
                        let query = RuleQuery {
                            source: source.as_str(),
                            major: major.as_deref(),
                            name: name.as_deref(),
                            path: Some(&path),
                            project: project.as_deref(),
                        };
                        let resolved = self.resolve_placement(&query, fallback, focus);
                        self.place_buffer(id, None, None, resolved);
                        self.refresh_reopened_view(id);
                    }
                    None => {
                        let query = RuleQuery {
                            source: source.as_str(),
                            major: None,
                            name: None,
                            path: Some(&path),
                            project: project.as_deref(),
                        };
                        let resolved = self.resolve_placement(&query, fallback, focus);
                        signals.extend(self.place_unopened_file(path, resolved));
                    }
                }
            }
        }
        signals
    }

    /// The buffer `buffer` names, made, seeded and given its minor if it
    /// was not there, and whether it already was. Seeded and given its
    /// minor before anything shows it, so the first frame is the finished
    /// buffer and its keys are live on the first keystroke. Never seeded
    /// over a buffer that exists: the same name is reused (`*org-capture*`),
    /// and its text may be a note the user is part-way through.
    pub(crate) fn ensure_synthetic(
        &mut self,
        buffer: &SyntheticBuffer,
        signals: &mut Vec<RendererSignal>,
    ) -> (BufferId, bool) {
        let reused = self.buffers.by_name(&buffer.name).is_some();
        let id = self.ensure_named_synthetic_document(
            &buffer.name,
            ModeId::new(&buffer.mode_id),
            crate::synthetic_buffers::SYNTHETIC_BUFFER_FLAGS,
        );
        // A view opened by name, so `q` (`Effect::BuryBuffer`) can hand its
        // pane back rather than quit the editor.
        self.in_pane_views.insert(id);
        if let Some(text) = &buffer.content
            && !reused
        {
            self.replace_owned_buffer(id, text);
        }
        if let Some(minor) = &buffer.activate_minor {
            signals.extend(self.activate_mode_by_id(id, ModeId::new(minor)));
        }
        (id, reused)
    }

    /// Show the buffer `id`, which exists, as `source`: in the active pane
    /// and focused, unless a rule says otherwise. The one call a host
    /// producer that has made its own buffer makes to show it.
    pub fn display_buffer(&mut self, id: BufferId, source: &str) -> Vec<RendererSignal> {
        self.display(DisplayRequest::existing(id, source))
    }

    /// Run `open` with every display it makes landing in the active pane,
    /// whatever the rules say: the user has already chosen the pane (a
    /// picker's `<C-v>`, a layout's command pane), so a rule moving the
    /// buffer elsewhere would leave that pane empty.
    pub fn in_explicit_pane<R>(&mut self, open: impl FnOnce(&mut Self) -> R) -> R {
        let outer = std::mem::replace(&mut self.placement_pinned, true);
        let result = open(self);
        self.placement_pinned = outer;
        result
    }

    /// Put the caret at `position` in the pane of this tab showing buffer
    /// `id`: the active pane's through the clamped setter, another pane's on
    /// the pane itself. A buffer no pane of this tab shows has no caret to
    /// move.
    pub fn put_cursor_where_shown(&mut self, id: BufferId, position: Position) {
        if self.pane_tree.active().buffer_id == id {
            self.set_cursor_clamped(position);
            return;
        }
        if let Some(pane) = self
            .pane_tree
            .leaves_mut()
            .iter_mut()
            .find(|p| p.buffer_id == id)
        {
            pane.cursor = position;
        }
    }

    /// The major mode of buffer `id`, when it has one.
    pub(crate) fn major_of(&self, id: BufferId) -> Option<String> {
        self.active_modes
            .get(&id)
            .and_then(|m| m.major())
            .map(|m| m.as_str().to_owned())
    }

    fn display_existing(
        &mut self,
        id: BufferId,
        source: &DisplaySource,
        fallback: Placement,
        focus: bool,
    ) -> Vec<RendererSignal> {
        if !self.buffers.contains(id) {
            tracing::warn!(
                source = source.as_str(),
                buffer = id.0,
                "a display named a buffer that is gone"
            );
            return Vec::new();
        }
        let major = self.major_of(id);
        let name = self.buffers.name_of(id);
        let path = self.path_for_buffer(id);
        let project = self.rule_project(path.as_deref());
        let query = RuleQuery {
            source: source.as_str(),
            major: major.as_deref(),
            name: name.as_deref(),
            path: path.as_deref(),
            project: project.as_deref(),
        };
        let resolved = self.resolve_placement(&query, fallback, focus);
        // A buffer with no file is some mode's view: a later one of the same
        // major may take its pane. Not a terminal, which is a running
        // process the user would lose sight of.
        let live = self.buffers.kind_of(id) == Some(BufferKind::Terminal);
        let reuse_major = major
            .filter(|_| path.is_none() && !live)
            .map(|m| ModeId::new(&m));
        self.place_buffer(id, reuse_major, None, resolved);
        Vec::new()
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
        let place = if self.placement_pinned {
            Placement::ActivePane
        } else {
            let project = self.rule_project(None);
            let query = RuleQuery {
                source: source.as_str(),
                major: None,
                name: None,
                path: None,
                project: project.as_deref(),
            };
            self.placement_rules
                .find(&query)
                .map_or(fallback, |rule| rule.place)
        };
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
    ///
    /// The rule matches on the source alone: the result is opened by its own
    /// effect (a file, a buffer, a location), which this readies the pane
    /// for and does not see.
    pub fn prepare_pane_for_picker_result(&mut self) {
        let project = self.rule_project(None);
        let query = RuleQuery {
            source: source::PICKER_RESULT,
            major: None,
            name: None,
            path: None,
            project: project.as_deref(),
        };
        let resolved = self.resolve_placement(&query, Placement::ActivePane, true);
        let made = match resolved.place {
            Placement::Split { orientation } => {
                // No preview-origin restore: the active pane is committed to
                // its own buffer (the preview was cleared at accept), so the
                // split already shows committed | candidate.
                self.snapshot_active_pane();
                Some(self.pane_tree.split_active(orientation))
            }
            Placement::Side { edge, size } => {
                self.snapshot_active_pane();
                let reused = resolved
                    .reuse
                    .as_ref()
                    .and_then(|key| self.placement_rules.reused_pane(key))
                    .and_then(|pane| self.pane_tree.index_of(pane));
                // Under zoom only the active pane is drawn; `add_at_edge`
                // clears it itself.
                self.pane_tree.clear_zoom();
                Some(reused.unwrap_or_else(|| self.pane_tree.add_at_edge(edge, size)))
            }
            Placement::Tab => {
                self.do_new_tab();
                None
            }
            Placement::ActivePane | Placement::Popup(_) | Placement::Floating(_) => None,
        };
        if let Some(pane) = made {
            self.pane_tree.set_active(pane);
            self.load_active_pane();
            if let Some(key) = resolved.reuse {
                let id = self.pane_tree.active().id;
                self.placement_rules.remember(key, id);
            }
        }
    }

    /// The root of the project an open is in, for its project's rules: the
    /// project of `path`, or for an open with no file, of the active
    /// buffer (where a buffer says which directory it belongs to, as a
    /// magit view does, that directory). Only a project found by its
    /// marker has rules; a working directory is not one. `None` without
    /// asking the resolver while no project has rules in force, so an open
    /// pays for this only once some project's rules exist.
    fn rule_project(&self, path: Option<&Path>) -> Option<std::path::PathBuf> {
        if !self.placement_rules.has_project_rules() {
            return None;
        }
        let resolver = self.services.get::<lattice_core::ProjectResolverHandle>()?;
        let active = self.active_pane_buffer_id();
        let from = match path {
            Some(path) => path.to_path_buf(),
            None => self
                .buffer_scope_dir(active)
                .or_else(|| self.path_for_buffer(active))
                .unwrap_or_default(),
        };
        let project = resolver.for_path(&from);
        matches!(project.kind, lattice_core::ProjectKind::Marker(_)).then_some(project.root)
    }

    /// The placement and focus for `query`: the first matching rule's, else
    /// the request's own. A buffer is always shown in a pane, so an overlay
    /// placement (a rule written for help content, say) is passed over.
    /// Pinned to an explicit pane, it is the active pane, whatever the rules.
    fn resolve_placement(
        &self,
        query: &RuleQuery<'_>,
        fallback: Placement,
        focus: bool,
    ) -> Resolved {
        if self.placement_pinned {
            return Resolved {
                place: Placement::ActivePane,
                focus: true,
                reuse: None,
            };
        }
        let ruled = self
            .placement_rules
            .find_where(query, |rule| !rule.place.is_overlay())
            .map(|(rule, key)| Resolved {
                place: rule.place,
                focus: rule.focus.unwrap_or(focus),
                reuse: key,
            });
        let resolved = ruled.unwrap_or(Resolved {
            place: fallback,
            focus,
            reuse: None,
        });
        if resolved.place.is_overlay() {
            tracing::warn!(
                source = query.source,
                "an overlay placement was asked for a buffer; showing it in a split"
            );
            return Resolved {
                place: Placement::Split {
                    orientation: SplitOrientation::Vertical,
                },
                ..resolved
            };
        }
        resolved
    }

    /// The index, in this tab, of the pane `resolved`'s `reuse` rule last
    /// placed a buffer in, while it is still there.
    fn reused_pane_index(&self, resolved: &Resolved) -> Option<usize> {
        let key = resolved.reuse.as_ref()?;
        let pane = self.placement_rules.reused_pane(key)?;
        self.pane_tree.index_of(pane)
    }

    /// Place buffer `id`, which exists. `reuse_major` names the major whose
    /// non-active pane a new pane would reuse; `cursor` is where a pane given
    /// the buffer puts its caret.
    fn place_buffer(
        &mut self,
        id: BufferId,
        reuse_major: Option<ModeId>,
        cursor: Option<Position>,
        resolved: Resolved,
    ) {
        let Resolved {
            place,
            focus,
            reuse,
        } = resolved.clone();
        let active = self.pane_tree.active_index();
        if place == Placement::ActivePane {
            if self.pane_tree.active().buffer_id != id {
                self.activate_buffer(id);
                if let Some(pos) = cursor {
                    self.set_cursor_clamped(pos);
                }
            }
            return;
        }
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
        let reused = self.reused_pane_index(&resolved);
        if reused == Some(active) {
            self.activate_buffer(id);
            if let Some(pos) = cursor {
                self.set_cursor_clamped(pos);
            }
            return;
        }
        let same_major = reused.or_else(|| {
            reuse_major.and_then(|mode| {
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
        let kind = self.buffers.kind_of(id).unwrap_or(BufferKind::Document);
        self.activate_major_for_placed(id, kind);
        let leaf = &mut self.pane_tree.leaves_mut()[pane];
        leaf.buffer = kind;
        leaf.buffer_id = id;
        leaf.cursor = cursor.unwrap_or_default();
        leaf.scroll = 0;
        leaf.leftcol = 0;
        let pane_id = leaf.id;
        if let Some(key) = reuse {
            self.placement_rules.remember(key, pane_id);
        }
        if focus {
            self.activate_pane(pane);
        }
    }

    /// Give buffer `id`, going into a pane other than the active one, the
    /// major its kind carries, as showing it in the active pane would: a
    /// terminal needs `terminal-mode` before its keys reach its scrollback
    /// rather than whatever document was last active. Already active, this
    /// is a cheap no-op.
    fn activate_major_for_placed(&mut self, id: BufferId, kind: BufferKind) {
        let signals = self.activate_major_for_buffer_kind(id, kind);
        self.enqueue_renderer_signals(signals);
    }

    /// A tab after the current one holding buffer `id`, not switched to.
    fn add_background_tab(&mut self, id: BufferId, cursor: Option<Position>) {
        let kind = self.buffers.kind_of(id).unwrap_or(BufferKind::Document);
        self.activate_major_for_placed(id, kind);
        let pane = PaneState {
            id: PaneId::next(),
            buffer: kind,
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

    /// Open `path`, which no buffer holds yet, where `resolved` says. A file
    /// can only be loaded into the active pane, so the pane chosen for it is
    /// focused, the file opened there as `:e` opens it, and focus returned
    /// unless the request keeps it there, all before this returns, so nothing
    /// is drawn in between. When the open fails, a pane made for it goes
    /// again; a reused pane stays as it was.
    fn place_unopened_file(
        &mut self,
        path: std::path::PathBuf,
        resolved: Resolved,
    ) -> Vec<RendererSignal> {
        if path.is_dir() {
            self.set_message(
                EchoLevel::Error,
                format!("{} is a directory, not a file to show", path.display()),
            );
            return Vec::new();
        }
        let focus = resolved.focus;
        let origin_tab = self.active_tab;
        let origin_pane = self.pane_tree.active().id;
        let reused = self.reused_pane_index(&resolved);
        let mut made_pane = false;
        let in_new_tab = match (reused, resolved.place) {
            (_, Placement::ActivePane) => {
                return open_outcome(self.do_edit(Some(path), false)).1;
            }
            (Some(pane), _) => {
                self.snapshot_active_pane();
                self.pane_tree.clear_zoom();
                self.pane_tree.set_active(pane);
                self.load_active_pane();
                false
            }
            (None, Placement::Split { orientation }) => {
                self.snapshot_active_pane();
                let made = self.pane_tree.split_active(orientation);
                self.pane_tree.set_active(made);
                self.load_active_pane();
                made_pane = true;
                false
            }
            (None, Placement::Side { edge, size }) => {
                self.snapshot_active_pane();
                let made = self.pane_tree.add_at_edge(edge, size);
                self.pane_tree.set_active(made);
                self.load_active_pane();
                made_pane = true;
                false
            }
            (None, Placement::Tab) => {
                self.do_new_tab();
                true
            }
            // `resolve_placement` never hands an overlay on.
            (None, Placement::Popup(_) | Placement::Floating(_)) => return Vec::new(),
        };
        let (opened, signals) = open_outcome(self.do_edit(Some(path), false));
        if opened
            && !in_new_tab
            && let Some(key) = resolved.reuse
        {
            let pane = self.pane_tree.active().id;
            self.placement_rules.remember(key, pane);
        }
        if in_new_tab {
            if !opened {
                self.do_close_tab();
            }
            if !(opened && focus) && self.active_tab != origin_tab && origin_tab < self.tabs.len() {
                self.do_switch_to_tab(origin_tab);
            }
        } else {
            self.snapshot_active_pane();
            if !opened && made_pane {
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
