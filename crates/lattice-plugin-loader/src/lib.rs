//! `lattice-plugin-loader` — the editor-side plugin loader (Phase 8).
//!
//! Phase 7 shipped the plugin *runtime* ([`lattice_plugin_host`]): the wasmtime
//! engine, the WIT API package, the capability/fuel/crash model, and every
//! extension seam, each exercised end-to-end by guest fixtures. That crate is
//! deliberately **substrate-neutral** — it owns "engine + seams" and knows
//! nothing about the editor: no XDG discovery, no ex-commands, no native
//! registries. A headless test harness or a future non-editor host can drive it
//! unchanged.
//!
//! This crate is the **subsystem that composes the runtime with the editor's
//! native registries**. It discovers plugins on disk ([`discovery`]), loads
//! them (`compile → spawn each declared seam → drain the contribution into its
//! native registry`), owns the loaded-plugin state past boot as a service, and
//! (PL8.C) will expose the user-facing load/unload/reload surface.
//!
//! # Where this sits (the loader-home decision)
//!
//! Three homes were weighed (slice plan, "where the loader lives"): inline in
//! `lattice-host`, folded into `lattice-plugin-host`, or a dedicated crate. This
//! is the dedicated crate — the genuinely-better long-term fit (heuristic #1):
//! the runtime crate stays "engine + seams"; inlining in the host would grow
//! `Editor::` methods + a host dispatch arm (the half-migration the
//! mode-ownership acid test forbids). The loader reaches the native registries
//! through the same [`SubsystemBoot`](lattice_mode::SubsystemBoot) seam every
//! other subsystem installs through, so wiring it into the editor is one line
//! ([`install`]) and zero host internals.
//!
//! # Status (PL8.B — picker / config / events / grammar / modes / completion)
//!
//! On-disk discovery + six seam→registry drains are live: a plugin dropped in
//! `<data>/lattice/plugins/` loads at boot and its contribution is reachable.
//! - **picker** RCU-registers its source into the
//!   [`PickerRegistryHandle`](lattice_picker::PickerRegistryHandle);
//! - **config** registers its typed options into the live
//!   [`ConfigRegistry`](lattice_config::ConfigRegistry);
//! - **events** subscribes its handlers on the [`EventBus`];
//! - **grammar** registers its motions / operators / text-objects / ex-commands
//!   into the runtime-mutable
//!   [`CommandRegistryHandle`](lattice_grammar::CommandRegistryHandle) (B3a/B3b)
//!   — the sync-trampoline seam, so the dispatcher fires it on keystroke off a
//!   wait-free `.load()` snapshot with no actor task;
//! - **modes** registers its minor modes into the runtime-mutable
//!   [`ModeRegistryHandle`](lattice_mode::ModeRegistryHandle) (B2), each mode's
//!   keymap binding landing in its own gated `MinorMode` layer on the
//!   [`KeymapHandle`] — declarative data, so the guest `Store` drops after
//!   registration (no task, nothing to keep alive);
//! - **completion** wraps its `WasmCompletionSource` as a native async
//!   `CompletionSourceContribution` carried by a loader-owned universal
//!   [`PluginCompletionMode`], so the aggregator reads it through
//!   `Mode::completion_sources()` like any LSP / snippet source (option A —
//!   completion is mode-attached; the async `generate` runs on a spawned actor,
//!   off the keystroke path).
//!
//! Each records provenance for `:list-plugins` via the [`PluginMetaSink`] seam.
//! That closes the PL8.B seam drains. **PL8.C** adds the user-facing lifecycle:
//! the loader self-registers `:plugin-load` / `:plugin-unload` / `:plugin-reload`
//! into the runtime-mutable command registry ([`register_ex_commands`](PluginLoader::register_ex_commands),
//! option A — zero host code), and [`unload`](PluginLoader::unload) reverses every
//! registry contribution via [`PluginTeardown`]. Decoration caching is the
//! separate hot-path slice PL8.E; `init.rs`-as-WASM is PL8.D.
//!
//! Design: `docs/dev/architecture/plugin-host.md`,
//! `docs/dev/architecture/boot-composition.md`. Slice plan:
//! `docs/dev/operations/slice-plans/plugin-loader.md`.

pub mod build;
pub mod declare;
pub mod discovery;
pub mod events;
mod ex_commands;
pub mod install;
// AT.5c: a plugin's `llm-tools` client adapted to lattice-ai's `ToolPlugin`.
mod llm_tools;
pub mod pipeline;
pub mod resolve;
pub mod source_record;
pub mod watch;

pub use build::{
    BuildOutcome, CargoComponentBuilder, ComponentBuilder, Stamp, Toolchain, ToolchainProblem,
    USER_WORLD_FILE, WASM_TARGET, artifact_path, build_plugin, refresh_wit_package, source_stamp,
    sync_wit_package,
};
pub use declare::DeclaredBy;
pub use discovery::{
    DiscoveredPlugin, default_core_plugins_dir, default_init_dir, default_plugins_dir,
    default_source_cache_dir, discover, discover_one,
};
pub use events::{LanguagesRegistered, PluginStatusChanged};
pub use install::{
    InstallEnv, autoload_enabled, disable_autoload, enable_autoload, flush_plugin_stores, install,
    run_required_in,
};
pub use pipeline::{Install, RequiredSpec, install_all, install_required, to_required_spec};
pub use resolve::{
    Fetcher, GitRunner, HttpFetcher, PluginSource, Resolved, SystemGit, git_cache_dir, resolve,
};

/// Each declared plugin's source and the file that declared it, by name.
type DeclaredSources = std::collections::HashMap<String, (SourceRecord, DeclaredBy)>;
pub use source_record::SourceRecord;

use std::sync::{Arc, Mutex};

use lattice_completion::{CompletionSourceContribution, CompletionSourceKind, SourceId};
use lattice_config::ConfigRegistry;
use lattice_grammar::CommandRegistryHandle;
use lattice_keymap::KeymapHandle;
use lattice_mode::{
    ActivationPolicy, AsyncContextSource, AsyncGutterDecorationSource, CapabilitySet,
    ContextSourceRegistryHandle, GutterDecorationSourceRegistryHandle, LifecycleFuture, Mode,
    ModeContext, ModeId, ModeKind, ModeRegistryHandle, PluginMetaSinkHandle,
};
use lattice_picker::{PickerRegistryHandle, PickerSourceGenerator};
use lattice_plugin_host::{
    Capability, LoadedPlugin, ManifestError, PluginBudget, PluginHost, PluginHostError, PluginId,
    PluginManifest, PluginSeam, PluginTeardown, TeardownRegistries, TeardownReport, TrustTier,
    WasmCompletionSource, WasmContextSource, WasmDecorationSource, WasmPickerSource,
};
use lattice_protocol::{Event, EventKind};
use lattice_runtime::{EventBus, EventFilter, SubscriptionTarget};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

mod status;
pub use status::{BuildState, FailedLoad, PluginHealth, PluginStatus};

/// An error and every cause behind it, as `outer: inner: innermost`.
///
/// **`err.to_string()` is the wrong thing to report and this exists to replace
/// it.** Every error type here is a `thiserror` enum whose variants carry a
/// `#[source]`, and `Display` prints only the outermost line. So a plugin that
/// failed to instantiate reported exactly `failed to instantiate the plugin
/// component` — the *category*, never the reason — while the wasmtime error
/// saying which import was missing or which type did not match sat one link
/// down, discarded.
///
/// That is a bad outcome anywhere and a specially bad one here, because the
/// message is the whole product: `record_failure` exists (its comment says so)
/// because a missing diagnostic once cost a debugging session, and it was
/// itself throwing away the half that identifies the fault. The generic line
/// then sends every reader to the same wrong fix, since the view's footer
/// suggests `--wit-sync` whether or not the ABI has anything to do with it.
///
/// Bounded at eight links: a chain longer than that is a wrapper bug, and an
/// unbounded walk over a cyclic `source()` would hang the loader rather than
/// report anything.
pub fn error_chain(err: &dyn std::error::Error) -> String {
    let mut out = err.to_string();
    let mut source = err.source();
    let mut depth = 0;
    while let Some(cause) = source {
        if depth == 8 {
            out.push_str(": …");
            break;
        }
        out.push_str(": ");
        out.push_str(&cause.to_string());
        source = cause.source();
        depth += 1;
    }
    out
}

/// The service handle other layers reach the loader through — the ex-command
/// surface (PL8.C), the plugin-manager view (PL8.H). Per the `ServiceRegistry`
/// Arc/TypeId rule, register **and** look up with this exact alias
/// (`Arc<PluginLoader>`), never a bare `PluginLoader`.
pub type PluginLoaderHandle = Arc<PluginLoader>;

/// A live loaded plugin: its host-issued [`PluginId`], its manifest id (the
/// user-facing name, and the key for `:plugin-unload <name>`), the source dir to
/// re-load from on `:plugin-reload`, the actor-lifecycle handles, and the
/// [`PluginTeardown`] bundle that reverses its registry contributions on unload.
struct LoadedRecord {
    id: PluginId,
    name: String,
    /// The directory this plugin was loaded from — re-loaded on
    /// `:plugin-reload`. `None` for plugins loaded from bytes in tests (reload
    /// is then a no-op with a logged reason).
    source_dir: Option<std::path::PathBuf>,
    /// Lifecycle-only plugins (base `plugin` world — `init.rs`, no-op) keep
    /// their instance alive here; dropping it drops the `Store`. Seam plugins
    /// are driven by their actor task instead, so this is `None` for them.
    lifecycle: Option<LoadedPlugin>,
    /// The detached actor tasks driving this plugin's seams (picker / events /
    /// completion). Aborted on unload — the actor-lifecycle half. Kept so the
    /// tasks are not cancelled by a dropped `JoinHandle` (tokio detaches on
    /// drop). [`PluginTeardown`] reverses the *registry* half; these are the
    /// running actors it does not cover.
    tasks: Vec<JoinHandle<()>>,
    /// The registry-contribution reversal bundle — each drain fills its surface's
    /// tokens (grammar / picker / modes / config options / event subscriptions);
    /// `PluginTeardown::unload` consumes it against the live registries on
    /// `:plugin-unload` / reload.
    teardown: PluginTeardown,
    /// PL8.H.1: the trust tier this plugin loaded under — reported in the
    /// manager view's status, and the gate that decides `denied` below.
    tier: TrustTier,
    /// PL8.H.1: capabilities the plugin requested AND received under `tier`
    /// (`requested` minus `denied`). Computed once at load from the manifest.
    granted: Vec<Capability>,
    /// PL8.H.1: requested-but-withheld capabilities (tier-gated). Never fatal —
    /// the plugin loaded degraded; the manager view surfaces this.
    denied: Vec<Capability>,
    /// PL8.H.1: live health — `Healthy` at load, flipped to `Quarantined` by the
    /// `Event::PluginCrashed` subscription ([`PluginLoader::subscribe_health`]).
    health: PluginHealth,
    /// PM.8a: where the plugin came from (its `.source` marker at load time).
    source: crate::source_record::SourceRecord,
    /// PMF.4: the manifest it loaded from, so a change to an option one of its
    /// grants follows can be re-resolved without re-reading the plugin — and,
    /// for PM.3 / OB.3b, so a changed `<id>.enabled` or `mode_gates` option maps
    /// back to the default modes to (de)activate.
    manifest: lattice_plugin_host::PluginManifest,
    /// PMF.3/PMF.4: how its option-bound grants resolved at load — compared
    /// against a fresh resolution when such an option changes, and shown in
    /// `:plugins` (PMF.6).
    option_bound: Vec<lattice_plugin_host::capability::OptionBoundGrant>,
    /// OB.2: the same for its option-bound process grants.
    spawn_bound: Vec<lattice_plugin_host::capability::SpawnBoundGrant>,
}

/// The release a loaded plugin is, as the `:plugins` view shows it.
///
/// The manifest's own `version` wins: it is carried inside the artifact, so
/// it is right for a local build and for a plugin in any language. A
/// manifest without one falls back to what the install itself knows: the tag
/// a release install fetched (`v0.7.0` shown as `0.7.0`, so both sources
/// read alike), or the editor's version for a plugin bundled with it.
fn installed_version(
    manifest: &lattice_plugin_host::PluginManifest,
    source: &crate::source_record::SourceRecord,
) -> Option<String> {
    use crate::source_record::SourceRecord;
    if let Some(version) = &manifest.version {
        return Some(version.clone());
    }
    match source {
        SourceRecord::Release { version, .. } => {
            Some(version.strip_prefix('v').unwrap_or(version).to_string())
        }
        SourceRecord::Bundled => Some(env!("CARGO_PKG_VERSION").to_string()),
        _ => None,
    }
}

/// PM.8b: what a build for one plugin is doing right now.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BuildActivity {
    Running,
    /// Carries the build's diagnostics, so the view can show *why* — see
    /// [`PluginStatus::build_error`].
    Failed(String),
}

/// PM.8a: is this plugin's artifact current with its source?
///
/// Recomputed from disk per snapshot rather than cached at load, because the
/// interesting transition happens *while the editor runs* — a user edits a
/// local plugin's source and wants the view to say `stale` without a restart.
/// It is two small file reads per row, on the `:plugins` refresh path, not a
/// per-frame cost.
/// The removable directories under `root`, given the names to keep.
///
/// Split from [`PluginLoader::removable_plugin_dirs`] so the rules can be
/// tested against a real directory tree without a loaded editor behind them —
/// `default_plugins_dir()` is the user's actual config root, which a test must
/// never read and certainly never delete from.
///
/// Name-ordered, like every other list the manager view reads.
fn removable_under(
    root: &std::path::Path,
    keep: &std::collections::HashSet<String>,
) -> Vec<(String, std::path::PathBuf)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<(String, std::path::PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if keep.contains(&name) {
                return None;
            }
            // Clause 4: no provenance, no removal. Re-installing needs a
            // source to re-install FROM; without one the bytes are the only
            // copy there is.
            if !e.path().join(".source").is_file() {
                tracing::debug!(
                    plugin = %name,
                    "clean: skipping a directory with no `.source` marker"
                );
                return None;
            }
            Some((name, e.path()))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Remove the `names` that still appear in `removable`.
///
/// The re-check is the point, not a formality: a confirmation the user left
/// sitting while a plugin loaded must not delete the plugin that just
/// arrived. A name that has stopped being removable is `Skipped`, never
/// deleted and never reported as a failure.
///
/// Split from [`PluginLoader::clean`] so that rule is testable without the
/// real config root behind it.
fn clean_listed(removable: &[(String, std::path::PathBuf)], names: &[String]) -> BulkReport {
    let by_name: std::collections::HashMap<&str, &std::path::PathBuf> =
        removable.iter().map(|(n, p)| (n.as_str(), p)).collect();
    let mut report = BulkReport::default();
    for name in names {
        let leg = match by_name.get(name.as_str()) {
            None => BulkLeg::Skipped("no longer removable".to_string()),
            Some(path) => match std::fs::remove_dir_all(path) {
                Ok(()) => {
                    tracing::info!(plugin = %name, path = %path.display(), "plugin directory removed");
                    BulkLeg::Done
                }
                Err(e) => BulkLeg::Failed(format!("remove {}: {e}", path.display())),
            },
        };
        report.legs.push((name.clone(), leg));
    }
    report
}

/// Which bulk verb [`PluginLoader::spawn_bulk`] should run.
///
/// A tag rather than three `spawn_*` methods: the scaffolding around each —
/// find the runtime, spawn, log the summary and every failure — is identical,
/// and the only difference is which `async fn` gets awaited in the middle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkOp {
    /// [`PluginLoader::rebuild_all`].
    Rebuild,
    /// [`PluginLoader::reload_all`].
    Reload,
    /// [`PluginLoader::update_all`].
    Update,
}

impl BulkOp {
    /// The past-tense word its summary counts with.
    fn past(self) -> &'static str {
        match self {
            BulkOp::Rebuild => "rebuilt",
            BulkOp::Reload => "reloaded",
            BulkOp::Update => "updated",
        }
    }
}

/// What a bulk run did to one plugin.
///
/// `Skipped` is not `Failed`, and keeping them apart is the whole reason this
/// is an enum rather than a `Result`. "Pinned, so there was nothing to update"
/// and "the build broke" both leave the plugin exactly as it was, but only one
/// of them is something the user needs to go and look at. A run that reports
/// `4 updated, 2 pinned` reads as success; the same run reporting `4 updated,
/// 2 failed` sends someone hunting for a problem that does not exist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BulkLeg {
    /// The operation ran and succeeded.
    Done,
    /// The operation did not apply to this plugin, for the reason given.
    Skipped(String),
    /// The operation applied, ran, and failed.
    Failed(String),
}

/// The outcome of a bulk operation, one leg per plugin.
///
/// Ordered as the plugins were visited, which is name order — the same order
/// `:plugins` lists them in, so a report can be read against the view.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BulkReport {
    pub legs: Vec<(String, BulkLeg)>,
    /// CG.10: set when the run was refused because a bulk plugin operation
    /// was already running — then there are no legs, and [`Self::summary`]
    /// says why.
    pub refused: Option<String>,
}

impl BulkReport {
    fn count(&self, f: impl Fn(&BulkLeg) -> bool) -> usize {
        self.legs.iter().filter(|(_, leg)| f(leg)).count()
    }

    /// How many legs succeeded.
    pub fn done(&self) -> usize {
        self.count(|l| matches!(l, BulkLeg::Done))
    }

    /// How many legs did not apply.
    pub fn skipped(&self) -> usize {
        self.count(|l| matches!(l, BulkLeg::Skipped(_)))
    }

    /// How many legs ran and failed.
    pub fn failed(&self) -> usize {
        self.count(|l| matches!(l, BulkLeg::Failed(_)))
    }

    /// Every plugin that failed, with its reason — what the caller logs.
    pub fn failures(&self) -> Vec<(&str, &str)> {
        self.legs
            .iter()
            .filter_map(|(name, leg)| match leg {
                BulkLeg::Failed(why) => Some((name.as_str(), why.as_str())),
                _ => None,
            })
            .collect()
    }

    /// A one-line summary for the echo.
    ///
    /// Names only the non-zero parts, so the common all-succeeded run says
    /// `3 updated` rather than `3 updated, 0 skipped, 0 failed` — a count of
    /// zero is noise that makes the counts that matter harder to find.
    pub fn summary(&self, verb_past: &str) -> String {
        if let Some(refused) = &self.refused {
            return refused.clone();
        }
        if self.legs.is_empty() {
            return "no plugins loaded".to_string();
        }
        let mut parts = vec![format!("{} {verb_past}", self.done())];
        if self.skipped() > 0 {
            parts.push(format!("{} skipped", self.skipped()));
        }
        if self.failed() > 0 {
            parts.push(format!("{} failed", self.failed()));
        }
        parts.join(", ")
    }
}

/// Why `update` can do nothing for `source` — `None` when it can.
///
/// Only the pinned-git arm refuses. `Local` is always current (the directory
/// IS the source), `Prebuilt` re-downloads on every resolve, and unpinned git
/// is the case the verb exists for. A pin, though, is already the answer to
/// "which commit": updating past it would discard the choice the user wrote
/// in `init.rs`, and updating to it is what boot already did.
///
/// Split out from [`PluginLoader::update`] so the table is testable without a
/// loaded plugin behind it — the refusal is a property of the source alone.
/// CG.10: what a refused rebuild / update says — and how a bulk leg tells
/// "already building" (a skip) from a build that failed.
pub const ALREADY_BUILDING: &str = "is already being rebuilt or updated";

fn update_refusal(name: &str, source: Option<&resolve::PluginSource>) -> Option<String> {
    match source {
        Some(resolve::PluginSource::Git { rev: Some(rev), .. }) => {
            Some(format!("`{name}` is pinned to {rev}; nothing to update"))
        }
        // A release named by its tag in `init.rs`: the tag is the answer, as
        // a git pin is. Change the `version` there to move it.
        Some(resolve::PluginSource::Release {
            version: Some(tag), ..
        }) => Some(format!(
            "`{name}` is pinned to release {tag}; change its `version` in init.rs to update it"
        )),
        _ => None,
    }
}

/// What to call the plugin in `dir` before it can be loaded: its manifest id,
/// else the directory's name. The same rule [`FailedLoad::name`] documents.
fn plugin_name(dir: &std::path::Path) -> String {
    discovery::manifest_id(dir).unwrap_or_else(|| {
        dir.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
}

/// The subdirectories of `dir` that are in-place plugin projects, name-sorted
/// so builds run (and their log lines read) in a predictable order.
fn in_place_projects(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| discovery::is_in_place_project(path))
        .collect();
    found.sort();
    found
}

/// Build state for a plugin built in place (see
/// [`discovery::is_in_place_project`]): its directory is its own source.
fn in_place_build_state(record: &LoadedRecord) -> BuildState {
    let Some(dir) = record
        .source_dir
        .as_ref()
        .filter(|dir| discovery::is_in_place_project(dir))
    else {
        return BuildState::NotBuilt;
    };
    let stamped = std::fs::read_to_string(dir.join(".build-stamp"))
        .ok()
        .as_deref()
        .and_then(crate::build::Stamp::parse);
    match stamped {
        // A hand-built component in a cargo project: nothing to compare.
        None => BuildState::NotBuilt,
        Some(stamped) if stamped == crate::build::Stamp::current(dir) => BuildState::Cached,
        Some(_) => BuildState::Stale,
    }
}

fn build_state_of(record: &LoadedRecord, activity: Option<&BuildActivity>) -> BuildState {
    // PM.8b: an in-flight or just-failed build is the more current answer —
    // the artifact on disk describes the *previous* build, and reporting
    // `cached` while a rebuild is running would tell the user their `b` did
    // nothing.
    match activity {
        Some(BuildActivity::Running) => return BuildState::Building,
        Some(BuildActivity::Failed(_)) => return BuildState::Failed,
        None => {}
    }
    let Some(source) = record.source.as_plugin_source() else {
        // No recorded source — but a plugin (or `init`) whose cargo project
        // sits beside its manifest is built in place, and its stamp answers
        // the same question the same way.
        return in_place_build_state(record);
    };
    if matches!(
        source,
        crate::resolve::PluginSource::Prebuilt { .. }
            | crate::resolve::PluginSource::Release { .. }
    ) {
        // A prebuilt or a release is downloaded, never built, so it has no
        // staleness.
        return BuildState::NotBuilt;
    }
    let Some(dir) = record.source_dir.as_ref() else {
        return BuildState::NotBuilt;
    };
    // The stamp records what the artifact was built from and the plugin API
    // generation it was built against; the source and this editor's API
    // generation are what they stand at now.
    let stamp_path = dir.join(".build-stamp");
    let Ok(text) = std::fs::read_to_string(&stamp_path) else {
        // No stamp: the artifact was placed by hand or by a lattice predating
        // PM.5. Nothing to compare against, so nothing to claim.
        return BuildState::NotBuilt;
    };
    let Some(stamped) = crate::build::Stamp::parse(&text) else {
        // A stamp from an older lattice. It cannot say which API generation
        // the artifact was built against, so it cannot support a `cached`
        // claim.
        return BuildState::NotBuilt;
    };
    let build_dir = match &source {
        crate::resolve::PluginSource::Local(p) => p.clone(),
        // A git plugin builds out of its source-cache checkout.
        _ => crate::default_source_cache_dir().join(&record.name),
    };
    if !build_dir.is_dir() {
        return BuildState::NotBuilt;
    }
    if stamped == crate::build::Stamp::current(&build_dir) {
        BuildState::Cached
    } else {
        // Either the source moved or the API generation did. Both are
        // answered the same way — rebuild from source — so `:plugins` does
        // not need to distinguish them, and the build log says which it was.
        BuildState::Stale
    }
}

/// PMF.14: when the plugins `init.rs` `require`s are reconciled — see
/// [`PluginLoader::apply_required`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequirePhase {
    /// At startup, before the user-root scan: install only; the scan loads.
    Boot,
    /// After startup: load what is new, reload what was rebuilt.
    AfterBoot,
}

/// The editor-side runtime environment the loader drives seams against —
/// captured once from the boot context in [`install`], or built directly by a
/// headless harness / test. Every handle is `Option` because a given consumer
/// wires only the seams it exercises; a seam drain with an absent handle is a
/// logged skip, never a panic. Grows one field per seam without churning the
/// [`PluginLoader::with_services`] signature.
#[derive(Default, Clone)]
pub struct LoaderServices {
    /// Where declared plugins install, and what installs them. Absent: the
    /// editor's own ([`InstallEnv::system`]).
    pub install: Option<InstallEnv>,
    /// CG.10: keys `:plugin-update` / `:plugin-rebuild` per plugin and the
    /// bulk runs (`cancellation.md` §9), so a second trigger while one runs
    /// is refused rather than starting a second build of the same plugin.
    /// Absent (a harness): builds run unkeyed, as before.
    pub foreground_cancel: Option<lattice_mode::ForegroundCancelHandle>,
    /// The shared multi-thread runtime handle (seam actors + discovery run here,
    /// never the current-thread editor actor).
    pub runtime: Option<Handle>,
    /// The typed event bus — seam-actor crash quarantine binds to it, and event
    /// plugins subscribe through it.
    pub bus: Option<Arc<EventBus>>,
    /// The runtime-mutable picker registry (RCU-register loaded picker sources).
    pub picker_registry: Option<PickerRegistryHandle>,
    /// The config registry (already interior-mutable) plugin options register into.
    pub config_registry: Option<Arc<ConfigRegistry>>,
    /// The runtime-mutable command registry (B3a/B3b) a grammar plugin's
    /// motions / operators / text-objects / ex-commands register into. The
    /// dispatch path (`DocumentActor`, host-side ex-command / completion reads)
    /// snapshots it wait-free with `.load()`, so a plugin registered at runtime
    /// is live for a buffer on its next keystroke.
    pub command_registry: Option<CommandRegistryHandle>,
    /// The runtime-mutable mode registry (B2) a mode plugin's minor modes
    /// register into. RCU'd like the command registry — an owned snapshot is
    /// cloned, `spawn_mode_plugin` drains into it, and it is published, so
    /// keymap-resolution / mode-activation reads stay wait-free.
    pub mode_registry: Option<ModeRegistryHandle>,
    /// The interior-mutable keymap handle a mode plugin's per-mode `MinorMode`
    /// keymap bindings land in (a shared clone — its writes are internally
    /// mutex+ArcSwap-routed, so `spawn_mode_plugin` mutates it through a `&`).
    pub keymap: Option<KeymapHandle>,
    /// The provenance sink — records `PluginId → name/doc` for `:list-plugins`.
    pub meta_sink: Option<PluginMetaSinkHandle>,
    /// PL8.E: the runtime-mutable decoration-producer registry (RCU-register a
    /// loaded decoration plugin's `WasmDecorationSource`). The host's per-tick
    /// `maybe_refresh_wasm_decorations` reads the same handle wait-free.
    pub decoration_registry: Option<GutterDecorationSourceRegistryHandle>,
    /// IM.6b: where a loaded `media` plugin's producer is registered.
    pub media_registry: Option<lattice_mode::MediaSourceRegistryHandle>,
    /// OM.A1: where a plugin's agenda-row producer lands. Absent leaves the
    /// seam `NotWired` — the load fails loudly rather than reporting success
    /// and contributing nothing to every `:agenda` forever.
    pub agenda_registry: Option<lattice_mode::ScannedExcerptSourceRegistryHandle>,
    /// CM.2: binds a plugin operator's declared chord into the universal
    /// operator-pending layer. The host owns it because the composition needs
    /// host-resolved builtins; the plugin owns the spec and `apply`. Absent
    /// leaves the seam `NotWired` for any plugin that declares a chord — an
    /// operator that registered correctly and has no keys is indistinguishable
    /// from one that never loaded.
    pub operator_chords: Option<lattice_mode::OperatorChordWirerHandle>,
    /// MV.1: the provider-view registry a plugin's declared multibuffer views
    /// register openers into — the SAME one the agenda and magit's project-diff
    /// use, so a plugin view opens through `open-provider-view` and refreshes
    /// through `gr` exactly as a native one does. Absent leaves the seam
    /// `NotWired`, failing the load loudly rather than reporting success and
    /// contributing a view that can never be opened.
    pub provider_view_registry: Option<lattice_mode::ProviderViewRegistryHandle>,
    /// The multibuffer registry the view's excerpts land in once `build`
    /// answers. Separate from the provider registry because they are different
    /// services: one resolves a NAME to an opener, the other a view's BufferId
    /// to its excerpt handle.
    pub multibuffer_registry: Option<lattice_multibuffer::registry::MultibufferRegistryHandle>,
    /// TC.2: the runtime-mutable context-producer registry (RCU-register a
    /// loaded context plugin's `WasmContextSource`). The host's reparse-driven
    /// refresh reads the same handle wait-free.
    pub context_registry: Option<ContextSourceRegistryHandle>,
    /// TC.4: the theme registry a `theme` plugin's elements register into — the
    /// SAME one builtins use, so a plugin element is themeable and
    /// `:customize`-able like any other.
    pub theme_registry: Option<lattice_theme::ThemeRegistryHandle>,
    /// SG.3a: the sign registry a `signs` plugin's definitions land in — the
    /// SAME one native producers use, so a plugin's sign is styled through the
    /// ordinary theme registry and contends for the mark cell by the same
    /// priority rule, with no host kind-branch.
    pub sign_registry: Option<lattice_mode::SignRegistryHandle>,
    /// OC.3 / ML.6: the modeline element registry a plugin's `ui.register-segment`
    /// declares into — the SAME one built-ins and native modes use, so a plugin
    /// segment lays out, orders and hides exactly like `lsp` or `claude-code`
    /// with no renderer branch anywhere.
    pub modeline: Option<lattice_mode::ModelineServiceHandle>,
    /// CM.6b: the compilation parser-factory registry an `error-parser`
    /// plugin's factory RCU-registers into. The compilation service reads
    /// the same handle once per run to mint each pipe reader's parser.
    pub parser_factories: Option<lattice_compilation::CompilationParserFactoriesHandle>,
    /// CR.3: the help-topic registry a `help` plugin's pages RCU-register
    /// into — the SAME one the builtin docs live in, so a plugin page opens,
    /// completes and cross-links like any other.
    pub help_topics: Option<lattice_help::topics::HelpTopicRegistryHandle>,
    /// CR.4: the dashboard section registry a `dashboard` plugin's sections
    /// RCU-register into. Shadowing rather than overwriting (CR.2), so a
    /// plugin replacing a builtin section is reversed by unload.
    pub dashboard_sections: Option<lattice_dashboard::DashboardRegistryHandle>,
    /// TR.2b: the transient-menu registry a `transient-source` plugin's menu
    /// registers into — the SAME one magit's menus live in, so a plugin menu
    /// opens through `Effect::OpenTransient` like any other. Owned by
    /// `editor_boot` since TR.1, which is what stops a plugin menu depending
    /// on whether magit happened to load.
    pub transient_registry: Option<lattice_picker::TransientSourceRegistryHandle>,
    /// AT.5c: lattice-ai's plugin tool registry, where an `llm-tools` plugin's
    /// tools are offered to the assistant beside lattice's own and each MCP
    /// server's. Registered by `lattice_ai::install`, which runs before the
    /// loader's.
    pub plugin_tools: Option<lattice_ai::llm::tools::plugin::PluginToolsHandle>,
    /// PO.2: the boundary tracer the loader attaches to each async seam actor
    /// (`actor.with_tracer(...)` before spawning `run()`), so the actor emits a
    /// `PluginTraceRecord` per guest call. `None` degrades to no tracing.
    pub tracer: Option<lattice_plugin_host::PluginTracerHandle>,
}

/// Which drain-required services the loader captured at [`install`] time —
/// reported by [`PluginLoader::wired_seams`]. Every flag must be `true` after a
/// real editor boot; a `false` is a boot-ordering regression (the loader was
/// installed before that service registered) that silently degrades the
/// dependent seam's drain to a `NotWired` skip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WiredSeams {
    pub runtime: bool,
    pub bus: bool,
    pub picker_registry: bool,
    pub config_registry: bool,
    pub command_registry: bool,
    pub mode_registry: bool,
    pub keymap: bool,
    pub meta_sink: bool,
    pub decoration_registry: bool,
    pub context_registry: bool,
    pub theme_registry: bool,
    /// SG.3a: the sign registry.
    pub sign_registry: bool,
    /// OC.3 / ML.6: the modeline element registry.
    pub modeline: bool,
    /// CM.6b: the compilation parser-factory registry.
    pub parser_factories: bool,
    /// CR.3: the help-topic registry.
    pub help_topics: bool,
    /// CR.4: the dashboard section registry.
    pub dashboard_sections: bool,
    /// IM.6b: the inline-media producer registry.
    ///
    /// Added at OM.A1 alongside `agenda_registry`. It was missing — media
    /// drained through a service this struct never reported on, so a boot
    /// ordering regression there would have degraded `drain_media` to a
    /// `NotWired` skip with nothing asserting otherwise. Adding the sibling
    /// and leaving this one silent would be aligned-by-silence.
    pub media_registry: bool,
    /// OM.A1: the agenda-row producer registry.
    pub agenda_registry: bool,
    /// TR.2b: the transient-menu registry.
    pub transient_registry: bool,
    /// AT.5c: lattice-ai's plugin tool registry.
    pub plugin_tools: bool,
    /// MV.1: the multibuffer registry — where a plugin's declared views land.
    pub multibuffer_registry: bool,
    /// OA.23 / HB.2b: whether the HOST carries an excerpt-source resolver.
    ///
    /// Not a service capture like its neighbours: `install` builds the resolver
    /// over the multibuffer registry and hands it to the host, so the thing to
    /// assert is what the host holds. Reported because the failure is invisible
    /// otherwise — an unwired seam answers `none`, which is also its answer for
    /// "this line is not composed", so a guest standing on an agenda row cannot
    /// tell a boot-ordering regression from an ordinary miss.
    pub excerpt_source: bool,
    /// OA.27: whether the HOST carries a view-args resolver.
    ///
    /// Reported for `excerpt_source`'s reason, and the invisibility is worse
    /// here: an unwired seam answers an EMPTY LIST, which a guest parses as a
    /// view showing nothing in particular — so every chord that walks a view
    /// silently restarts from the default span, day and filter set, with no
    /// error on any path. That is the bug the seam replaces; a boot-ordering
    /// regression would reinstate it unnoticed.
    pub view_args: bool,
    /// OA.30: whether the HOST carries the decoration-refresh counter.
    ///
    /// Reported for `view_args`' reason and it fails the same silent way: a
    /// guest producer whose state changed can say so, nobody is listening, and
    /// the gutter simply never updates.
    pub view_decoration_epoch: bool,
    /// CD.6b: whether the HOST carries the buffer store `clamp-position` reads.
    ///
    /// Unwired, every buffer reads as closed, so a capture's write-back into
    /// its caller is skipped with a message blaming a buffer that is open.
    pub buffer_store: bool,
    /// LH.0.4: whether the HOST carries the editor's language-server
    /// registrar, which `register-server` forwards to.
    ///
    /// Unwired, every registration is refused — a server manager would install
    /// servers the editor then never starts. The LSP subsystem publishes the
    /// registrar from its own `install`, so this is a boot-ORDER pin: it goes
    /// `false` if the loader is ever installed ahead of it.
    pub language_servers: bool,
    /// LH.0.5: `output-*` refuses every call on a host with no output store,
    /// and a plugin's progress buffer then never gains a line.
    pub plugin_output: bool,
    /// OB.3: [`PluginHost::effect_sink_wired`].
    pub effect_sink: bool,
    /// OB.3c: [`PluginHost::active_modes_query_wired`]. Unwired, every
    /// `buffer-text` is `none`, and a babel result never finds its block.
    pub active_modes: bool,
}

impl WiredSeams {
    /// True when every drain-required service was captured — the boot pin's
    /// assertion. `runtime` + `bus` are always present (`install` clones them
    /// from the boot context directly, not via `service::<T>()`).
    pub fn all(&self) -> bool {
        self.runtime
            && self.bus
            && self.picker_registry
            && self.config_registry
            && self.command_registry
            && self.mode_registry
            && self.keymap
            && self.meta_sink
            && self.decoration_registry
            && self.context_registry
            && self.theme_registry
            && self.sign_registry
            && self.modeline
            && self.parser_factories
            && self.help_topics
            && self.dashboard_sections
            && self.transient_registry
            && self.plugin_tools
            && self.multibuffer_registry
            && self.excerpt_source
            && self.view_args
            && self.view_decoration_epoch
            && self.buffer_store
            && self.language_servers
            && self.plugin_output
            && self.effect_sink
            && self.active_modes
    }
}

/// The plugin loader subsystem: owns the runtime, the loaded-plugin set, and the
/// discovery + load orchestration. Stood up at boot by [`install`], which
/// captures the editor environment and registers the loader as a
/// [`PluginLoaderHandle`] service so the user surface reaches it generically.
pub struct PluginLoader {
    host: Arc<PluginHost>,
    env: LoaderServices,
    /// `std::sync::Mutex` (not `tokio`): taken only to push / read the loaded
    /// set *after* the async load work completes, never across an `.await`.
    loaded: Mutex<Vec<LoadedRecord>>,
    /// Loads, reloads and the scan's "already loaded?" check run one at a
    /// time. `tokio`, not `std`: held across the whole async load.
    ///
    /// Without it, "is `org` loaded?" could be answered from the middle of
    /// someone else's reload. Boot did exactly that: a `require`d plugin whose
    /// grant moved during its own load (PMF.4) was being reloaded — unloaded,
    /// not yet loaded again — when the user-root scan reached its directory,
    /// saw nothing loaded, and loaded a second copy. Two `org`s in `:plugins`,
    /// or one and a failure, depending on which won.
    load_ops: tokio::sync::Mutex<()>,
    /// PM.8b: builds running (or failed) **this session**, keyed by plugin
    /// name.
    ///
    /// The only piece of build state not derived from disk. It is
    /// deliberately not persisted: a build interrupted by a crash is not
    /// still running after a restart, and a failure the user has since fixed
    /// should not greet them on the next boot. On a fresh start the artifact
    /// either exists — with a stamp saying whether it is stale — or it does
    /// not, and that is the whole truth.
    building: Mutex<std::collections::HashMap<String, BuildActivity>>,
    /// PM.8b: how many builds are running, as a lock-free counter.
    ///
    /// Duplicated from `building` on purpose. The headerline's `version()` is
    /// polled by the cells worker on **every tick** and the trait's contract
    /// says it must not block; taking a mutex there — even an uncontended one
    /// — puts a lock on a per-tick path for a number that is almost always
    /// zero. The map stays the source of truth for *which* plugin is doing
    /// what; this is the cheap "is anything happening" the tick asks.
    building_count: std::sync::atomic::AtomicUsize,
    /// PM.7b: specs declared via `plugin-manager.require`, accumulated as
    /// config guests load and drained once by the boot task.
    ///
    /// It lives here rather than being returned from `load_discovered`
    /// because the seam is one of several a guest may provide — an init.rs
    /// that also contributes a keymap goes down the same path — and threading
    /// a second return value through every arm to serve one of them would put
    /// the cost on all of them.
    required: Mutex<Vec<(DeclaredBy, pipeline::RequiredSpec)>>,
    /// Where each `require`d plugin was declared to come from, by name — kept
    /// after `required` is drained.
    ///
    /// The `.source` marker is written beside an ARTIFACT, so a plugin whose
    /// first build failed has none: nothing was staged. Without this, the one
    /// plugin a user most needs to rebuild from `:plugins` — the one that has
    /// never built — would answer "no buildable source", its source having
    /// been named in `init.rs` a minute earlier.
    declared: Mutex<DeclaredSources>,
    /// The configuration file whose `[plugins]` table was declared from, so a
    /// reload re-reads the same file boot did.
    config_file: Mutex<Option<std::path::PathBuf>>,
    /// WT.4: plugins that tried to load and could not, for `:plugins`.
    ///
    /// In memory, not on disk. A load failure is a fact about *this* boot
    /// against *this* editor — persisting it would mean showing a user an error
    /// about a plugin they have since rebuilt, which is the same reasoning
    /// [`BuildState::Failed`] is in-memory for.
    failed: Mutex<Vec<FailedLoad>>,
    /// Plugins waiting for a plugin they `require` to load, with the tier
    /// each was being loaded at.
    ///
    /// A plugin's requirements are checked as it loads; one that is not met
    /// parks it here instead of failing it, and every successful load
    /// retries the set. That makes the outcome independent of the order
    /// plugins are declared or discovered in, on every path into the loader.
    /// A parked plugin is also recorded in `failed` with the reason, so
    /// `:plugins` shows what it is waiting for, and is cleared when it loads.
    parked: Mutex<Vec<(DiscoveredPlugin, TrustTier)>>,
}

/// Why a plugin failed to load. Every variant is graceful-degradation input for
/// the caller (discovery logs + skips; the editor never aborts boot on one bad
/// plugin) — the load path returns a value, never panics.
#[derive(Debug, thiserror::Error)]
pub enum PluginLoaderError {
    /// The manifest was malformed or declared an unrecognised capability/seam.
    #[error("plugin manifest invalid: {0}")]
    Manifest(#[from] ManifestError),
    /// The component failed to compile, instantiate, activate, or spawn a seam —
    /// a wasm trap, fuel/epoch exhaustion, or a capability failure.
    #[error("plugin runtime error: {0}")]
    Host(#[from] PluginHostError),
    /// A seam was declared but the loader was constructed without the editor
    /// environment needed to drive it (the minimal test constructor). Never
    /// happens on the real boot path.
    #[error("plugin loader not wired for seam `{0}` (no editor environment)")]
    NotWired(&'static str),
    /// The plugin declared no seam the loader can drain yet, so nothing loaded.
    #[error("plugin declares no loadable seam")]
    NothingLoaded,
    /// `:plugin-load <path>` pointed at a directory that is not a plugin (no
    /// `plugin.toml`, bad TOML, or missing/ambiguous component).
    #[error("cannot load plugin from path: {0}")]
    Discovery(String),
    /// `:plugin-unload` / `:plugin-reload <target>` named no currently-loaded
    /// plugin (by manifest id or numeric plugin id).
    #[error("no loaded plugin named `{0}`")]
    NotLoaded(String),
    /// `:plugin-reload` on a plugin the loader can't re-read from disk (loaded
    /// from bytes in a test, or its source dir is gone).
    #[error("plugin `{0}` has no on-disk source to reload from")]
    NotReloadable(String),
    /// The plugin `requires` a plugin that is not loaded, so it is parked and
    /// loads as soon as that plugin does. The message is the whole reason —
    /// which plugin is missing, or the cycle it is part of.
    #[error("{0}")]
    RequirementsUnmet(String),
}

/// The canonical id of the user-config plugin — the `:reload-config` /
/// auto-reload target, and the `id = "init"` a `<config>/lattice/init/plugin.toml`
/// declares.
pub(crate) const INIT_PLUGIN_ID: &str = "init";

/// Does `dir` hold a user config to load: a manifest, a cargo project, or a
/// component that carries its own manifest? An absent or empty directory is a
/// user configured by `lattice.toml` alone.
fn init_present(dir: &std::path::Path) -> bool {
    dir.join("plugin.toml").is_file()
        || dir.join("Cargo.toml").is_file()
        || crate::discover_one(dir).is_ok()
}

/// How the source → artifact build went during [`reload_config`] — a
/// `:reload-config` or a plugins-view rebuild of the `init` row. Carried in
/// [`ReloadConfigReport`] so the surface (the `*messages*` echo, the plugins
/// view row) can say precisely what happened, and on a failure show the
/// compiler diagnostics rather than a bare "it failed".
///
/// [`reload_config`]: PluginLoader::reload_config
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigBuildStatus {
    /// The cargo project was rebuilt from source; the fresh artifact was loaded.
    Rebuilt,
    /// The source was already current (stamp match); the cached artifact was
    /// reloaded — no toolchain ran.
    AlreadyCurrent,
    /// The init dir holds no cargo project — a hand-built `init.wasm` was
    /// reloaded as-is (nothing to compile).
    HandBuilt,
    /// There is no `init.rs`: only `lattice.toml`'s plugins were reconciled.
    NoInit,
    /// The build failed. A previous artifact (if any) is still loaded, so the
    /// editor keeps running the LAST good config — but the edit did NOT take.
    /// Carries the compiler diagnostics (the tail of cargo's stderr).
    BuildFailed(String),
}

/// The detailed outcome of a [`reload_config`](PluginLoader::reload_config) —
/// enough for the user to see what happened and, on a build failure, the
/// compiler error.
#[derive(Debug, Clone)]
pub struct ReloadConfigReport {
    /// The host id of the (re)loaded `init` plugin; `None` when there is no
    /// `init.rs`.
    pub id: Option<PluginId>,
    /// How the build went.
    pub build: ConfigBuildStatus,
}

impl ReloadConfigReport {
    /// Did the edited `init.rs` actually take effect? `false` when the build
    /// failed and the previous artifact is what is running.
    pub fn applied_new_config(&self) -> bool {
        !matches!(self.build, ConfigBuildStatus::BuildFailed(_))
    }

    /// A user-facing message for `*messages*` / an echo — a one-line verdict,
    /// plus the compiler diagnostics on a build failure.
    pub fn summary(&self) -> String {
        match &self.build {
            ConfigBuildStatus::Rebuilt => {
                "config reloaded: rebuilt init.rs and applied it".to_string()
            }
            ConfigBuildStatus::AlreadyCurrent => {
                "config reloaded: init.rs already up to date, re-applied".to_string()
            }
            ConfigBuildStatus::HandBuilt => {
                "config reloaded: re-applied the prebuilt init.wasm (no cargo project)".to_string()
            }
            ConfigBuildStatus::NoInit => {
                "config reloaded: no init.rs; installed what lattice.toml declares".to_string()
            }
            ConfigBuildStatus::BuildFailed(error) => format!(
                "config reload FAILED to rebuild init.rs — still running the previous \
                 config. Fix the error and reload again:\n{error}"
            ),
        }
    }
}

/// Match a loaded record against a `:plugin-unload` / `:plugin-reload` target —
/// its manifest id (the common case) or its numeric host-issued plugin id.
/// The chain of parked plugins leading from `from` back to `to` through
/// their `requires`, or `None` when there is none. `parked` is `(id,
/// requires)`. Depth-first with a visited set, so a cycle that does not pass
/// through `to` cannot loop it.
fn requirement_path(parked: &[(String, Vec<String>)], from: &str, to: &str) -> Option<Vec<String>> {
    fn walk(parked: &[(String, Vec<String>)], at: &str, to: &str, seen: &mut Vec<String>) -> bool {
        if seen.iter().any(|s| s == at) {
            return false;
        }
        seen.push(at.to_string());
        let Some((_, requires)) = parked.iter().find(|(id, _)| id == at) else {
            seen.pop();
            return false;
        };
        if requires.iter().any(|r| r == to) {
            return true;
        }
        for r in requires {
            if walk(parked, r, to, seen) {
                return true;
            }
        }
        seen.pop();
        false
    }
    let mut seen = Vec::new();
    walk(parked, from, to, &mut seen).then_some(seen)
}

fn record_matches(record: &LoadedRecord, target: &str) -> bool {
    record.name == target || target.parse::<u32>().ok() == Some(record.id.0)
}

/// Default priority bucket for a plugin completion source — below LSP (200) and
/// snippets (150), above bare buffer-word sources. A per-plugin priority
/// override (a manifest field / `completion.source.<id>.priority` option) is
/// future work; for now every plugin source shares this documented default.
const PLUGIN_COMPLETION_DEFAULT_PRIORITY: u32 = 100;

/// OA.14d: how long a load waits for its `pre-plugin-loaded` handlers.
///
/// Generous rather than tight, because what runs behind it is an `init.rs`
/// handler doing a handful of `set-option` calls — a whole second is already
/// three orders of magnitude of headroom, and the number exists only so a
/// handler that hangs cannot hang the boot with it. It is not a latency budget;
/// nothing user-visible is waiting on this (plugin loading is already off the
/// boot thread by design).
const PRE_PLUGIN_LOADED_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// The loader-owned minor mode that carries a plugin's completion source into
/// the native aggregator (option A — completion is mode-attached everywhere:
/// LSP rides the LSP mode, snippets ride the snippet mode). Registered
/// [`ActivationPolicy::Universal`] so the source contributes on every
/// completion-capable buffer; `recompute_active_completion_sources_for` walks
/// the mode registry and picks up [`completion_sources`](Mode::completion_sources)
/// like any native mode's. A manifest-declared scope (attach to a named
/// language / major mode instead of universal) is the natural extension.
#[derive(Debug)]
struct PluginCompletionMode {
    id: ModeId,
    source: CompletionSourceContribution,
}

impl Mode for PluginCompletionMode {
    type Guard = ();

    fn id(&self) -> ModeId {
        self.id
    }

    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }

    fn activation_policy(&self) -> ActivationPolicy {
        ActivationPolicy::Universal
    }

    fn required_capabilities(&self) -> CapabilitySet {
        CapabilitySet::empty()
    }

    fn completion_sources(&self) -> Vec<CompletionSourceContribution> {
        vec![self.source.clone()]
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

impl PluginLoader {
    /// Construct a loader over `host` with **no** editor environment — the
    /// minimal constructor for tests exercising only the lifecycle spine.
    /// [`install`] uses [`with_env`](Self::with_env) to wire the real seams.
    pub fn new(host: Arc<PluginHost>) -> Self {
        Self {
            host,
            env: LoaderServices::default(),
            loaded: Mutex::new(Vec::new()),
            load_ops: tokio::sync::Mutex::new(()),
            building: Mutex::new(std::collections::HashMap::new()),
            building_count: std::sync::atomic::AtomicUsize::new(0),
            required: Mutex::new(Vec::new()),
            declared: Mutex::new(std::collections::HashMap::new()),
            config_file: Mutex::new(None),
            failed: Mutex::new(Vec::new()),
            parked: Mutex::new(Vec::new()),
        }
    }

    /// Construct a loader wired with the editor environment ([`LoaderServices`])
    /// — the boot path ([`install`]) and headless harnesses / tests. The seams a
    /// plugin declares are driven against the wired handles; an absent handle
    /// makes that seam a logged skip.
    pub fn with_services(host: Arc<PluginHost>, services: LoaderServices) -> Self {
        // OA.14d: give the HOST the option registry, so every store it mints
        // can answer `get-option` — not only the seams whose spawn signature
        // happens to take one. Done here rather than in `install` because a
        // test harness builds its loader through this constructor too, and the
        // gap this closes (`theme` and `language` reading org's keyword set)
        // is exactly the kind that hides when production and tests wire
        // different things.
        if let Some(registry) = &services.config_registry {
            host.set_config_registry(Arc::clone(registry));
        }
        // OB.3a: and the command registry, for the command gate — the same
        // constructor for the same reason. Unwired, a plugin can name no
        // command at all.
        if let Some(commands) = &services.command_registry {
            host.set_command_registry(Arc::clone(commands));
        }
        // RF.2e: the same reasoning for buffer-local reads — every store, and
        // the test harnesses that build through this constructor too.
        if let Some(bus) = &services.bus {
            host.set_buffer_options(
                lattice_plugin_host::config_host::BufferOptionsView::subscribe(bus),
            );
        }
        Self {
            host,
            env: services,
            loaded: Mutex::new(Vec::new()),
            load_ops: tokio::sync::Mutex::new(()),
            building: Mutex::new(std::collections::HashMap::new()),
            building_count: std::sync::atomic::AtomicUsize::new(0),
            required: Mutex::new(Vec::new()),
            declared: Mutex::new(std::collections::HashMap::new()),
            config_file: Mutex::new(None),
            failed: Mutex::new(Vec::new()),
            parked: Mutex::new(Vec::new()),
        }
    }

    /// The number of currently-loaded plugins. The spine proof + the PL8.H
    /// manager view read it.
    pub fn loaded_count(&self) -> usize {
        self.loaded
            .lock()
            .expect("plugin-loader loaded-set mutex poisoned")
            .len()
    }

    /// Which drain-required services the loader captured from the boot context
    /// ([`install`]). A boot-ordering regression (installing the loader before a
    /// service it depends on registers) silently leaves a field `false`, turning
    /// that seam's drain into a `NotWired` skip — so the boot pin asserts every
    /// flag is set after `Editor::boot`. Test/introspection affordance.
    pub fn wired_seams(&self) -> WiredSeams {
        WiredSeams {
            runtime: self.env.runtime.is_some(),
            bus: self.env.bus.is_some(),
            picker_registry: self.env.picker_registry.is_some(),
            config_registry: self.env.config_registry.is_some(),
            command_registry: self.env.command_registry.is_some(),
            mode_registry: self.env.mode_registry.is_some(),
            keymap: self.env.keymap.is_some(),
            meta_sink: self.env.meta_sink.is_some(),
            decoration_registry: self.env.decoration_registry.is_some(),
            context_registry: self.env.context_registry.is_some(),
            theme_registry: self.env.theme_registry.is_some(),
            sign_registry: self.env.sign_registry.is_some(),
            modeline: self.env.modeline.is_some(),
            parser_factories: self.env.parser_factories.is_some(),
            help_topics: self.env.help_topics.is_some(),
            dashboard_sections: self.env.dashboard_sections.is_some(),
            media_registry: self.env.media_registry.is_some(),
            agenda_registry: self.env.agenda_registry.is_some(),
            transient_registry: self.env.transient_registry.is_some(),
            plugin_tools: self.env.plugin_tools.is_some(),
            multibuffer_registry: self.env.multibuffer_registry.is_some(),
            excerpt_source: self.host.excerpt_source_wired(),
            view_args: self.host.view_args_wired(),
            view_decoration_epoch: self.host.decoration_epoch_wired(),
            buffer_store: self.host.buffer_store_wired(),
            language_servers: self.host.language_server_registrar_wired(),
            plugin_output: self.host.plugin_output_wired(),
            effect_sink: self.host.effect_sink_wired(),
            active_modes: self.host.active_modes_query_wired(),
        }
    }

    /// Whether a plugin with manifest id `name` is currently loaded (the
    /// `:plugin-unload <name>` / `:plugin-reload <name>` resolution, PL8.C).
    pub fn is_loaded(&self, name: &str) -> bool {
        self.loaded
            .lock()
            .expect("plugin-loader loaded-set mutex poisoned")
            .iter()
            .any(|r| r.name == name)
    }

    /// Discover every plugin under `dir` and load each, logging + skipping any
    /// that fails (never aborting the others). Returns the count loaded. Runs on
    /// the caller (the multi-thread runtime), off the editor actor.
    pub async fn discover_and_load(&self, dir: &std::path::Path, tier: TrustTier) -> usize {
        self.discover_and_load_with(dir, tier, Arc::new(build::CargoComponentBuilder))
            .await
    }

    /// [`discover_and_load`](Self::discover_and_load) with the builder
    /// injected, so the build-then-report behaviour is testable on a machine
    /// that cannot compile a component.
    ///
    /// Before loading anything, every plugin in `dir` whose source lives in
    /// its own directory is brought up to date — the same in-place,
    /// stamp-checked build `init.rs` gets. Then anything that carries a
    /// manifest and still cannot be loaded is **recorded**, with its build
    /// error as the reason when it has one. Both halves used to be missing:
    /// the scan built nothing, and a plugin with no component was a `warn!`
    /// about a "malformed plugin dir" — so a plugin author's broken build was
    /// the one build failure `:plugins` had no way to show.
    pub async fn discover_and_load_with(
        &self,
        dir: &std::path::Path,
        tier: TrustTier,
        builder: Arc<dyn build::ComponentBuilder>,
    ) -> usize {
        let mut build_errors: std::collections::HashMap<std::path::PathBuf, String> =
            std::collections::HashMap::new();
        // User plugins only. The core set ships prebuilt and its scan must
        // stay a pure load whatever happens to be in that directory.
        let buildable = if tier == TrustTier::UserInstalled {
            in_place_projects(dir)
        } else {
            Vec::new()
        };
        for plugin_dir in buildable {
            // Loaded already (a `require` got there first): it is running,
            // and rebuilding under it is `b`'s job, not the scan's.
            if self.is_loaded(&plugin_name(&plugin_dir)) {
                continue;
            }
            if let Some(error) = self
                .ensure_built_in_place(builder.clone(), &plugin_dir, false)
                .await
            {
                tracing::warn!(
                    dir = %plugin_dir.display(),
                    %error,
                    "plugin build failed; using its previous build if there is one \
                     (`:plugins` keeps the error)"
                );
                build_errors.insert(plugin_dir, error);
            }
        }

        let (discovered, malformed) = discovery::discover_reporting(dir);
        for (plugin_dir, reason) in malformed {
            let name = plugin_name(&plugin_dir);
            if self.is_loaded(&name) {
                continue;
            }
            // The build error is the cause; "no component in this directory"
            // is only what it led to.
            let detail = build_errors.remove(&plugin_dir).unwrap_or(reason);
            self.record_failure(&name, &plugin_dir, tier, &detail);
        }

        let mut loaded = 0;
        for plugin in discovered {
            // Already loaded by something else — skip rather than load it a
            // SECOND time. Boot has two paths into the same directory: a
            // `require`d plugin is staged into the user root and loaded
            // eagerly (so `enable_mode` can fire against a real load), and the
            // on-disk scan then walks that same root. Without this, every
            // `require`d plugin registered its modes, commands and keymaps
            // twice and appeared twice in `:plugins`.
            //
            // The guard belongs here, on the SCANNING path, rather than in
            // `load_discovered`: "load everything in this directory" can
            // always skip what is already in, whereas an explicit
            // `:plugin-load` is a request the user made and `reload` unloads
            // before loading again.
            // The check and the load are one step: see `load_ops`.
            let _serial = self.load_ops.lock().await;
            if self.is_loaded(&plugin.manifest.id) {
                tracing::debug!(
                    plugin = %plugin.manifest.id,
                    dir = %plugin.dir.display(),
                    "already loaded; not loading it a second time"
                );
                continue;
            }
            match self.load_discovered(&plugin, tier).await {
                Ok(_) => {
                    loaded += 1;
                    self.clear_failure(&plugin.manifest.id);
                }
                // Waiting for a plugin this scan may not have reached yet is
                // the normal case for a dependent, not a failure worth a
                // `warn!`; the record still says what it is waiting for.
                Err(PluginLoaderError::RequirementsUnmet(reason)) => {
                    self.record_failure(&plugin.manifest.id, &plugin.dir, tier, &reason);
                }
                Err(err) => {
                    // WT.4: `warn!` reaches `*messages*`, and the record reaches
                    // `:plugins`. Both, because they answer different questions:
                    // the log says a thing went wrong just now, the record
                    // answers "why is org not here?" asked ten minutes later.
                    // `error_chain`, not `%err`: Display on these enums is
                    // the category alone, and the cause is what a reader needs.
                    let detail = error_chain(&err);
                    tracing::warn!(
                        plugin = %plugin.manifest.id,
                        dir = %plugin.dir.display(),
                        error = %detail,
                        "plugin failed to load; skipped"
                    );
                    self.record_failure(&plugin.manifest.id, &plugin.dir, tier, &detail);
                }
            }
        }
        loaded
    }

    /// Load one already-discovered plugin: compile, then either drive the
    /// lifecycle spine (empty `provides`) or drain each declared seam, and
    /// record its provenance. Returns the host-issued [`PluginId`].
    ///
    /// A plugin whose `requires` are not all loaded is **parked** rather than
    /// loaded or failed, and the call returns
    /// [`RequirementsUnmet`](PluginLoaderError::RequirementsUnmet). Every
    /// successful load then retries the parked set, so a dependent declared
    /// before what it depends on still loads, right after it.
    pub async fn load_discovered(
        &self,
        plugin: &DiscoveredPlugin,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        if let Some(reason) = self.unmet_requirements(&plugin.manifest) {
            tracing::debug!(plugin = %plugin.manifest.id, %reason, "parked until its requirements load");
            self.park(plugin.clone(), tier);
            return Err(PluginLoaderError::RequirementsUnmet(reason));
        }
        let id = self.load_ready(plugin, tier).await?;
        self.load_parked_now_ready().await;
        Ok(id)
    }

    /// Why `manifest`'s requirements are not met, or `None` when every plugin
    /// it `requires` is loaded.
    ///
    /// A requirement that is itself parked and needs this plugin back is
    /// named as a cycle: both would otherwise wait forever, each reported as
    /// missing the other, which reads as two install problems rather than
    /// one packaging bug.
    fn unmet_requirements(&self, manifest: &lattice_plugin_host::PluginManifest) -> Option<String> {
        let missing: Vec<&String> = manifest
            .requires
            .iter()
            .filter(|r| !self.is_loaded(r))
            .collect();
        if missing.is_empty() {
            return None;
        }
        let parked: Vec<(String, Vec<String>)> = self
            .parked
            .lock()
            .expect("plugin-loader parked-set mutex poisoned")
            .iter()
            .map(|(p, _)| (p.manifest.id.clone(), p.manifest.requires.clone()))
            .collect();
        for m in &missing {
            if let Some(path) = requirement_path(&parked, m, &manifest.id) {
                return Some(format!(
                    "`{}` and {} require each other (a cycle), so none of them can load",
                    manifest.id,
                    path.iter()
                        .map(|p| format!("`{p}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        let names: Vec<String> = missing.iter().map(|m| format!("`{m}`")).collect();
        Some(format!(
            "waiting for {}, which {} not loaded",
            names.join(", "),
            if names.len() == 1 { "is" } else { "are" }
        ))
    }

    /// Hold `plugin` until its requirements load, replacing any earlier
    /// parked copy of the same plugin: a second scan root reaching it must
    /// not queue it twice.
    fn park(&self, plugin: DiscoveredPlugin, tier: TrustTier) {
        let mut parked = self
            .parked
            .lock()
            .expect("plugin-loader parked-set mutex poisoned");
        parked.retain(|(p, _)| p.manifest.id != plugin.manifest.id);
        parked.push((plugin, tier));
    }

    /// Load every parked plugin whose requirements are now met, repeating
    /// until a pass loads nothing, so a chain (`c` needs `b` needs `a`)
    /// settles in one call.
    async fn load_parked_now_ready(&self) {
        loop {
            let ready = {
                let snapshot: Vec<lattice_plugin_host::PluginManifest> = self
                    .parked
                    .lock()
                    .expect("plugin-loader parked-set mutex poisoned")
                    .iter()
                    .map(|(p, _)| p.manifest.clone())
                    .collect();
                let Some(id) = snapshot
                    .iter()
                    .find(|m| m.requires.iter().all(|r| self.is_loaded(r)))
                    .map(|m| m.id.clone())
                else {
                    return;
                };
                let mut parked = self
                    .parked
                    .lock()
                    .expect("plugin-loader parked-set mutex poisoned");
                let Some(pos) = parked.iter().position(|(p, _)| p.manifest.id == id) else {
                    return;
                };
                parked.remove(pos)
            };
            let (plugin, tier) = ready;
            match self.load_ready(&plugin, tier).await {
                Ok(_) => self.clear_failure(&plugin.manifest.id),
                Err(err) => {
                    let detail = error_chain(&err);
                    tracing::warn!(
                        plugin = %plugin.manifest.id,
                        error = %detail,
                        "plugin failed to load once its requirements did; skipped"
                    );
                    self.record_failure(&plugin.manifest.id, &plugin.dir, tier, &detail);
                }
            }
        }
    }

    /// [`load_discovered`](Self::load_discovered) past the requirements check:
    /// compile, drain, record.
    ///
    /// A plugin that fails part-way may already have posted placement rules
    /// from a seam that ran; it is never recorded, so no unload would take
    /// them, and they are withdrawn here. Not when a plugin of the same id is
    /// loaded: those rules are the live one's.
    async fn load_ready(
        &self,
        plugin: &DiscoveredPlugin,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        let loaded = self.load_ready_inner(plugin, tier).await;
        if loaded.is_err() && !self.is_loaded(&plugin.manifest.id) {
            self.host.withdraw_placement_rules(&plugin.manifest.id);
        }
        loaded
    }

    async fn load_ready_inner(
        &self,
        plugin: &DiscoveredPlugin,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        let manifest = &plugin.manifest;
        let component = self.host.compile(&plugin.component_bytes)?;

        // PL8.H.1: resolve the capability grant once for the manager-view status.
        // `grant` is pure (manifest + tier), so this mirrors exactly what each
        // seam spawn computes internally — `denied` is the tier-withheld set,
        // `granted` the requested capabilities that survived it.
        let outcome = self.host.grant_for(manifest, tier);
        let denied = outcome.denied.clone();
        let granted: Vec<Capability> = manifest
            .requested
            .iter()
            .filter(|cap| !denied.contains(cap))
            .cloned()
            .collect();

        let mut record = LoadedRecord {
            id: PluginId(0),
            name: manifest.id.clone(),
            source_dir: Some(plugin.dir.clone()),
            lifecycle: None,
            tasks: Vec::new(),
            teardown: {
                let mut t = PluginTeardown::new(PluginId(0));
                // OC.3 / ML.6: recorded up front rather than per drain, because
                // reversal is by NAMESPACE — any seam of this plugin may
                // register a modeline segment, at any point in its life, and a
                // per-drain token list would miss the late ones and leave an
                // orphan descriptor rendering forever.
                t.modeline_namespace = Some(manifest.id.clone());
                t.option_contributor = Some(manifest.id.clone());
                t
            },
            tier,
            granted,
            denied,
            health: PluginHealth::Healthy,
            source: plugin.source.clone(),
            manifest: manifest.clone(),
            option_bound: outcome.option_bound.clone(),
            spawn_bound: outcome.spawn_bound.clone(),
        };
        // EVERY host id this load issued, in DRAIN order (see the sort below —
        // no longer the order `provides` lists them in).
        //
        // Each `spawn_*` issues its own — deliberately, since a provenance id
        // must never be derived from guest-controlled input and so cannot be
        // keyed on the manifest's string id. That means a plugin providing N
        // seams stamps its contributions with N provenances, and teardown has
        // to reverse all of them. Keeping only the first is why bundled
        // `auto-pair` (grammar, modes, config, help) leaked its `:help` pages
        // on unload.
        let mut seam_ids: Vec<PluginId> = Vec::new();

        if manifest.provides.is_empty() {
            // OA.14d: fires here too, so the event's contract is "once per
            // load, before this plugin runs anything" rather than "once per
            // load that happens to declare seams". A lifecycle-only plugin
            // declares no options of its own, but a handler may still want to
            // set a CORE option before its `activate` reads one.
            self.announce_pre_load(&manifest.id).await;
            // Lifecycle-only (base `plugin` world): instantiate + activate.
            let mut instance = self
                .host
                .instantiate_plugin(&component, manifest, tier, PluginBudget::default())
                .await?;
            instance.activate().await?;
            seam_ids.push(instance.id());
            record.lifecycle = Some(instance);
        } else {
            // OM.0: drain in DEPENDENCY order, not manifest order. A
            // `mode-keymap-binding` resolves its command name against the
            // `CommandRegistry` at registration, so a mode binding a chord to
            // the plugin's own grammar action needs `grammar` drained first —
            // and `provides` is guest-controlled input, so trusting its order
            // made a load-bearing invariant depend on a comment in someone
            // else's TOML. `drain_rank` decides; the sort is stable, so ties
            // keep the author's ordering.
            let mut seams = manifest.provides.clone();
            seams.sort_by_key(|s| s.drain_rank());
            // OA.14d: `pre-plugin-loaded` fires on the rank-0 boundary — after
            // every seam that DECLARES an option has drained, before the first
            // seam that READS one. Both halves matter and neither is arbitrary:
            // fire earlier and a handler's `set-option` names an option that
            // does not exist yet (the host rejects it as unknown and logs);
            // fire later and org's `register-theme-elements` has already
            // derived its per-keyword elements from the compiled default,
            // which IS the reported bug.
            let mut announced = false;
            for seam in &seams {
                if !announced && seam.drain_rank() > 0 {
                    self.announce_pre_load(&manifest.id).await;
                    announced = true;
                }
                match seam {
                    PluginSeam::PickerSource => {
                        let id = self
                            .drain_picker(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Config => {
                        let id = self
                            .drain_config(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Events => {
                        let id = self
                            .drain_events(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Grammar => {
                        let id = self.drain_grammar(&component, manifest, tier)?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Modes => {
                        let id = self
                            .drain_mode(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::CompletionSource => {
                        let id = self
                            .drain_completion(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Keymap => {
                        let id = self
                            .drain_keymap(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Media => {
                        let id = self
                            .drain_media(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Decorations => {
                        let id = self
                            .drain_decorations(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Context => {
                        let id = self
                            .drain_context(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Theme => {
                        let id = self
                            .drain_theme(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Signs => {
                        let id = self
                            .drain_signs(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    // PO.5: `logging` is a host import the guest CONSUMES (Layer 2),
                    // not a contribution it provides — it never appears in a
                    // well-formed `provides`, and the import is wired into the
                    // linker for every async world regardless. A malformed manifest
                    // that lists it drains nothing (no-op), never an error.
                    // PM.7b: the `require` seam. Drained during the ordinary
                    // load, so the component compiled at the top of this
                    // function is reused — the alternative (spawning the
                    // guest a second time to read its specs) would compile
                    // init.rs twice on every boot to fetch a list.
                    PluginSeam::PluginManager => {
                        let id = self
                            .drain_require(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    // CM.6b: live. The registry holds a FACTORY rather than a
                    // parser because the compilation `ParserRegistry` is built
                    // per pipe reader — stdout and stderr each get one — and a
                    // `WasmErrorParser` owns a `Store`, so it cannot be shared
                    // between them. Each reader mints its own, which is also
                    // semantically right: the two streams carry independent
                    // pending state.
                    PluginSeam::ErrorParser => {
                        let id = self.drain_error_parser(&component, manifest, tier)?;
                        seam_ids.push(id);
                    }
                    // OM.A1: an agenda-row producer. Live, like `media` — the
                    // guest stays instantiated and is called once per file of
                    // every scan, so its per-scan state (`begin`) has
                    // somewhere to live.
                    PluginSeam::ScannedExcerptSource => {
                        let id = self
                            .drain_agenda(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    // TR.2b: a keyed menu. Live, like `dashboard` — a menu's
                    // rows depend on where it was opened from, so the guest
                    // stays instantiated and `build` is called per open.
                    PluginSeam::TransientSource => {
                        let id = self
                            .drain_transient(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    // AT.5c: tools for the LLM assistant. Live, like
                    // `transient-source`: the guest stays instantiated and is
                    // called once per model tool call.
                    PluginSeam::LlmTools => {
                        let id = self
                            .drain_llm_tools(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    // CR.3: the plugin's `:help` pages. Data, not a live
                    // guest — the bodies cross once here and the store is
                    // dropped, so reading `:help` never touches wasm.
                    PluginSeam::Help => {
                        let id = self.drain_help(&component, manifest, tier).await?;
                        seam_ids.push(id);
                    }
                    // LG.3c: the plugin's languages. Data like `help` — the
                    // grammar bytes and query sources cross once here, the
                    // host compiles the grammar, and the guest is dropped.
                    // Parsing never touches wasm-the-plugin again.
                    PluginSeam::Language => {
                        let id = self.drain_language(&component, manifest, tier).await?;
                        seam_ids.push(id);
                    }
                    // CR.4: the plugin's launch-page sections. Unlike `help`,
                    // each keeps a live guest — a section is a function of a
                    // `DashboardCtx`, so it is called per compose.
                    PluginSeam::Dashboard => {
                        let id = self.drain_dashboard(&component, manifest, tier)?;
                        seam_ids.push(id);
                    }
                    // MV.1: a plugin-owned multibuffer view.
                    PluginSeam::MultibufferViewSource => {
                        let id = self
                            .drain_multibuffer_views(&component, manifest, tier, &mut record)
                            .await?;
                        seam_ids.push(id);
                    }
                    PluginSeam::Logging => {} // Exhaustive: every contribution `PluginSeam` variant is drained
                                              // (PL8.E closed the last, decorations). A new seam variant
                                              // must add its drain here — the compiler enforces it rather
                                              // than a silent skip.
                }
            }
            // A plugin whose every seam is rank 0 never crossed the boundary.
            // Fire anyway, so "exactly once per load" is a property a handler
            // and a test can rely on rather than one that holds for most
            // manifests.
            if !announced {
                self.announce_pre_load(&manifest.id).await;
            }
        }

        // The FIRST id is the plugin's user-facing identity (`:list-plugins`,
        // `SourceLayer::Plugin` rendering); all of them are what teardown
        // reverses.
        let Some(&id) = seam_ids.first() else {
            return Err(PluginLoaderError::NothingLoaded);
        };
        record.id = id;
        record.teardown.plugin_id = id;
        record.teardown.seam_ids = seam_ids;

        // Provenance: `SourceLayer::Plugin(id)` renders as the name, and
        // `:list-plugins` shows it. Doc falls back to the manifest field.
        if let Some(sink) = &self.env.meta_sink {
            sink.register_plugin(
                id.0,
                manifest.id.clone(),
                manifest.doc.clone().unwrap_or_default(),
            );
            // Every seam's contributions are stamped with THAT seam's id, so
            // the name has to resolve from all of them — or a keymap-seam
            // binding reads `<plugin:29>` beside the same plugin's named
            // grammar.
            let seam_ids: Vec<u32> = record.teardown.seam_ids.iter().map(|s| s.0).collect();
            sink.register_seam_ids(id.0, &seam_ids);
        }

        self.loaded
            .lock()
            .expect("plugin-loader loaded-set mutex poisoned")
            .push(record);
        // CI.1: announce the load AFTER the full drain (every seam registered) so
        // a subscriber's handler observes a fully-loaded plugin — an `init.rs`
        // runs its deferred `on-plugin-loaded` config here. Fires for `init.rs`
        // itself too (harmless: handlers match other plugins by name).
        if let Some(bus) = &self.env.bus {
            bus.publish(lattice_protocol::Event::PluginLoaded {
                name: manifest.id.clone(),
                id: id.0,
            });
        }
        // PM.3: a plugin declaring a `default_mode` gets a `<id>.enabled` bool
        // gate (default true). Register it, read its current value, and enable /
        // disable the declared mode accordingly — the batteries-included path
        // (auto-pair on out of the box), user-overridable via `:set
        // <id>.enabled=false`. Subsequent changes are handled by
        // `subscribe_mode_gates`.
        self.apply_default_mode_gate(manifest);
        // PMF.4: the plugin has registered its options by now; a grant default
        // that disagrees with the option's own default is a plugin bug the user
        // would otherwise meet as a refusal.
        self.warn_grant_default_mismatch(manifest);
        // PMF.4: the grant was resolved before the plugin registered its
        // options. A value set up front (`lattice.toml`, `init.rs`'s
        // `register_options`) is held by the registry and was already in that
        // grant (PMF.15/16); one `init.rs` set mid-load, from its
        // `pre-plugin-loaded` handler, was not. Re-resolve now; anything that
        // moved is announced through `OptionChanged`, which
        // `subscribe_grant_options` turns into a reload — rather than
        // reloading from inside this load.
        self.announce_moved_grants(manifest, tier, &outcome.option_bound, &outcome.spawn_bound);
        // LA.1: the mode/language CATALOG changed. Separate from `PluginLoaded`
        // above because the subscriber is different and much more expensive —
        // it re-resolves the major mode of every open buffer
        // (`mode-architecture.md` §7.4). Published last, after the default-mode
        // gate, so a subscriber resolving against the catalog sees it settled:
        // registered by the drain AND enabled/disabled by the gate.
        if manifest.provides.iter().any(|s| {
            matches!(
                s,
                lattice_plugin_host::PluginSeam::Language | lattice_plugin_host::PluginSeam::Modes
            )
        }) && let Some(bus) = &self.env.bus
        {
            bus.publish_typed(crate::events::LanguagesRegistered { plugin: id });
        }
        // One-shot, user-actionable event (the "LSP server attached" class).
        tracing::info!(plugin = %manifest.id, id = id.0, "plugin loaded");
        Ok(id)
    }

    /// OA.14d: publish `PrePluginLoaded` for `name` and **wait** for every
    /// guest handler to return before the load continues.
    ///
    /// The wait is the whole feature. An ordinary publish hands the event to
    /// each plugin's actor channel and returns; the actor runs on the same
    /// multi-thread runtime this load is running on, so without the barrier the
    /// handler's `set-option` and the export that reads that option race — and
    /// the race is invisible when it is lost, because the export simply sees
    /// the compiled default and produces a plausible, wrong result.
    ///
    /// Bounded, because a barrier that a guest can hold forever is a boot that
    /// a guest can hang. On expiry the load proceeds and says so: the user gets
    /// an editor with one plugin misconfigured rather than no editor at all.
    async fn announce_pre_load(&self, name: &str) {
        let Some(bus) = &self.env.bus else { return };
        let waits = bus.publish_awaited(Event::PrePluginLoaded {
            name: name.to_string(),
        });
        if waits.is_empty() {
            return;
        }
        let handlers = waits.len();
        // `Err` on a receiver means the handler will never run (actor gone,
        // plugin quarantined) — which is a completed wait, not a failure. So
        // every arm of `join_all` is simply ignored; what is awaited is that
        // each one is *over*.
        let all = futures::future::join_all(waits);
        match tokio::time::timeout(PRE_PLUGIN_LOADED_TIMEOUT, all).await {
            Ok(_) => tracing::debug!(
                plugin = %name,
                handlers,
                "pre-plugin-loaded handlers completed"
            ),
            Err(_) => tracing::warn!(
                plugin = %name,
                handlers,
                timeout_secs = PRE_PLUGIN_LOADED_TIMEOUT.as_secs(),
                "pre-plugin-loaded handlers did not finish in time; loading anyway \
                 — options this plugin reads at load may fall back to their defaults"
            ),
        }
    }

    /// The name of a plugin's enable-gate option — `<id>.enabled` (PM.3).
    fn enabled_option_name(plugin_id: &str) -> String {
        format!("{plugin_id}.enabled")
    }

    /// PM.3: register (if new) the `<id>.enabled` gate for a plugin declaring a
    /// `default_mode`, then request the mode's enablement to match the option's
    /// current value. A no-op when the plugin declares no default mode, or when no
    /// config registry / bus is wired.
    ///
    /// OB.3b: a mode the manifest names in `mode_gates` also needs its own
    /// option true; that option is registered here too, if the plugin has not.
    fn apply_default_mode_gate(&self, manifest: &lattice_plugin_host::PluginManifest) {
        if manifest.default_modes.is_empty() {
            return;
        }
        let (Some(registry), Some(bus)) =
            (self.env.config_registry.as_ref(), self.env.bus.as_ref())
        else {
            return;
        };
        // Idempotent: a re-load (or a plugin that declared the option itself)
        // leaves the existing value untouched; only the first load registers it.
        lattice_plugin_host::config_host::register_plugin_option(
            registry,
            &Self::enabled_option_name(&manifest.id),
            lattice_plugin_host::config_host::PluginOptionKind::Boolean,
            "true",
            "Enable this plugin's default mode.",
        );
        for (mode, option) in &manifest.mode_gates {
            lattice_plugin_host::config_host::register_plugin_option(
                registry,
                option,
                lattice_plugin_host::config_host::PluginOptionKind::Boolean,
                "true",
                &format!("Enable `{mode}`, while `{}.enabled` is on.", manifest.id),
            );
        }
        // One gate, N modes (OC.1a). `<id>.enabled` is the PLUGIN's switch, so
        // a plugin with two on-by-default modes gets one option rather than
        // one per mode — the user is turning org on or off, not curating its
        // internals. A mode that is a separable feature says so in
        // `mode_gates` (OB.3b) and gets a second, narrower switch.
        let read = |option: &str| Self::option_is_on(registry, option);
        for mode in &manifest.default_modes {
            bus.publish(lattice_protocol::Event::ModeEnablementRequested {
                mode: mode.clone(),
                enabled: Self::mode_is_on(manifest, mode, &read),
            });
        }
    }

    /// A boolean option's value, `true` when it is missing: a gate the
    /// registry does not hold has not been turned off.
    fn option_is_on(registry: &ConfigRegistry, option: &str) -> bool {
        registry
            .lookup(option)
            .map(|opt| opt.get_formatted() == "true")
            .unwrap_or(true)
    }

    /// Whether a default `mode` of `manifest` should be enabled: `<id>.enabled`
    /// and, when `mode_gates` names one, the mode's own option (OB.3b).
    fn mode_is_on(
        manifest: &lattice_plugin_host::PluginManifest,
        mode: &str,
        read: &dyn Fn(&str) -> bool,
    ) -> bool {
        read(&Self::enabled_option_name(&manifest.id))
            && manifest
                .mode_gates
                .iter()
                .filter(|(gated, _)| gated == mode)
                .all(|(_, option)| read(option))
    }

    /// PM.7/PM.8 follow-up: honour a `require`'s `enable-mode` sugar.
    ///
    /// Publishes the same `ModeEnablementRequested` the manifest
    /// `default_mode` gate publishes — one mechanism, two ways of asking for
    /// it (a plugin declaring its own default, or a user's `init.rs` asking
    /// for it at the call site).
    ///
    /// The host never learns the mode-id statically: it arrives in the spec
    /// and is forwarded as an opaque string, so the mode stays the plugin's
    /// own surface (`feedback_mode_owns_its_surface`).
    ///
    /// A missing bus is a silent skip — the same degradation every other
    /// event publisher here uses when the editor is not fully wired (tests,
    /// headless harnesses).
    pub fn request_mode_enablement(&self, mode: &str) {
        let Some(bus) = self.env.bus.as_ref() else {
            return;
        };
        bus.publish(lattice_protocol::Event::ModeEnablementRequested {
            mode: mode.to_string(),
            enabled: true,
        });
    }

    /// PL8.H.1: a read-only snapshot of every loaded plugin — identity, trust
    /// tier, capabilities granted/denied, and health — for the `:plugins`
    /// manager view (PL8.H.2/.3). Cloned out under the loaded-set lock, so the
    /// view renders a stable frame while loads/unloads proceed.
    pub fn plugin_status(&self) -> Vec<PluginStatus> {
        // Snapshot the in-flight set once, outside the loaded-set lock: two
        // locks held at once is how a deadlock gets written, and the build
        // task takes `building` while the view takes `loaded`.
        let activity = self.building.lock().map(|m| m.clone()).unwrap_or_default();
        let project_root = self.host.current_project_root();
        let mut rows: Vec<PluginStatus> = self
            .loaded
            .lock()
            .expect("plugin-loader loaded-set mutex poisoned")
            .iter()
            .map(|r| PluginStatus {
                id: r.id.0,
                name: r.name.clone(),
                tier: r.tier,
                granted: r.granted.clone(),
                denied: r.denied.clone(),
                option_bound: r.option_bound.clone(),
                project_root: project_root.clone(),
                health: r.health.clone(),
                source: r.source.clone(),
                declared_by: self.declared_by(&r.name),
                build: build_state_of(r, activity.get(&r.name)),
                build_error: match activity.get(&r.name) {
                    Some(BuildActivity::Failed(error)) => Some(error.clone()),
                    _ => None,
                },
                version: installed_version(&r.manifest, &r.source),
            })
            .collect();
        // Stable, name-sorted order (not raw load order). The `:plugins` view keys
        // its in-view chords on `cursor.line → this Vec's index`, and a `:plugin`
        // reload internally unloads + re-appends (moving the record to the end of
        // `loaded`). Sorting by name keeps a reloaded plugin's row in place, so the
        // cursor still targets it, and makes the list order predictable for the
        // user rather than discovery-order. Names are unique per loaded set.
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        rows
    }

    /// WT.4: the plugins that tried to load this session and could not.
    ///
    /// Name-sorted like [`plugin_status`](Self::plugin_status), for the same
    /// reason: the view is read down a column, and discovery order is not
    /// something a user can predict or reproduce.
    pub fn failed_loads(&self) -> Vec<FailedLoad> {
        let mut rows = self.failed.lock().map(|f| f.clone()).unwrap_or_default();
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        rows
    }

    /// `name`'s failure record, if it tried to load this session and could
    /// not — what lets [`reload`](Self::reload), [`rebuild`](Self::rebuild)
    /// and [`update`](Self::update) act on a plugin that is not loaded.
    ///
    /// Those three used to look in the loaded set alone and answer "not
    /// loaded" otherwise, which is true and is the whole problem: the plugin
    /// whose build needs re-running is by definition the one that is not
    /// there. The record has what a retry needs — where it lives, and the
    /// tier it loads at.
    fn failed_load(&self, name: &str) -> Option<FailedLoad> {
        let failed = self.failed.lock().ok()?;
        failed.iter().find(|f| f.name == name).cloned()
    }

    /// Replace the reason on `name`'s failure record, keeping the rest.
    ///
    /// A retry that fails in the BUILD never reaches `load_path`, so nothing
    /// would otherwise update the entry — it would go on showing the error
    /// from before the user's fix, under a build that had just failed for a
    /// different reason. A no-op for a plugin with no record: one that is
    /// loaded and running reports a failed build on its row instead.
    fn refresh_failure(&self, name: &str, error: &str) {
        if let Some(f) = self.failed_load(name) {
            self.record_failure(name, &f.dir, f.tier, error);
        }
    }

    /// Record (or replace) `name`'s load failure.
    ///
    /// Replaces rather than appends: a `:plugin-reload` that fails again should
    /// leave one row saying what is wrong now, not a growing pile of attempts.
    /// The view is a description of the current state, not a history.
    ///
    /// Pass [`error_chain`]'s output, not `err.to_string()` — see its doc.
    pub(crate) fn record_failure(
        &self,
        name: &str,
        dir: &std::path::Path,
        tier: TrustTier,
        error: &str,
    ) {
        let Ok(mut failed) = self.failed.lock() else {
            // A poisoned mutex here would mean losing a diagnostic, and losing a
            // diagnostic is not worth taking the editor down over — this whole
            // mechanism exists because a missing message cost a debugging
            // session, so it must not itself become a crash.
            tracing::debug!(plugin = name, "failed-load set poisoned; not recording");
            return;
        };
        failed.retain(|f| f.name != name);
        failed.push(FailedLoad {
            name: name.to_string(),
            dir: dir.to_path_buf(),
            tier,
            error: error.to_string(),
        });
        // Released before publishing: a subscriber's first move is to call
        // `failed_loads`, which takes this same lock.
        drop(failed);
        self.publish_status_changed();
    }

    /// Tell an open `:plugins` view its snapshot is out of date. See
    /// [`PluginStatusChanged`] for why the lifecycle events are not enough.
    fn publish_status_changed(&self) {
        if let Some(bus) = &self.env.bus {
            bus.publish_typed(PluginStatusChanged);
        }
    }

    /// Drop `name`'s failure record — it loaded.
    ///
    /// Called on every successful load rather than only on a reload, because the
    /// paths into a load are several (boot scan, `require`, `:plugin-load`,
    /// `:plugin-reload`) and a stale "failed" row surviving a load that worked
    /// is a worse lie than no row at all.
    fn clear_failure(&self, name: &str) {
        let cleared = match self.failed.lock() {
            Ok(mut failed) => {
                let before = failed.len();
                failed.retain(|f| f.name != name);
                failed.len() != before
            }
            Err(_) => false,
        };
        // Only when a record actually went away: this runs on every
        // successful load, and almost none of them had failed before.
        if cleared {
            self.publish_status_changed();
        }
    }

    /// Mark the plugin `plugin` quarantined (its instance trapped): the body of
    /// the `Event::PluginCrashed` subscription ([`subscribe_health`]), exposed
    /// directly so a test can drive the health flip without a live bus. A crash
    /// id matching no loaded plugin is ignored (it may have been unloaded
    /// between the trap and the drain), never a panic.
    ///
    /// `plugin` is the id of the seam that trapped, and each seam has its own
    /// (a plugin's grammar, picker and event instances are separate stores),
    /// so it is matched against all of them, not the first seam's id the
    /// record is known by.
    ///
    /// An open `:plugins` view is told once the record has flipped. It also
    /// hears the `PluginCrashed` itself, but in a task of its own that can
    /// render before this one has run, and then shows the plugin healthy.
    ///
    /// [`subscribe_health`]: Self::subscribe_health
    pub fn mark_quarantined(&self, plugin: u32, func: String, kind: String) {
        let mut loaded = self
            .loaded
            .lock()
            .expect("plugin-loader loaded-set mutex poisoned");
        let Some(record) = loaded
            .iter_mut()
            .find(|r| r.teardown.seam_ids.iter().any(|seam| seam.0 == plugin))
        else {
            return;
        };
        record.health = PluginHealth::Quarantined { func, kind };
        // Released before publishing: the view's first move is to read
        // `plugin_status`, which takes this lock.
        drop(loaded);
        self.publish_status_changed();
    }

    /// PL8.H.1: subscribe to `Event::PluginCrashed` so a trapped plugin's health
    /// flips to `Quarantined` in the manager view. Filtered by kind (indexed
    /// dispatch); events drain on the shared runtime via a `Channel` sink, OFF
    /// the keystroke path (the bus calls the sink lock-dropped). Holds a
    /// `Weak<Self>` so the drain task never keeps the loader alive — the loop
    /// ends when the loader drops. Called once by [`install`]; a no-op if no
    /// bus/runtime was wired (the minimal test constructor).
    pub fn subscribe_health(self: &Arc<Self>) {
        let (Some(bus), Some(runtime)) = (self.env.bus.as_ref(), self.env.runtime.as_ref()) else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
        bus.subscribe(
            EventFilter::kind(EventKind::PluginCrashed),
            SubscriptionTarget::Channel(tx),
        );
        let weak = Arc::downgrade(self);
        runtime.spawn(async move {
            while let Some(event) = rx.recv().await {
                if let Event::PluginCrashed { plugin, func, kind } = event {
                    let Some(loader) = weak.upgrade() else { break };
                    loader.mark_quarantined(plugin, func, kind);
                }
            }
        });
    }

    /// PMF.4: warn when an option-bound grant's default (`{org.directory|~/org}`)
    /// disagrees with the default the plugin registered for that option.
    ///
    /// The template states its own default because the grant is made before the
    /// plugin registers its options — so the two can drift, and a plugin that
    /// looks in one place by default while being allowed to write in another
    /// fails every write until the user sets the option.
    fn warn_grant_default_mismatch(&self, manifest: &lattice_plugin_host::PluginManifest) {
        let Some(registry) = self.env.config_registry.as_ref() else {
            return;
        };
        for cap in &manifest.requested {
            let (Capability::FsReadOption(op) | Capability::FsWriteOption(op)) = cap else {
                continue;
            };
            let Some(registered) = registry.lookup(&op.option) else {
                tracing::warn!(
                    plugin = %manifest.id,
                    option = %op.option,
                    "a capability follows `{}`, which the plugin never registered; \
                     its grant stays at the manifest default",
                    op.option
                );
                continue;
            };
            // An option with no default leaves the template's in force, which
            // is the template's purpose; only a default that NAMES directories
            // can disagree with it.
            let registered =
                lattice_plugin_host::capability::registered_default_paths(registered.as_ref());
            if !registered.is_empty()
                && op.default.iter().cloned().collect::<Vec<_>>() != registered
            {
                tracing::warn!(
                    plugin = %manifest.id,
                    option = %op.option,
                    grant_default = ?op.default,
                    option_default = ?registered,
                    "the manifest grants a different default directory than the option uses"
                );
            }
        }
    }

    /// PMF.4: reload a plugin when an option one of its grants follows changes
    /// — `:set org.directory=…`, a config reload, or `init.rs` setting it while
    /// the plugin loads.
    ///
    /// A grant is fixed for an instance's life (WASI pre-opened directories and
    /// host-side checks), so following a new value means a new instance. Only
    /// when the resolved paths actually differ: a reload re-registers the
    /// plugin's options, which may announce a change again, and comparing paths
    /// is what stops that becoming a loop. A change that resolves to the same
    /// paths (a default becoming the user's identical value) only updates what
    /// `:plugins` reports.
    /// PMF.4: after a load, publish `OptionChanged` for each option-bound grant
    /// whose resolution differs from the one the plugin was instantiated with.
    fn announce_moved_grants(
        &self,
        manifest: &lattice_plugin_host::PluginManifest,
        tier: TrustTier,
        at_load: &[lattice_plugin_host::capability::OptionBoundGrant],
        spawn_at_load: &[lattice_plugin_host::capability::SpawnBoundGrant],
    ) {
        let Some(bus) = self.env.bus.as_ref() else {
            return;
        };
        let now = self.host.grant_for(manifest, tier);
        for (name, old, new) in moved_grant_options(at_load, &now.option_bound) {
            bus.publish(Event::OptionChanged { name, old, new });
        }
        // OB.2: a process grant that moved is a reason to reload as well.
        for (then, now) in spawn_at_load.iter().zip(&now.spawn_bound) {
            if then.commands != now.commands {
                bus.publish(Event::OptionChanged {
                    name: now.option.clone(),
                    old: (!then.commands.is_empty()).then(|| then.commands.join(",")),
                    new: now.commands.join(","),
                });
            }
        }
    }

    /// PMF.5: name the user's `init.rs` (by manifest id) as the one plugin that
    /// may set an option another plugin's file access follows.
    pub fn set_config_authority(&self, plugin_id: &str) {
        self.host.set_config_authority(plugin_id);
    }

    pub fn subscribe_grant_options(self: &Arc<Self>) {
        let (Some(bus), Some(runtime)) = (self.env.bus.as_ref(), self.env.runtime.as_ref()) else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
        bus.subscribe(
            EventFilter::kind(EventKind::OptionChanged),
            SubscriptionTarget::Channel(tx),
        );
        let weak = Arc::downgrade(self);
        runtime.spawn(async move {
            while let Some(event) = rx.recv().await {
                let Event::OptionChanged { name, .. } = event else {
                    continue;
                };
                let Some(loader) = weak.upgrade() else { break };
                let affected: Vec<(String, TrustTier, lattice_plugin_host::PluginManifest)> = {
                    let loaded = loader
                        .loaded
                        .lock()
                        .expect("plugin-loader loaded-set mutex poisoned");
                    loaded
                        .iter()
                        .filter(|r| {
                            r.option_bound.iter().any(|g| g.option == name)
                                || r.spawn_bound.iter().any(|g| g.option == name)
                        })
                        .map(|r| (r.name.clone(), r.tier, r.manifest.clone()))
                        .collect()
                };
                for (plugin, tier, manifest) in affected {
                    let fresh_outcome = loader.host.grant_for(&manifest, tier);
                    let (fresh, fresh_spawn) = (fresh_outcome.option_bound, fresh_outcome.spawn_bound);
                    let changed = {
                        let mut loaded = loader
                            .loaded
                            .lock()
                            .expect("plugin-loader loaded-set mutex poisoned");
                        let Some(record) = loaded.iter_mut().find(|r| r.name == plugin) else {
                            continue;
                        };
                        let paths = |g: &[lattice_plugin_host::capability::OptionBoundGrant]| {
                            g.iter()
                                .map(|g| (g.option.clone(), g.path.clone(), g.write))
                                .collect::<Vec<_>>()
                        };
                        let changed = paths(&record.option_bound) != paths(&fresh)
                            || record.spawn_bound != fresh_spawn;
                        if !changed {
                            record.option_bound = fresh;
                            record.spawn_bound = fresh_spawn;
                        }
                        changed
                    };
                    if !changed {
                        continue;
                    }
                    tracing::info!(
                        plugin = %plugin,
                        option = %name,
                        "an option this plugin's file access follows changed; reloading it"
                    );
                    if let Err(err) = loader.reload(&plugin, tier).await {
                        tracing::warn!(plugin = %plugin, error = %err, "reload after a grant change failed");
                    }
                }
            }
        });
    }

    /// PM.3: react to `<id>.enabled` changes — the config gate for a plugin's
    /// default mode. On a `:set <id>.enabled=<bool>` (an `OptionChanged`), map the
    /// option back to the loaded plugin's default modes and request the mode's
    /// enablement to match, so the toggle activates / deactivates it live. Mirrors
    /// [`Self::subscribe_health`]; a no-op when no bus/runtime was wired.
    ///
    /// OB.3b: a `mode_gates` option is followed the same way, and every request
    /// is computed from both switches.
    pub fn subscribe_mode_gates(self: &Arc<Self>) {
        let (Some(bus), Some(runtime)) = (self.env.bus.as_ref(), self.env.runtime.as_ref()) else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
        bus.subscribe(
            EventFilter::kind(EventKind::OptionChanged),
            SubscriptionTarget::Channel(tx),
        );
        let bus = bus.clone();
        let weak = Arc::downgrade(self);
        runtime.spawn(async move {
            while let Some(event) = rx.recv().await {
                let Event::OptionChanged { name, new, .. } = event else {
                    continue;
                };
                if !name.ends_with(".enabled") {
                    continue;
                }
                let Some(loader) = weak.upgrade() else { break };
                // `<id>.enabled` → every default mode of that plugin; an
                // OB.3b gate option → the modes it gates. Each is recomputed
                // from BOTH switches, reading the changed one from the event
                // (the registry may not have caught up with it) and the other
                // from the registry.
                let manifests: Vec<lattice_plugin_host::PluginManifest> = {
                    let loaded = loader
                        .loaded
                        .lock()
                        .expect("plugin-loader loaded-set mutex poisoned");
                    loaded
                        .iter()
                        .filter(|r| {
                            name == Self::enabled_option_name(&r.name)
                                || r.manifest.mode_gates.iter().any(|(_, o)| *o == name)
                        })
                        .map(|r| r.manifest.clone())
                        .collect()
                };
                let registry = loader.env.config_registry.clone();
                let read = |option: &str| {
                    if option == name {
                        new == "true"
                    } else {
                        registry
                            .as_deref()
                            .is_none_or(|r| Self::option_is_on(r, option))
                    }
                };
                for manifest in &manifests {
                    let plugin_switch = name == Self::enabled_option_name(&manifest.id);
                    for mode in &manifest.default_modes {
                        let gated_here = manifest
                            .mode_gates
                            .iter()
                            .any(|(m, o)| m == mode && *o == name);
                        if !plugin_switch && !gated_here {
                            continue;
                        }
                        bus.publish(lattice_protocol::Event::ModeEnablementRequested {
                            mode: mode.clone(),
                            enabled: Self::mode_is_on(manifest, mode, &read),
                        });
                    }
                }
            }
        });
    }

    /// Self-register the `:plugin-load` / `:plugin-unload` / `:plugin-reload`
    /// ex-commands into the runtime-mutable command registry (option A — the
    /// loader owns its full command surface; zero host code). Plain command
    /// names resolve directly via `id_by_name` (no `expand_alias` host entry),
    /// exactly like plugin-contributed ex-commands. Called once by [`install`]
    /// after the loader is constructed; a no-op (logged) if no command registry
    /// was wired.
    ///
    /// The apply closures capture a `Weak<Self>`. The command registry holds
    /// them and the loader holds the registry, so a strong capture was a cycle
    /// that kept the loader — and its plugin host's engine and threads — alive
    /// after the editor that booted it had been dropped.
    pub fn register_ex_commands(self: &Arc<Self>) {
        let Some(registry) = self.env.command_registry.clone() else {
            tracing::warn!(
                "no command registry wired; :plugin-load / :plugin-unload / :plugin-reload unavailable"
            );
            return;
        };
        // load → clone → register → store (single-threaded at boot; no retry).
        let mut next = (**registry.load()).clone();
        ex_commands::register_all(&mut next, self);
        registry.store(Arc::new(next));
    }

    /// Spawn an async [`load_path`](Self::load_path) on the loader's own runtime
    /// — the `:plugin-load` apply path (a sync ex-command closure kicking off
    /// async work). Completion / failure surfaces via `tracing` (→ `*messages*`).
    pub(crate) fn spawn_load_path(self: &Arc<Self>, dir: std::path::PathBuf) {
        let Some(runtime) = self.env.runtime.clone() else {
            tracing::warn!("no runtime wired; :plugin-load cannot run");
            return;
        };
        let this = Arc::clone(self);
        runtime.spawn(async move {
            // A plugin directory that is a cargo project is built first, so
            // `:plugin-load` on a plugin you are writing — or one whose build
            // you have just fixed — does not need a `cargo build` and a copy
            // in between.
            let build_error = this
                .ensure_built_in_place(Arc::new(build::CargoComponentBuilder), &dir, false)
                .await;
            match this.load_path(&dir, TrustTier::UserInstalled).await {
                Ok(id) => {
                    tracing::info!(id = id.0, dir = %dir.display(), "plugin loaded (:plugin-load)")
                }
                Err(err) => {
                    tracing::warn!(dir = %dir.display(), error = %err, ":plugin-load failed");
                    // With no component, `load_path` sees "not a plugin" and
                    // records nothing — but the build that should have
                    // produced one failed, and that is worth showing.
                    if let Some(error) = build_error {
                        this.record_failure(
                            &plugin_name(&dir),
                            &dir,
                            TrustTier::UserInstalled,
                            &error,
                        );
                    }
                }
            }
        });
    }

    /// Spawn an async [`reload`](Self::reload) on the loader's own runtime — the
    /// `:plugin-reload` apply path. Reports via `tracing` (→ `*messages*`).
    pub(crate) fn spawn_reload(self: &Arc<Self>, target: String) {
        let Some(runtime) = self.env.runtime.clone() else {
            tracing::warn!("no runtime wired; :plugin-reload cannot run");
            return;
        };
        let this = Arc::clone(self);
        runtime.spawn(async move {
            match this.reload(&target, TrustTier::UserInstalled).await {
                Ok(id) => {
                    tracing::info!(id = id.0, plugin = %target, "plugin reloaded (:plugin-reload)")
                }
                Err(err) => {
                    tracing::warn!(plugin = %target, error = %err, ":plugin-reload failed")
                }
            }
        });
    }

    /// The loaded plugins, in the order `:plugins` lists them.
    ///
    /// Snapshotted before a bulk run starts rather than iterated live: every
    /// leg of a rebuild or update unloads and re-appends its plugin, so
    /// walking the live set while mutating it would visit some plugins twice
    /// and miss others.
    fn bulk_targets(&self) -> Vec<(String, SourceRecord)> {
        self.plugin_status()
            .into_iter()
            .map(|row| (row.name, row.source))
            .collect()
    }

    /// Run `op` over every loaded plugin, reporting each leg as it starts.
    ///
    /// **Sequential, deliberately.** The obvious reading is that N plugins
    /// should run concurrently, and it is wrong three times over: `cargo`
    /// already saturates the machine, so N of them contend rather than
    /// parallelise (and can exhaust the disk — a full build tree is tens of
    /// gigabytes); every leg finishes by reloading, which mutates the shared
    /// registries by copy-on-write RCU, so overlapping legs race to publish;
    /// and a user watching the view wants to read which plugin is building
    /// now, not six rows all claiming to be.
    ///
    /// A leg's failure never stops the next one — the same rule `install_all`
    /// follows at boot, for the same reason: one broken plugin should cost you
    /// that plugin, not the rest.
    ///
    /// `on_leg(done, total, name)` fires BEFORE each leg runs, which is what
    /// lets the `:plugins` view say which plugin it is on rather than only
    /// what it finished. A caller with nothing to show passes a no-op.
    pub async fn run_bulk(
        &self,
        op: BulkOp,
        on_leg: &(dyn Fn(usize, usize, &str) + Send + Sync),
    ) -> BulkReport {
        // CG.10: one bulk run at a time. Each leg is a build or a reload of
        // every plugin; a second one alongside would race the first leg by leg.
        let _bulk = match self.begin_task(
            lattice_mode::TaskKey::run_to_completion("plugin:bulk", "").with_inputs(op.past()),
        ) {
            Ok(ticket) => ticket,
            Err(_) => {
                return BulkReport {
                    refused: Some("a bulk plugin operation is already running".to_string()),
                    ..BulkReport::default()
                };
            }
        };
        let targets = self.bulk_targets();
        let total = targets.len();
        let mut report = BulkReport::default();
        for (done, (name, source)) in targets.into_iter().enumerate() {
            on_leg(done, total, &name);
            let leg = self.run_leg(op, &name, &source).await;
            report.legs.push((name, leg));
        }
        report
    }

    /// One plugin's leg of a bulk run.
    ///
    /// The skip arms are what keeps `op` honest about scope: a bundled plugin
    /// has nothing to build from and a pinned one has nothing to update to, and
    /// neither is a failure the user should go looking into.
    async fn run_leg(&self, op: BulkOp, name: &str, source: &SourceRecord) -> BulkLeg {
        match op {
            BulkOp::Reload => match self.reload(name, TrustTier::UserInstalled).await {
                Ok(_) => BulkLeg::Done,
                // `error_chain`, not `to_string`: a reload failure is almost
                // always reported by an inner cause (a missing artifact, a
                // trap at instantiation), and the outer layer alone says
                // nothing actionable.
                Err(why) => BulkLeg::Failed(error_chain(&why)),
            },
            BulkOp::Rebuild => {
                // `init` is buildable in place even though its `SourceRecord` is
                // `Unknown` (see `rebuild`), so it is the one exception to the
                // buildable-source skip — `rebuild` routes it correctly.
                if name != INIT_PLUGIN_ID
                    && !source.is_buildable()
                    && self.in_place_dir(name).is_none()
                {
                    // Bundled ships prebuilt; Unknown has nowhere to build from.
                    return BulkLeg::Skipped(format!("no buildable source ({})", source.label()));
                }
                match self.rebuild(name).await {
                    Ok(()) => BulkLeg::Done,
                    // CG.10: building already — a skip, not a failure.
                    Err(why) if why.contains(ALREADY_BUILDING) => BulkLeg::Skipped(why),
                    Err(why) => BulkLeg::Failed(why),
                }
            }
            BulkOp::Update => {
                if let Some(why) = update_refusal(name, source.as_plugin_source().as_ref()) {
                    return BulkLeg::Skipped(why);
                }
                if source.as_plugin_source().is_none() {
                    return BulkLeg::Skipped(format!("no updatable source ({})", source.label()));
                }
                match self.update(name).await {
                    Ok(()) => BulkLeg::Done,
                    Err(why) if why.contains(ALREADY_BUILDING) => BulkLeg::Skipped(why),
                    Err(why) => BulkLeg::Failed(why),
                }
            }
        }
    }

    /// CG.10: begin a keyed task on the foreground-cancel service, or run
    /// unkeyed (`Ok(None)`) in a harness that wired none.
    fn begin_task(
        &self,
        key: lattice_mode::TaskKey,
    ) -> Result<Option<lattice_mode::TaskTicket>, lattice_mode::AlreadyRunning> {
        match &self.env.foreground_cancel {
            Some(cancel) => cancel.begin(key).map(Some),
            None => Ok(None),
        }
    }

    /// CG.10: a rebuild or update of `name`, keyed per plugin and
    /// run-to-completion (`cancellation.md` §9.2): it drives git in the
    /// plugin's source cache, where a kill partway can leave `index.lock`
    /// behind. A second trigger while one runs is refused — the same reason
    /// the build-activity flag can no longer be cleared by the first of two
    /// concurrent builds of one plugin.
    fn begin_build(
        &self,
        name: &str,
        verb: &str,
    ) -> Result<Option<lattice_mode::TaskTicket>, String> {
        self.begin_task(
            lattice_mode::TaskKey::run_to_completion("plugin:build", name).with_inputs(verb),
        )
        .map_err(|_| format!("`{name}` {ALREADY_BUILDING}"))
    }

    /// Rebuild every loaded plugin from the source it already has, then reload
    /// each. See [`Self::run_bulk`].
    pub async fn rebuild_all(&self) -> BulkReport {
        self.run_bulk(BulkOp::Rebuild, &|_, _, _| {}).await
    }

    /// Update every loaded plugin: bring each source up to date, rebuild,
    /// reload. Pinned plugins are skipped. See [`Self::run_bulk`].
    pub async fn update_all(&self) -> BulkReport {
        self.run_bulk(BulkOp::Update, &|_, _, _| {}).await
    }

    /// Re-instantiate every loaded plugin from the artifact already on disk —
    /// no build, no network. See [`Self::run_bulk`].
    pub async fn reload_all(&self) -> BulkReport {
        self.run_bulk(BulkOp::Reload, &|_, _, _| {}).await
    }

    /// Staged plugin directories that nothing this session claims — what
    /// `clean` would remove.
    ///
    /// A directory is removable only when **all** of these hold, and each
    /// clause is here because dropping it deletes something a user wanted:
    ///
    /// 1. **Not loaded.** The obvious one.
    /// 2. **Not a load FAILURE this session.** A plugin that tried and broke
    ///    is still a plugin the user asked for; cleaning it would turn "my
    ///    plugin is failing" into "my plugin is gone" and hide the error the
    ///    view was showing.
    /// 3. **Not `init`.** That is the user's own configuration, not a plugin,
    ///    and it is never in the loaded set under that name.
    /// 4. **Carries a `.source` marker.** Provenance is what makes removal
    ///    recoverable — with it the directory can be re-resolved and rebuilt,
    ///    without it the bytes are the only copy. A hand-staged directory has
    ///    no marker, and is exactly the case where deleting is unrecoverable.
    ///
    /// Returns `(name, path)` pairs in name order. Reading only — the caller
    /// decides whether to act, which is what lets `:plugin-clean` show the
    /// list and `:plugin-clean!` act on it.
    pub fn removable_plugin_dirs(&self) -> Vec<(String, std::path::PathBuf)> {
        let Some(root) = default_plugins_dir() else {
            return Vec::new();
        };
        removable_under(&root, &self.clean_keep_set())
    }

    /// Every name `clean` must leave alone — clauses 1-3 of
    /// [`Self::removable_plugin_dirs`].
    fn clean_keep_set(&self) -> std::collections::HashSet<String> {
        self.plugin_status()
            .into_iter()
            .map(|r| r.name)
            .chain(self.failed_loads().into_iter().map(|f| f.name))
            .chain(std::iter::once("init".to_string()))
            .collect()
    }

    /// Remove the named staged plugin directories.
    ///
    /// Takes names rather than re-deriving the list, so the thing the user
    /// confirmed is the thing that gets deleted — `Effect::Confirm` carries
    /// the payload for this reason (effect.rs, IX.1). Re-deriving after the
    /// prompt would let a reload land in between and change the answer.
    ///
    /// Each name is re-checked against [`Self::removable_plugin_dirs`] before
    /// its directory goes: a confirmation the user left sitting while a plugin
    /// loaded must not delete the plugin that just arrived.
    pub fn clean(&self, names: &[String]) -> BulkReport {
        clean_listed(&self.removable_plugin_dirs(), names)
    }

    /// Run a bulk verb on the loader's runtime, reporting through `*messages*`.
    ///
    /// The ex-command `apply` that calls this must return immediately — a bulk
    /// rebuild is minutes of `cargo`, and the dispatch path is the keystroke
    /// path. So the whole run is spawned and its outcome surfaces the way
    /// every other async plugin outcome does: one `info!` with the counts, one
    /// `warn!` per failure naming the plugin.
    pub(crate) fn spawn_bulk(self: &Arc<Self>, op: BulkOp) {
        let Some(runtime) = self.env.runtime.clone() else {
            tracing::warn!(?op, "no runtime wired; bulk plugin operation cannot run");
            return;
        };
        let this = Arc::clone(self);
        runtime.spawn(async move {
            let report = this.run_bulk(op, &|_, _, _| {}).await;
            for (name, why) in report.failures() {
                tracing::warn!(plugin = %name, error = %why, ?op, "bulk plugin operation failed");
            }
            tracing::info!(summary = %report.summary(op.past()), ?op, "bulk plugin operation done");
        });
    }

    /// `:plugin-update <name>` — [`Self::update`] on the loader's runtime.
    ///
    /// Mirrors [`Self::spawn_reload`]: the ex-command's `apply` must not block
    /// the dispatch path, so the work is spawned and its outcome reported
    /// through `*messages*` — the one-shot user-actionable class.
    pub(crate) fn spawn_update(self: &Arc<Self>, target: String) {
        let Some(runtime) = self.env.runtime.clone() else {
            tracing::warn!("no runtime wired; :plugin-update cannot run");
            return;
        };
        let this = Arc::clone(self);
        runtime.spawn(async move {
            match this.update(&target).await {
                Ok(()) => tracing::info!(plugin = %target, "plugin updated (:plugin-update)"),
                // CG.10: refused, not failed — a build of it is running.
                Err(err) if err.contains(ALREADY_BUILDING) => {
                    tracing::info!(plugin = %target, "{err}")
                }
                Err(err) => tracing::warn!(plugin = %target, error = %err, ":plugin-update failed"),
            }
        });
    }

    /// Load a single plugin from an explicit directory — the `:plugin-load <path>`
    /// entry point (PL8.C). Unlike [`discover_and_load`](Self::discover_and_load)
    /// (a tree scan that silently skips non-plugin dirs), a direct request
    /// surfaces a bad path as a [`PluginLoaderError::Discovery`] the user sees.
    pub async fn load_path(
        &self,
        dir: &std::path::Path,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        let _serial = self.load_ops.lock().await;
        self.load_path_serialised(dir, tier).await
    }

    /// [`load_path`](Self::load_path)'s body, for a caller already holding
    /// `load_ops` (a reload holds it across its unload and load).
    async fn load_path_serialised(
        &self,
        dir: &std::path::Path,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        // WT.4: "this directory is not a plugin" is deliberately NOT recorded —
        // the caller asked about it and gets the error. But a directory that IS
        // a plugin and is refused while being read (a malformed manifest, one
        // that needs a newer editor) is a plugin that should be here and is
        // not, and belongs in `:plugins` however the load was triggered. PMF.1's
        // `min_lattice` refusal is raised here, and a `require`d plugin reaches
        // the editor only through this path — so recording only past discovery
        // made the refusal invisible exactly where it mattered.
        let plugin = match discovery::load_one(dir) {
            Ok(Some(plugin)) => plugin,
            Ok(None) => {
                return Err(PluginLoaderError::Discovery(
                    discovery::discover_one(dir)
                        .err()
                        .unwrap_or_else(|| "not a plugin directory".to_string()),
                ));
            }
            Err(reason) => {
                self.record_failure(&plugin_name(dir), dir, tier, &reason);
                return Err(PluginLoaderError::Discovery(reason));
            }
        };
        // Past this point a failure is likewise a plugin that should be here.
        let outcome = self.load_discovered(&plugin, tier).await;
        match &outcome {
            Ok(_) => self.clear_failure(&plugin.manifest.id),
            Err(err) => self.record_failure(&plugin.manifest.id, dir, tier, &error_chain(err)),
        }
        outcome
    }

    /// PM.8b: how many builds are running right now.
    ///
    /// The `:plugins` headerline reads this, per the
    /// async-buffer-status-in-headerline rule — a build takes seconds to
    /// minutes and the user needs to see it is happening somewhere other than
    /// a status line that the next echo will overwrite.
    pub fn builds_in_flight(&self) -> usize {
        self.building_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Bring the in-place cargo project in `dir` up to date, reflecting the
    /// build in `:plugins` as it runs. Returns the diagnostics when the build
    /// failed, `None` when it succeeded, was already current, or `dir` is not
    /// a cargo project at all.
    ///
    /// `force` discards the stamp first — the `b` chord's meaning: build now,
    /// whatever the stamp says.
    pub(crate) async fn ensure_built_in_place(
        &self,
        builder: Arc<dyn build::ComponentBuilder>,
        dir: &std::path::Path,
        force: bool,
    ) -> Option<String> {
        if !dir.join("Cargo.toml").is_file() {
            return None;
        }
        let name = plugin_name(dir);
        self.set_build_activity(&name, Some(BuildActivity::Running));
        if force {
            let _ = std::fs::remove_file(dir.join(".build-stamp"));
        }
        let outcome = crate::install::build_in_place(builder, dir).await;
        match outcome.as_ref().and_then(|o| o.error()) {
            Some(error) => {
                self.note_build_failure(&name, error);
                Some(error.to_string())
            }
            None => {
                self.set_build_activity(&name, None);
                None
            }
        }
    }

    /// The directory `name` is built in place from, when it is loaded from a
    /// cargo project with no other recorded source.
    ///
    /// A plugin that failed to load answers from its failure record: the
    /// directory is the same one, and "it did not load" is the usual reason
    /// to be rebuilding it.
    fn in_place_dir(&self, name: &str) -> Option<std::path::PathBuf> {
        let (source, dir) = self.source_of(name)?;
        if source.is_buildable() {
            return None;
        }
        dir.filter(|dir| discovery::is_in_place_project(dir))
    }

    /// Where `name` came from and where it sits on disk — for a loaded plugin
    /// from its record, for one that failed to load from the `.source` marker
    /// beside whatever was staged. `None` when it is neither.
    fn source_of(&self, name: &str) -> Option<(SourceRecord, Option<std::path::PathBuf>)> {
        if let Ok(loaded) = self.loaded.lock()
            && let Some(record) = loaded.iter().find(|r| r.name == name)
        {
            return Some((record.source.clone(), record.source_dir.clone()));
        }
        let failed = self.failed_load(name)?;
        // The marker first — it describes what is actually staged. With none
        // (a first build that never produced an artifact), what `init.rs`
        // declared this session.
        let source = match source_record::read(&failed.dir) {
            SourceRecord::Unknown => self
                .declared
                .lock()
                .ok()
                .and_then(|d| d.get(name).map(|(source, _)| source.clone()))
                .unwrap_or(SourceRecord::Unknown),
            marked => marked,
        };
        Some((source, Some(failed.dir)))
    }

    /// Record that `name`'s build failed, with its diagnostics.
    ///
    /// For the build paths that do not run through [`rebuild`](Self::rebuild)
    /// — the boot build of `init.rs` and of everything it `require`s. Those
    /// used to `warn!` and move on, so a build that failed *at boot* was the
    /// one build failure `:plugins` could not show: the row read `cached`
    /// (the previous artifact's state) or was missing altogether.
    pub(crate) fn note_build_failure(&self, name: &str, error: &str) {
        self.set_build_activity(name, Some(BuildActivity::Failed(error.to_string())));
    }

    fn set_build_activity(&self, name: &str, activity: Option<BuildActivity>) {
        if let Ok(mut map) = self.building.lock() {
            match activity {
                Some(a) => {
                    map.insert(name.to_string(), a);
                }
                None => {
                    map.remove(name);
                }
            }
            // Recount under the same lock the map was mutated under, so the
            // counter can never disagree with it.
            let running = map
                .values()
                .filter(|a| matches!(a, BuildActivity::Running))
                .count();
            self.building_count
                .store(running, std::sync::atomic::Ordering::Relaxed);
        }
        // Outside the lock, for the same reason as `record_failure`.
        self.publish_status_changed();
    }

    /// PM.8b: force a fresh build of `name` from its recorded source, then
    /// reload it.
    ///
    /// "Force" is the difference from an ordinary load: the build service
    /// short-circuits on a matching stamp, which is exactly what you do NOT
    /// want when a user pressed rebuild. The stamp is removed first so the
    /// build is unconditional — the user asked, not the staleness check.
    ///
    /// Returns the error when the rebuild could not happen or did not
    /// succeed, having left the plugin as it was. A failed rebuild never
    /// unloads a working plugin: PM.5's `StaleKept` keeps the old artifact,
    /// and this reloads from it.
    ///
    /// Blocking work runs on `spawn_blocking`; only the reload is awaited.
    pub async fn rebuild(&self, name: &str) -> Result<(), String> {
        // CG.10: one build of a plugin at a time.
        let _build = self.begin_build(name, "rebuild")?;
        // `init` compiles in place in the config dir and carries no buildable
        // `SourceRecord`, so the generic `rebuild_with` pipeline (stage-into-
        // cache, refuses a non-buildable source) cannot rebuild it — the
        // plugins view's `b` on the `init` row would fail with "no buildable
        // source". Route it to the in-place build the boot path and
        // `:reload-config` share, so `b` on `init` does the thing the user
        // pressed it for and surfaces the compiler error on failure.
        if name == INIT_PLUGIN_ID {
            return self.rebuild_init().await;
        }
        // The same is true of any plugin whose source sits beside its
        // manifest: no `SourceRecord`, nothing to resolve, and a perfectly
        // good cargo project to build. `b` on a plugin you are writing used
        // to answer "no buildable source (unknown)".
        if let Some(dir) = self.in_place_dir(name) {
            if let Some(error) = self
                .ensure_built_in_place(Arc::new(build::CargoComponentBuilder), &dir, true)
                .await
            {
                self.refresh_failure(name, &error);
                return Err(error);
            }
            return self
                .reload(name, TrustTier::UserInstalled)
                .await
                .map(|_| ())
                .map_err(|e| format!("rebuilt, but reload failed: {}", error_chain(&e)));
        }
        self.rebuild_with(name, resolve::RefreshPolicy::UseCache, "rebuild")
            .await
    }

    /// The plugins-view `b` on the `init` row (and `B` when it reaches `init`):
    /// build `init.rs` in place, reload, and reflect the build in the view's
    /// activity flag so the row reads `cached` on success or `build-failed` on
    /// failure. A build failure returns `Err` with the compiler diagnostics —
    /// even though the previous config keeps running — so the handler logs the
    /// detail to `*messages*` and the row flips to `build-failed`.
    async fn rebuild_init(&self) -> Result<(), String> {
        // The activity flag is `reload_config`'s to set: `:reload-config`
        // reaches the same build without passing through here, and it used
        // to leave the row reading `cached` over a build that had just failed.
        match self.reload_config().await {
            Ok(report) => match report.build {
                ConfigBuildStatus::BuildFailed(error) => Err(error),
                _ => Ok(()),
            },
            Err(err) => Err(error_chain(&err)),
        }
    }

    /// Bring `name` up to date with its upstream, then rebuild and reload it.
    ///
    /// The difference from [`Self::rebuild`] is one argument — the
    /// [`RefreshPolicy`](resolve::RefreshPolicy) the resolver runs under — but
    /// it is the whole verb: rebuild compiles the source you already have,
    /// update goes and gets a newer one first.
    ///
    /// What "newer" means is the source's to answer, and each kind
    /// answers it without any work here:
    ///
    /// | source | update |
    /// |---|---|
    /// | `Git { rev: None }` | fetch, move to the tracked head, rebuild |
    /// | `Git { rev: Some(_) }` | **declines** — a pin is the answer already |
    /// | `Local(_)` | rebuild; the directory IS the source, so it is always current |
    /// | `Prebuilt { url }` | re-download (the resolver fetches unconditionally) |
    /// | `Release { version: None }` | install the newest compatible release, if newer |
    /// | `Release { version: Some(_) }` | **declines** — the tag is a pin |
    ///
    /// The pinned arm declines rather than silently rebuilding, because those
    /// are different outcomes and a user who pinned a plugin and then pressed
    /// update is owed the reason nothing moved.
    pub async fn update(&self, name: &str) -> Result<(), String> {
        // CG.10: one build of a plugin at a time.
        let _build = self.begin_build(name, "update")?;
        let (source, _) = self
            .source_of(name)
            .ok_or_else(|| format!("`{name}` is not loaded"))?;
        if let Some(reason) = update_refusal(name, source.as_plugin_source().as_ref()) {
            return Err(reason);
        }
        self.rebuild_with(name, resolve::RefreshPolicy::Update, "update")
            .await
    }

    /// The body [`Self::rebuild`] and [`Self::update`] share.
    ///
    /// `verb` appears only in the error text for a failed task join, so the
    /// message names the thing the user actually pressed.
    async fn rebuild_with(
        &self,
        name: &str,
        policy: resolve::RefreshPolicy,
        verb: &str,
    ) -> Result<(), String> {
        let (source, dir) = self
            .source_of(name)
            .ok_or_else(|| format!("`{name}` is not loaded"))?;
        // Rebuilding compiles the source you have, so a downloaded plugin
        // (prebuilt, release) has nothing to rebuild. Updating fetches it
        // again, so for an update the gate is "has a source" instead.
        // Bundled ships with the editor and Unknown has nowhere to come
        // from: neither verb has anything to do for those.
        if policy == resolve::RefreshPolicy::UseCache && !source.is_buildable() {
            return Err(format!(
                "`{name}` has no buildable source ({})",
                source.label()
            ));
        }
        let Some(plugin_source) = source.as_plugin_source() else {
            return Err(format!(
                "`{name}` has no source to update from ({})",
                source.label()
            ));
        };
        let Some(user_root) = default_plugins_dir() else {
            return Err("no config directory for the plugin cache".to_string());
        };

        self.set_build_activity(name, Some(BuildActivity::Running));
        // Drop the stamp so the build is unconditional — see above.
        if let Some(dir) = &dir {
            let _ = std::fs::remove_file(dir.join(".build-stamp"));
        }

        let spec = pipeline::RequiredSpec {
            name: name.to_string(),
            source: plugin_source,
            enable_mode: None,
            pinned: false,
        };
        let cache_root = default_source_cache_dir();
        let install = tokio::task::spawn_blocking(move || {
            pipeline::install_required(
                &resolve::SystemGit,
                &resolve::HttpFetcher,
                &build::CargoComponentBuilder,
                &spec,
                &cache_root,
                &user_root,
                policy,
            )
        })
        .await
        .map_err(|e| format!("{verb} task failed: {e}"))?;

        match install {
            pipeline::Install::Ready {
                stale: Some(err), ..
            } => {
                self.note_build_failure(name, &err);
                self.refresh_failure(name, &err);
                Err(err)
            }
            pipeline::Install::Skipped { error, .. } => {
                self.note_build_failure(name, &error);
                self.refresh_failure(name, &error);
                Err(error)
            }
            pipeline::Install::Ready { .. } => {
                // Clear before the reload, not after: the reload republishes
                // status, and a row still reading `building…` after its build
                // finished is the kind of stuck indicator users stop trusting.
                self.set_build_activity(name, None);
                let tier = TrustTier::UserInstalled;
                self.reload(name, tier)
                    .await
                    .map(|_| ())
                    .map_err(|e| format!("rebuilt, but reload failed: {e}"))
            }
        }
    }

    /// PMF.14: act on the results of installing what `init.rs` `require`s.
    ///
    /// `require` declares the plugins the user wants; this reconciles that
    /// with what is loaded rather than loading every spec, which loaded each
    /// `require`d plugin by a second path into the directory the boot scan
    /// also walks.
    ///
    /// - [`RequirePhase::Boot`]: nothing is loaded here. The user-root scan
    ///   runs next and is the one loader for the directory; the `enable_mode`
    ///   requests come back to be applied after it
    ///   ([`enable_required_modes`](Self::enable_required_modes)).
    /// - [`RequirePhase::AfterBoot`] (a `:reload-config`, or init's watcher):
    ///   a plugin not loaded yet is loaded; a loaded one is reloaded only if
    ///   this install rebuilt it; anything else is left alone.
    ///
    /// A spec that produced nothing loadable is recorded for `:plugins`
    /// either way.
    pub async fn apply_required(
        &self,
        installs: Vec<pipeline::Install>,
        user_root: &std::path::Path,
        phase: RequirePhase,
    ) -> Vec<(String, String)> {
        let mut pending_modes = Vec::new();
        for install in installs {
            match install {
                pipeline::Install::Ready {
                    name,
                    stale,
                    enable_mode,
                    rebuilt,
                    ..
                } => {
                    if let Some(error) = stale {
                        tracing::warn!(
                            plugin = %name,
                            %error,
                            "plugin is running a previous build (rebuild failed)"
                        );
                        self.note_build_failure(&name, &error);
                    }
                    if phase == RequirePhase::Boot {
                        if let Some(mode) = enable_mode {
                            pending_modes.push((name, mode));
                        }
                        continue;
                    }
                    let dir = user_root.join(&name);
                    let tier = TrustTier::UserInstalled;
                    let outcome = if !self.is_loaded(&name) {
                        Some(self.load_path(&dir, tier).await)
                    } else if rebuilt {
                        Some(self.reload(&name, tier).await)
                    } else {
                        None
                    };
                    match outcome {
                        Some(Ok(id)) => {
                            tracing::info!(plugin = %name, id = id.0, "required plugin loaded");
                            // use-package's `enable-mode` sugar, only after a
                            // load that succeeded.
                            if let Some(mode) = enable_mode {
                                self.request_mode_enablement(&mode);
                            }
                        }
                        Some(Err(err)) => tracing::warn!(
                            plugin = %name,
                            error = %err,
                            "required plugin built but failed to load"
                        ),
                        None => tracing::debug!(
                            plugin = %name,
                            "required plugin already loaded and unchanged"
                        ),
                    }
                }
                pipeline::Install::Skipped { name, error } => {
                    tracing::warn!(plugin = %name, %error, "required plugin skipped");
                    // A plugin that never produced an artifact never reaches
                    // `load_path`, so nothing else records it.
                    self.record_failure(
                        &name,
                        &user_root.join(&name),
                        TrustTier::UserInstalled,
                        &error,
                    );
                }
            }
        }
        pending_modes
    }

    /// PMF.15/16: report, once every plugin has loaded, the options your
    /// configuration (`lattice.toml`, `init.rs`) set that no plugin registered — a misspelt name, or a plugin that did not
    /// load. `warn!`, so it reaches `*messages*`: without it the setting would
    /// simply never take effect, which is the silent failure holding them
    /// replaced (the unknown-option warning at the time of the set).
    pub fn report_unclaimed_options(&self) {
        for (name, source) in self.host.unclaimed_held_options() {
            let source = source.label();
            tracing::warn!(
                option = %name,
                source,
                "{source} sets `{name}`, but no loaded plugin declares that option \
                 — check the name, and `:plugins` for a plugin that failed to load"
            );
        }
    }

    /// PMF.14: apply the `enable_mode` requests [`apply_required`](Self::apply_required)
    /// deferred at boot, once the scan has loaded the plugins they belong to.
    /// A plugin that did not load gets none: there is no mode to enable.
    pub fn enable_required_modes(&self, pending: Vec<(String, String)>) {
        for (plugin, mode) in pending {
            if self.is_loaded(&plugin) {
                self.request_mode_enablement(&mode);
            }
        }
    }

    /// PM.7b: take the plugins declared via `require` so far, leaving the
    /// queue empty.
    ///
    /// Drained exactly once per boot by the install task. Draining rather than
    /// reading is what stops a second call from resolving, building and
    /// loading the same set twice.
    ///
    /// Both front-ends' declarations meet here, so this is where a plugin
    /// named by `init.rs` and `lattice.toml` is resolved to one spec
    /// ([`declare::merge_declared`]): `init.rs`'s.
    pub fn take_required(&self) -> Vec<pipeline::RequiredSpec> {
        let queue = self
            .required
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        declare::merge_declared(queue)
    }

    /// Queue `specs` for install and remember where each was declared.
    ///
    /// The one path both front-ends declare through. The queue is drained by
    /// [`take_required`](Self::take_required); the record of where each plugin
    /// came from outlives it, so `:plugins` can rebuild a plugin whose first
    /// install never staged anything. That record follows the precedence the
    /// drain applies: a `lattice.toml` declaration never replaces an
    /// `init.rs` one.
    pub fn declare(&self, by: DeclaredBy, specs: Vec<pipeline::RequiredSpec>) {
        if specs.is_empty() {
            return;
        }
        if let Ok(mut declared) = self.declared.lock() {
            for spec in &specs {
                let outranked = declared
                    .get(&spec.name)
                    .is_some_and(|(_, kept)| kept.outranks(by));
                if !outranked {
                    declared.insert(
                        spec.name.clone(),
                        (SourceRecord::from_plugin_source(&spec.source), by),
                    );
                }
            }
        }
        if let Ok(mut queue) = self.required.lock() {
            queue.extend(specs.into_iter().map(|spec| (by, spec)));
        }
    }

    /// Declare the release plugins in the `[plugins]` table of the
    /// configuration file at `config`, the user's `lattice.toml`.
    ///
    /// An entry that cannot be declared is logged and recorded under its id,
    /// so `:plugins` says why it is not there, with the file as its location.
    /// A missing or unparseable file declares nothing and says nothing here:
    /// the editor's config load reports a broken file.
    ///
    /// The file is remembered for [`reload_config`](Self::reload_config), and
    /// a re-read replaces what the previous read rejected: an entry the user
    /// fixed or deleted must not stay listed as broken.
    pub fn declare_from_config_file(&self, config: &std::path::Path) {
        if let Ok(mut remembered) = self.config_file.lock() {
            *remembered = Some(config.to_path_buf());
        }
        let cleared = self.failed.lock().is_ok_and(|mut failed| {
            let before = failed.len();
            failed.retain(|f| f.dir != config);
            failed.len() != before
        });
        if cleared {
            // Released above: a subscriber's first move is `failed_loads`.
            self.publish_status_changed();
        }
        let Some(declarations) = lattice_config::read_plugin_declarations(config) else {
            return;
        };
        let (specs, rejected) = declare::lower_declarations(declarations);
        for r in rejected {
            tracing::warn!(
                plugin = %r.id,
                file = %config.display(),
                "plugin not declared: {}",
                r.reason
            );
            self.record_failure(&r.id, config, TrustTier::UserInstalled, &r.reason);
        }
        if !specs.is_empty() {
            tracing::debug!(count = specs.len(), file = %config.display(), "plugins declared");
        }
        self.declare(DeclaredBy::LatticeToml, specs);
    }

    /// Which configuration file declared `name`, if one did. When both did,
    /// `init.rs`: the file whose declaration is the one installed.
    pub fn declared_by(&self, name: &str) -> Option<DeclaredBy> {
        self.declared
            .lock()
            .ok()
            .and_then(|d| d.get(name).map(|(_, by)| *by))
    }

    /// The install environment this loader was given, if any.
    pub(crate) fn install_env(&self) -> Option<InstallEnv> {
        self.env.install.clone()
    }

    /// Unload the plugin named `target` (its manifest id, or its numeric plugin
    /// id): abort its actor tasks and reverse every registry contribution via
    /// [`PluginTeardown`]. Returns the [`TeardownReport`] (what each surface
    /// removed), or `None` if no loaded plugin matched. **Synchronous** —
    /// teardown and `JoinHandle::abort` don't await — so an ex-command `apply`
    /// closure can call it directly. Idempotent per the teardown contract.
    pub fn unload(&self, target: &str) -> Option<TeardownReport> {
        // A parked plugin is not loaded, but asking to unload it means the
        // user no longer wants it to load when its requirements do.
        self.parked
            .lock()
            .expect("plugin-loader parked-set mutex poisoned")
            .retain(|(p, _)| p.manifest.id != target);
        // Dependents first, and parked rather than dropped: one left loaded
        // would hold contributions to options that are about to stop existing
        // and rows naming commands that no longer resolve. Parked, they load
        // again with this plugin, which is what makes a reload of it whole.
        let (name, dependents): (String, Vec<(String, Option<std::path::PathBuf>, TrustTier)>) = {
            let loaded = self
                .loaded
                .lock()
                .expect("plugin-loader loaded-set mutex poisoned");
            let name = loaded
                .iter()
                .find(|r| record_matches(r, target))?
                .name
                .clone();
            let dependents = loaded
                .iter()
                .filter(|r| r.manifest.requires.contains(&name))
                .map(|r| (r.name.clone(), r.source_dir.clone(), r.tier))
                .collect();
            (name, dependents)
        };
        for (dependent, dir, tier) in dependents {
            let _ = self.unload(&dependent);
            let Some(dir) = dir else { continue };
            match discovery::load_one(&dir) {
                Ok(Some(plugin)) => {
                    let reason = format!("waiting for `{name}`, which is not loaded");
                    self.record_failure(&plugin.manifest.id, &dir, tier, &reason);
                    self.park(plugin, tier);
                }
                Ok(None) | Err(_) => tracing::debug!(
                    plugin = %dependent,
                    dir = %dir.display(),
                    "dependent unloaded and not re-readable; not parked"
                ),
            }
        }
        let record = {
            let mut loaded = self
                .loaded
                .lock()
                .expect("plugin-loader loaded-set mutex poisoned");
            let pos = loaded.iter().position(|r| record_matches(r, target))?;
            loaded.remove(pos)
        };

        // The running-actor half: abort the detached seam tasks (picker / events
        // / completion). The registry half is the `PluginTeardown` below.
        for task in &record.tasks {
            task.abort();
        }
        let report = self.run_teardown(&record.teardown);
        if let Some(sink) = &self.env.meta_sink {
            sink.unregister_plugin(record.id.0);
        }
        // PO.1/PO.5: reclaim this plugin's boundary-trace state (its per-plugin
        // ring, gate override, and hot-path gate). ids are monotonic, so without
        // this every unload/reload would leak a ring — the global ring keeps the
        // historical records. The tracer lock is poison-tolerant, so this never
        // fails the unload.
        if let Some(tracer) = &self.env.tracer {
            tracer.forget_plugin(record.id.0);
        }
        // LH.0.5: and its output buffers, which are owned by NAME — a plugin
        // that is gone must not keep a name another could use.
        self.host.forget_plugin_output(&record.name);
        // And its placement rules, which it published under that name.
        self.host.withdraw_placement_rules(&record.name);
        // CI.1: announce the unload AFTER teardown reversed every contribution, so
        // a handler tears down its own dependent setup against a plugin that's
        // already gone from the registries.
        if let Some(bus) = &self.env.bus {
            bus.publish(lattice_protocol::Event::PluginUnloaded {
                name: record.name.clone(),
                id: record.id.0,
            });
        }
        tracing::info!(
            plugin = %record.name,
            id = record.id.0,
            ?report,
            "plugin unloaded"
        );
        Some(report)
    }

    /// Reload the plugin named `target`: [`unload`](Self::unload) it, then
    /// re-[`load_path`](Self::load_path) from its recorded source directory —
    /// minting a fresh `Store` with a fresh, untripped `Quarantine` (the reload
    /// contract, teardown.rs §"Why no reload method"). A plugin that is not
    /// loaded because its load FAILED is tried again, from where it failed and
    /// at the tier it failed at. Errors if `target` names
    /// no loaded plugin ([`NotLoaded`](PluginLoaderError::NotLoaded)) or it has
    /// no on-disk source ([`NotReloadable`](PluginLoaderError::NotReloadable)).
    pub async fn reload(
        &self,
        target: &str,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        // Unload and load as one step, so no scan sees the gap between them.
        let _serial = self.load_ops.lock().await;
        // Capture the source dir before unloading (unload removes the record).
        let dir = {
            let loaded = self
                .loaded
                .lock()
                .expect("plugin-loader loaded-set mutex poisoned");
            match loaded.iter().find(|r| record_matches(r, target)) {
                Some(record) => Some(
                    record
                        .source_dir
                        .clone()
                        .ok_or_else(|| PluginLoaderError::NotReloadable(record.name.clone()))?,
                ),
                None => None,
            }
        };
        let Some(dir) = dir else {
            // Not loaded — but if it TRIED to load, reloading it means trying
            // again: there is nothing to unload, and the record knows where it
            // lives and the tier it loads at (the caller's `tier` describes a
            // plugin that was running, which this one never was).
            let failed = self
                .failed_load(target)
                .ok_or_else(|| PluginLoaderError::NotLoaded(target.to_string()))?;
            return self.load_path_serialised(&failed.dir, failed.tier).await;
        };
        self.unload(target);
        self.load_path_serialised(&dir, tier).await
    }

    /// Load the `init` config if it isn't loaded, or reload it if it is — the
    /// idempotent "make init reflect what's on disk" the auto-reload watcher
    /// (PL8.D.4) fires on every change to `<config>/lattice/init/`. First good
    /// build loads; a rebuild reloads (unbinding the old keymaps / commands and
    /// re-applying); a *broken* rebuild leaves `init` unloaded (reload unloads
    /// before it fails to re-load), which the next good build heals — `is_loaded`
    /// is then false, so this loads rather than reloads. Errors propagate for the
    /// caller to log; never panics.
    pub async fn sync_init(
        &self,
        init_dir: &std::path::Path,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        // PMF.15: init.rs declares the values it holds for plugins' options
        // afresh as it loads; a line the user deleted must not keep applying.
        self.host.clear_held_options();
        let loaded = if self.is_loaded(INIT_PLUGIN_ID) {
            self.reload(INIT_PLUGIN_ID, tier).await
        } else {
            self.load_path(init_dir, tier).await
        }?;
        // PMF.14: the reloaded init.rs has declared its `require`s again.
        // Reconcile them now — a plugin added since boot is installed and
        // loaded, a rebuilt one reloaded, an unchanged one left alone —
        // rather than leaving them recorded and unread until the next restart.
        crate::install::run_required(self, RequirePhase::AfterBoot).await;
        Ok(loaded)
    }

    /// The `source_dir` of the loaded `init` plugin, if it is loaded — the dir
    /// `reload_config` rebuilds and reloads from. `None` before init's first
    /// load (the caller then falls back to [`default_init_dir`](crate::default_init_dir)).
    fn init_source_dir(&self) -> Option<std::path::PathBuf> {
        let loaded = self.loaded.lock().ok()?;
        loaded
            .iter()
            .find(|r| r.name == INIT_PLUGIN_ID)?
            .source_dir
            .clone()
    }

    /// Rebuild the user's `init.rs` **in place**, then (re)load it — the
    /// source → artifact step `:reload-config` and the plugins view's
    /// rebuild-of-`init` need and that the bare artifact reload
    /// ([`reload`](Self::reload) / [`load_path`](Self::load_path)) cannot do.
    ///
    /// This mirrors the boot path ([`install::build_init`](crate::install) +
    /// [`sync_init`](Self::sync_init)). Before it existed, `:reload-config`
    /// re-instantiated the **stale** on-disk `init.wasm`, so an edited option
    /// (e.g. `tabstop`) took effect only after a full restart — the one path
    /// that recompiled. `init`'s `SourceRecord` is `Unknown` (it is discovered
    /// directly, never "installed", so it has no `.source` marker) and it
    /// compiles in place rather than staging into the plugin cache, so it
    /// cannot go through the generic [`rebuild_with`](Self::rebuild_with)
    /// pipeline — hence this dedicated seam.
    ///
    /// Loads at the [`Bundled`](TrustTier::Bundled) tier the boot path uses —
    /// the user's own config is trusted, not a third-party plugin.
    ///
    /// A build failure with a previous artifact present keeps the last good
    /// config running and reports [`ConfigBuildStatus::BuildFailed`] with the
    /// compiler error (an `Ok` whose [`applied_new_config`] is `false`); a build
    /// failure with **no** previous artifact surfaces as `Err` — there is
    /// nothing to load.
    ///
    /// [`applied_new_config`]: ReloadConfigReport::applied_new_config
    pub async fn reload_config(&self) -> Result<ReloadConfigReport, PluginLoaderError> {
        // Rebuild exactly what is loaded: prefer the loaded `init` record's own
        // source dir (which `sync_init` → `reload` reloads from), so the build
        // target and the reload target can never diverge; fall back to the
        // default config dir for the first load (init not yet loaded).
        let init_dir = self
            .init_source_dir()
            .or_else(crate::default_init_dir)
            .ok_or_else(|| {
                PluginLoaderError::Discovery(
                    "no config directory for init.rs (set XDG_CONFIG_HOME / HOME)".to_string(),
                )
            })?;
        self.reload_config_at(&init_dir).await
    }

    /// [`reload_config`](Self::reload_config) with `init_dir` as the user's
    /// `init.rs` directory.
    ///
    /// The `[plugins]` table of the file boot declared from is read again
    /// first, so a plugin added to `lattice.toml` since is installed by the
    /// same reconcile as `init.rs`'s. With no `init.rs` in `init_dir` that
    /// reconcile is the whole reload: a user configured by `lattice.toml`
    /// alone is not reported an `init` failure for a file they never wrote.
    pub async fn reload_config_at(
        &self,
        init_dir: &std::path::Path,
    ) -> Result<ReloadConfigReport, PluginLoaderError> {
        let config_file = self.config_file.lock().ok().and_then(|f| f.clone());
        if let Some(config) = config_file {
            self.declare_from_config_file(&config);
        }
        if !init_present(init_dir) {
            crate::install::run_required(self, RequirePhase::AfterBoot).await;
            return Ok(ReloadConfigReport {
                id: None,
                build: ConfigBuildStatus::NoInit,
            });
        }
        let init_dir = init_dir.to_path_buf();
        // Compile source → artifact in place first (the step reload cannot do).
        self.set_build_activity(INIT_PLUGIN_ID, Some(BuildActivity::Running));
        let outcome = crate::install::build_init(&init_dir).await;
        let build = match &outcome {
            // No cargo project: a hand-built init.wasm is loaded as-is.
            None => ConfigBuildStatus::HandBuilt,
            Some(o) => match o.error() {
                // A `Fresh` build recompiled; a `Cached` one was already current.
                None => {
                    if matches!(o, crate::build::BuildOutcome::Fresh { .. }) {
                        ConfigBuildStatus::Rebuilt
                    } else {
                        ConfigBuildStatus::AlreadyCurrent
                    }
                }
                // `StaleKept` / `Failed`: the build failed. If a previous
                // artifact survived (`StaleKept`) `sync_init` reloads it below;
                // if not (`Failed`, no artifact) the load errors and the `?`
                // propagates — either way the user gets the compiler error.
                Some(error) => ConfigBuildStatus::BuildFailed(error.to_string()),
            },
        };
        // Settle the flag BEFORE the reload: the reload republishes status,
        // and the row must not read `building…` over a build that is done.
        match &build {
            ConfigBuildStatus::BuildFailed(error) => self.note_build_failure(INIT_PLUGIN_ID, error),
            _ => self.set_build_activity(INIT_PLUGIN_ID, None),
        }
        match self.sync_init(&init_dir, TrustTier::Bundled).await {
            Ok(id) => Ok(ReloadConfigReport {
                id: Some(id),
                build,
            }),
            Err(err) => {
                // Nothing loaded. With a failed build behind it, the build's
                // diagnostics are the cause and the load error ("no .wasm in
                // this directory") is only its consequence — and that
                // consequence is the one failure `load_path` declines to
                // record, so without this the config would be absent from
                // `:plugins` entirely.
                let detail = match &build {
                    ConfigBuildStatus::BuildFailed(error) => error.clone(),
                    _ => error_chain(&err),
                };
                self.note_build_failure(INIT_PLUGIN_ID, &detail);
                self.record_failure(INIT_PLUGIN_ID, &init_dir, TrustTier::Bundled, &detail);
                Err(err)
            }
        }
    }

    /// Spawn [`reload_config`](Self::reload_config) on the runtime and report the
    /// detailed result to `*messages*`: `info!` when the edited config applied,
    /// `warn!` when the build failed but the previous config still runs, `error!`
    /// when `init` did not load at all. The ex-command's `apply` returns
    /// immediately (it must not block the dispatch path); this is where the
    /// success/failure detail the user asked for lands.
    ///
    /// `info!` / `warn!` / `error!` route to `*messages*` via `MessagesLayer`
    /// (the one-shot, user-actionable log-level rule), so the compiler error on
    /// a failed rebuild is visible to `:messages` without a keypress.
    pub fn spawn_reload_config(self: &Arc<Self>) {
        let Some(runtime) = self.env.runtime.clone() else {
            tracing::warn!("no runtime wired; :reload-config cannot run");
            return;
        };
        let this = Arc::clone(self);
        runtime.spawn(async move {
            match this.reload_config().await {
                Ok(report) if report.applied_new_config() => {
                    tracing::info!(id = ?report.id, "{}", report.summary());
                }
                Ok(report) => {
                    // Build failed; the previous config is still running.
                    tracing::warn!(id = ?report.id, "{}", report.summary());
                }
                Err(err) => tracing::error!(
                    error = %error_chain(&err),
                    "config reload FAILED — init.rs did not load"
                ),
            }
        });
    }

    /// Reverse a plugin's registry contributions against the live registries.
    /// The `ArcSwap`-held registries (command / picker / mode) are RCU'd —
    /// snapshot-clone → `&mut` → [`PluginTeardown::unload`] → store — while the
    /// `Arc`-shared interior-mutable ones (config / keymap / bus) pass by
    /// reference. A missing registry handle (a partially-wired test loader)
    /// downgrades to a logged no-op reversal, never a panic.
    fn run_teardown(&self, teardown: &PluginTeardown) -> TeardownReport {
        // CR.3: the help registry is reversed FIRST, and deliberately outside
        // the all-or-nothing `let-else` below.
        //
        // Two reasons. It lives in `lattice-help`, so `PluginTeardown::unload`
        // — which is in `lattice-plugin-host` — cannot touch it without
        // pulling that crate across the boundary for one field. And it shares
        // nothing with the handles the `let-else` demands, so gating it on
        // them would mean an under-wired loader leaves a plugin's `:help`
        // pages behind after `:plugin-unload` reported success. Stale docs
        // for code that is gone is a worse failure than the partial teardown
        // that caused it, and a quieter one.
        // Over EVERY seam id — `help` is rarely a plugin's first seam, and
        // reversing only `plugin_id` is what left `auto-pair`'s pages behind.
        let provenances = teardown.provenances();
        let mut help_topics_removed = 0;
        if let Some(help_h) = self.env.help_topics.as_ref() {
            help_h.rcu(|current| {
                let mut next = (**current).clone();
                help_topics_removed = 0;
                for id in &provenances {
                    help_topics_removed += next.unregister_plugin(id.0 as u64);
                }
                Arc::new(next)
            });
        }
        // LG.3c: same placement and reasoning as `help` above, with one
        // difference worth noting — the language registry is process-global,
        // so unlike every other registry here there is no handle that can be
        // absent and therefore no way for this to be silently skipped by an
        // under-wired loader. Leaving a language registered would be worse
        // than stale docs: a buffer would keep claiming a grammar its plugin
        // no longer provides.
        let languages_removed: usize = provenances
            .iter()
            .map(|id| lattice_syntax::plugin_lang::unregister_plugin(id.0 as u64))
            .sum();
        // CR.4: same placement, same reasoning — plus one of its own. Leaving
        // a plugin's section registered after unload would keep calling a
        // guest whose plugin is gone on every compose.
        let mut dashboard_sections_removed = 0;
        if let Some(dash_h) = self.env.dashboard_sections.as_ref() {
            dash_h.rcu(|current| {
                let mut next = (**current).clone();
                dashboard_sections_removed = 0;
                for id in &provenances {
                    dashboard_sections_removed += next.unregister_plugin(id.0 as u64);
                }
                Arc::new(next)
            });
        }
        // TR.2b: same placement and reasoning as `help` above — the registry is
        // `Arc`-shared with interior mutability rather than one of the `&mut`
        // snapshots below, and leaving a name registered would be worse than
        // stale docs: the entry holds a client whose actor has ended, so the
        // chord would report a host error rather than "unknown source".
        let mut transient_sources_removed = 0;
        if let Some(tr_h) = self.env.transient_registry.as_ref() {
            for name in &teardown.transient_sources {
                if tr_h.unregister(name) {
                    transient_sources_removed += 1;
                }
            }
        }
        // AT.5c: same placement and reasoning as `transient` above. Left
        // registered, the model would keep being offered tools whose actor has
        // ended, and every call would fail.
        let mut llm_tools_removed = 0;
        if let (Some(tools), Some(name)) = (self.env.plugin_tools.as_ref(), &teardown.llm_tools) {
            llm_tools_removed = usize::from(tools.unregister(name));
        }
        // MV.1: same placement and reasoning as `help` and `transient` above,
        // and it is a correctness point rather than tidiness. The guard below
        // is all-or-nothing — a missing command registry skips the ENTIRE
        // unload — and a command registry is not a precondition for reversing a
        // VIEW registration. Leaving one registered is worse than stale docs:
        // `ProviderViewRegistry::register` refuses rather than replaces, so a
        // reload would hit `false` against the plugin's own dead opener and its
        // views would come back permanently broken.
        if let Some(pv_h) = self.env.provider_view_registry.as_ref() {
            for name in &teardown.provider_views {
                pv_h.unregister(name);
            }
        }
        let (
            Some(cmd_h),
            Some(pick_h),
            Some(mode_h),
            Some(config),
            Some(keymap),
            Some(bus),
            Some(deco_h),
            Some(ctx_h),
            Some(theme_h),
            Some(parsers_h),
        ) = (
            self.env.command_registry.as_ref(),
            self.env.picker_registry.as_ref(),
            self.env.mode_registry.as_ref(),
            self.env.config_registry.as_ref(),
            self.env.keymap.as_ref(),
            self.env.bus.as_ref(),
            self.env.decoration_registry.as_ref(),
            self.env.context_registry.as_ref(),
            self.env.theme_registry.as_ref(),
            self.env.parser_factories.as_ref(),
        )
        else {
            tracing::warn!(
                "plugin teardown skipped: loader missing a registry handle (partial unload)"
            );
            return TeardownReport {
                help_topics: help_topics_removed,
                dashboard_sections: dashboard_sections_removed,
                languages: languages_removed,
                transient_sources: transient_sources_removed,
                llm_tools: llm_tools_removed,
                ..TeardownReport::default()
            };
        };

        // Owned snapshots of the ArcSwap registries for the `&mut` unload needs.
        let mut commands = (**cmd_h.load()).clone();
        let mut pickers = (**pick_h.load()).clone();
        let mut modes = (**mode_h.load()).clone();
        let mut decorations = (**deco_h.load()).clone();
        let mut contexts = (**ctx_h.load()).clone();
        let report = {
            let mut media_reg = self
                .env
                .media_registry
                .as_ref()
                .map(|r| (**r.load()).clone())
                .unwrap_or_default();
            let mut agenda_reg = self
                .env
                .agenda_registry
                .as_ref()
                .map(|r| (**r.load()).clone())
                .unwrap_or_default();
            let mut reg = TeardownRegistries {
                // Reversed ABOVE the guard, not here — see the comment there.
                provider_views: None,
                media: &mut media_reg,
                agenda: &mut agenda_reg,
                commands: &mut commands,
                pickers: &mut pickers,
                modes: &mut modes,
                keymap,
                config,
                bus,
                decorations: &mut decorations,
                contexts: &mut contexts,
                theme: &**theme_h,
                // SG.3a: NOT part of the guard tuple above, for the same
                // reason as `modeline` below — a sign registry is not a
                // precondition for reversing a config option, and making it
                // one would turn every unload in a harness without one into a
                // silent no-op.
                signs: self.env.sign_registry.as_ref(),
                // OC.3: NOT part of the guard tuple above. That tuple is
                // all-or-nothing — a missing handle skips the ENTIRE unload —
                // and a modeline is not a precondition for reversing a config
                // option. `WiredSeams::all()` is where its absence is caught.
                modeline: self.env.modeline.as_ref(),
                // CM.6b: RCU'd inside `unload` (it holds the `ArcSwap`
                // handle directly rather than a `&mut` snapshot), because a
                // compilation run may be reading it concurrently and the
                // common case removes nothing at all.
                parsers: parsers_h,
            };
            let report = teardown.unload(&mut reg);
            // The media / agenda snapshots are `&mut` clones, so the reversal
            // has to be published back the same way the ArcSwap registries
            // below are. Missing this is how an unloaded producer keeps
            // contributing until the next reload.
            if let Some(h) = self.env.media_registry.as_ref() {
                h.store(Arc::new(media_reg));
            }
            if let Some(h) = self.env.agenda_registry.as_ref() {
                h.store(Arc::new(agenda_reg));
            }
            report
        };
        // Publish the reversed snapshots (RCU store).
        cmd_h.store(Arc::new(commands));
        pick_h.store(Arc::new(pickers));
        mode_h.store(Arc::new(modes));
        deco_h.store(Arc::new(decorations));
        ctx_h.store(Arc::new(contexts));
        let mut report = report;
        report.help_topics = help_topics_removed;
        report.transient_sources = transient_sources_removed;
        report.llm_tools = llm_tools_removed;
        report.languages = languages_removed;
        report.dashboard_sections = dashboard_sections_removed;
        report
    }

    /// Drain the picker seam: spawn the source actor, fetch its spec, register
    /// the `WasmPickerSource` into the picker registry by copy-on-write RCU, and
    /// spawn the actor's `run` loop on the runtime. Records the actor task +
    /// source id on `record` for teardown (PL8.C).
    async fn drain_picker(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("picker-source"))?;
        let runtime = self
            .env
            .runtime
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("picker-source"))?;
        let registry = self
            .env
            .picker_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("picker-source"))?;

        let (client, actor) = self
            .host
            .spawn_picker_source(
                component,
                manifest,
                tier,
                PluginBudget::default(),
                bus,
                // OR.6: a source reads options to decide what it offers. Absent,
                // `get-option` answers `none` on this store and a
                // configuration-driven source reports itself unconfigured.
                self.env.config_registry.as_ref(),
            )
            .await?;

        // Drive the actor's request loop on the multi-thread runtime FIRST —
        // `connect_all` below issues a `register-picker-sources()` guest call
        // over the client channel, which the actor must be running to answer
        // (else the await deadlocks). PO.2: attach the boundary tracer so the
        // actor emits a trace record per guest call (a no-op when unwired).
        let actor = actor.with_tracer(self.env.tracer.clone());
        // The host-issued id, captured before `client` moves into the
        // registration call — a plugin that declares NO sources still loaded,
        // and still has an identity to report.
        let plugin_id = client.id();
        let task = runtime.spawn(actor.run());

        // OR.5b: registration is a guest call that may declare SEVERAL sources.
        // A trapping registration fails loudly rather than registering broken
        // sources; an empty list registers nothing, which is what a plugin that
        // declared nothing asked for.
        let sources = WasmPickerSource::connect_all(client).await?;
        let id = plugin_id;
        // Own the ids for the teardown tokens before the sources move into the
        // generators below.
        let source_ids: Vec<String> = sources.iter().map(|s| s.spec().id.to_string()).collect();

        // Copy-on-write RCU into the wait-free registry: clone the current
        // snapshot, add every source, publish. Concurrent picker-open readers
        // keep seeing the old snapshot until the store lands — no lock on their
        // path. ONE rcu for the whole batch, so a plugin's sources appear
        // together rather than one snapshot at a time.
        let generators: Vec<Arc<dyn PickerSourceGenerator>> = sources
            .into_iter()
            .map(|s| Arc::new(s) as Arc<dyn PickerSourceGenerator>)
            .collect();
        registry.rcu(|current| {
            let mut next = (**current).clone();
            for generator in &generators {
                next.register_generator(generator.clone());
            }
            Arc::new(next)
        });

        record.tasks.push(task);
        // Teardown tokens: the picker registry unregisters each source by id.
        record.teardown.picker_sources.extend(source_ids);
        Ok(id)
    }

    /// MV.1 — drain the multibuffer-view seam: spawn the view actor, ask the
    /// guest which views it owns, and register a provider-view opener for each.
    ///
    /// ## Why the opener is sync and the build is not
    ///
    /// `ProviderViewOpener` is a synchronous closure called on the dispatch
    /// path; `build` is an async guest call that may read files. So the opener
    /// seats an empty view with an in-progress headerline and returns, and a
    /// spawned task awaits the guest and fills it — `providers/agenda.rs`'s
    /// shape, for its reason: a plugin's file reads must never land on the
    /// dispatch path.
    ///
    /// The fill publishes `MultibufferExcerptsReady`, which has a wake wired.
    /// Without it the rows would sit until the user happened to press a key,
    /// and the symptom would read as a rendering bug rather than a missing
    /// wake — the bug class this codebase has re-introduced repeatedly.
    async fn drain_multibuffer_views(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("multibuffer-view-source"))?;
        let runtime = self
            .env
            .runtime
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("multibuffer-view-source"))?;
        let providers = self
            .env
            .provider_view_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("multibuffer-view-source"))?;
        let mb_registry = self
            .env
            .multibuffer_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("multibuffer-view-source"))?;

        let (client, actor) = self
            .host
            .spawn_multibuffer_view_source(
                component,
                manifest,
                tier,
                PluginBudget::default(),
                bus,
                self.env.config_registry.as_ref(),
            )
            .await?;

        // Drive the actor FIRST — `register_views` is a guest call over the
        // client channel, which the actor must be running to answer.
        let actor = actor.with_tracer(self.env.tracer.clone());
        let plugin_id = client.id();
        let task = runtime.spawn(actor.run());

        let specs = client.register_views().await?;

        // SECURITY: the plugin's effective fs grant, resolved once for the
        // whole drain.
        //
        // An excerpt names a PATH the guest chose, and the host reads it to
        // build the source document. Without this, a plugin holding no fs
        // capability at all could name `/etc/passwd` — or a symlink pointing
        // there — and have the host read it into a buffer on its behalf. The
        // authorizer's own rule is that guest-named paths are checked at the
        // BOUNDARY, where provenance is still known; by the time an excerpt
        // reaches `lattice-multibuffer` the host no longer knows which plugin
        // asked, exactly as `EffectAuthorizer` documents for `WriteToFile`.
        let grant = self.host.grant_for(manifest, tier).grant;

        for spec in specs {
            let native = lattice_multibuffer::providers::plugin_view::PluginViewSpec {
                id: spec.id.clone(),
                doc: spec.doc.clone(),
                buffer_name: spec.buffer_name.clone(),
                view_mode: spec.view_mode.clone(),
                reuse: spec.reuse,
            };
            // MV.3: a `scan` view is driven by the host's walk over the
            // registered `scanned-excerpt-source`s — the agenda's machinery,
            // now parameterised by identity rather than by module constants. A
            // `pull` view calls the guest's `build`.
            let is_pull = matches!(
                spec.input,
                lattice_plugin_host::lattice::plugin_host::types::MultibufferViewInput::Pull
            );

            let client = client.clone();
            let grant = grant.clone();
            let mb = (*mb_registry).clone();
            let bus = (*bus).clone();
            let runtime = runtime.clone();
            let view_id = spec.id.clone();
            // The view this opener made last time, so `reuse` re-enters its OWN
            // buffer rather than resolving a guest-chosen name — which would
            // let a plugin declare `*agenda*` and take over someone else's view.
            let last_view: Arc<std::sync::Mutex<Option<lattice_core::BufferId>>> =
                Arc::new(std::sync::Mutex::new(None));
            let opener: lattice_mode::ProviderViewOpener = Arc::new(
                move |activator: &mut dyn lattice_mode::ModeActivator,
                      args: &lattice_grammar::Args| {
                    // A scan view IS the agenda's shape, so it takes the
                    // agenda's opener with this view's identity. Nothing about
                    // the walk, the sort or the grouping differs — only who
                    // named the view.
                    if !is_pull {
                        return lattice_multibuffer::providers::scan_view::open_scan_view(
                            activator,
                            &lattice_multibuffer::providers::scan_view::ScanViewIdentity {
                                provider: native.id.clone(),
                                buffer_name: native.buffer_name.clone(),
                                view_mode: native.view_mode.clone(),
                                no_rows_message: "no plugin provides rows for it".to_string(),
                            },
                            args,
                        );
                    }
                    let previous = last_view.lock().ok().and_then(|g| *g);
                    let outcome = lattice_multibuffer::providers::plugin_view::open_plugin_view(
                        activator, &native, previous,
                    );
                    let lattice_mode::ProviderViewOutcome::Opened { view, .. } = outcome else {
                        return outcome;
                    };
                    if let Ok(mut slot) = last_view.lock() {
                        *slot = Some(view);
                    }
                    let args: Vec<String> = match args {
                        lattice_grammar::Args::String(s) if !s.trim().is_empty() => {
                            vec![s.trim().to_string()]
                        }
                        // Only the string-shaped values carry through: a view's
                        // args are names and paths, and a bool or an int in the
                        // list is a caller error rather than something to
                        // stringify into a filter the guest will not recognise.
                        lattice_grammar::Args::List(items) => items
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect(),
                        _ => Vec::new(),
                    };
                    let client = client.clone();
                    let grant = grant.clone();
                    let mb = mb.clone();
                    let bus = bus.clone();
                    let view_id = view_id.clone();
                    runtime.spawn(async move {
                        match client.build(view_id.clone(), args).await {
                            Ok(Ok(result)) => {
                                let spec_for_fill =
                                    lattice_multibuffer::providers::plugin_view::PluginViewSpec {
                                        id: view_id,
                                        doc: String::new(),
                                        buffer_name: String::new(),
                                        view_mode: None,
                                        reuse: true,
                                    };
                                lattice_multibuffer::providers::plugin_view::fill_plugin_view(
                                    &mb,
                                    Some(&bus),
                                    view,
                                    &spec_for_fill,
                                    convert_view_result(result, &grant),
                                );
                            }
                            // The guest's own words — the host has no vocabulary
                            // for "nothing links here yet".
                            Ok(Err(message)) => {
                                lattice_multibuffer::providers::plugin_view::decline_plugin_view(
                                    &mb,
                                    Some(&bus),
                                    view,
                                    &format!("{view_id}: {message}"),
                                );
                            }
                            Err(error) => {
                                lattice_multibuffer::providers::plugin_view::decline_plugin_view(
                                    &mb,
                                    Some(&bus),
                                    view,
                                    &format!("{view_id}: {error}"),
                                );
                            }
                        }
                    });
                    outcome
                },
            );

            if !providers.register(&spec.id, opener) {
                // An id a NATIVE provider already owns. Refused with both names
                // — and the guest's OTHER views still register, because one bad
                // name must not cost a plugin its whole contribution.
                tracing::warn!(
                    plugin = %manifest.id,
                    view = %spec.id,
                    "multibuffer view id is already registered; this view is unreachable"
                );
                continue;
            }
            record.teardown.provider_views.push(spec.id.clone());
        }

        record.tasks.push(task);
        Ok(plugin_id)
    }

    /// TR.2b — drain the transient seam: spawn the menu actor, ask the guest for
    /// the name it registers under, and install a `register_async` builder into
    /// the editor's `TransientSourceRegistry`. Records the actor task + the
    /// menu name on `record` for teardown.
    ///
    /// The `id()` call happens ONCE, here, because it keys the registry entry
    /// and cannot change. `build` is called per open — that is the point of the
    /// seam, and it is what makes a plugin menu context-aware the way magit's
    /// dispatch is.
    async fn drain_transient(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("transient-source"))?;
        let runtime = self
            .env
            .runtime
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("transient-source"))?;
        let registry = self
            .env
            .transient_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("transient-source"))?;
        // The builder resolves each row's command NAME at build time, so it
        // needs the live registry rather than a snapshot taken here — a menu
        // opened later must see commands registered later.
        let commands = self
            .env
            .command_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("transient-source"))?;

        let (client, actor) = self
            .host
            .spawn_transient_source(
                component,
                manifest,
                tier,
                PluginBudget::default(),
                bus,
                self.env.config_registry.as_ref(),
            )
            .await?;

        // Drive the actor's request loop FIRST — `menu_id()` below is a guest
        // call over the client channel, which the actor must be running to
        // answer (else the await deadlocks). Same ordering as `drain_picker`.
        let actor = actor.with_tracer(self.env.tracer.clone());
        let id = client.id();
        let task = runtime.spawn(actor.run());

        // A menu with no name has nothing to register under, so a failed or
        // blank `id()` fails the drain loudly rather than registering an
        // unreachable menu.
        let name = self.host_transient_name(&client, &manifest.id).await?;

        registry.register_async(
            name.clone(),
            lattice_plugin_host::transient_builder(
                client,
                (*commands).clone(),
                manifest.id.clone(),
            ),
        );

        record.tasks.push(task);
        record.teardown.transient_sources.push(name.clone());
        tracing::debug!(
            plugin = %manifest.id,
            menu = %name,
            "transient plugin registered its menu"
        );
        Ok(id)
    }

    /// AT.5c: drain the `llm-tools` seam. Spawn the plugin's tool actor, adapt
    /// its client to lattice-ai's `ToolPlugin`, and offer its tools under the
    /// plugin's id. Whether they ask is decided here, from the grant the plugin
    /// was actually given (after its trust tier), never from the plugin.
    ///
    /// A refused registration (the name is lattice's own, an MCP server's or
    /// another plugin's) does not fail the load: the plugin's other seams still
    /// work, the refusal is warned and listed, and the client is dropped,
    /// which ends the actor.
    async fn drain_llm_tools(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("llm-tools"))?;
        let runtime = self
            .env
            .runtime
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("llm-tools"))?;
        let tools = self
            .env
            .plugin_tools
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("llm-tools"))?;

        let (client, actor) = self
            .host
            .spawn_llm_tools(
                component,
                manifest,
                tier,
                PluginBudget::default(),
                bus,
                self.env.config_registry.as_ref(),
            )
            .await?;
        // The actor first: registering lists the tools, which is a guest call
        // the running actor must answer.
        let id = client.id();
        let task = runtime.spawn(actor.with_tracer(self.env.tracer.clone()).run());
        record.tasks.push(task);

        let grant = llm_tools::grant(&self.host.grant_for(manifest, tier).grant);
        let plugin = Arc::new(llm_tools::ClientPlugin::new(client, manifest.id.clone()));
        tracing::debug!(plugin = %manifest.id, ?grant, "plugin offers llm tools");
        // A refusal is already warned and listed by `register`.
        if tools.register(&manifest.id, plugin, grant).await.is_ok() {
            record.teardown.llm_tools = Some(manifest.id.clone());
        }
        Ok(id)
    }

    /// Ask a transient guest for its menu name, rejecting a blank one.
    ///
    /// Split out so the failure reads as one sentence at the call site: a blank
    /// name would register a menu `Effect::OpenTransient` could never address,
    /// which is a plugin that loads "successfully" and contributes nothing.
    async fn host_transient_name(
        &self,
        client: &lattice_plugin_host::TransientClient,
        plugin: &str,
    ) -> Result<String, PluginLoaderError> {
        let name = client.menu_id().await?;
        let trimmed = name.trim();
        if trimmed.is_empty() {
            tracing::warn!(plugin, "transient plugin returned a blank menu name");
            return Err(PluginLoaderError::NotWired("transient-source"));
        }
        Ok(trimmed.to_string())
    }

    /// Drain the config seam: run the guest's `register-options` against the live
    /// config registry (already interior-mutable — `:set` / `:describe-option` /
    /// `:customize` treat plugin options uniformly). One-shot: no actor to spawn.
    async fn drain_config(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let registry = self
            .env
            .config_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("config"))?;
        let (id, names) = self
            .host
            .spawn_config_plugin(component, manifest, tier, PluginBudget::default(), registry)
            .await?;
        tracing::debug!(plugin = %manifest.id, options = ?names, "config plugin registered options");
        // Teardown token: the config registry unregisters each option by name.
        record.teardown.config_options = names;
        Ok(id)
    }

    /// Drain the events seam: register the guest's subscriptions on the bus and
    /// drive its `on-event` actor on the runtime (off the keystroke path). A
    /// trapping handler quarantines the plugin without touching the publisher or
    /// other subscribers (the event-seam isolation contract).
    async fn drain_events(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("events"))?;
        let runtime = self
            .env
            .runtime
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("events"))?;

        let (subscriptions, actor) = self
            .host
            .spawn_event_plugin(
                component,
                manifest,
                tier,
                PluginBudget::event(),
                bus,
                self.env.config_registry.as_ref(),
            )
            .await?;
        let id = actor.id();
        // PO.2: attach the boundary tracer so the actor emits a trace record per
        // guest call (a no-op when unwired).
        let actor = actor.with_tracer(self.env.tracer.clone());
        let task = runtime.spawn(actor.run());
        record.tasks.push(task);
        tracing::debug!(
            plugin = %manifest.id,
            subscriptions = subscriptions.len(),
            "event plugin subscribed"
        );
        // Teardown token: the bus unsubscribes each subscription id.
        record.teardown.subscriptions = subscriptions;
        Ok(id)
    }

    /// Drain the grammar seam: instantiate the `grammar-plugin` component, drive
    /// its `register-grammar` export, and register the resulting native specs
    /// into the runtime-mutable command registry (B3a/B3b).
    ///
    /// The grammar seam is the **synchronous** one (the PH7.7 fork): each
    /// contributed motion / operator / text-object / ex-command carries a sync
    /// trampoline the dispatcher fires on keystroke, so — unlike the async actor
    /// seams (picker / events) — there is *no* actor `run()` loop to spawn. The
    /// command registry itself owns the guest `Store` (inside the boxed
    /// trampolines the specs carry), so registering the set is all that keeps the
    /// plugin's grammar alive; teardown (PL8.C) unregisters by `plugin_id`.
    ///
    /// Registration is **load → clone → register → store**, *not* an
    /// [`rcu`](arc_swap::ArcSwap::rcu): [`register_all`] consumes the set (the
    /// specs own non-`Clone` boxed trampolines) so it cannot run inside a
    /// retrying `rcu` closure. B3a made `CommandRegistry: Clone` (Arc'd spec
    /// closures) precisely so this snapshot clone is cheap (Arc bumps, no deep
    /// copy). Loads are serialized — boot discovery is a sequential
    /// [`discover_and_load`](Self::discover_and_load) loop, and the PL8.C
    /// `:plugin-load` ex-command dispatches one at a time — so the load→store
    /// window carries no lost-write race against a concurrent grammar
    /// registration. A malformed spec fails loudly with `PluginHostError`
    /// (mapped to [`PluginLoaderError::Host`]); a *runtime* `apply` trap degrades
    /// to a graceful no-op inside the trampoline (`CommandError::Plugin`), never
    /// a host crash.
    ///
    /// [`register_all`]: lattice_plugin_host::GrammarContributionSet::register_all
    fn drain_grammar(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("grammar"))?;
        let registry = self
            .env
            .command_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("grammar"))?;

        // SYNC end to end (no async host import to drive) — instantiation +
        // `register-grammar` run at load time, off the keystroke path (the
        // sibling `self.host.compile` above is likewise a synchronous call).
        // PO.3: attach the boundary tracer so the sync grammar trampoline emits a
        // gated boundary-trace record per guest call (zero cost at the default
        // gate — a single relaxed-atomic load; design §4).
        let set = self.host.instantiate_grammar_plugin(
            component,
            manifest,
            tier,
            bus,
            self.env.tracer.as_ref(),
            // AP.3: the shared editor config registry, so a grammar action can
            // read an option (auto-pair's `auto-pair.style` gate).
            self.env.config_registry.as_ref(),
        )?;
        let id = set.plugin_id();
        let count = set.len();

        // load → clone → register → store. `register_all` consumes `set`, so a
        // retrying `rcu` closure is impossible; the serialized-load invariant
        // (doc above) makes the plain swap race-free in practice.
        let mut next = (**registry.load()).clone();
        let operator_chords = set.register_all(&mut next);
        registry.store(Arc::new(next));

        // CM.2: an operator that registered but has no keys is indistinguishable
        // from one that never loaded — so a declared chord with nowhere to land
        // fails the load rather than being skipped, the `agenda_registry`
        // contract.
        if !operator_chords.is_empty() {
            // Degrades, like the two cases below it. The first draft made this
            // `NotWired` on the `agenda_registry` precedent, and that precedent
            // does not transfer: an agenda plugin whose registry is missing
            // contributes NOTHING — its whole purpose is the view. A chord is
            // one contribution among many, and refusing the load costs the
            // plugin's motions, text objects and actions to punish a missing
            // keybinding. A harness with no keymap would kill every grammar
            // plugin too, which is how this was found.
            let Some(wirer) = self.env.operator_chords.as_ref() else {
                tracing::warn!(
                    plugin = %manifest.id,
                    "operator chord(s) declared but no chord wirer is wired; \
                     the operator is reachable by name only"
                );
                return Ok(id);
            };
            // The chords belong to the plugin's own minor mode, not to the
            // universal grammar: bound at `Builtin` they would outlive
            // `:set <id>.enabled=false` and point at a handler that is gone.
            // A chord with no mode to scope to has nowhere legitimate to land:
            // `Builtin` is the universal grammar and a plugin does not belong
            // there.
            //
            // But this DEGRADES rather than failing the load, for the same
            // reason a withheld capability does — it is a plugin-authoring
            // error, not broken infrastructure, and the rest of the plugin's
            // contributions are fine. Only a missing wirer (above) fails the
            // load, because that is a host wiring bug.
            //
            // Caught by `discovered_grammar_plugin_registers_and_dispatches_
            // through_the_registry`: the fixture gained a chord, that test's
            // manifest declares no modes, and the first draft of this refused
            // the whole plugin. One contribution that cannot be bound must not
            // cost the other nine.
            let Some(mode) = manifest.default_modes.first() else {
                tracing::warn!(
                    plugin = %manifest.id,
                    "operator chord(s) declared but the manifest has no \
                     `default_modes` to scope them to; the operator is \
                     reachable by name only"
                );
                return Ok(id);
            };
            // CM.2: the chord is a declared capability. `grant` is pure over
            // (manifest, tier), so this resolves exactly what every seam spawn
            // resolves internally.
            //
            // Withheld is NOT a load failure — distinct from the missing-wirer
            // case above. That one is broken infrastructure; this one is the
            // user's decision, and `register-binding`'s standing contract is
            // that a plugin never silently mis-binds. The operator stays
            // registered and reachable by name.
            if !self.host.grant_for(manifest, tier).grant.grammar_chord {
                tracing::info!(
                    plugin = %manifest.id,
                    "operator chord(s) not bound: `grammar:chord` was not \
                     granted. The operator is still reachable by name."
                );
                return Ok(id);
            }

            let mode_id = lattice_mode::ModeId::new(mode);
            for c in operator_chords {
                if let Err(err) = wirer.wire(
                    c.operator,
                    &c.chord,
                    c.doubled,
                    mode_id,
                    lattice_mode::PluginOrigin {
                        id: id.0,
                        name: &manifest.id,
                    },
                    false,
                ) {
                    tracing::warn!(
                        plugin = %manifest.id,
                        chord = %c.chord,
                        %err,
                        "operator chord could not be bound; the operator is \
                         reachable by name only"
                    );
                }
            }
        }

        tracing::debug!(
            plugin = %manifest.id,
            contributions = count,
            "grammar plugin registered its motions / operators / text-objects / ex-commands"
        );
        // No teardown token needed: `PluginTeardown::unload` unconditionally
        // removes every `SourceLayer::Plugin(id)` command by provenance (grammar
        // here + the modes seam's `:<mode>` toggles).
        Ok(id)
    }

    /// Drain the modes seam: instantiate the `modes-plugin` component, drive its
    /// `register-modes` export, and register each accepted minor mode into the
    /// runtime-mutable mode registry (B2), binding each mode's declared keymap
    /// into its own `MinorMode` layer.
    ///
    /// A registered mode is **declarative data** — id / kind / activation policy
    /// / capability requirements + keymap bindings that resolve to *existing*
    /// commands — so once `spawn_mode_plugin` copies it into the registry, the
    /// guest `Store` drops (no actor task, no live callback, nothing to keep
    /// alive); teardown (PL8.C) removes the modes + keymap layers by `plugin_id`.
    ///
    /// Registration RCUs the mode registry — **load → clone → spawn → store**.
    /// `spawn_mode_plugin` takes `&mut ModeRegistry` (registration drains after
    /// its async `register-modes`) so it holds the borrow across an `.await`;
    /// passing a local owned snapshot clone keeps that sound, and it can't run in
    /// a retrying `rcu` closure anyway (it instantiates a guest). B2 made
    /// `ModeRegistry` an `ArcSwap` handle + `Clone` for exactly this. The
    /// `commands` snapshot (read-only, for bind-time command resolution) and the
    /// interior-mutable `keymap` handle come straight from the wired services.
    /// A missing service degrades the modes seam to a logged skip
    /// (`NotWired("modes")`), never a boot abort; a `register-modes` trap maps to
    /// `PluginLoaderError::Host` and skips only this plugin.
    async fn drain_mode(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let mode_registry = self
            .env
            .mode_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("modes"))?;
        let keymap = self
            .env
            .keymap
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("modes"))?;
        let commands = self
            .env
            .command_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("modes"))?;

        // Read-only command snapshot for keymap-binding resolution; owned so it
        // outlives the `&mut next` borrow across the await.
        let commands_snapshot = commands.load_full();
        // load → clone → spawn → store (see the RCU note above).
        let mut next = (**mode_registry.load()).clone();
        let (id, mode_ids) = self
            .host
            .spawn_mode_plugin(
                component,
                manifest,
                tier,
                PluginBudget::default(),
                lattice_plugin_host::mode_host::ModeTargets {
                    modes: &mut next,
                    commands: &commands_snapshot,
                    keymap,
                    // MO.1: resolves each declared option override's name + value
                    // against the registry `:set` writes to. Absent in a loader
                    // built without config (the minimal harnesses) — the overrides
                    // are then skipped with a warning naming the mode, the same
                    // logged-skip every other unwired handle takes.
                    config: self.env.config_registry.as_deref(),
                },
            )
            .await?;
        mode_registry.store(Arc::new(next));

        // Give each plugin-registered mode the SAME `:<mode-name>` toggle
        // ex-command native modes get at boot (`register_mode_toggle_commands`)
        // — so plugin modes are togglable by name uniformly and the
        // `:describe-mode` / `:list-modes` "Toggle with `:<mode-id>`" hint is
        // honest. Registered under `SourceLayer::Plugin(id)` so unload's
        // `unregister_plugin` reverses them; the registry `generation` bump the
        // registration triggers refreshes `:`-command completion. RCU the
        // command registry (load → clone → register → store), mirroring
        // `drain_grammar` above.
        if !mode_ids.is_empty() {
            // D2: these carry the modes instance's id, not the grammar
            // instance's, so attribute it too, or the plugin's own menus
            // could not name its own mode toggles.
            self.host.attribute_commands(id, manifest);
            let mut next_cmds = (**commands.load()).clone();
            for mode in &mode_ids {
                let name = mode.to_string();
                next_cmds.register_plugin_ex_command(
                    id.0,
                    &name,
                    lattice_grammar::registry::MODE_TOGGLE_COMMAND_DOC,
                    lattice_grammar::registry::mode_toggle_ex_command_spec(&name),
                );
            }
            commands.store(Arc::new(next_cmds));
        }

        tracing::debug!(
            plugin = %manifest.id,
            modes = ?mode_ids,
            "mode plugin registered its minor modes"
        );
        // Teardown tokens: each mode reverses via `ModeRegistry::unregister` +
        // `KeymapHandle::remove_layer(MinorMode(id))`; the `:<mode>` toggle
        // ex-commands registered above reverse via `unregister_plugin(id)` in
        // `PluginTeardown::unload` (provenance-driven, no per-command token).
        record.teardown.modes.extend(mode_ids);
        Ok(id)
    }

    /// Drain the completion seam: spawn the source actor, wrap the plugin's
    /// `WasmCompletionSource` as a native async `CompletionSourceContribution`,
    /// and register a loader-owned universal [`PluginCompletionMode`] carrying it
    /// into the runtime-mutable mode registry (option A).
    ///
    /// Completion is mode-attached across the whole editor (the aggregator
    /// `recompute_active_completion_sources_for` walks the mode registry calling
    /// `completion_sources()`), so the source rides a mode rather than a parallel
    /// registry. The async `generate` runs on the spawned actor (off the
    /// keystroke path); matching / ranking / annotation stay native, so paramount
    /// #1 holds. The `WasmCompletionSource` actor mirrors the picker seam — driven
    /// on the runtime, recorded on `record` for unload (PL8.C).
    ///
    /// Runtime-visibility caveat: a Universal mode contributes on a buffer only
    /// once it is *active* there and the completion-source cache is recomputed
    /// (on mode-activation transitions). At boot, discovery runs before buffers
    /// open, so the first cache build includes it; a plugin loaded *after* buffers
    /// are open reaches new buffers immediately but needs a re-activation +
    /// recompute pass for existing ones — that pass lands with the PL8.C
    /// `:plugin-load` / reload surface. A missing service degrades the seam to a
    /// logged skip (`NotWired`); a spawn/connect trap maps to
    /// `PluginLoaderError::Host` and skips only this plugin.
    async fn drain_completion(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("completion-source"))?;
        let runtime = self
            .env
            .runtime
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("completion-source"))?;
        let mode_registry = self
            .env
            .mode_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("completion-source"))?;

        let (client, actor) = self
            .host
            .spawn_completion_source(
                component,
                manifest,
                tier,
                PluginBudget::default(),
                bus,
                self.env.config_registry.as_ref(),
            )
            .await?;
        // Drive the actor FIRST — `connect` issues a `spec()` guest call over the
        // client channel, which the actor must be running to answer.
        // PO.2: attach the boundary tracer so the actor emits a trace record per
        // guest call (a no-op when unwired).
        let actor = actor.with_tracer(self.env.tracer.clone());
        let task = runtime.spawn(actor.run());
        let source = WasmCompletionSource::connect(client).await?;
        let id = source.plugin_id();
        let source_id = source.id().to_string();

        let contribution = CompletionSourceContribution {
            // OR.7: carried from the guest's own spec. Hardcoding `false`
            // here would make the flag unreachable from WASM, which is the
            // only place it is needed.
            accepts_non_word_query: source.accepts_non_word_query(),
            id: SourceId::new(&source_id),
            default_priority: PLUGIN_COMPLETION_DEFAULT_PRIORITY,
            auto_trigger: true,
            trigger_chars: Vec::new(),
            popup_filter_chord: None,
            kind: CompletionSourceKind::Async(Arc::new(source)),
        };

        // RCU-register the carrier mode (load → clone → register → store; B2 made
        // ModeRegistry an ArcSwap handle + Clone). The `-mode` suffix satisfies
        // the registry's naming gate.
        let mode_id = format!("{}-completion-mode", manifest.id);
        let mode = PluginCompletionMode {
            id: ModeId::new(&mode_id),
            source: contribution,
        };
        let carrier_id = ModeId::new(&mode_id);
        let mut next = (**mode_registry.load()).clone();
        match next.register(mode) {
            Ok(_) => mode_registry.store(Arc::new(next)),
            Err(error) => {
                // An id collision (a mode already owns `<id>-completion-mode`)
                // leaves the source unreachable — abort the actor and fail loudly
                // rather than leak a dangling task or claim a phantom load.
                task.abort();
                tracing::warn!(
                    plugin = %manifest.id,
                    mode = %mode_id,
                    %error,
                    "completion carrier mode id collision; source unreachable, skipped"
                );
                return Err(PluginLoaderError::NothingLoaded);
            }
        }

        record.tasks.push(task);
        // Teardown token: unregistering the carrier mode drops the source; the
        // actor task is aborted separately from `record.tasks`.
        record.teardown.modes.push(carrier_id);
        tracing::debug!(
            plugin = %manifest.id,
            source = %source_id,
            mode = %mode_id,
            "completion plugin registered its source on a universal carrier mode"
        );
        Ok(id)
    }

    /// Drain the keymap seam (PL8.D): bind the plugin's user keybindings into
    /// `KeymapLayer::User` and record them as teardown tokens (unbound on unload).
    ///
    /// Direct registration, like config — the seam binds into the shared,
    /// interior-mutable [`KeymapHandle`] during `register-keymap`, so there is no
    /// RCU and no actor task. The command-registry snapshot resolves each
    /// binding's command name at bind time; an unregistered command / unparseable
    /// chord / withheld `KeymapCapability::User` binds nothing (logged, no trap).
    /// The first consumer is the user's `init.rs` (PL8.D.3).
    async fn drain_keymap(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let keymap = self
            .env
            .keymap
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("keymap"))?;
        let commands = self
            .env
            .command_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("keymap"))?;

        // Owned command snapshot for bind-time command-name resolution.
        let commands_snapshot = commands.load_full();
        let (id, tokens) = self
            .host
            .spawn_keymap_plugin(
                component,
                manifest,
                tier,
                PluginBudget::default(),
                keymap,
                &commands_snapshot,
            )
            .await?;

        tracing::debug!(
            plugin = %manifest.id,
            bindings = tokens.len(),
            "keymap plugin bound user keybindings into KeymapLayer::User"
        );
        // Teardown tokens: each binding is unbound from `KeymapLayer::User` on
        // unload / reload.
        record.teardown.keymap_bindings = tokens;
        Ok(id)
    }

    /// PM.7b: run a config guest's `register-plugins` export and record the
    /// plugins it declared.
    ///
    /// The specs are *declarations*. Nothing is resolved, cloned, built or
    /// downloaded here — see `plugin_manager_host` for why that split is
    /// load-bearing. The boot task drains them via
    /// [`PluginLoader::take_required`] and runs the pipeline off-thread.
    ///
    /// A guest that declares the seam and requires nothing is fine: the drain
    /// is empty and the load still counts (the plugin loaded, it just asked
    /// for no company).
    async fn drain_require(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        _record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let (id, specs) = self
            .host
            .spawn_plugin_manager_plugin(component, manifest, PluginBudget::default(), tier)
            .await?;
        tracing::debug!(
            plugin = %manifest.id,
            count = specs.len(),
            "config guest declared plugins via require"
        );
        self.declare(
            DeclaredBy::InitRs,
            specs.into_iter().map(pipeline::to_required_spec).collect(),
        );
        // The seam contributes no registry entries, so there is nothing for
        // teardown to reverse — unloading the guest cannot un-install the
        // plugins it asked for, any more than removing a package list
        // uninstalls the packages.
        Ok(id)
    }

    /// TC.4 — drain the theme seam: instantiate the component, drive its
    /// `register-theme-elements` export once, and record the namespaced element
    /// names for teardown. No actor and no registry RCU: elements are declared
    /// synchronously into the shared registry, like config options.
    async fn drain_theme(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let registry = self
            .env
            .theme_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("theme"))?;
        let (id, elements) = self
            .host
            .spawn_theme_plugin(component, manifest, tier, PluginBudget::default(), registry)
            .await?;
        tracing::debug!(
            plugin = %manifest.id,
            id = id.0,
            elements = elements.len(),
            "theme plugin registered its elements"
        );
        record.teardown.theme_elements = elements;
        Ok(id)
    }

    /// SG.3a — drain the sign seam: instantiate the component, drive its
    /// `register-signs` export once, and record the namespaced sign names for
    /// teardown. No actor and no registry RCU beyond the declaration itself:
    /// signs are declared synchronously into the shared registry, like theme
    /// elements and config options.
    ///
    /// Drains at rank 2, after `theme`, so a plugin that registers the element
    /// its signs name has already done so — its signs then paint in their own
    /// colours on the first frame rather than falling back to `gutter.sign`
    /// until something republishes.
    async fn drain_signs(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let registry = self
            .env
            .sign_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("signs"))?;
        let (id, signs) = self
            .host
            .spawn_sign_plugin(component, manifest, tier, PluginBudget::default(), registry)
            .await?;
        tracing::debug!(
            plugin = %manifest.id,
            id = id.0,
            signs = signs.len(),
            "sign plugin declared its signs"
        );
        record.teardown.signs = signs;
        Ok(id)
    }

    /// CM.6b — the `error-parser` seam's drain.
    ///
    /// Mints the factory (which instantiates once, so a component that
    /// cannot start fails the load rather than silently contributing
    /// nothing to every build) and RCU-registers it into the compilation
    /// parser-factory registry.
    ///
    /// Takes no `record`: teardown is by **provenance**, not by token —
    /// `PluginTeardown` removes every factory carrying this plugin's
    /// host-issued id, exactly as it does for commands. There is no list
    /// to record and therefore none to forget.
    fn drain_error_parser(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        let registry = self
            .env
            .parser_factories
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("error-parser"))?;

        // The Reflex-class budget, not the lifecycle default: `feed` runs
        // once per captured line on a fast producer's critical path.
        let (id, factory) =
            self.host
                .error_parser_factory(component, manifest, tier, PluginBudget::grammar())?;

        let factory: Arc<dyn lattice_compilation::CompilationParserFactory> = Arc::new(factory);
        registry.rcu(|current| {
            let mut next = (**current).clone();
            next.register(factory.clone());
            Arc::new(next)
        });
        tracing::debug!(
            plugin = %manifest.id,
            id = id.0,
            "error-parser plugin registered its parser factory"
        );
        Ok(id)
    }

    /// CR.3 — the `help` seam's drain.
    ///
    /// Drives `register-help-topics` once, then RCU-registers what the guest
    /// declared into the help registry, each topic stamped with this plugin's
    /// host-issued id. Teardown is by that provenance
    /// (`HelpTopicRegistry::unregister_plugin`), so — like `error-parser` —
    /// there is no list to record on `record` and therefore none to forget.
    ///
    /// The guest is dropped when `spawn_help_plugin` returns: the bodies are
    /// already across as owned `String`s, so nothing about the plugin needs to
    /// be alive for `:help` to render its pages.
    ///
    /// A plugin that declared no topics still loads. It is a strange plugin,
    /// not a broken one, and failing the load would be a worse answer than a
    /// debug line.
    async fn drain_help(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        let registry = self
            .env
            .help_topics
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("help"))?;

        let (id, specs) = self
            .host
            .spawn_help_plugin(component, manifest, tier, PluginBudget::default())
            .await?;

        let count = specs.len();
        if count > 0 {
            registry.rcu(|current| {
                let mut next = (**current).clone();
                for spec in &specs {
                    next.register(lattice_help::topics::HelpTopic {
                        name: spec.name.clone(),
                        summary: spec.summary.clone(),
                        // `Static` needs a `&'static str` and a plugin's body
                        // is runtime data, so the owned-`String` variant is
                        // the one that fits. `Dynamic` would be the wrong
                        // shape twice over: it re-invokes a closure on every
                        // open, and the guest it would have to call is gone.
                        body: lattice_help::topics::HelpTopicBody::Owned(spec.body.clone()),
                        related_command_patterns: spec.related_command_patterns.clone(),
                        plugin_id: Some(id.0 as u64),
                    });
                }
                Arc::new(next)
            });
        }
        tracing::debug!(
            plugin = %manifest.id,
            id = id.0,
            topics = count,
            "help plugin registered its topics"
        );
        Ok(id)
    }

    /// LG.3c — the `language` seam's drain.
    ///
    /// Drives `register-languages` once, then compiles each declared grammar
    /// and registers it, stamped with this plugin's host-issued id. Teardown
    /// is by that provenance, so — like `error-parser` and `help` — there is
    /// no list to record on `record` and therefore none to forget.
    ///
    /// **The grammar is compiled HERE, after the guest's store is gone.**
    /// `spawn_language_plugin` returns plain bytes; turning them into a
    /// `tree_sitter::Language` costs ~100 ms of Cranelift, and doing it inside
    /// the guest call would hold a `wasmtime::Store` alive across it for no
    /// reason. This runs on the loader's off-boot-thread task, which is the
    /// only place that cost is acceptable — it is emphatically not on the
    /// keystroke or frame path.
    ///
    /// **One bad language costs only itself.** A grammar that fails to load or
    /// a query that fails to compile is logged with the offending language and
    /// reason named, and the plugin's other languages — and its other
    /// contributions — still register. A plugin that declared no languages
    /// still loads: strange, not broken.
    async fn drain_language(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        let (id, specs) = self
            .host
            .spawn_language_plugin(component, manifest, tier, PluginBudget::default())
            .await?;

        let mut registered = 0usize;
        for spec in &specs {
            // Loaded by the GRAMMAR's export name, registered under the
            // LANGUAGE's name — they differ whenever a grammar's upstream
            // name is not the filetype's (`sequel` vs `sql`).
            let grammar =
                match lattice_syntax::wasm_grammar::load(&spec.grammar_name, &spec.grammar) {
                    Ok(g) => g,
                    Err(err) => {
                        tracing::warn!(
                            plugin = %manifest.id,
                            language = %spec.name,
                            %err,
                            "plugin language rejected: grammar failed to load"
                        );
                        continue;
                    }
                };
            let grammar_spec = lattice_syntax::GrammarSpec {
                grammar,
                highlights: spec.highlights.clone(),
                folds: spec.folds.clone(),
                injections: spec.injections.clone(),
                indents: spec.indents.clone(),
                textobjects: spec.textobjects.clone(),
                conceal_rules: spec.conceal_rules.clone(),
            };
            let exts: Vec<&str> = spec.extensions.iter().map(String::as_str).collect();
            // TK.1: hand over the theme registry so a query capture may
            // name a registered element. The `theme` seam drains before
            // this one, so a plugin's own elements already exist —
            // without that order a capture would resolve to
            // `Style::Default` and render unstyled, silently.
            match lattice_syntax::plugin_lang::register_with_grammar_themed(
                &spec.name,
                &exts,
                &grammar_spec,
                id.0 as u64,
                self.env.theme_registry.as_deref(),
            ) {
                Ok(_) => registered += 1,
                Err(err) => tracing::warn!(
                    plugin = %manifest.id,
                    language = %spec.name,
                    %err,
                    "plugin language rejected"
                ),
            }
        }

        tracing::debug!(
            plugin = %manifest.id,
            id = id.0,
            declared = specs.len(),
            registered,
            "language plugin registered its languages"
        );
        Ok(id)
    }

    /// CR.4 — the `dashboard` seam's drain.
    ///
    /// Instantiates one live guest per declared section and RCU-registers
    /// them, each stamped with this plugin's host-issued id. Teardown is by
    /// that provenance; CR.2's shadow stack means removing a plugin section
    /// that replaced a builtin resurfaces the builtin with no restore step.
    ///
    /// Synchronous, unlike every other declaration drain here: the world
    /// instantiates against the sync linker because `render-section` runs
    /// inside the compositor and must not suspend.
    fn drain_dashboard(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
    ) -> Result<PluginId, PluginLoaderError> {
        let registry = self
            .env
            .dashboard_sections
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("dashboard"))?;

        // The Reflex-class budget, not the lifecycle default: `render-section`
        // runs on the actor thread during a Display-class action, and the fuel
        // cap is what bounds a pathological guest to a bounded stall.
        let (id, sections) = self.host.spawn_dashboard_sections(
            component,
            manifest,
            tier,
            PluginBudget::grammar(),
        )?;

        let count = sections.len();
        if count > 0 {
            let sections: Vec<Arc<dyn lattice_dashboard::DashboardSection>> = sections
                .into_iter()
                .map(|s| Arc::new(s) as Arc<dyn lattice_dashboard::DashboardSection>)
                .collect();
            registry.rcu(|current| {
                let mut next = (**current).clone();
                for section in &sections {
                    next.register(section.clone());
                }
                Arc::new(next)
            });
        }
        tracing::debug!(
            plugin = %manifest.id,
            id = id.0,
            sections = count,
            "dashboard plugin registered its sections"
        );
        Ok(id)
    }

    /// TC.2 — drain the context seam: spawn the producer actor, register the
    /// `WasmContextSource` into the context registry by copy-on-write RCU, and
    /// spawn the actor's `run` loop on the runtime. Records the actor task +
    /// source id on `record` for teardown. Mirror of [`Self::drain_decorations`]
    /// — a context source, like a decoration source, carries no id/doc metadata,
    /// so there is no `connect` spec round-trip.
    async fn drain_context(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("context"))?;
        let runtime = self
            .env
            .runtime
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("context"))?;
        let registry = self
            .env
            .context_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("context"))?;

        let (client, actor) = self
            .host
            .spawn_context_source(
                component,
                manifest,
                tier,
                PluginBudget::context(),
                bus,
                self.env.config_registry.as_ref(),
            )
            .await?;
        // PO.2: attach the boundary tracer so the actor emits a trace record per
        // guest call (a no-op when unwired).
        let actor = actor.with_tracer(self.env.tracer.clone());
        let task = runtime.spawn(actor.run());
        let source = WasmContextSource::new(client);
        let id = source.plugin_id();

        // Copy-on-write RCU into the wait-free registry (load -> clone ->
        // register -> store), like the decoration seam. Concurrent host
        // refreshes keep reading the prior snapshot until the store lands.
        let producer: Arc<dyn AsyncContextSource> = Arc::new(source);
        registry.rcu(|current| {
            let mut next = (**current).clone();
            next.register(producer.clone());
            Arc::new(next)
        });

        record.tasks.push(task);
        // Teardown token: the context registry unregisters this producer by id.
        record.teardown.context_sources.push(id.0 as u64);
        tracing::debug!(
            plugin = %manifest.id,
            id = id.0,
            "context plugin registered its context-scope producer"
        );
        Ok(id)
    }

    /// IM.6b: drain the `media` seam — spawn the producer actor and register
    /// its source. The twin of [`Self::drain_decorations`]; a media provider
    /// carries no id/doc metadata either, so there is no `connect` round-trip.
    async fn drain_media(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("media"))?;
        let runtime = self
            .env
            .runtime
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("media"))?;
        let registry = self
            .env
            .media_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("media"))?;

        let (client, actor) = self
            .host
            .spawn_media_source(component, manifest, tier, PluginBudget::default(), bus)
            .await?;
        let actor = actor.with_tracer(self.env.tracer.clone());
        let task = runtime.spawn(actor.run());
        let source = lattice_plugin_host::WasmMediaSource::new(client);
        let id = source.plugin_id();

        // Copy-on-write RCU into the wait-free registry, like every other
        // producer seam: concurrent host refreshes keep reading the prior
        // snapshot until the store lands, so there is no lock on the read path.
        let producer: Arc<dyn lattice_mode::AsyncMediaSource> = Arc::new(source);
        registry.rcu(|current| {
            let mut next = (**current).clone();
            next.register(producer.clone());
            Arc::new(next)
        });

        record.tasks.push(task);
        // Teardown token: the media registry unregisters this producer by id.
        record.teardown.media_sources.push(id.0 as u64);
        tracing::debug!(
            plugin = %manifest.id,
            id = id.0,
            "media plugin registered its inline-media producer"
        );
        Ok(id)
    }

    /// OM.A1: instantiate the plugin's scanned-excerpt-source, resolve the extensions
    /// it claims ONCE, and register it as a producer.
    ///
    /// The `extensions()` round-trip happens here rather than per file for
    /// the reason `WasmScannedExcerptSource::extensions` records: the answer cannot
    /// change, and a scan already pays one boundary crossing per file.
    ///
    /// A source claiming NOTHING is registered anyway and logged at `warn`.
    /// Refusing the load would fail a plugin over one empty list while its
    /// other seams were fine; registering silently would leave a producer
    /// that can never contribute — the `NotWired` shape. The log is the
    /// middle answer, and it names the plugin.
    async fn drain_agenda(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("scanned-excerpt-source"))?;
        let runtime = self
            .env
            .runtime
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("scanned-excerpt-source"))?;
        let registry = self
            .env
            .agenda_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("scanned-excerpt-source"))?;

        let (client, actor) = self
            .host
            .spawn_scan_source(
                component,
                manifest,
                tier,
                PluginBudget::default(),
                bus,
                self.env.config_registry.as_ref(),
            )
            .await?;
        let actor = actor.with_tracer(self.env.tracer.clone());
        let task = runtime.spawn(actor.run());

        // Ask before registering: the producer is immutable once in the
        // registry, and a `claims()` that consults a lock per file would put
        // contention on the walk for an answer that never changes.
        let declared = client.extensions().await.unwrap_or_else(|e| {
            tracing::warn!(
                plugin = %manifest.id,
                error = %e,
                "scan source could not declare its file extensions; it will scan nothing"
            );
            Vec::new()
        });
        let extensions = lattice_plugin_host::normalise_extensions(declared);
        if extensions.is_empty() {
            tracing::warn!(
                plugin = %manifest.id,
                "scan source claims no file extensions; it will never be offered a file"
            );
        }

        // OM.A3: the minor the provider activates on the agenda view, so the
        // source can act on its own rows. Resolved here for the same reason
        // `extensions` is — the provider reads it on every open, and it
        // cannot change. A `none` (or a failed call) is a source that only
        // produces rows, which is the ordinary case.
        let view_mode = match client.view_mode().await {
            Ok(m) => m.filter(|m| !m.trim().is_empty()),
            Err(e) => {
                tracing::debug!(
                    plugin = %manifest.id,
                    error = %e,
                    "scan source declared no view mode"
                );
                None
            }
        };
        // OT.3b: persist this source's rows beside the plugin's own data, so a
        // restart does not reparse the whole project. A plugin whose id is not
        // a safe directory name gets no cache and simply scans as before.
        let source =
            lattice_plugin_host::WasmScannedExcerptSource::new(client, extensions, view_mode);
        let source = match self.host.plugin_data_dir(&manifest.id) {
            Some(dir) => source.with_cache(dir.as_path()),
            None => source,
        };
        let id = source.plugin_id();

        // Copy-on-write RCU into the wait-free registry, like every other
        // producer seam: a scan already running keeps reading the prior
        // snapshot until the store lands, so there is no lock on the read
        // path.
        let producer: Arc<dyn lattice_mode::ScannedExcerptSource> = Arc::new(source);
        registry.rcu(|current| {
            let mut next = (**current).clone();
            next.register(producer.clone());
            Arc::new(next)
        });

        record.tasks.push(task);
        record.teardown.agenda_sources.push(id.0 as u64);
        tracing::debug!(
            plugin = %manifest.id,
            id = id.0,
            "scan source registered its row producer"
        );
        Ok(id)
    }

    /// Drain the decorations seam (PL8.E): spawn the producer actor, wrap the
    /// plugin's [`WasmDecorationSource`] as a native
    /// [`AsyncGutterDecorationSource`], and RCU-register it into the
    /// runtime-mutable [`GutterDecorationSourceRegistryHandle`] the host's
    /// per-tick refresh drives.
    ///
    /// The decoration producer is the one hot-path-sensitive seam: it must NEVER
    /// run at paint time (a per-frame WASM call would violate paramount #1). The
    /// host caches its output per buffer and the renderer reads only the cache;
    /// the async `gutter_decorations` runs on the spawned actor (off the
    /// keystroke path), mirroring the picker / completion actor seams — driven on
    /// the runtime, recorded on `record` for unload. A missing service degrades
    /// the seam to a logged skip (`NotWired`); a spawn trap maps to
    /// `PluginLoaderError::Host` and skips only this plugin.
    async fn drain_decorations(
        &self,
        component: &lattice_plugin_host::Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        record: &mut LoadedRecord,
    ) -> Result<PluginId, PluginLoaderError> {
        let bus = self
            .env
            .bus
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("decorations"))?;
        let runtime = self
            .env
            .runtime
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("decorations"))?;
        let registry = self
            .env
            .decoration_registry
            .as_ref()
            .ok_or(PluginLoaderError::NotWired("decorations"))?;

        let (client, actor) = self
            .host
            .spawn_decoration_source(component, manifest, tier, PluginBudget::default(), bus)
            .await?;
        // Drive the producer actor on the multi-thread runtime (off the keystroke
        // path). Unlike picker / completion there is no `connect` spec round-trip
        // — a decoration source carries no id/doc metadata; it is a pure producer.
        // PO.2: attach the boundary tracer so the actor emits a trace record per
        // guest call (a no-op when unwired).
        let actor = actor.with_tracer(self.env.tracer.clone());
        let task = runtime.spawn(actor.run());
        // SG.3b: hand the producer the sign registry so a placement naming
        // one of the plugin's own signs resolves. The HANDLE, so a plugin
        // loading after this one still has its signs seen.
        let source = WasmDecorationSource::new(client, self.env.sign_registry.clone());
        let id = source.plugin_id();

        // Copy-on-write RCU into the wait-free registry (load → clone → register
        // → store), like the picker seam. Concurrent host refreshes keep reading
        // the prior snapshot until the store lands — no lock on the read path.
        let producer: Arc<dyn AsyncGutterDecorationSource> = Arc::new(source);
        registry.rcu(|current| {
            let mut next = (**current).clone();
            next.register(producer.clone());
            Arc::new(next)
        });

        record.tasks.push(task);
        // Teardown token: the decoration registry unregisters this producer by id.
        record.teardown.decoration_sources.push(id.0 as u64);
        tracing::debug!(
            plugin = %manifest.id,
            id = id.0,
            "decoration plugin registered its gutter-decoration producer"
        );
        Ok(id)
    }
}

/// MV.1: the WIT view result, converted to what `lattice-multibuffer` consumes.
///
/// A free function rather than a `WitBoundary` impl because the native type
/// lives in `lattice-multibuffer`, which knows nothing about WIT — the
/// conversion belongs to whoever depends on both, which is the loader.
fn convert_view_result(
    wit: lattice_plugin_host::multibuffer_view_task::MultibufferViewResult,
    grant: &lattice_plugin_host::CapabilityGrant,
) -> lattice_multibuffer::providers::plugin_view::PluginViewResult {
    let mut denied = 0usize;
    let excerpts: Vec<_> = wit
        .excerpts
        .into_iter()
        .filter_map(|e| {
            let path = std::path::PathBuf::from(e.path);
            // SECURITY: the capability gate for a guest-named read path.
            //
            // `grant_permits_read` canonicalises the FILE first, so a symlink
            // inside a granted tree that points out of it is refused — the
            // ordering `a_symlink_out_of_the_grant_is_denied` pins, and the
            // reason gating on the parent alone is not enough.
            if !lattice_plugin_host::host_services::grant_permits_read(grant, &path) {
                denied += 1;
                // info!, not debug!: a plugin denied fs access is
                // user-actionable and sends the author to their manifest.
                tracing::info!(
                    path = %path.display(),
                    "multibuffer view excerpt denied: outside the plugin's fs grant"
                );
                return None;
            }
            Some(lattice_multibuffer::providers::plugin_view::PluginExcerpt {
                path,
                start_line: e.start_line,
                end_line: e.end_line,
                header: e.header,
                match_count: e.match_count,
            })
        })
        .collect();
    let summary = if denied == 0 {
        wit.summary
    } else {
        // Surfaced rather than silently shortened: a view that is quietly
        // missing rows because of a manifest is indistinguishable from a view
        // whose data is wrong.
        format!("{} ({denied} outside the plugin's fs grant)", wit.summary)
    };
    lattice_multibuffer::providers::plugin_view::PluginViewResult { excerpts, summary }
}

#[cfg(test)]
mod error_chain_tests {
    use super::error_chain;

    #[derive(Debug)]
    struct Layer(&'static str, Option<Box<Layer>>);

    impl std::fmt::Display for Layer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }

    impl std::error::Error for Layer {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.1
                .as_deref()
                .map(|l| l as &(dyn std::error::Error + 'static))
        }
    }

    /// The whole point: the CAUSE survives. `to_string()` on the outer error
    /// yields only "failed to instantiate the plugin component", which names
    /// the category and not the fault — the real
    /// `no export \`on-wake\` found` sits one link down and used to be dropped
    /// on the floor by both the log and the `:plugins` row.
    #[test]
    fn the_cause_survives_rather_than_only_the_category() {
        let err = Layer(
            "failed to instantiate the plugin component",
            Some(Box::new(Layer("no export `on-wake` found", None))),
        );
        assert_eq!(
            err.to_string(),
            "failed to instantiate the plugin component",
            "Display alone is the category — this is what was being reported"
        );
        assert_eq!(
            error_chain(&err),
            "failed to instantiate the plugin component: no export `on-wake` found"
        );
    }

    #[test]
    fn an_error_with_no_cause_is_unchanged() {
        assert_eq!(error_chain(&Layer("just this", None)), "just this");
    }

    /// A runaway or cyclic `source()` must not hang the loader — this runs on
    /// the boot path, where a hang is indistinguishable from a dead editor.
    #[test]
    fn a_very_long_chain_is_bounded_rather_than_walked_forever() {
        let mut err = Layer("innermost", None);
        for i in 0..40 {
            err = Layer(
                match i % 2 {
                    0 => "wrap-a",
                    _ => "wrap-b",
                },
                Some(Box::new(err)),
            );
        }
        let out = error_chain(&err);
        assert!(
            out.ends_with(": …"),
            "truncation is marked, not silent: {out}"
        );
        assert_eq!(
            out.matches(": ").count(),
            9,
            "eight causes plus the ellipsis: {out}"
        );
    }
}

/// `update`'s arm table, tested without a loaded plugin behind it — the
/// refusal is a property of the source alone.
#[cfg(test)]
mod update_refusal_tests {
    use super::{resolve, update_refusal};

    /// The only arm that refuses. A pin is the answer to "which commit", so
    /// there is nothing to update TO, and moving past it would discard what
    /// the user wrote in `init.rs`.
    #[test]
    fn update_declines_on_a_pinned_git_source_and_names_the_pin() {
        let reason = update_refusal(
            "demo",
            Some(&resolve::PluginSource::Git {
                url: "https://example.invalid/p.git".into(),
                rev: Some("abc123".into()),
            }),
        )
        .expect("a pinned source refuses");
        assert!(
            reason.contains("abc123"),
            "the refusal names the pin, so the user knows why nothing moved: {reason}"
        );
    }

    /// The three that proceed, for the three different reasons they do:
    /// unpinned git is the case the verb exists for, a local directory IS the
    /// source, and a prebuilt artifact is re-downloaded by the resolver on
    /// every pass.
    #[test]
    fn update_proceeds_on_every_other_source() {
        for source in [
            resolve::PluginSource::Git {
                url: "https://example.invalid/p.git".into(),
                rev: None,
            },
            resolve::PluginSource::Local(std::path::PathBuf::from("/tmp/demo")),
            resolve::PluginSource::Prebuilt {
                url: "https://example.invalid/demo.wasm".into(),
            },
            // An unpinned release: an update looks for a newer one.
            resolve::PluginSource::Release {
                repo: "example/demo".into(),
                version: None,
                sha256: None,
            },
        ] {
            assert_eq!(
                update_refusal("demo", Some(&source)),
                None,
                "{source:?} has somewhere to update from"
            );
        }
    }

    /// A release named by its tag is pinned, as a git rev is: the message
    /// says where to change it.
    #[test]
    fn update_declines_a_release_pinned_to_a_tag() {
        let reason = update_refusal(
            "org",
            Some(&resolve::PluginSource::Release {
                repo: "dhruvasagar/lattice-org-plugin".into(),
                version: Some("v0.2.0".into()),
                sha256: None,
            }),
        )
        .expect("a tagged release is pinned");
        assert!(reason.contains("pinned to release v0.2.0"), "{reason}");
        assert!(
            reason.contains("init.rs"),
            "says where to change it: {reason}"
        );
    }

    /// A record with no recorded source falls through to `rebuild_with`, which
    /// owns the "no source to update from" message — two functions must not both
    /// answer the same question differently.
    #[test]
    fn update_leaves_a_sourceless_record_to_the_rebuild_path() {
        assert_eq!(update_refusal("demo", None), None);
    }
}

/// [`BulkReport`]'s arithmetic and the sentence it produces. Pure over the
/// legs, so the counting is pinned without running a build behind it.
#[cfg(test)]
mod bulk_report_tests {
    use super::{BulkLeg, BulkReport};

    fn report(legs: &[(&str, BulkLeg)]) -> BulkReport {
        BulkReport {
            legs: legs
                .iter()
                .map(|(n, l)| ((*n).to_string(), l.clone()))
                .collect(),
            ..BulkReport::default()
        }
    }

    /// The common run says one number. Zeroes are noise that makes the count
    /// that matters harder to find.
    #[test]
    fn an_all_succeeded_run_reports_only_the_one_count() {
        let r = report(&[("a", BulkLeg::Done), ("b", BulkLeg::Done)]);
        assert_eq!(r.summary("updated"), "2 updated");
    }

    /// Skipped is reported and is NOT failed — the distinction is the reason
    /// `BulkLeg` is an enum rather than a `Result`. `4 updated, 2 pinned`
    /// reads as success; `4 updated, 2 failed` sends someone hunting.
    #[test]
    fn skipped_is_counted_apart_from_failed() {
        let r = report(&[
            ("a", BulkLeg::Done),
            ("b", BulkLeg::Skipped("pinned to abc123".into())),
            ("c", BulkLeg::Failed("build broke".into())),
        ]);
        assert_eq!(r.done(), 1);
        assert_eq!(r.skipped(), 1);
        assert_eq!(r.failed(), 1);
        assert_eq!(r.summary("updated"), "1 updated, 1 skipped, 1 failed");
    }

    /// Only failures are worth a `warn!` line each, and each must name its
    /// plugin — a summary saying `2 failed` with no names is not actionable.
    #[test]
    fn failures_name_the_plugin_and_the_reason() {
        let r = report(&[
            ("a", BulkLeg::Done),
            ("b", BulkLeg::Failed("build broke".into())),
            ("c", BulkLeg::Skipped("bundled".into())),
        ]);
        assert_eq!(r.failures(), vec![("b", "build broke")]);
    }

    /// An editor with no plugins says so rather than `0 updated`, which reads
    /// like something went wrong.
    #[test]
    fn an_empty_run_says_there_was_nothing_to_do() {
        assert_eq!(
            BulkReport::default().summary("updated"),
            "no plugins loaded"
        );
    }
}

/// `clean`'s safety rules, against a real directory tree.
///
/// Every test here is a clause that, if dropped, deletes something the user
/// wanted — which is why they are tested one clause at a time rather than as
/// one "it works" case.
#[cfg(test)]
mod removable_tests {
    #![allow(clippy::unwrap_used)]
    use super::removable_under;
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn tempdir(tag: &str) -> PathBuf {
        // A counter as well as the pid: a timestamp alone collides under a
        // parallel `cargo test`.
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("lattice-clean-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A staged plugin directory: a marker, and something to delete.
    fn staged(root: &Path, name: &str, marker: bool) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.wasm")), b"\0asm").unwrap();
        if marker {
            std::fs::write(dir.join(".source"), "kind = local\npath = /tmp/x\n").unwrap();
        }
    }

    fn keep(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    #[test]
    fn an_unclaimed_staged_directory_with_provenance_is_removable() {
        let root = tempdir("basic");
        staged(&root, "ghost", true);
        let got = removable_under(&root, &keep(&[]));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "ghost");
    }

    /// Clause 1 + 2. A plugin that FAILED to load is still one the user asked
    /// for: cleaning it would turn "my plugin is broken" into "my plugin is
    /// gone", and take the error message in the view with it.
    #[test]
    fn a_loaded_or_failed_plugin_is_never_removable() {
        let root = tempdir("claimed");
        staged(&root, "loaded", true);
        staged(&root, "failed", true);
        staged(&root, "ghost", true);
        let got = removable_under(&root, &keep(&["loaded", "failed"]));
        assert_eq!(
            got.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            vec!["ghost"]
        );
    }

    /// Clause 3. `init` is the user's own configuration, not a plugin, and it
    /// never appears in the loaded set under that name — so without naming it
    /// explicitly, clean would delete the user's config.
    #[test]
    fn the_users_init_directory_is_never_removable() {
        let root = tempdir("init");
        staged(&root, "init", true);
        assert!(removable_under(&root, &keep(&["init"])).is_empty());
    }

    /// Clause 4. Provenance is what makes removal recoverable. A hand-staged
    /// directory has no `.source`, and deleting it destroys the only copy.
    #[test]
    fn a_directory_without_provenance_is_left_alone() {
        let root = tempdir("nomarker");
        staged(&root, "handmade", false);
        assert!(
            removable_under(&root, &keep(&[])).is_empty(),
            "no `.source` marker ⇒ nothing to re-install from ⇒ never delete"
        );
    }

    /// Files beside the plugin directories are not plugins and are not
    /// candidates — only directories are.
    #[test]
    fn a_stray_file_in_the_root_is_not_a_candidate() {
        let root = tempdir("stray");
        std::fs::write(root.join("notes.txt"), "hello").unwrap();
        assert!(removable_under(&root, &keep(&[])).is_empty());
    }

    /// A missing plugins root is an empty answer, not an error: a user who has
    /// never installed a plugin has no directory, and `:plugin-clean` there
    /// should say "nothing to clean".
    #[test]
    fn a_missing_root_is_empty_rather_than_an_error() {
        let root = tempdir("gone");
        let missing = root.join("nope");
        assert!(removable_under(&missing, &keep(&[])).is_empty());
    }

    /// The removal itself: what was listed goes, and the directory is really
    /// gone rather than emptied.
    #[test]
    fn cleaning_a_listed_name_removes_its_directory() {
        let root = tempdir("remove");
        staged(&root, "ghost", true);
        let listed = removable_under(&root, &keep(&[]));
        let report = super::clean_listed(&listed, &["ghost".to_string()]);
        assert_eq!(report.done(), 1);
        assert!(!root.join("ghost").exists(), "the directory is gone");
    }

    /// The re-check. A confirmation left sitting while a plugin loaded must
    /// not delete the plugin that just arrived — so a name that has stopped
    /// being removable is skipped, and its files are still there afterwards.
    #[test]
    fn a_name_that_stopped_being_removable_is_skipped_not_deleted() {
        let root = tempdir("recheck");
        staged(&root, "arrived", true);
        // Listed when nothing claimed it...
        let listed = removable_under(&root, &keep(&[]));
        assert_eq!(listed.len(), 1);
        // ...but by the time the user confirms, it has loaded.
        let now = removable_under(&root, &keep(&["arrived"]));
        let report = super::clean_listed(&now, &["arrived".to_string()]);
        assert_eq!(report.skipped(), 1, "skipped, not failed");
        assert_eq!(report.done(), 0);
        assert!(
            root.join("arrived").is_dir(),
            "the plugin that just loaded still has its files"
        );
    }
}

/// CG.10: a plugin's rebuild / update, and the bulk runs, are keyed — a
/// second trigger while one runs is refused (`cancellation.md` §9).
#[cfg(test)]
mod keyed_builds {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    fn keyed_loader() -> (tempfile::TempDir, PluginLoader) {
        let base = tempfile::tempdir().unwrap();
        let host = Arc::new(
            PluginHost::with_dirs(base.path().join("cache"), base.path().join("data")).unwrap(),
        );
        let loader = PluginLoader::with_services(
            host,
            LoaderServices {
                foreground_cancel: Some(Arc::default()),
                ..LoaderServices::default()
            },
        );
        (base, loader)
    }

    #[test]
    fn a_plugin_building_refuses_another_build_of_it_only() {
        let (_base, loader) = keyed_loader();
        let building = loader.begin_build("org", "rebuild").unwrap();
        let refused = loader.begin_build("org", "update").unwrap_err();
        assert!(refused.contains(ALREADY_BUILDING), "{refused}");
        assert!(
            loader.begin_build("lighthouse", "update").is_ok(),
            "another plugin builds alongside"
        );
        drop(building);
        assert!(
            loader.begin_build("org", "update").is_ok(),
            "done, it can build again"
        );
    }

    #[tokio::test]
    async fn rebuild_and_update_are_refused_while_the_plugin_builds() {
        let (_base, loader) = keyed_loader();
        let _building = loader.begin_build("org", "rebuild").unwrap();
        for result in [loader.rebuild("org").await, loader.update("org").await] {
            let why = result.unwrap_err();
            assert!(why.contains(ALREADY_BUILDING), "{why}");
        }
    }

    /// A bulk leg whose plugin is building already is a skip, not a
    /// failure: nothing went wrong, the build is just elsewhere.
    #[tokio::test]
    async fn a_bulk_leg_for_a_plugin_already_building_is_skipped() {
        let (base, loader) = keyed_loader();
        let _building = loader.begin_build("org", "rebuild").unwrap();
        let leg = loader
            .run_leg(
                BulkOp::Rebuild,
                "org",
                &SourceRecord::Local(base.path().to_path_buf()),
            )
            .await;
        assert!(
            matches!(&leg, BulkLeg::Skipped(why) if why.contains(ALREADY_BUILDING)),
            "{leg:?}"
        );
    }

    #[tokio::test]
    async fn a_second_bulk_run_is_refused_and_says_so() {
        let (_base, loader) = keyed_loader();
        let _running = loader
            .begin_task(
                lattice_mode::TaskKey::run_to_completion("plugin:bulk", "")
                    .with_inputs(BulkOp::Update.past()),
            )
            .unwrap();
        let report = loader.run_bulk(BulkOp::Rebuild, &|_, _, _| {}).await;
        assert!(report.legs.is_empty(), "nothing ran");
        assert_eq!(
            report.summary(BulkOp::Rebuild.past()),
            "a bulk plugin operation is already running"
        );
    }
}

/// PMF.4 / OB.1: the options whose resolved grant differs between `then` and
/// `now`, as `(option, old, new)` with each side's paths comma-joined (`None`
/// when the option granted nothing before).
///
/// Compared per OPTION, over all of its entries: a list-valued grant resolves
/// to one entry per path, so pairing entries one-for-one would miss a list
/// that gained an entry while keeping every entry it had.
fn moved_grant_options(
    then: &[lattice_plugin_host::capability::OptionBoundGrant],
    now: &[lattice_plugin_host::capability::OptionBoundGrant],
) -> Vec<(String, Option<String>, String)> {
    let paths = |grants: &[lattice_plugin_host::capability::OptionBoundGrant], option: &str| {
        grants
            .iter()
            .filter(|g| g.option == option)
            .filter_map(|g| g.path.as_ref().map(|p| p.display().to_string()))
            .collect::<Vec<_>>()
    };
    let mut options: Vec<&str> = Vec::new();
    for g in then.iter().chain(now) {
        if !options.contains(&g.option.as_str()) {
            options.push(&g.option);
        }
    }
    options
        .into_iter()
        .filter_map(|option| {
            let (old, new) = (paths(then, option), paths(now, option));
            (old != new).then(|| {
                let old = (!old.is_empty()).then(|| old.join(","));
                (option.to_string(), old, new.join(","))
            })
        })
        .collect()
}

#[cfg(test)]
mod moved_grant_tests {
    #![allow(clippy::unwrap_used)]
    use super::moved_grant_options;
    use lattice_plugin_host::capability::OptionBoundGrant;
    use std::path::PathBuf;

    fn g(option: &str, path: Option<&str>) -> OptionBoundGrant {
        OptionBoundGrant {
            option: option.to_string(),
            path: path.map(PathBuf::from),
            from_default: false,
            write: true,
        }
    }

    /// OB.1: a list-valued grant that gains an entry has moved, though every
    /// entry it had before is unchanged — pairing entries one-for-one missed it.
    #[test]
    fn a_list_that_gains_an_entry_has_moved() {
        let then = [g("org.t", Some("/a"))];
        let now = [g("org.t", Some("/a")), g("org.t", Some("/c"))];
        let moved = moved_grant_options(&then, &now);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert_eq!(moved[0].0, "org.t");
        assert_eq!(moved[0].1.as_deref(), Some("/a"));
        assert_eq!(moved[0].2, "/a,/c");
    }

    #[test]
    fn a_list_that_loses_an_entry_has_moved_and_an_unchanged_one_has_not() {
        let then = [
            g("org.t", Some("/a")),
            g("org.t", Some("/b")),
            g("org.d", Some("/o")),
        ];
        let now = [g("org.t", Some("/a")), g("org.d", Some("/o"))];
        let moved = moved_grant_options(&then, &now);
        assert_eq!(moved.len(), 1, "org.d did not move: {moved:?}");
        assert_eq!(moved[0].0, "org.t");
    }

    #[test]
    fn a_scalar_that_becomes_empty_has_moved_to_nothing() {
        let moved = moved_grant_options(&[g("org.d", Some("/o"))], &[g("org.d", None)]);
        assert_eq!(
            moved,
            vec![("org.d".to_string(), Some("/o".to_string()), String::new())]
        );
    }
}

#[cfg(test)]
mod installed_version_tests {
    #![allow(clippy::unwrap_used)]
    use super::installed_version;
    use crate::source_record::SourceRecord;
    use lattice_plugin_host::PluginManifest;

    fn manifest(text: &str) -> PluginManifest {
        PluginManifest::from_toml_str(text).unwrap()
    }

    fn release(version: &str) -> SourceRecord {
        SourceRecord::Release {
            repo: "owner/org".into(),
            version: version.into(),
            sha256: None,
            api: "0.9".into(),
            latest: true,
        }
    }

    /// The artifact's own label beats what the install recorded: a release
    /// tag can be anything, the manifest is what was built.
    #[test]
    fn the_manifest_version_wins() {
        let m = manifest("id = \"org\"\nversion = \"0.7.0\"\n");
        assert_eq!(
            installed_version(&m, &release("v0.6.9")).as_deref(),
            Some("0.7.0")
        );
        assert_eq!(
            installed_version(&m, &SourceRecord::Unknown).as_deref(),
            Some("0.7.0")
        );
    }

    #[test]
    fn without_one_a_release_shows_its_tag_and_a_bundled_plugin_the_editors() {
        let m = manifest("id = \"org\"\n");
        assert_eq!(
            installed_version(&m, &release("v0.7.0")).as_deref(),
            Some("0.7.0")
        );
        assert_eq!(
            installed_version(&m, &release("0.7.0")).as_deref(),
            Some("0.7.0")
        );
        assert_eq!(
            installed_version(&m, &SourceRecord::Bundled).as_deref(),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(
            installed_version(&m, &SourceRecord::Local("/p".into())),
            None
        );
    }
}
