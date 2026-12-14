//! The `modes` guest→host mode-declaration seam (PH7.11a).
//!
//! A mode plugin implements the `modes-plugin` world: it **imports** the `modes`
//! API (`register-mode`) and **exports** `register-modes` (the host calls it once
//! to drive declaration). This module holds the `bindgen!` for that world plus
//! the host-side registration logic — building a marker [`Mode`] impl
//! ([`PluginMode`], the `EmacsKeysMode` template) from the declaration and
//! registering it into the SAME [`ModeRegistry`](lattice_mode::ModeRegistry)
//! builtins use, so `:describe-mode` / mode introspection treat it uniformly.
//!
//! **The canonical API is the WIT** (`modes.wit`) — any component-model language
//! calls `register-mode` directly. The mapping + register logic live here so they
//! are unit-testable without a `Store` (the `config_host` / `host_services`
//! precedent).
//!
//! Registration flow (the `register-grammar` drain precedent): `register-mode`
//! records the declaration into the Store's [`ModeContributions`]; after the
//! guest's `register-modes` export returns, [`PluginHost::spawn_mode_plugin`]
//! drains them and registers each into a `&mut ModeRegistry` (registration needs
//! `&mut`, not a live handle — unlike config's `Arc<ConfigRegistry>`).
//!
//! PH7.11a lands mode declaration + registration; PH7.11b the keymap bindings.
//! **OM.2 adds major modes**, because a plugin-contributed *language* can get a
//! major no other way: `major_mode_id_for_lang` is a hand-written match over the
//! `Lang` enum and has no arm for `Lang::Plugin(_)`. A declared major claims its
//! language through `target-language`, the registry indexes it
//! (`ModeRegistry::find_major_for_lang`), and a document of that language
//! activates it through the same resolver a built-in major uses.
//!
//! Lifecycle callbacks, decorations and typed option-overrides remain deferred
//! (fragment / Phase 8).

use lattice_config::ConfigRegistry;
use lattice_grammar::source::SourceLocation;
use lattice_grammar::{CommandInvocation, CommandRegistry};
use lattice_keymap::{BindingMode, KeymapCapability, KeymapHandle, KeymapLayer};
use lattice_mode::{
    ActivationPolicy, CapabilitySet, FormSpec, LifecycleFuture, Mode, ModeContext, ModeId,
    ModeKind, ModeRegistry, OptionOverride, OptionOverrideSet, OverridePriority,
};

use crate::{
    Component, PluginBudget, PluginHost, PluginHostError, PluginId, PluginManifest, TrustTier,
    arm_store, classify_trap,
};

pub(crate) mod bindings {
    wasmtime::component::bindgen!({
        world: "modes-plugin",
        path: "../lattice-wit/wit",
        // `register-modes` is wired into the same async linker as WASI + the
        // `modes` host func, so the export is async (the `config` / `events`
        // precedent: async export, sync `register-mode` host func).
        exports: { default: async },
    });
}

/// Major vs minor — the host-side mirror of the WIT `mode-kind`, kept as a plain
/// enum (no bindgen type) so the registration logic is unit-testable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PluginModeKind {
    Major,
    Minor,
}

/// One keymap binding a mode contributes (PH7.11b) — the native projection of
/// the WIT `mode-keymap-binding`. `command` is resolved by name against the
/// `CommandRegistry` at bind time.
pub(crate) struct PluginKeymapBinding {
    pub mode: BindingMode,
    pub chord: String,
    pub command: String,
}

/// A native intermediate for one declared mode, projected from the WIT
/// `mode-declaration` at the Host-impl boundary so the register logic here needs
/// no bindgen types.
pub(crate) struct PluginModeDecl {
    pub id: String,
    pub kind: PluginModeKind,
    pub policy: ActivationPolicy,
    pub caps: CapabilitySet,
    pub keymap: Vec<PluginKeymapBinding>,
    /// OM.2: the language a MAJOR claims (`Some("org")`). Ignored on a minor.
    pub target_language: Option<String>,
    /// MO.1: options this mode sets for its own buffers, still as the strings
    /// the guest sent. Resolved against the `ConfigRegistry` at drain, for the
    /// same reason `keymap`'s command names are: a declaration is data, and the
    /// registry it must agree with is native.
    pub options: Vec<PluginModeOverride>,
    /// The mode's form, if its buffers are forms. Its command names are
    /// checked against the `CommandRegistry` before registration
    /// ([`check_declared_commands`]).
    pub form: Option<FormSpec>,
    /// The command `gr` runs in this mode's buffers.
    pub refresh_action: Option<String>,
    /// The command `<Tab>` runs in this mode's buffers.
    pub fold_toggle_action: Option<String>,
    /// The minors this mode switches on, by id. Checked against the registry
    /// and the plugin's own declarations before registration
    /// ([`check_declared_implies`]).
    pub implies: Vec<String>,
}

/// MO.1: one option override a mode declares — the native projection of the WIT
/// `mode-option-override`, before any name or value has been resolved.
pub(crate) struct PluginModeOverride {
    pub name: String,
    pub value: String,
    pub priority: OverridePriority,
}

/// The per-plugin accumulator the `modes::Host` impl records into during
/// `register-modes` (`lib.rs`). Drained by [`PluginHost::spawn_mode_plugin`]
/// after the export returns (the `GrammarContributions` precedent).
#[derive(Default)]
pub(crate) struct ModeContributions {
    recorded: Vec<PluginModeDecl>,
}

impl ModeContributions {
    /// Record a declaration (the `register-mode` host-func body).
    pub fn record(&mut self, decl: PluginModeDecl) {
        self.recorded.push(decl);
    }

    /// Drain the recorded declarations, leaving the accumulator empty.
    pub fn take(&mut self) -> Vec<PluginModeDecl> {
        std::mem::take(&mut self.recorded)
    }
}

/// A plugin-declared mode — a marker `Mode` (the `EmacsKeysMode` shape): it
/// carries an id + kind + activation policy + capability requirements, allocates
/// no per-buffer resources (`Guard = ()`), and its `on_activate` is a no-op. The
/// mode's *behavior* is composed from the other seams — keymap bindings (PH7.11b)
/// bind its chords to commands; action bodies arrive via the grammar
/// `register-action` trampoline (PH7.7). Lifecycle callbacks are Phase 8.
struct PluginMode {
    id: ModeId,
    kind: ModeKind,
    policy: ActivationPolicy,
    caps: CapabilitySet,
    /// OM.2: the language this mode is the default major for. Already filtered
    /// to majors by `register_plugin_mode`, and filtered again by the registry
    /// — belt and braces, because installing a minor as a buffer's major is
    /// not a failure that announces itself.
    target_language: Option<String>,
    /// MO.1: the options this mode sets for its own buffers, already resolved to
    /// `(TypeId, typed value)` at registration.
    ///
    /// Resolved once here rather than on each `options()` call because the trait
    /// requires the answer be pure — *"same return value every call"* — and
    /// because `options()` is read on every layer recompute, which is every mode
    /// activation and every buffer switch. Doing registry lookups and value
    /// parsing there would put string work on a path that currently does none.
    options: OptionOverrideSet,
    /// The form its buffers are, with names already checked.
    form: Option<FormSpec>,
    /// What `gr` runs, already checked.
    refresh_action: Option<String>,
    /// What `<Tab>` runs, already checked.
    fold_toggle_action: Option<String>,
    /// The minors it switches on, already checked.
    implies: Vec<ModeId>,
}

impl Mode for PluginMode {
    type Guard = ();

    fn id(&self) -> ModeId {
        self.id
    }

    fn kind(&self) -> ModeKind {
        self.kind
    }

    fn target_language(&self) -> Option<&str> {
        self.target_language.as_deref()
    }

    fn activation_policy(&self) -> ActivationPolicy {
        self.policy.clone()
    }

    fn required_capabilities(&self) -> CapabilitySet {
        self.caps
    }

    /// MO.1. Nothing downstream distinguishes this from a native mode's set —
    /// `recompute_options_for_buffer` reads it through the same `DynMode` blanket
    /// impl, tags it with the same `OptionOrigin::ModeContribution`, and the same
    /// conflict policy applies. A plugin mode is not special here, which is the
    /// point: mode ownership means owning the surface, not getting a parallel one.
    fn options(&self) -> OptionOverrideSet {
        self.options.clone()
    }

    /// The same contract a native mode's declarations have: `form-mode`,
    /// `refreshable-view-mode` and `foldable-view-mode` arrive through the
    /// implies cascade, and the host runs the named commands, which a plugin
    /// registered through the grammar seam.
    fn form(&self) -> Option<FormSpec> {
        self.form.clone()
    }

    fn refresh_action(&self) -> Option<std::borrow::Cow<'static, str>> {
        self.refresh_action.clone().map(Into::into)
    }

    fn fold_toggle_action(&self) -> Option<std::borrow::Cow<'static, str>> {
        self.fold_toggle_action.clone().map(Into::into)
    }

    fn implies(&self) -> &[ModeId] {
        &self.implies
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// Drop each command a mode declares (its form's submit and discard, its
/// refresh and fold toggle) that `commands` does not know, warning with the
/// mode and the field. Resolved as a keymap binding's command is, and skipped
/// the same way: an unknown name costs the mode that one declaration, never
/// its registration.
///
/// A form whose submit is unknown is dropped whole, since a form that cannot
/// submit would refuse every `:w`; one whose discard cleanup is unknown keeps
/// the form and closes without cleanup.
pub(crate) fn check_declared_commands(commands: &CommandRegistry, decl: &mut PluginModeDecl) {
    let known = |field: &str, name: &str| {
        let found = commands.id_by_name(name).is_some();
        if !found {
            tracing::warn!(
                mode = %decl.id,
                field,
                command = name,
                "register-mode: declared command is not registered; the declaration is dropped"
            );
        }
        found
    };
    if let Some(form) = &decl.form
        && !known("form.submit", &form.submit)
    {
        decl.form = None;
    }
    if let Some(form) = &mut decl.form
        && let Some(discard) = &form.discard
        && !known("form.discard", discard)
    {
        form.discard = None;
    }
    if let Some(action) = &decl.refresh_action
        && !known("refresh-action", action)
    {
        decl.refresh_action = None;
    }
    if let Some(action) = &decl.fold_toggle_action
        && !known("fold-toggle-action", action)
    {
        decl.fold_toggle_action = None;
    }
}

/// Drop each minor `decl` implies that will not be there to activate,
/// warning with the mode and the id. Kept: a minor `registry` already holds
/// (the native ones, and earlier plugins'), or one `batch` — this plugin's own
/// minor declarations — names, since a major is often declared before the
/// minor it implies.
///
/// Checked here rather than left to the registry, which refuses to activate a
/// mode whose implied minor is missing: for a native mode that is a wiring bug
/// worth failing on, but a plugin's implication can name a mode the user has
/// not installed, and that must cost the one implication, never the mode.
pub(crate) fn check_declared_implies(
    registry: &ModeRegistry,
    batch: &[&str],
    decl: &mut PluginModeDecl,
) {
    let mode = decl.id.clone();
    decl.implies.retain(|dep| {
        let native = registry
            .get(ModeId::new(dep))
            .map(|entry| entry.kind() == ModeKind::Minor);
        let keep = *dep != mode
            && (native == Some(true) || (native.is_none() && batch.contains(&dep.as_str())));
        if !keep {
            tracing::warn!(
                %mode,
                implies = %dep,
                "register-mode: implied mode is not a registered minor; the implication is dropped"
            );
        }
        keep
    });
}

/// MO.1: resolve a mode's declared overrides against the native option registry.
///
/// Each entry is put through **`parse_for_buffer_local`, the same parse + validate
/// `:setlocal name=value` uses** — deliberately, so a mode and a user cannot
/// disagree about what a value means, and so an option's own validator is the one
/// that judges it. It resolves and coerces without writing, returning exactly the
/// `(TypeId, erased value)` an `OptionOverride` is made of.
///
/// **Skip-and-warn per entry, never per set.** One unresolvable name must not
/// cost a mode its other options — the rule `bind_mode_keymap` already follows
/// for an unknown command, and the transient seam for a bad row. The warning
/// names the mode AND the option, because the failure it describes is otherwise
/// a buffer that quietly behaves wrong, which is the exact class of
/// silent-nothing this codebase keeps paying for.
///
/// `None` for `config` means the host was built without a config registry (the
/// minimal test harnesses). Declared overrides are then skipped as a set, with
/// one warning naming the mode — an absent handle is a logged skip, the
/// documented behaviour for every other seam handle.
fn resolve_mode_options(
    config: Option<&ConfigRegistry>,
    mode_id: &str,
    declared: &[PluginModeOverride],
) -> OptionOverrideSet {
    if declared.is_empty() {
        return OptionOverrideSet::default();
    }
    let Some(config) = config else {
        tracing::warn!(
            mode = mode_id,
            count = declared.len(),
            "register-mode: option overrides skipped — no config registry wired"
        );
        return OptionOverrideSet::default();
    };

    let mut set = OptionOverrideSet::with_capacity(declared.len());
    for ov in declared {
        // Always the `name=value` spelling, so this is `parse_set`'s Assign arm
        // rather than the bare-name / `no`-prefix vim shorthands. A mode
        // declares a value; it does not get the shorthand grammar, which would
        // make `{ name, value }` mean two different things.
        let spec = format!("{}={}", ov.name, ov.value);
        match config.parse_for_buffer_local(&spec) {
            Ok((key, value, canonical)) => {
                tracing::debug!(
                    mode = mode_id,
                    option = %canonical,
                    value = %ov.value,
                    "register-mode: option override resolved"
                );
                set.push(OptionOverride {
                    key,
                    value,
                    priority: ov.priority,
                });
            }
            Err(error) => tracing::warn!(
                mode = mode_id,
                option = %ov.name,
                value = %ov.value,
                %error,
                "register-mode: option override skipped; the mode's other options still apply"
            ),
        }
    }
    set
}

/// The `register-mode` host-service body (PH7.11a; majors OM.2). Builds a
/// [`PluginMode`] from `decl` and registers it into the SAME `ModeRegistry`
/// builtins use, returning the registered [`ModeId`] on success. Returns `None`
/// (registering nothing) when `ModeRegistry::register` rejects it (missing
/// `-mode` suffix, id collision) — logged, never a panic (graceful
/// degradation).
///
/// A `target-language` on a MINOR is dropped with a warning rather than
/// carried: a buffer has exactly one major, so indexing a minor's claim would
/// install it as that major. The registry refuses the same thing independently;
/// saying it here means the plugin author reads a message naming their mode.
pub(crate) fn register_plugin_mode(
    registry: &mut ModeRegistry,
    config: Option<&ConfigRegistry>,
    decl: &PluginModeDecl,
) -> Option<ModeId> {
    let kind = match decl.kind {
        PluginModeKind::Major => ModeKind::Major,
        PluginModeKind::Minor => ModeKind::Minor,
    };
    let target_language = match (decl.kind, decl.target_language.as_deref()) {
        (PluginModeKind::Major, lang) => lang.map(str::to_owned),
        (PluginModeKind::Minor, Some(lang)) => {
            tracing::warn!(
                mode = %decl.id,
                %lang,
                "register-mode: target-language ignored on a minor mode; only a \
                 major can own a language (a minor rides one via activation-policy)"
            );
            None
        }
        (PluginModeKind::Minor, None) => None,
    };
    let mode = PluginMode {
        id: ModeId::new(&decl.id),
        kind,
        policy: decl.policy.clone(),
        caps: decl.caps,
        target_language,
        options: resolve_mode_options(config, &decl.id, &decl.options),
        form: decl.form.clone(),
        refresh_action: decl.refresh_action.clone(),
        fold_toggle_action: decl.fold_toggle_action.clone(),
        implies: decl.implies.iter().map(|id| ModeId::new(id)).collect(),
    };
    // CI.3: a plugin mode registers **available but not enabled** — the user
    // enables it (`enable-mode` / init.rs), the plugin author does not seize
    // auto-activation (config-and-init.md §6).
    match registry.register_available(mode) {
        Ok(id) => Some(id),
        Err(error) => {
            tracing::warn!(mode = %decl.id, %error, "register-mode rejected by the registry");
            None
        }
    }
}

/// Bind a plugin mode's declared keymap into its OWN layer (PH7.11b),
/// returning the number of bindings that landed. Each binding resolves its
/// command name against `commands` and installs a capability-gated write with
/// [`KeymapCapability::OwnedLayer`] — so the mode can write ONLY its own layer
/// (the write-gate). An unparseable chord, an unknown command, or a capability
/// denial skips that one binding with a `warn!` (graceful degradation), never a
/// panic. Provenance is `SourceLocation::plugin(plugin_id)` — host-issued, so the
/// binding traces to the plugin (§6).
///
/// OM.2: which layer follows the mode's KIND — `MajorMode(id)` for a major,
/// `MinorMode(id)` for a minor. Both are gated tries keyed by mode id, merged
/// in active-modes order at lookup, so a minor overlays its major and neither
/// touches the built-in vim grammar.
pub(crate) fn bind_mode_keymap(
    keymap: &KeymapHandle,
    commands: &CommandRegistry,
    plugin_id: u32,
    mode_id: &ModeId,
    kind: ModeKind,
    bindings: &[PluginKeymapBinding],
) -> usize {
    let capability = KeymapCapability::OwnedLayer { mode_id: *mode_id };
    let layer = match kind {
        ModeKind::Major => KeymapLayer::MajorMode(*mode_id),
        ModeKind::Minor => KeymapLayer::MinorMode(*mode_id),
    };
    let mut bound = 0;
    for binding in bindings {
        let Some(command_id) = commands.id_by_name(&binding.command) else {
            tracing::warn!(
                mode = %mode_id.as_str(),
                command = %binding.command,
                "mode keymap binding skipped: command not registered"
            );
            continue;
        };
        // RF.4d: an operator bound in Visual or Select acts on the selection,
        // the one thing an operator can mean there — as the host binds Visual
        // `x` / `s` to delete / change. Bound bare it would sit waiting for a
        // range it never gets, so a plugin could not give its operator a
        // Visual-only key (vim-exchange's `X`).
        let over_selection = matches!(binding.mode, BindingMode::Visual | BindingMode::Select)
            && commands
                .lookup(command_id)
                .is_some_and(|spec| matches!(spec.kind, lattice_grammar::CommandKind::Operator));
        let invocation = if over_selection {
            CommandInvocation::of(command_id).with_range(lattice_grammar::Range::Selection)
        } else {
            CommandInvocation::of(command_id)
        };
        match keymap.try_bind_chord_string(
            capability,
            layer,
            binding.mode,
            &binding.chord,
            invocation,
            SourceLocation::plugin(plugin_id),
        ) {
            Ok(()) => bound += 1,
            Err(error) => {
                tracing::warn!(
                    mode = %mode_id.as_str(),
                    chord = %binding.chord,
                    %error,
                    "mode keymap binding skipped"
                );
            }
        }
    }
    bound
}

/// The registries a mode plugin's declarations land in.
pub struct ModeTargets<'a> {
    /// Where each declared mode registers.
    pub modes: &'a mut ModeRegistry,
    /// Resolves the command names a mode's keymap binds.
    pub commands: &'a CommandRegistry,
    /// Where each mode's keymap is bound, in the mode's own layer.
    pub keymap: &'a KeymapHandle,
    /// MO.1: resolves declared option overrides; `None` skips them with a
    /// warning naming the mode.
    pub config: Option<&'a ConfigRegistry>,
}

impl PluginHost {
    /// Instantiate a `modes-plugin` component under its capability grant, run its
    /// `register-modes` export to declare modes, register each into `registry`,
    /// and return the successfully-registered [`ModeId`]s. Grant / data-dir /
    /// WASI are identical to
    /// [`instantiate_plugin`](PluginHost::instantiate_plugin) (shared
    /// `build_plugin_wasi` + `new_store`).
    ///
    /// Registration is drained AFTER `register-modes` returns because
    /// `ModeRegistry::register` needs `&mut ModeRegistry` — unlike config's live
    /// `Arc<ConfigRegistry>` handle. A declaration the registry rejects is logged +
    /// skipped (not in the returned ids); the teardown seam (PH7.12) will
    /// remove a plugin's modes.
    pub async fn spawn_mode_plugin(
        &self,
        component: &Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        budget: PluginBudget,
        targets: ModeTargets<'_>,
    ) -> Result<(PluginId, Vec<ModeId>), PluginHostError> {
        let ModeTargets {
            modes: registry,
            commands,
            keymap,
            config,
        } = targets;
        let (wasi, outcome, _data_dir) = self.build_plugin_wasi(manifest, tier);
        for denied in &outcome.denied {
            tracing::warn!(
                plugin = %manifest.id,
                capability = ?denied,
                "mode plugin loaded with a withheld capability (reduced function)"
            );
        }
        let mut store = self.new_store(wasi, outcome.grant, budget, Some(&manifest.id))?;
        let bindings =
            bindings::ModesPlugin::instantiate_async(&mut store, component, &self.linker)
                .await
                .map_err(|e| PluginHostError::Instantiate(e.into()))?;
        let plugin_id = self.alloc_id();
        // PO.5: route this plugin's `logging` calls into the tracer (Layer 2) —
        // before register-modes, so the guest may narrate from there.
        store.data_mut().log_ctx = self.log_ctx_for(plugin_id);

        arm_store(&mut store, budget)?;
        bindings
            .call_register_modes(&mut store)
            .await
            .map_err(|source| PluginHostError::Trap {
                func: "register-modes",
                kind: classify_trap(&source),
                source: source.into(),
            })?;

        // Register each mode, then bind its keymap into its OWN layer
        // (PH7.11b, capability-gated) — `MajorMode` or `MinorMode` per the
        // declared kind (OM.2). A mode the registry rejects contributes no
        // keymap (its layer never exists).
        let recorded = store.data_mut().mode_contributions.take();
        let batch_minors: Vec<String> = recorded
            .iter()
            .filter(|d| d.kind == PluginModeKind::Minor)
            .map(|d| d.id.clone())
            .collect();
        let batch_minors: Vec<&str> = batch_minors.iter().map(String::as_str).collect();
        let mut ids = Vec::with_capacity(recorded.len());
        for mut decl in recorded {
            check_declared_commands(commands, &mut decl);
            check_declared_implies(registry, &batch_minors, &mut decl);
            if let Some(id) = register_plugin_mode(registry, config, &decl) {
                // OB.3c: provenance for `buffer-text`'s gate — recorded only
                // once the registry has accepted the mode, and only for a
                // mode that runs where something chose it: a major's buffers
                // (`majors`) or ones it was turned on in (`manual`). A
                // `global` or `universal` mode is on in every buffer, so
                // counting it would let a plugin read every buffer with no
                // capability at all, which is the reach the gate exists to
                // withhold (review, 2026-11-23).
                let scoped = matches!(
                    decl.policy,
                    ActivationPolicy::Majors(_) | ActivationPolicy::Manual
                );
                if scoped && let Ok(mut owners) = self.mode_owners().lock() {
                    owners.insert(id.as_str().to_string(), manifest.id.clone());
                }
                let kind = match decl.kind {
                    PluginModeKind::Major => ModeKind::Major,
                    PluginModeKind::Minor => ModeKind::Minor,
                };
                bind_mode_keymap(keymap, commands, plugin_id.0, &id, kind, &decl.keymap);
                ids.push(id);
            }
        }
        // Surface the host-issued `plugin_id` alongside the accepted modes: the
        // loader records it for provenance (`:list-plugins`) + teardown-by-id
        // (PL8.C), consistent with the other seam spawns (picker / config /
        // events). The modes themselves are declarative data now living in the
        // registry, so the guest `store` / `bindings` drop here — no handle to
        // keep alive.
        Ok((plugin_id, ids))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    fn minor(id: &str) -> PluginModeDecl {
        PluginModeDecl {
            id: id.to_string(),
            kind: PluginModeKind::Minor,
            policy: ActivationPolicy::Manual,
            caps: CapabilitySet::empty(),
            keymap: Vec::new(),
            target_language: None,
            options: Vec::new(),
            form: None,
            refresh_action: None,
            fold_toggle_action: None,
            implies: Vec::new(),
        }
    }

    /// OM.2: a major claiming a language — the org shape.
    fn major_for(id: &str, lang: &str) -> PluginModeDecl {
        PluginModeDecl {
            id: id.to_string(),
            kind: PluginModeKind::Major,
            policy: ActivationPolicy::Manual,
            caps: CapabilitySet::empty(),
            keymap: Vec::new(),
            target_language: Some(lang.to_string()),
            options: Vec::new(),
            form: None,
            refresh_action: None,
            fold_toggle_action: None,
            implies: Vec::new(),
        }
    }

    /// An unknown discard cleanup costs the form only its cleanup; an
    /// unknown submit costs the whole form; each action field goes alone.
    #[test]
    fn unknown_declared_commands_are_dropped_one_declaration_at_a_time() {
        let mut commands = CommandRegistry::new();
        let _ = lattice_grammar::ex_commands::populate(&mut commands);
        let known = "ex:write";
        assert!(commands.id_by_name(known).is_some());

        let mut decl = minor("form-mode-test");
        decl.form = Some(FormSpec::compose(known).with_discard("no-such-cleanup"));
        decl.refresh_action = Some(known.to_string());
        decl.fold_toggle_action = Some("no-such-fold".to_string());
        check_declared_commands(&commands, &mut decl);
        let form = decl.form.as_ref().expect("a known submit keeps the form");
        assert!(form.discard.is_none(), "the unknown cleanup is dropped");
        assert_eq!(decl.refresh_action.as_deref(), Some(known));
        assert!(decl.fold_toggle_action.is_none());

        let mut decl = minor("form-mode-test");
        decl.form = Some(FormSpec::compose("no-such-submit").with_discard(known));
        check_declared_commands(&commands, &mut decl);
        assert!(decl.form.is_none(), "a form that cannot submit is dropped");
    }

    /// An implication survives only when its minor will be there: one the
    /// registry holds, or one this plugin declares in the same batch.
    #[test]
    fn implied_modes_are_kept_only_when_they_are_minors_that_will_exist() {
        let mut registry = ModeRegistry::new();
        register_plugin_mode(&mut registry, None, &minor("native-table-mode")).unwrap();
        register_plugin_mode(&mut registry, None, &major_for("other-major-mode", "x")).unwrap();
        let mut decl = major_for("my-org-mode", "org");
        decl.implies = vec![
            "native-table-mode".into(),
            "my-org-table-mode".into(),
            "missing-mode".into(),
            "other-major-mode".into(),
            "my-org-mode".into(),
        ];
        check_declared_implies(&registry, &["my-org-table-mode"], &mut decl);
        assert_eq!(decl.implies, ["native-table-mode", "my-org-table-mode"]);
    }

    /// A major that implies a minor from its own batch activates both.
    #[tokio::test]
    async fn a_plugin_major_switches_on_the_minor_it_implies() {
        let mut registry = ModeRegistry::new();
        let mut major = major_for("my-org-mode", "org");
        major.implies = vec!["my-org-table-mode".into()];
        check_declared_implies(&registry, &["my-org-table-mode"], &mut major);
        let major_id = register_plugin_mode(&mut registry, None, &major).unwrap();
        let minor_id =
            register_plugin_mode(&mut registry, None, &minor("my-org-table-mode")).unwrap();
        assert_eq!(registry.get(major_id).unwrap().implies(), [minor_id]);

        let mut active = lattice_mode::ActiveModes::new();
        registry
            .activate_major(
                &mut active,
                &lattice_mode::GuardStoreHandle::new(),
                &std::sync::Arc::new(ConfigRegistry::new()),
                &std::sync::Arc::new(lattice_runtime::EventBus::new()),
                &std::sync::Arc::new(lattice_mode::ServiceRegistry::new()),
                lattice_protocol::ids::BufferId::new(1),
                major_id,
                CapabilitySet::empty(),
            )
            .unwrap();
        assert!(active.has_minor(minor_id));
        assert_eq!(active.implied_by(minor_id), Some(major_id));
    }

    /// What the plugin declared is what the registered mode answers.
    #[test]
    fn a_registered_plugin_mode_answers_its_declarations() {
        let mut registry = ModeRegistry::new();
        let mut decl = minor("declares-all-mode");
        decl.form = Some(FormSpec::view("ex:write"));
        decl.refresh_action = Some("ex:edit".to_string());
        decl.fold_toggle_action = Some(lattice_mode::FOLD_TOGGLE_DEFAULT_ACTION.to_string());
        let id = register_plugin_mode(&mut registry, None, &decl).unwrap();
        let mode = registry.get(id).unwrap();
        assert_eq!(
            mode.form().map(|f| f.submit.to_string()).as_deref(),
            Some("ex:write")
        );
        assert_eq!(mode.refresh_action().as_deref(), Some("ex:edit"));
        assert_eq!(
            mode.fold_toggle_action().as_deref(),
            Some(lattice_mode::FOLD_TOGGLE_DEFAULT_ACTION)
        );
    }

    #[test]
    fn registers_a_minor_mode_into_the_registry() {
        let mut registry = ModeRegistry::default();
        let id = register_plugin_mode(&mut registry, None, &minor("git-blame-mode"))
            .expect("a well-formed minor mode registers");
        assert_eq!(id.as_str(), "git-blame-mode");
        assert!(registry.is_registered(ModeId::new("git-blame-mode")));
    }

    #[test]
    fn a_bare_id_without_the_mode_suffix_is_rejected() {
        let mut registry = ModeRegistry::default();
        assert!(
            register_plugin_mode(&mut registry, None, &minor("git-blame")).is_none(),
            "the registry enforces the `-mode` suffix"
        );
        assert!(!registry.is_registered(ModeId::new("git-blame")));
    }

    /// OM.2 — the inverse of what this test used to assert. A plugin
    /// contributing a language must be able to contribute its major, because
    /// the host's `major_mode_id_for_lang` table has no arm for a language it
    /// has never heard of.
    #[test]
    fn a_major_registers_and_claims_its_language() {
        let mut registry = ModeRegistry::default();
        let id = register_plugin_mode(&mut registry, None, &major_for("org-mode", "org"))
            .expect("a well-formed major registers");
        assert_eq!(id.as_str(), "org-mode");
        assert_eq!(
            registry.get(id).expect("registered").kind(),
            ModeKind::Major,
            "it registers AS a major, not silently downgraded to a minor"
        );
        assert_eq!(
            registry.find_major_for_lang("org"),
            Some(id),
            "and the language index resolves documents onto it"
        );
    }

    /// A plugin major may name a COMPILED-IN language, and the name survives
    /// to the registered mode.
    ///
    /// That is all the plugin side has to do for its pathless buffers to be
    /// highlighted: the host reads `target_language()` off the active major
    /// (`Editor::lang_for_major`) and resolves a built-in name to the built-in
    /// grammar. It is the declaration `shell-command-mode` makes natively for
    /// `*shell-command*`, and `compile_run.rs` in `lattice-host` proves the
    /// host half over this same registry lookup.
    #[test]
    fn a_major_may_name_a_built_in_language_for_its_buffers() {
        let mut registry = ModeRegistry::default();
        let id = register_plugin_mode(&mut registry, None, &major_for("my-output-mode", "bash"))
            .expect("a well-formed major registers");
        assert_eq!(
            registry.get(id).expect("registered").target_language(),
            Some("bash")
        );
    }

    /// A major need not claim a language — that is manual activation, and the
    /// index must stay empty rather than gaining a `None` key.
    #[test]
    fn a_major_without_a_language_registers_but_claims_nothing() {
        let mut registry = ModeRegistry::default();
        let mut decl = major_for("scratch-mode", "unused");
        decl.target_language = None;
        let id = register_plugin_mode(&mut registry, None, &decl).expect("registers");
        assert_eq!(
            registry.get(id).expect("registered").kind(),
            ModeKind::Major
        );
        assert_eq!(registry.find_major_for_lang("unused"), None);
    }

    /// A minor's language claim is dropped, not honoured — indexing it would
    /// install the minor as every org buffer's major.
    #[test]
    fn a_minor_claiming_a_language_registers_without_the_claim() {
        let mut registry = ModeRegistry::default();
        let mut decl = minor("org-todo-mode");
        decl.target_language = Some("org".to_string());
        let id =
            register_plugin_mode(&mut registry, None, &decl).expect("the mode still registers");
        assert_eq!(
            registry.get(id).expect("registered").kind(),
            ModeKind::Minor
        );
        assert_eq!(
            registry.find_major_for_lang("org"),
            None,
            "the claim was dropped, so org documents do not resolve onto a minor"
        );
    }

    /// The write-gate follows the kind: a major's bindings land in its own
    /// `MajorMode` layer under the same `OwnedLayer` capability a minor uses.
    #[test]
    fn a_majors_keymap_lands_in_its_own_major_layer() {
        let keymap = KeymapHandle::new();
        let mut commands = CommandRegistry::new();
        let _ = lattice_grammar::ex_commands::populate(&mut commands);
        let mode_id = ModeId::new("org-mode");
        let bindings = vec![PluginKeymapBinding {
            mode: BindingMode::Normal,
            chord: "<C-s>".to_string(),
            command: "ex:write".to_string(),
        }];

        let bound = bind_mode_keymap(&keymap, &commands, 3, &mode_id, ModeKind::Major, &bindings);
        assert_eq!(bound, 1, "the binding landed");

        let chord = lattice_protocol::parse_chord_sequence("<C-s>").unwrap();
        assert!(
            matches!(
                keymap.lookup_with_context(BindingMode::Normal, &chord, &[mode_id]),
                lattice_keymap::LookupResult::Bound { .. }
            ),
            "resolves when the major is active"
        );
        assert!(
            matches!(
                keymap.lookup_with_context(BindingMode::Normal, &chord, &[]),
                lattice_keymap::LookupResult::Unbound
            ),
            "a major's layer is gated too — it is not always-on (K.1.c)"
        );
    }

    #[test]
    fn a_duplicate_id_is_rejected_keeping_the_original() {
        let mut registry = ModeRegistry::default();
        assert!(register_plugin_mode(&mut registry, None, &minor("dup-mode")).is_some());
        assert!(
            register_plugin_mode(&mut registry, None, &minor("dup-mode")).is_none(),
            "a second registration under the same id is refused"
        );
    }

    #[test]
    fn capabilities_and_policy_are_carried_onto_the_registered_mode() {
        let mut registry = ModeRegistry::default();
        let decl = PluginModeDecl {
            id: "lsp-lens-mode".to_string(),
            kind: PluginModeKind::Minor,
            policy: ActivationPolicy::Universal,
            caps: CapabilitySet::LSP | CapabilitySet::DIAGNOSTICS,
            keymap: Vec::new(),
            target_language: None,
            options: Vec::new(),
            form: None,
            refresh_action: None,
            fold_toggle_action: None,
            implies: Vec::new(),
        };
        let id = register_plugin_mode(&mut registry, None, &decl).unwrap();
        let mode = registry.get(id).expect("registered");
        assert!(matches!(
            mode.activation_policy(),
            ActivationPolicy::Universal
        ));
        assert_eq!(
            mode.required_capabilities(),
            CapabilitySet::LSP | CapabilitySet::DIAGNOSTICS
        );
    }

    /// A registry carrying the real native options, which is what a mode's
    /// declared override has to resolve against.
    fn config() -> ConfigRegistry {
        let r = ConfigRegistry::new();
        r.init_from_linkme();
        r
    }

    fn override_of(name: &str, value: &str) -> PluginModeOverride {
        PluginModeOverride {
            name: name.to_string(),
            value: value.to_string(),
            priority: OverridePriority::Normal,
        }
    }

    /// MO.1, the hole this closes: a plugin mode can finally say what its
    /// buffers need. Org's `foldmethod = syntax` is the consumer — before this
    /// it worked only because the user happened to `:set` it globally, which
    /// made org's folding correct by coincidence on one machine.
    #[test]
    fn a_declared_option_override_reaches_the_registered_mode() {
        use lattice_config::FoldMethodOption;
        use lattice_core::FoldMethod;

        let cfg = config();
        let mut registry = ModeRegistry::default();
        let mut decl = major_for("org-mode", "org");
        decl.options = vec![override_of("foldmethod", "syntax")];

        let id = register_plugin_mode(&mut registry, Some(&cfg), &decl).expect("registers");
        let mode = registry.get(id).expect("registered");

        let set = mode.options();
        assert_eq!(set.len(), 1, "the override crossed");
        let ov = set.iter().next().expect("one override");
        assert_eq!(
            ov.key,
            std::any::TypeId::of::<FoldMethodOption>(),
            "resolved to the NATIVE option's identity, not a name the mode kept"
        );
        assert_eq!(
            ov.downcast_value::<FoldMethod>(),
            Some(&FoldMethod::Syntax),
            "and the string was coerced by the option's own parser"
        );
        assert_eq!(ov.priority, OverridePriority::Normal);
    }

    /// Declaring an override must not touch the user's global setting. It is a
    /// resolution *layer*, not a write — the distinction users ask about, and
    /// the one that would make a mode able to silently reconfigure the editor.
    #[test]
    fn an_override_does_not_write_the_global_option() {
        use lattice_config::FoldMethodOption;
        use lattice_core::FoldMethod;

        let cfg = config();
        let before = *cfg.get_typed::<FoldMethodOption>().expect("registered");
        assert_eq!(before, FoldMethod::Manual, "sanity: the shipped default");

        let mut registry = ModeRegistry::default();
        let mut decl = major_for("org-mode", "org");
        decl.options = vec![override_of("foldmethod", "syntax")];
        register_plugin_mode(&mut registry, Some(&cfg), &decl).expect("registers");

        assert_eq!(
            *cfg.get_typed::<FoldMethodOption>().expect("registered"),
            FoldMethod::Manual,
            "the global value is untouched — the override is a layer"
        );
    }

    /// One bad entry must not cost a mode its other options. The same rule
    /// `bind_mode_keymap` follows for an unknown command, and the reason is the
    /// same: a mode half-configured because of one typo behaves wrong in a way
    /// nothing announces.
    #[test]
    fn an_unresolvable_override_is_skipped_and_the_rest_apply() {
        use lattice_config::Number;

        let cfg = config();
        let mut registry = ModeRegistry::default();
        let mut decl = minor("test-opts-mode");
        decl.options = vec![
            override_of("no-such-option-anywhere", "true"),
            override_of("number", "false"),
        ];

        let id = register_plugin_mode(&mut registry, Some(&cfg), &decl).expect("registers");
        let set = registry.get(id).expect("registered").options();

        assert_eq!(set.len(), 1, "the bad entry is dropped, not the set");
        assert_eq!(
            set.iter().next().expect("one").key,
            std::any::TypeId::of::<Number>(),
            "and it is the GOOD one that survived"
        );
    }

    /// A value the option's own validator rejects is skipped the same way — the
    /// judgement is the option's, so a mode cannot smuggle a value past the
    /// check `:set` would have applied.
    #[test]
    fn a_value_the_option_rejects_is_skipped() {
        let cfg = config();
        let mut registry = ModeRegistry::default();
        let mut decl = minor("test-badvalue-mode");
        decl.options = vec![override_of("foldmethod", "definitely-not-a-fold-method")];

        let id = register_plugin_mode(&mut registry, Some(&cfg), &decl).expect("registers");
        assert!(
            registry.get(id).expect("registered").options().is_empty(),
            "an invalid value contributes nothing"
        );
    }

    /// RF.4e′ closed the hole this test used to assert. An option the plugin
    /// itself registered through the config seam has no native type identity,
    /// and `OptionOverride` was keyed by `TypeId`, so the override was skipped
    /// with a warning. `plugin-mode-options.md` §3c was the fix, waiting for a
    /// consumer; `refactor.declaration` was it. The key is now the option's
    /// canonical name, so the override crosses like a native one.
    #[test]
    fn a_plugin_declared_option_can_be_overridden() {
        let cfg = config();
        assert!(
            crate::config_host::register_plugin_option(
                &cfg,
                "testplug.inline-images",
                crate::config_host::PluginOptionKind::Boolean,
                "false",
                "a plugin-registered option",
            ),
            "sanity: the option registers"
        );
        assert!(
            cfg.lookup("testplug.inline-images").is_some(),
            "sanity: and is findable by name"
        );

        let mut registry = ModeRegistry::default();
        let mut decl = minor("test-ownopt-mode");
        decl.options = vec![override_of("testplug.inline-images", "true")];

        let id = register_plugin_mode(&mut registry, Some(&cfg), &decl).expect("registers");
        let set = registry.get(id).expect("registered").options();
        assert_eq!(set.len(), 1, "the override crossed, not skipped");
        let ov = set.iter().next().expect("one override");
        assert_eq!(
            ov.key,
            lattice_config::OptionKey::Plugin("testplug.inline-images".into()),
            "keyed by the option's canonical name"
        );
        assert_eq!(
            ov.downcast_value::<bool>(),
            Some(&true),
            "and coerced by the option's own parser"
        );
    }

    /// Priority crosses rather than being flattened to Normal. A mode that
    /// genuinely must out-rank a peer has to be able to say so, and silently
    /// demoting it would make the conflict policy lie.
    #[test]
    fn priority_crosses_the_seam() {
        let cfg = config();
        let mut registry = ModeRegistry::default();
        let mut decl = minor("test-priority-mode");
        decl.options = vec![PluginModeOverride {
            name: "number".to_string(),
            value: "false".to_string(),
            priority: OverridePriority::High,
        }];

        let id = register_plugin_mode(&mut registry, Some(&cfg), &decl).expect("registers");
        let set = registry.get(id).expect("registered").options();
        assert_eq!(
            set.iter().next().expect("one").priority,
            OverridePriority::High
        );
    }

    /// No config registry wired — the minimal harnesses. The mode still
    /// registers; only its options are skipped. Refusing the mode outright would
    /// turn a missing handle into a missing feature.
    #[test]
    fn without_a_config_registry_the_mode_still_registers() {
        let mut registry = ModeRegistry::default();
        let mut decl = minor("test-noconfig-mode");
        decl.options = vec![override_of("number", "false")];

        let id = register_plugin_mode(&mut registry, None, &decl).expect("registers anyway");
        assert!(registry.get(id).expect("registered").options().is_empty());
    }

    #[test]
    fn keymap_binding_lands_in_the_owned_layer_and_resolves() {
        use lattice_keymap::LookupResult;

        // A command the binding targets by name.
        let mut commands = CommandRegistry::new();
        let _ = lattice_grammar::ex_commands::populate(&mut commands);
        let target = "ex:write";
        assert!(
            commands.id_by_name(target).is_some(),
            "sanity: target exists"
        );

        let keymap = KeymapHandle::new();
        let mode_id = ModeId::new("git-blame-mode");
        let bindings = vec![PluginKeymapBinding {
            mode: BindingMode::Normal,
            chord: "<C-s>".to_string(),
            command: target.to_string(),
        }];
        let bound = bind_mode_keymap(&keymap, &commands, 7, &mode_id, ModeKind::Minor, &bindings);
        assert_eq!(bound, 1, "the well-formed binding landed");

        // Build the lookup chord the same way the binding parsed it.
        let chord = lattice_protocol::parse_chord_sequence("<C-s>").expect("chord parses");

        // The binding resolves ONLY when the mode is active (gated layer).
        assert!(
            matches!(
                keymap.lookup_with_context(BindingMode::Normal, &chord, &[mode_id]),
                LookupResult::Bound { .. }
            ),
            "the chord resolves in the mode's owned layer when active"
        );
        assert!(
            matches!(
                keymap.lookup_with_context(BindingMode::Normal, &chord, &[]),
                LookupResult::Unbound
            ),
            "with the mode inactive the gated binding does not fire"
        );
    }

    #[test]
    fn keymap_binding_to_an_unknown_command_is_skipped() {
        let commands = CommandRegistry::new();
        let keymap = KeymapHandle::new();
        let bindings = vec![PluginKeymapBinding {
            mode: BindingMode::Normal,
            chord: "gx".to_string(),
            command: "ex:does-not-exist".to_string(),
        }];
        let bound = bind_mode_keymap(
            &keymap,
            &commands,
            1,
            &ModeId::new("x-mode"),
            ModeKind::Minor,
            &bindings,
        );
        assert_eq!(
            bound, 0,
            "an unknown command binds nothing (logged + skipped)"
        );
    }
}
