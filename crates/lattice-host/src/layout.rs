//! Applying a layout to the window, and reading the window back as one.
//!
//! Two generic pane-tree primitives on [`Editor`]: [`Editor::apply_layout`]
//! and [`Editor::layout_snapshot`]. They know nothing of layout files,
//! presets, rules or history, which belong to the layout plugin; they are
//! what that plugin, and later session restore, build on. Design:
//! `docs/dev/architecture/layout.md` §5.1 and §5.4.
//!
//! The data they exchange lives in `lattice_core::ui::layout`, so that it
//! can cross the plugin boundary as it stands.

use std::collections::HashSet;

use lattice_core::BufferId;
use lattice_core::ui::layout::{
    ApplyReport, ApplyTarget, BufferRef, LayoutError, LayoutSnapshot, LeafProblem, Lowered,
    PaneCommand, PaneContent, PaneInfo, TabSnapshot, capture, lower,
};
use lattice_core::ui::pane::{PaneId, PaneState, PaneTree};
use lattice_core::ui::tab::TabSlot;

use crate::dispatch::{DoEditOutcome, normalize_user_path_with_cwd};
use crate::editor::Editor;

/// What a pane still has to be given once its tab's tree exists.
enum Fill {
    Buffer(BufferRef),
    File(std::path::PathBuf),
    Synthetic(lattice_core::ui::display::SyntheticBuffer),
    Empty,
}

/// How deeply layouts may apply each other through their command panes.
const MAX_LAYOUT_NESTING: u32 = 4;

impl Editor {
    /// Replace the panes of the current tab, or open new tabs, with `spec`.
    ///
    /// The whole layout is built, every pane given its buffer and focus set
    /// before anything is published, so no frame shows it half-built. A
    /// buffer that loses its pane stays open, as `:only` leaves it: applying
    /// a layout never closes anything. A pane whose content cannot be had (a
    /// missing file, an unknown buffer, a failing command) shows a new empty
    /// buffer and is listed in the report; the rest of the layout applies.
    ///
    /// `File` panes open as `:e` opens them, before the publish, with their
    /// reads started together so the apply waits one grace period for all
    /// of them: a file that is not read in that time shows a loading buffer
    /// its read fills later (`docs/dev/architecture/async-open.md` §6). `Command` panes show an empty buffer and come back in
    /// [`ApplyReport::commands`] for the caller to run once the layout is on
    /// screen. Focus ends on the spec's focused pane of its first tab.
    ///
    /// An invalid spec is refused whole, before anything changes.
    pub fn apply_layout(
        &mut self,
        spec: &lattice_core::ui::layout::LayoutSpec,
        target: ApplyTarget,
    ) -> Result<ApplyReport, LayoutError> {
        spec.validate()?;
        let area = self.buffer_area_rect();
        let lowered = spec
            .tabs
            .iter()
            .map(|tab| lower(&tab.root, area))
            .collect::<Result<Vec<_>, _>>()?;

        self.publish_cache
            .lock()
            .expect("publish_cache mutex poisoned")
            .publish_batch_depth += 1;
        self.snapshot_active_pane();
        // Every file pane's read starts now, under one grace period, so a
        // layout of slow files holds the actor for one period, not one each.
        let files: Vec<std::path::PathBuf> = lowered
            .iter()
            .flat_map(|tab| tab.panes.iter())
            .filter_map(|pane| match &pane.content {
                PaneContent::File(path) => Some(normalize_user_path_with_cwd(
                    path,
                    self.current_dir.as_deref(),
                )),
                _ => None,
            })
            .filter(|path| self.reads_on_open(path))
            .collect();
        self.prestart_file_reads(files);
        // `Existing` panes are named against the tab the apply started from.
        let origin: Vec<PaneState> = self.pane_tree.leaves().to_vec();
        let mut report = ApplyReport::default();
        let mut first_tab = None;
        for (tab, (tab_spec, lowered)) in spec.tabs.iter().zip(lowered).enumerate() {
            let replace = tab == 0 && target == ApplyTarget::CurrentTab;
            self.install_tab(
                tab,
                tab_spec.label.clone(),
                lowered,
                replace,
                &origin,
                &mut report,
            );
            first_tab.get_or_insert(self.active_tab);
        }
        if let Some(first) = first_tab
            && first != self.active_tab
        {
            self.do_switch_to_tab(first);
        }
        self.forget_prestarted_reads();
        self.reconcile_pane_history();
        self.publish_cache
            .lock()
            .expect("publish_cache mutex poisoned")
            .publish_batch_depth -= 1;
        self.publish_render_state();
        Ok(report)
    }

    /// Apply `spec` as a plugin or a command asked: the layout, then each
    /// `Command` pane's command in its own pane, then focus back where the
    /// layout put it.
    ///
    /// A spec that does not validate is refused whole and echoed; panes that
    /// could not show their content are echoed in one line. Filling the
    /// panes says nothing of its own: each fill is a buffer switch the layout
    /// made, not one the user asked for, so its `switched to buffer` echo
    /// would bury what was said before the layout (why it was applied, what
    /// it held back). The commands' own echoes stand. Each command runs
    /// inside [`Editor::in_explicit_pane`], so a placement rule for the
    /// buffer it opens (a `terminal` rule, say) cannot move it out of the
    /// pane the layout gave it.
    pub(crate) fn apply_layout_and_run(
        &mut self,
        spec: &lattice_core::ui::layout::LayoutSpec,
        target: ApplyTarget,
        if_unchanged: Option<lattice_core::ui::layout::TabVersion>,
        out: &mut crate::dispatch::DispatchOutcome,
    ) {
        if let Some(seen) = if_unchanged
            && seen != self.current_tab_version()
        {
            // Applying it would drop the panes it did not see. Nothing has
            // moved, and the next try reads the tab as it is.
            tracing::info!("layout refused: the tab changed since it was read");
            self.set_message(
                crate::action::EchoLevel::Warn,
                "layout not applied: the tab's panes changed while it was worked out; run it again",
            );
            return;
        }
        // A command pane may itself apply a layout whose command panes do
        // the same; a few levels is a layout calling a preset, more is a
        // loop.
        if self.layout_depth >= MAX_LAYOUT_NESTING {
            tracing::info!("layout refused: layouts apply each other too deeply");
            self.set_message(
                crate::action::EchoLevel::Error,
                "layout refused: its command panes apply layouts too deeply",
            );
            return;
        }
        let said = self.last_message.clone();
        let report = match self.apply_layout(spec, target) {
            Ok(report) => {
                self.last_message = said;
                report
            }
            Err(err) => {
                // info!: the user asked for this layout and is owed why it
                // did not come up. One line, not per keystroke.
                tracing::info!(%err, "layout refused");
                self.set_message(
                    crate::action::EchoLevel::Error,
                    format!("layout refused: {err}"),
                );
                return;
            }
        };
        let home_pane = self.pane_tree.active().id;
        self.layout_depth += 1;
        for command in &report.commands {
            if !self.focus_pane_anywhere(command.pane) {
                continue;
            }
            self.in_explicit_pane(|editor| editor.run_command_here(&command.line, out));
        }
        self.layout_depth -= 1;
        // By id, not by tab index: a command that opened a tab has moved the
        // indices. A command that closed the pane leaves focus where it is.
        if !report.commands.is_empty() {
            self.focus_pane_anywhere(home_pane);
        }
        if !report.problems.is_empty() {
            let lines: Vec<String> = report
                .problems
                .iter()
                .map(|p| format!("tab {} pane {}: {}", p.tab + 1, p.pane + 1, p.reason))
                .collect();
            tracing::info!(problems = %lines.join("; "), "layout applied with empty panes");
            self.set_message(
                crate::action::EchoLevel::Warn,
                format!("layout: {}", lines.join("; ")),
            );
        }
    }

    /// Publish `publisher`'s rules for `tier`. A set that does not compile
    /// leaves the one before it in force and says which rule and why; an
    /// unnamed publisher, which only a boundary that forgot to stamp one
    /// could send, is refused, since its set could never be withdrawn.
    pub(crate) fn set_placement_rules(
        &mut self,
        publisher: &str,
        tier: lattice_core::ui::display::RuleTier,
        rules: Vec<lattice_core::ui::display::PlacementRule>,
    ) {
        if publisher.is_empty() {
            tracing::warn!("placement rules with no publisher refused");
            return;
        }
        // Which of the publisher's sets, so the user can find the file.
        let whose = match &tier {
            lattice_core::ui::display::RuleTier::Project(root) => {
                format!("for {}", root.display())
            }
            lattice_core::ui::display::RuleTier::User => "of yours".to_owned(),
            lattice_core::ui::display::RuleTier::Init => "from init.rs".to_owned(),
            lattice_core::ui::display::RuleTier::Host => "of the editor's".to_owned(),
        };
        if let Err(err) = self.placement_rules.publish(tier, publisher, rules) {
            tracing::info!(%publisher, %whose, %err, "placement rules refused");
            self.set_message(
                crate::action::EchoLevel::Warn,
                format!(
                    "placement rules {whose} from {publisher} refused, the ones before stay: {err}"
                ),
            );
        }
    }

    /// Run a command pane's command to completion in the active pane.
    ///
    /// Its opens are host-applied, so they land here. What it hands back
    /// for later, the actions it re-dispatches (`:terminal`) and the display
    /// requests it signals (`:help`), the peer would run after the host
    /// returns, in whichever pane has focus by then; so both are finished
    /// here too, while the pane is active.
    fn run_command_here(&mut self, line: &str, out: &mut crate::dispatch::DispatchOutcome) {
        let mut inner = crate::dispatch::DispatchOutcome::default();
        // The name runs THAT command, as `invoke-command` does: a plugin's
        // layout was checked by this name, resolved as `parse_named`
        // resolves it (an alias such as `Tree` included), so the line's own
        // syntax must not choose another (a `g` read as `:global`). A name
        // that resolves to nothing never comes from a plugin, whose boundary
        // refuses one, and is parsed as a line.
        let (name, rest) = lattice_core::ui::layout::command_parts(line);
        let registry = self.registry.load_full();
        match crate::excommand::parse_named(name, rest, &registry) {
            Some(Ok(invocation)) => self.dispatch_invocation(invocation, &mut inner),
            Some(Err(err)) => self.set_message(crate::action::EchoLevel::Error, err.to_string()),
            None => self.execute_ex_line(line, &mut inner),
        }
        // Bounded: a re-dispatched action may queue another, but a command
        // that keeps doing so is a bug, not a reason to spin.
        for _ in 0..8 {
            let actions = std::mem::take(&mut inner.next_actions);
            if actions.is_empty() {
                break;
            }
            for action in actions {
                inner.merge(self.dispatch(action));
            }
        }
        out.next_actions.append(&mut inner.next_actions);
        // Applied already, in this pane; the record is the peers', whose arms
        // for an open are no-ops.
        out.effects.append(&mut inner.effects);
        // A display request (`:help`, `:describe-key`) comes back as a signal
        // the peers answer with `Editor::display`, after the host returns;
        // answered here instead, it opens in this pane, pinned like the rest.
        for signal in std::mem::take(&mut inner.renderer_signals) {
            match signal {
                crate::dispatch::RendererSignal::DisplayBuffer(request) => {
                    out.renderer_signals.extend(self.display(*request));
                }
                other => out.renderer_signals.push(other),
            }
        }
    }

    /// Make the pane `id` active, in whichever tab holds it. `false` when
    /// no tab does.
    fn focus_pane_anywhere(&mut self, id: PaneId) -> bool {
        if self.pane_tree.index_of(id).is_none() {
            let Some(tab) = (0..self.tabs.len())
                .find(|&t| t != self.active_tab && self.tabs[t].panes.index_of(id).is_some())
            else {
                return false;
            };
            self.do_switch_to_tab(tab);
        }
        match self.pane_tree.index_of(id) {
            Some(idx) => {
                self.activate_pane(idx);
                true
            }
            None => false,
        }
    }

    /// The current tab as a snapshot would see it now.
    pub(crate) fn current_tab_version(&self) -> lattice_core::ui::layout::TabVersion {
        lattice_core::ui::layout::TabVersion {
            tab: self
                .tabs
                .get(self.active_tab)
                .map_or_else(lattice_core::ui::tab::TabId::default, |slot| slot.id),
            shape: self.pane_tree.shape_stamp(),
        }
    }

    /// Every tab's layout, with what each pane shows.
    pub fn layout_snapshot(&self) -> LayoutSnapshot {
        let tabs = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, slot)| {
                let tree = if i == self.active_tab {
                    &*self.pane_tree
                } else {
                    &slot.panes
                };
                TabSnapshot {
                    id: slot.id,
                    shape: tree.shape_stamp(),
                    label: slot.label.clone(),
                    root: capture(tree),
                    panes: self.pane_infos(tree),
                }
            })
            .collect();
        LayoutSnapshot {
            tabs,
            active_tab: self.active_tab,
            area: self.buffer_area_rect(),
        }
    }

    /// Fold every pane's file path, in every tab, into `h`. A path lives on
    /// the document, which changes it itself (a save-as names an unnamed
    /// buffer), so no registry version moves when it does; the publish
    /// hashes the paths to know when a snapshot is stale. One snapshot load
    /// and a path clone per pane.
    pub(crate) fn hash_pane_paths(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        for (i, slot) in self.tabs.iter().enumerate() {
            let tree = if i == self.active_tab {
                &*self.pane_tree
            } else {
                &slot.panes
            };
            for pane in tree.leaves() {
                self.buffers.document_path(pane.buffer_id).hash(h);
            }
        }
    }

    fn pane_infos(&self, tree: &PaneTree) -> Vec<PaneInfo> {
        let active = tree.active_index();
        tree.leaves()
            .iter()
            .enumerate()
            .map(|(i, pane)| PaneInfo {
                id: pane.id,
                buffer: pane.buffer_id,
                name: self.buffers.name_of(pane.buffer_id),
                path: self.buffers.document_path(pane.buffer_id),
                major: self
                    .active_modes
                    .get(&pane.buffer_id)
                    .and_then(|modes| modes.major())
                    .map(|id| id.as_str().to_owned()),
                active: i == active,
            })
            .collect()
    }

    /// Build one tab's tree, make it the live one, and give each pane its
    /// content.
    fn install_tab(
        &mut self,
        tab: usize,
        label: Option<String>,
        lowered: Lowered,
        replace: bool,
        origin: &[PaneState],
        report: &mut ApplyReport,
    ) {
        // A pane still to be filled shows the active pane's buffer until it
        // is, as a split does; nothing is published in between.
        let placeholder = PaneState {
            id: PaneId::next(),
            cursor: Default::default(),
            scroll: 0,
            leftcol: 0,
            committed_buffer_id: None,
            scroll_lines: None,
            ..*self.pane_tree.active()
        };
        let mut reused = HashSet::new();
        let mut fills = Vec::new();
        let mut states = Vec::with_capacity(lowered.panes.len());
        for (pane, spec) in lowered.panes.iter().enumerate() {
            let fresh = PaneState {
                id: PaneId::next(),
                ..placeholder
            };
            let state = match &spec.content {
                PaneContent::Existing(id) => match origin.iter().find(|p| p.id == *id) {
                    // The pane itself, with its cursor, scroll and history,
                    // when it stays in its own tab; a copy of its view
                    // anywhere else, since one pane cannot be in two places.
                    Some(found) if replace && reused.insert(*id) => *found,
                    Some(found) => PaneState {
                        id: PaneId::next(),
                        ..*found
                    },
                    None => {
                        report.problems.push(LeafProblem {
                            tab,
                            pane,
                            reason: format!("no pane {id:?} in the current tab"),
                        });
                        fills.push((pane, Fill::Empty));
                        fresh
                    }
                },
                PaneContent::Buffer(buffer) => {
                    fills.push((pane, Fill::Buffer(buffer.clone())));
                    fresh
                }
                PaneContent::File(path) => {
                    fills.push((pane, Fill::File(path.clone())));
                    fresh
                }
                PaneContent::Command(line) => {
                    report.commands.push(PaneCommand {
                        pane: fresh.id,
                        line: line.clone(),
                    });
                    fills.push((pane, Fill::Empty));
                    fresh
                }
                PaneContent::Synthetic(buffer) => {
                    fills.push((pane, Fill::Synthetic(buffer.clone())));
                    fresh
                }
                PaneContent::Empty => {
                    fills.push((pane, Fill::Empty));
                    fresh
                }
            };
            states.push(state);
        }
        let Some(tree) = PaneTree::from_parts(lowered.root, states, lowered.focus) else {
            // `lower` names every pane exactly once, so this is unreachable;
            // refusing the tab beats installing a tree that cannot be drawn.
            report.problems.push(LeafProblem {
                tab,
                pane: 0,
                reason: "the layout's tree does not match its panes".to_owned(),
            });
            return;
        };

        if replace {
            // A new tree in the tab's place is a change to the tab's layout.
            let mut tree = tree;
            tree.mark_shape_changed();
            *self.pane_tree = tree;
            let active = self.active_tab;
            self.tabs[active].label = label;
        } else {
            let active = self.active_tab;
            std::mem::swap(&mut *self.pane_tree, &mut self.tabs[active].panes);
            let mut slot = TabSlot::new();
            slot.label = label;
            self.tabs.insert(active + 1, slot);
            self.active_tab = active + 1;
            *self.pane_tree = tree;
        }
        self.load_active_pane();

        for (pane, fill) in fills {
            self.activate_pane(pane);
            if let Err(reason) = self.fill_pane(fill) {
                report.problems.push(LeafProblem { tab, pane, reason });
                self.show_empty_buffer();
            }
        }
        self.activate_pane(lowered.focus);
    }

    /// Give the active pane what `fill` names.
    fn fill_pane(&mut self, fill: Fill) -> Result<(), String> {
        match fill {
            Fill::Empty => {
                self.show_empty_buffer();
                Ok(())
            }
            Fill::Buffer(BufferRef::Id(id)) => self.show_buffer(id, || format!("{id:?}")),
            Fill::Buffer(BufferRef::Name(name)) => match self.buffers.by_name(&name) {
                Some(id) => self.show_buffer(id, || name.clone()),
                None => Err(format!("no buffer named {name}")),
            },
            Fill::File(path) => self.show_file(path),
            Fill::Synthetic(buffer) => {
                let mut signals = Vec::new();
                let (id, reused) = self.ensure_synthetic(&buffer, &mut signals);
                self.enqueue_renderer_signals(signals);
                // A mode that is not registered leaves a writable buffer with
                // no major and none of the mode's keys: not the view asked
                // for, so it is reported like any fill that failed.
                if self.major_of(id).as_deref() != Some(buffer.mode_id.as_str()) {
                    return Err(format!("no mode {} for {}", buffer.mode_id, buffer.name));
                }
                self.show_buffer(id, || buffer.name.clone())?;
                if let Some(pos) = buffer.cursor.filter(|_| !reused) {
                    self.set_cursor_clamped(pos);
                }
                Ok(())
            }
        }
    }

    fn show_buffer(&mut self, id: BufferId, name: impl Fn() -> String) -> Result<(), String> {
        if !self.buffers.contains(id) {
            return Err(format!("no buffer {}", name()));
        }
        // `activate_buffer`'s `false` is "nothing more to run" (already
        // active, or a kind with its own activation), not a refusal; what
        // the pane shows afterwards is the answer.
        self.activate_buffer(id);
        if self.active_pane_buffer_id() == id {
            Ok(())
        } else {
            Err(format!("cannot show buffer {}", name()))
        }
    }

    /// Open `path` in the active pane as `:e` would, except that a file
    /// already open is shown rather than reloaded.
    fn show_file(&mut self, path: std::path::PathBuf) -> Result<(), String> {
        let target = normalize_user_path_with_cwd(&path, self.current_dir.as_deref());
        if let Some(id) = self.find_document_by_path(&target) {
            return self.show_buffer(id, || target.display().to_string());
        }
        match self.do_edit(Some(target.clone()), false) {
            DoEditOutcome::Opened(signals)
            | DoEditOutcome::Activated(signals)
            | DoEditOutcome::Reloaded(signals) => {
                self.enqueue_renderer_signals(signals);
                Ok(())
            }
            DoEditOutcome::Directory(dir) => {
                let signals = self.do_open_oil(Some(dir));
                self.enqueue_renderer_signals(signals);
                Ok(())
            }
            DoEditOutcome::NotText(_) => Err(format!("{} is not a text file", target.display())),
            DoEditOutcome::NoFileName | DoEditOutcome::Failed => {
                Err(format!("cannot open {}", target.display()))
            }
        }
    }

    /// Show a new empty, unnamed buffer in the active pane, as `:new` does.
    fn show_empty_buffer(&mut self) {
        let id = self.create_inmemory_document("", None, None);
        self.activate_buffer(id);
    }
}
