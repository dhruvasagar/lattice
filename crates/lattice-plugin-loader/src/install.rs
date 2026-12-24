//! PL8.A/B — the crate-owned `install(boot)` entry point.
//!
//! Wiring the loader into the editor is **one line** in the host's Phase-B
//! install list (`lattice_plugin_loader::install(&mut boot)`) and zero host
//! internals — the mode-ownership acid test: no `Editor::` method, no host
//! `Action` variant. `install` stands the runtime up, captures the editor
//! environment (runtime handle, event bus, the runtime-mutable picker registry,
//! the provenance sink) from the generic `SubsystemBoot` seams, registers the
//! [`PluginLoaderHandle`] service, and spawns on-disk discovery **off the boot
//! thread** so no plugin cold-start delays boot.

use std::sync::Arc;

use lattice_config::ConfigRegistry;
use lattice_mode::{PluginMetaSinkHandle, SubsystemBoot};
use lattice_picker::PickerRegistryHandle;
use lattice_plugin_host::{
    PluginHost, PluginTracePushed, PluginTracer, PluginTracerHandle, TraceLevel, TrustTier,
};
use lattice_protocol::{Event, EventKind};
use lattice_runtime::{EventFilter, SubscriptionTarget};

use std::sync::atomic::{AtomicBool, Ordering};

use crate::{LoaderServices, PluginLoader, PluginLoaderHandle};

/// OC.2: the concrete timer behind the `wake-every` seam.
///
/// It lives here rather than in `lattice-plugin-host` because that crate keeps
/// `tokio` a dev-dependency on purpose — `futures` was picked over `tokio::sync`
/// so the lib owns no runtime and every actor is spawned by its caller. This
/// crate IS that caller, so the executor dependency lands where the executor
/// already is.
struct TokioSleeper;

impl lattice_plugin_host::Sleeper for TokioSleeper {
    fn sleep(&self, dur: std::time::Duration) -> futures::future::BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(dur))
    }
}

/// Process-global opt-**in** to boot-time plugin auto-discovery, set by
/// [`enable_autoload`]. Checked (together with the
/// `LATTICE_DISABLE_PLUGIN_AUTOLOAD` env var, which still overrides) in
/// [`install`].
///
/// ## Why opt-in, and what it cost to learn
///
/// This was an opt-**out** (`disable_autoload`), and 42 of the 45 test files
/// that boot a real `Editor` never called it. Every one of them silently
/// loaded the developer's real `~/.config/lattice/plugins/` — so a test's
/// behaviour depended on which plugins the person running it happened to have
/// installed, and CI (with an empty home) and a laptop disagreed.
///
/// It is not a hypothetical: `lsp_async_wake.rs` asserts that no
/// `async_landed` wake fires within a second of settling, and a real plugin
/// load fires one. The test passed for everyone until an org plugin was
/// installed, then failed on that machine only — the shape that costs an
/// afternoon, because nothing in the failure points at the cause.
///
/// The fix has to be structural rather than 42 edits: a per-file opt-out is a
/// thing the 43rd file forgets, and its absence does not announce itself. So
/// the default is now sealed and production opts in.
///
/// **The trade this accepts:** if the [`enable_autoload`] call is ever lost
/// from the binary's startup, a shipped editor loads no plugins. That is a
/// loud failure — the first run shows it — where the one it replaces was
/// silent and machine-dependent.
static AUTOLOAD_ENABLED: AtomicBool = AtomicBool::new(false);

/// Turn on boot-time plugin auto-discovery for this process.
///
/// **Called by the binary's startup, once, before any `Editor::boot`.** Every
/// other embedder — tests, benches, tools — gets a sealed editor by default
/// and has to say otherwise.
pub fn enable_autoload() {
    AUTOLOAD_ENABLED.store(true, Ordering::Relaxed);
}

/// Write out every plugin's store before the process exits.
///
/// **Called by the binary, after its UI returns.** A store is otherwise
/// written only when it changes, at most once a second, so the last second of
/// changes would be lost on exit: `Drop` never runs for a store whose handle a
/// task on a `static` runtime still holds.
pub fn flush_plugin_stores() {
    lattice_plugin_host::plugin_store::flush_all();
}

/// Suppress boot-time plugin auto-discovery for this process.
///
/// Now that the default is sealed this is only meaningful *after*
/// [`enable_autoload`] — a binary turning discovery back off, or a test in a
/// process that enabled it. Kept because it is the honest inverse and because
/// existing callers state their intent, which is worth reading even where it
/// is a no-op.
pub fn disable_autoload() {
    AUTOLOAD_ENABLED.store(false, Ordering::Relaxed);
}

/// Whether boot-time auto-discovery is currently on. The env override is
/// deliberately NOT consulted: this reports the latch, which is what a caller
/// setting it wants to confirm, and what `autoload_is_opt_in.rs` pins.
pub fn autoload_enabled() -> bool {
    AUTOLOAD_ENABLED.load(Ordering::Relaxed)
}

fn autoload_disabled() -> bool {
    !AUTOLOAD_ENABLED.load(Ordering::Relaxed)
        || std::env::var_os("LATTICE_DISABLE_PLUGIN_AUTOLOAD").is_some()
}

pub fn install(boot: &mut impl SubsystemBoot) {
    let host = match PluginHost::new() {
        Ok(host) => Arc::new(host),
        Err(err) => {
            tracing::warn!(
                error = %err,
                "plugin host unavailable; the editor runs without plugin support"
            );
            return;
        }
    };

    // PO.1 (plugin observability): stand the boundary tracer up — its publisher
    // bound to the runtime bus so every appended `PluginTraceRecord` streams as a
    // typed `PluginTracePushed` event (the `LspLogger` boot-wiring precedent). The
    // seams emit into it (PO.2/PO.3, via `LoaderServices.tracer`); the trace-buffer
    // views subscribe (PO.4). Off the hot path by contract — this only wires it.
    let tracer: PluginTracerHandle = Arc::new(PluginTracer::with_defaults());
    let trace_bus = boot.event_bus().clone();
    tracer.set_event_publisher(Box::new(move |record| {
        trace_bus.publish_typed(PluginTracePushed { record });
    }));
    // PO.5: hand the tracer to the host so each instantiate/spawn stamps the
    // plugin's `log_ctx` and the guest `logging` seam (Layer 2) routes into the
    // same ring as the boundary trace.
    host.set_tracer(tracer.clone());
    // PR.6: hand the host what the guest `project` seam answers from. Both
    // halves are required — the resolver turns a path into a project, the
    // buffer store turns a `buffer` id into that path — so an absent either
    // leaves the seam answering `none` rather than half-answering.
    // CG.4: hand the host the foreground-cancel registry so `<C-g>`
    // interrupts a running guest call, not just the next one.
    // OC.3 / ML.6: hand the host what a plugin's modeline calls act on. Both
    // halves together — a registry with no bus lets a plugin register a
    // descriptor and push content that nothing ever repaints, which is
    // half-wired in the exact way this seam is most likely to be.
    if let Some(modeline) = boot.service::<lattice_mode::ModelineServiceHandle>() {
        host.set_modeline((*modeline).clone(), boot.event_bus().clone());
    } else {
        tracing::debug!("modeline seam unwired: plugin segments will not register");
    }
    // OC.2: hand the host a timer for the `wake-every` seam. `lattice-plugin-host`
    // owns no runtime by design, so it cannot make one — this crate, which spawns
    // every actor, is where an executor is actually in scope.
    host.set_sleeper(Arc::new(TokioSleeper));
    // LH.0.5: the store plugins write output lines into, its publisher bound
    // to the runtime bus (the tracer's wiring, above). Registered as a service
    // so `plugin-output-mode` can seed from it at activation.
    let output: lattice_plugin_host::output::PluginOutputHandle =
        Arc::new(lattice_plugin_host::output::PluginOutput::new());
    let output_bus = boot.event_bus().clone();
    output.set_event_publisher(Box::new(move |pushed| {
        output_bus.publish_typed(pushed);
    }));
    host.set_plugin_output(output.clone());
    boot.register_service::<lattice_plugin_host::output::PluginOutputHandle>(output);
    // LH.0.4: the LSP subsystem publishes itself as the language-server
    // registrar (`lattice_lsp::install`, which runs before this). Looked up
    // under the alias it was registered under.
    if let Some(registrar) = boot.service::<lattice_mode::LanguageServerRegistrarHandle>() {
        host.set_language_server_registrar((*registrar).clone());
    } else {
        tracing::debug!("language-server registrar unwired: `register-server` will refuse");
    }
    if let Some(cancel) = boot.service::<lattice_mode::ForegroundCancelHandle>() {
        host.set_foreground_cancel((*cancel).clone());
    } else {
        tracing::debug!("foreground-cancel unwired: plugin calls run to their budget");
    }
    if let (Some(resolver), Some(buffers)) = (
        boot.service::<lattice_core::ProjectResolverHandle>(),
        boot.service::<lattice_mode::BufferStoreHandle>(),
    ) {
        host.set_project_context((*resolver).clone(), (*buffers).clone());
    } else {
        tracing::debug!("project seam unwired: no resolver or buffer store at plugin install");
    }
    // CD.6b: the store `clamp-position` measures. Its own slot rather than
    // `project`'s, so whether a buffer exists does not depend on whether
    // project resolution was wired.
    if let Some(buffers) = boot.service::<lattice_mode::BufferStoreHandle>() {
        host.set_buffer_store((*buffers).clone());
    } else {
        tracing::debug!("clamp-position unwired: no buffer store at plugin install");
    }
    // OB.3c: which modes are active where, for `buffer-text`'s gate — a
    // plugin reads back only a buffer one of its own modes runs in. Unwired,
    // every read is `none`, and a babel result never finds its block.
    if let Some(query) = boot.service::<lattice_mode::ActiveModesQueryHandle>() {
        host.set_active_modes_query((*query).clone());
    } else {
        tracing::debug!("buffer-text unwired: no active-modes query at plugin install");
    }
    // The tabs and panes, for `layout.snapshot`. Unwired, every snapshot is
    // `none`, and the layout plugin's presets have nothing to re-tile.
    if let Some(query) = boot.service::<lattice_mode::LayoutQueryHandle>() {
        host.set_layout_query((*query).clone());
    } else {
        tracing::debug!("layout.snapshot unwired: no layout query at plugin install");
    }
    // OA.23: what answers "which file did this composed line come from".
    //
    // The registry alone: it maps a view's composed line to a source document,
    // and a source carries its own path. Unwired leaves `excerpt-source`
    // answering `none`, which is what a host with no multibuffers should say.
    if let Some(views) = boot.service::<lattice_multibuffer::MultibufferRegistryHandle>() {
        host.set_excerpt_source_resolver(std::sync::Arc::new(
            lattice_multibuffer::registry::MultibufferExcerptSource::new((*views).clone()),
        ));
    } else {
        tracing::debug!("excerpt-source seam unwired: no multibuffer registry");
    }
    // OA.27: what answers "what is this provider view showing".
    //
    // The per-view scan state, which already holds the arguments the view was
    // opened with and carries them across every re-open. Unwired leaves
    // `view-args` answering an empty list — and a guest reads that as a fresh
    // view, so every chord that walks a view starts over from the default with
    // no error anywhere. That silence is why this wiring has a boot pin.
    if let Some(scan_views) =
        boot.service::<lattice_multibuffer::providers::scan_view::ScanViewServiceHandle>()
    {
        host.set_view_args_resolver(std::sync::Arc::new(
            lattice_multibuffer::providers::scan_view::ScanViewArgs::new((*scan_views).clone()),
        ));
    } else {
        tracing::debug!("view-args seam unwired: no scan-view service");
    }
    // OB.3: where `post-effects` lands. An inbound bus: its send wakes the
    // editor's actor (`async_landed`), and the drain hands the posted batch to
    // the host to apply — so a result a plugin's events seam posts reaches the
    // screen without a keypress. A bare tick callback would sit until the next
    // key (CLAUDE.md, "Async results must reach the screen WITHOUT a keypress").
    let posted = boot.inbound::<lattice_grammar::Effect, _>(|effect| vec![effect]);
    host.set_effect_sink(std::sync::Arc::new(move |effect| {
        if posted.send(effect).is_err() {
            tracing::warn!("post-effects: the editor's inbound path is closed; effects dropped");
        }
    }));
    // OA.30: the counter `refresh-decorations` bumps. Without it a guest
    // decoration producer is asked once and cached forever — its answer never
    // repaints, with no error anywhere, which reads as a broken feature rather
    // than a missing wire.
    if let Some(epoch) = boot.service::<lattice_mode::DecorationEpochHandle>() {
        host.set_decoration_epoch((*epoch).clone());
    } else {
        tracing::debug!("refresh-decorations unwired: no decoration epoch service");
    }

    // Capture the editor environment from the generic boot seams. `service`
    // returns `Arc<Handle-alias>` (double-Arc); unwrap one layer to the handle.
    // CG.10: registered in Phase A, before every install.
    let foreground_cancel = boot
        .service::<lattice_mode::ForegroundCancelHandle>()
        .map(|h| (*h).clone());
    if foreground_cancel.is_none() {
        tracing::warn!(
            "plugin loader: no foreground-cancel service at install; a plugin \
             rebuilt or updated again will build twice rather than be refused"
        );
    }
    let services = LoaderServices {
        // The editor installs with the real git, network and toolchain.
        install: None,
        foreground_cancel,
        media_registry: boot
            .service::<lattice_mode::MediaSourceRegistryHandle>()
            .map(|h| (*h).clone()),
        agenda_registry: boot
            .service::<lattice_mode::ScannedExcerptSourceRegistryHandle>()
            .map(|h| (*h).clone()),
        // CM.2: absent only in harnesses that wire no keymap. A plugin that
        // declares an operator chord then fails its load loudly rather than
        // registering an operator nobody can press.
        operator_chords: boot
            .service::<lattice_mode::OperatorChordWirerHandle>()
            .map(|h| (*h).clone()),
        runtime: Some(boot.runtime_handle().clone()),
        bus: Some(boot.event_bus().clone()),
        // MV.1: where a plugin's declared views register their openers, and
        // where their excerpts land once `build` answers.
        provider_view_registry: boot
            .service::<lattice_mode::ProviderViewRegistryHandle>()
            .map(|h| (*h).clone()),
        multibuffer_registry: boot
            .service::<lattice_multibuffer::registry::MultibufferRegistryHandle>()
            .map(|h| (*h).clone()),
        picker_registry: boot.service::<PickerRegistryHandle>().map(|h| (*h).clone()),
        config_registry: boot.service::<Arc<ConfigRegistry>>().map(|h| (*h).clone()),
        command_registry: boot
            .service::<lattice_grammar::CommandRegistryHandle>()
            .map(|h| (*h).clone()),
        mode_registry: boot
            .service::<lattice_mode::ModeRegistryHandle>()
            .map(|h| (*h).clone()),
        keymap: boot
            .service::<lattice_keymap::KeymapHandle>()
            .map(|h| (*h).clone()),
        meta_sink: boot.service::<PluginMetaSinkHandle>().map(|h| (*h).clone()),
        decoration_registry: boot
            .service::<lattice_mode::GutterDecorationSourceRegistryHandle>()
            .map(|h| (*h).clone()),
        context_registry: boot
            .service::<lattice_mode::ContextSourceRegistryHandle>()
            .map(|h| (*h).clone()),
        theme_registry: boot
            .service::<lattice_theme::ThemeRegistryHandle>()
            .map(|h| (*h).clone()),
        // SG.3a: registered by `editor_boot` beside the theme registry, and
        // for the same reason it must be captured HERE — the loader captures
        // its drain services at install time, so a `signs` plugin's
        // definitions have nowhere to land if the service is registered after
        // this line. `plugin_loader_captures_every_drain_service` is the boot
        // pin that catches it.
        sign_registry: boot
            .service::<lattice_mode::SignRegistryHandle>()
            .map(|h| (*h).clone()),
        // OC.3 / ML.6: registered by `editor_boot` in Phase A, alongside the
        // built-in element registration — well before this line.
        modeline: boot
            .service::<lattice_mode::ModelineServiceHandle>()
            .map(|h| (*h).clone()),
        // CM.6b: registered by `lattice_compilation::install`, which runs
        // early in Phase B — well before this line.
        parser_factories: boot
            .service::<lattice_compilation::CompilationParserFactoriesHandle>()
            .map(|h| (*h).clone()),
        // CR.3: registered by the host in Phase A (the `builtin_topics()`
        // hoist), so it is present well before this line.
        help_topics: boot
            .service::<lattice_help::topics::HelpTopicRegistryHandle>()
            .map(|h| (*h).clone()),
        // CR.4: registered by `lattice_dashboard::install`, which runs early
        // in Phase B — well before this line.
        dashboard_sections: boot
            .service::<lattice_dashboard::DashboardRegistryHandle>()
            .map(|h| (*h).clone()),
        // TR.2b: registered by `editor_boot` in Phase A (TR.1 moved it there
        // from magit precisely so it is present regardless of which feature
        // crates loaded), so it is available well before this line.
        transient_registry: boot
            .service::<lattice_picker::TransientSourceRegistryHandle>()
            .map(|h| (*h).clone()),
        // AT.5c: registered by `lattice_ai::install`, which `editor_boot`
        // runs in Phase B well before this line.
        plugin_tools: boot
            .service::<lattice_ai::llm::tools::plugin::PluginToolsHandle>()
            .map(|h| (*h).clone()),
        tracer: Some(tracer.clone()),
    };
    if services.picker_registry.is_none() {
        // The host always registers the picker registry; its absence means a
        // boot-order regression. Degrade to no plugin support, logged.
        tracing::warn!("picker registry service missing; the editor runs without plugin support");
        return;
    }

    let loader: PluginLoaderHandle = Arc::new(PluginLoader::with_services(host, services));
    // Option A (PL8.C.2): the loader self-registers its `:plugin-load` /
    // `:plugin-unload` / `:plugin-reload` ex-commands into the runtime-mutable
    // command registry — zero host code, the full command surface owned by the
    // loader crate.
    loader.register_ex_commands();
    // PL8.H.1: track plugin health for the manager view — a `PluginCrashed`
    // subscription drained on the runtime flips a trapped plugin to quarantined.
    loader.subscribe_health();
    // PM.3: react to `<id>.enabled` toggles — activate/deactivate a core plugin's
    // default mode live (`:set auto-pair.enabled=false`).
    loader.subscribe_mode_gates();
    // PMF.4: an option a plugin's file access follows (`org.directory`)
    // changing reloads that plugin with the new grant.
    loader.subscribe_grant_options();
    boot.register_service::<PluginLoaderHandle>(loader.clone());

    // PO.4.3: observe `:set plugin.trace-level=…` and push the new default into
    // the tracer live — PO.3's republish then reaches every un-overridden hot gate
    // on the next keystroke. Mechanism B (the dashboard `install_recompose_triggers`
    // precedent): the subsystem that OWNS the tracer subscribes its own
    // `OptionChanged` channel and name-filters, rather than adding a plugin arm to
    // the host's option cascade (mode-ownership — the App stays a thin host). The
    // event carries the new value as a string, so no `lattice-config` value-type
    // coupling — `TraceLevel::parse` bridges (the labels match `PluginTraceLevel`).
    let observer_tracer = tracer.clone();
    let (option_tx, mut option_rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
    boot.event_bus().subscribe(
        EventFilter::kind(EventKind::OptionChanged),
        SubscriptionTarget::Channel(option_tx),
    );
    boot.runtime_handle().spawn(async move {
        while let Some(event) = option_rx.recv().await {
            let Event::OptionChanged { name, new, .. } = event else {
                continue;
            };
            if name != "plugin.trace-level" {
                continue;
            }
            match TraceLevel::parse(&new) {
                Some(level) => observer_tracer.set_default_level(level),
                None => tracing::warn!(value = %new, "ignoring unparseable plugin.trace-level"),
            }
        }
    });

    // PO.1: register the tracer (built above) as a boot service so the
    // trace-buffer views (PO.4) resolve it; the seams already hold it via
    // `LoaderServices.tracer`.
    boot.register_service::<PluginTracerHandle>(tracer);

    // Headless / CI / test opt-out: `LATTICE_DISABLE_PLUGIN_AUTOLOAD` skips the
    // boot-time filesystem discovery below (core plugins + init.rs + on-disk
    // plugins), so a developer's real `~/.config/lattice` never leaks into a
    // test editor and CI can boot deterministically. The loader service and its
    // `:plugin-load` / `:plugin-unload` / `:plugin-reload` ex-commands are
    // already wired above, so manual loading still works — only auto-discovery
    // is suppressed.
    if autoload_disabled() {
        tracing::debug!("plugin auto-load disabled; skipping boot-time plugin discovery");
        return;
    }

    // CI.2: `init.rs` loads FIRST, then on-disk plugins — in ONE task, off the
    // boot thread. init.rs is config authority (`<config>/lattice/init/`, loaded
    // with a boot-capability `Bundled` tier); it must register its
    // `plugin-loaded` subscriptions BEFORE any plugin fires that event, so a
    // deferred `on-plugin-loaded` handler can't miss its plugin
    // (config-and-init.md §3). Both stay OFF the boot thread — a plugin
    // cold-start must not delay boot; contributions appear a frame or two after
    // boot (the eventual-consistency the UX contract permits). An absent init /
    // plugins dir (the common case) is a benign skip.
    let init_dir = crate::default_init_dir();
    let plugins_dir = crate::default_plugins_dir();
    // PM.1: the core-plugins root — prebuilt plugins that ship WITH lattice,
    // discovered from a runtime search path (plugin-manager.md §7). `None` when no
    // runtime root is present (a source checkout with no staged `runtime/`, etc.).
    let core_plugins_dir = crate::default_core_plugins_dir();
    // PL8.D.4: watch the init dir so a rebuilt `init.wasm` auto-reloads without a
    // manual `:reload-config`. A no-op if the dir doesn't exist.
    if let Some(ref dir) = init_dir {
        crate::watch::spawn_init_watcher(loader.clone(), dir.clone(), boot.runtime_handle());
    }
    if core_plugins_dir.is_some() || init_dir.is_some() || plugins_dir.is_some() {
        let loader = loader.clone();
        boot.runtime_handle().spawn(async move {
            // The plugins `lattice.toml` declares, queued before init.rs so
            // both sets are in the queue when it drains; which one wins a
            // shared name is decided there, not by this order. Read here
            // rather than handed over by the editor's config load, so the
            // order of the two loads cannot matter.
            if let Some(config) = lattice_config::default_user_config_path() {
                loader.declare_from_config_file(&config);
            }
            // 0. CORE plugins first (prebuilt runtime root, `Bundled` tier) — PM.1.
            //    They enable via a config gate (PM.3), NOT init.rs, so loading them
            //    before init.rs is correct: a user init.rs `on-plugin-loaded`
            //    handler targets USER plugins (step 2), which still load after it.
            if let Some(core_dir) = core_plugins_dir {
                let n = loader
                    .discover_and_load(&core_dir, TrustTier::Bundled)
                    .await;
                if n > 0 {
                    tracing::info!(
                        count = n,
                        dir = %core_dir.display(),
                        "core plugins loaded from the runtime root"
                    );
                }
            }
            // `enable_mode` requests from `require`, applied after step 2.
            let mut required_modes = Vec::new();
            // 1. init.rs next — AWAITED, so its subscriptions are live before
            //    step 2 loads plugins that fire `plugin-loaded`.
            if let Some(init_dir) = init_dir {
                // PM.7b: build init.rs before loading it. It is a
                // `wasm32-wasip2` component like any other, so the PM.5
                // service builds it — one build primitive, two callers
                // (design §6). This is what removes the "run cargo by hand
                // first" step: an edited init.rs rebuilds on the next boot,
                // and an unchanged one is a pure load that never invokes a
                // toolchain.
                //
                // Failure is a skip. A user whose init.rs stopped compiling
                // must still get an editor — with their previous init.wasm if
                // one exists (`StaleKept`), and without config if not.
                let build_error = build_init_if_needed(&loader, &init_dir).await;
                // PMF.5: init.rs is the user's configuration, so it — and no
                // other plugin — may set an option a plugin's grant follows.
                // Named before it loads, so its first `set-option` already counts.
                if let Ok(init) = crate::discover_one(&init_dir) {
                    loader.set_config_authority(&init.manifest.id);
                }
                match loader.load_path(&init_dir, TrustTier::Bundled).await {
                    Ok(id) => tracing::info!(
                        id = id.0,
                        dir = %init_dir.display(),
                        "user init.rs config loaded"
                    ),
                    // WT.4: **this arm was the silent failure.** One `debug!`
                    // covered two entirely different situations — "the user has
                    // no init.rs", which is normal and uninteresting, and "the
                    // user has an init.rs and it would not load", which is the
                    // most consequential thing that can happen at boot: init.rs
                    // holds the `require` that installs and rebuilds every other
                    // plugin, so when it dies nothing else loads either. The
                    // editor opened, everything was absent, and this line said
                    // it at a level nobody sees.
                    //
                    // A `plugin.toml` or a cargo project in the init dir is
                    // what tells them apart: if one is there the user meant to
                    // have config, so its absence is a failure they need to be
                    // told about. (PMF.10: a scaffold from 0.9.10 on embeds its
                    // manifest and has no `plugin.toml`.)
                    Err(err)
                        if init_dir.join("plugin.toml").is_file()
                            || init_dir.join("Cargo.toml").is_file() =>
                    {
                        tracing::warn!(
                            dir = %init_dir.display(),
                            error = %err,
                            "user init.rs failed to load — plugins it requires will not \
                             install. `:plugins` shows why; `lattice --wit-sync` then \
                             restart if the plugin API has changed"
                        );
                        // The log says it happened; `:plugins` is where a user
                        // goes to ask why their config is not there. A failed
                        // build is the cause when there was one — the load
                        // error it leads to ("no component in this directory")
                        // is what `load_path` deliberately does not record.
                        let detail = build_error.unwrap_or_else(|| crate::error_chain(&err));
                        loader.record_failure(
                            crate::INIT_PLUGIN_ID,
                            &init_dir,
                            TrustTier::Bundled,
                            &detail,
                        );
                    }
                    Err(err) => tracing::debug!(
                        dir = %init_dir.display(),
                        error = %err,
                        "no user init.rs loaded"
                    ),
                }
                // PM.7b / PMF.14: whatever init.rs `require`d is now queued.
                // Resolve, build and stage it BEFORE step 2's on-disk scan —
                // but do not load it: the scan is the one loader for that
                // directory, so a required plugin cannot be loaded twice by
                // two paths into it.
                required_modes = run_required(&loader, crate::RequirePhase::Boot).await;
            }
            // 2. Then the plugins the init.rs handlers react to — `require`d
            //    and hand-installed alike.
            if let Some(dir) = plugins_dir {
                let n = loader
                    .discover_and_load(&dir, TrustTier::UserInstalled)
                    .await;
                if n > 0 {
                    tracing::info!(count = n, dir = %dir.display(), "plugins loaded from disk");
                }
            }
            // 3. use-package's `enable-mode`, now that the plugins it names
            //    are loaded.
            loader.enable_required_modes(required_modes);
            // 4. Anything init.rs set for an option no plugin turned out to
            //    declare (PMF.15).
            loader.report_unclaimed_options();
        });
    }
}

/// PM.7b: build the user's `init.rs` in place, returning the [`BuildOutcome`] —
/// or `None` when the directory holds no cargo project (the common case is a
/// hand-built `init.wasm` dropped in place, which must keep working, so this
/// returns `None` rather than an error and the caller loads the artifact as-is).
///
/// This is the reusable core the boot build ([`build_init_if_needed`]),
/// `:reload-config`, and the plugins view's rebuild-of-`init` all share, so all
/// three compile source → artifact identically. Returning the outcome (rather
/// than logging and discarding it, as the boot-only helper used to) is what lets
/// `:reload-config` surface the compiler error to the user instead of leaving it
/// in a log they were not watching.
///
/// The build stages into the same directory the loader then discovers, so
/// nothing downstream needs to know a build happened.
///
/// Runs on `spawn_blocking`: a cold component build is seconds to minutes, and
/// every caller is either the boot task or an off-keystroke reload task, both of
/// which share the async runtime with the editor (paramount goal #1 / #4).
pub(crate) async fn build_init(init_dir: &std::path::Path) -> Option<crate::build::BuildOutcome> {
    build_in_place(
        std::sync::Arc::new(crate::build::CargoComponentBuilder),
        init_dir,
    )
    .await
}

/// Build the cargo project in `dir` **in place**: the artifact is staged
/// into the directory it was built from, as `<dir-name>.wasm`.
///
/// `init.rs` was the only caller, and there was no reason for it to be. A
/// plugin under `plugins/` whose source sits beside its manifest is the same
/// shape — it is what `--scaffold-plugin` writes — and was the one kind of
/// plugin the editor would not build: the user ran cargo and copied the
/// component by hand, and a build that failed left a directory the scan
/// skipped as "malformed". Everything the init build does applies unchanged:
/// stamp-checked (an unchanged source is a pure load), the API package
/// refreshed first, no resolver, no network.
///
/// `None` when `dir` is not a cargo project — a hand-built component dropped
/// in place must keep working, so that is not an error.
pub(crate) async fn build_in_place(
    builder: std::sync::Arc<dyn crate::build::ComponentBuilder>,
    dir: &std::path::Path,
) -> Option<crate::build::BuildOutcome> {
    if !dir.join("Cargo.toml").is_file() {
        tracing::debug!(
            dir = %dir.display(),
            "not a cargo project; loading any prebuilt component as-is"
        );
        return None;
    }
    let dir = dir.to_path_buf();
    match tokio::task::spawn_blocking(move || {
        let parent = dir.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        crate::build::build_plugin(builder.as_ref(), &dir, &name, &parent, false)
    })
    .await
    {
        Ok(outcome) => Some(outcome),
        Err(e) => {
            tracing::warn!(error = %e, "in-place build task failed to run");
            Some(crate::build::BuildOutcome::Failed {
                error: format!("build task failed to run: {e}"),
            })
        }
    }
}

/// PM.7b: build the user's `init.rs` if its source changed (the boot path).
///
/// A thin wrapper over [`build_init`] that logs the outcome and hands a
/// failure to the loader, returning its diagnostics. A build failure falls
/// back to the previous artifact regardless.
///
/// This used to log and *discard*. At boot nobody is watching `*messages*`,
/// so the warning scrolled past unread and the failure existed nowhere else:
/// `:plugins` showed the old artifact as `cached`, or — with no artifact at
/// all — showed nothing, because a directory with no component in it "is not
/// a plugin" and so is not a failed one either.
async fn build_init_if_needed(
    loader: &crate::PluginLoader,
    init_dir: &std::path::Path,
) -> Option<String> {
    let outcome = build_init(init_dir).await?;
    match outcome.error() {
        Some(error) => {
            tracing::warn!(
                dir = %init_dir.display(),
                %error,
                "init.rs build failed; using the previous build if there is one \
                 (`:plugins` keeps the error)"
            );
            loader.note_build_failure(crate::INIT_PLUGIN_ID, error);
            Some(error.to_string())
        }
        None => {
            tracing::debug!(dir = %init_dir.display(), "init.rs is current");
            None
        }
    }
}

/// Where declared plugins install to, and the git, network and toolchain that
/// install them.
///
/// The loader carries one ([`LoaderServices::install`](crate::LoaderServices));
/// when it is absent, the editor's own ([`InstallEnv::system`]) is used. A test
/// supplies its own so an install never touches the network or the user's
/// plugin directory.
#[derive(Clone)]
pub struct InstallEnv {
    /// The user plugin root: one directory per installed plugin.
    pub user_root: std::path::PathBuf,
    /// Where git sources are checked out.
    pub cache_root: std::path::PathBuf,
    /// Runs git for `Git` sources.
    pub git: Arc<dyn crate::resolve::GitRunner>,
    /// Downloads `Prebuilt` and `Release` sources.
    pub fetcher: Arc<dyn crate::resolve::Fetcher>,
    /// Builds sources into components.
    pub builder: Arc<dyn crate::build::ComponentBuilder>,
}

impl InstallEnv {
    /// The real git, network and toolchain, installing into the user's plugin
    /// root. `None` when no config directory resolves, so there is nowhere to
    /// install.
    pub fn system() -> Option<Self> {
        Some(Self {
            user_root: crate::default_plugins_dir()?,
            cache_root: crate::default_source_cache_dir(),
            git: Arc::new(crate::resolve::SystemGit),
            fetcher: Arc::new(crate::resolve::HttpFetcher),
            builder: Arc::new(crate::build::CargoComponentBuilder),
        })
    }
}

/// PM.7b / PMF.14: resolve and build every declared plugin, then reconcile it
/// with what is loaded ([`PluginLoader::apply_required`]). Returns the
/// `enable_mode` requests a [`RequirePhase::Boot`] run defers until the
/// user-root scan has loaded the plugins.
///
/// [`run_required_in`] with the loader's [`InstallEnv`], or the system's.
///
/// [`RequirePhase::Boot`]: crate::RequirePhase::Boot
pub(crate) async fn run_required(
    loader: &crate::PluginLoader,
    phase: crate::RequirePhase,
) -> Vec<(String, String)> {
    let Some(env) = loader.install_env().or_else(InstallEnv::system) else {
        if !loader.take_required().is_empty() {
            tracing::warn!("require: no config dir; cannot install declared plugins");
        }
        return Vec::new();
    };
    run_required_in(loader, phase, env).await
}

/// Drain the declared plugins, install them through `env`, and reconcile the
/// result with what is loaded.
///
/// Each spec is independent: one broken source costs that plugin and nothing
/// else. Resolution and builds run on `spawn_blocking` — they clone, download
/// and compile — and only the loads return to the async context.
pub async fn run_required_in(
    loader: &crate::PluginLoader,
    phase: crate::RequirePhase,
    env: InstallEnv,
) -> Vec<(String, String)> {
    let specs = loader.take_required();
    if specs.is_empty() {
        return Vec::new();
    }
    tracing::info!(count = specs.len(), "installing declared plugins");

    let user_root = env.user_root.clone();
    let installs = match tokio::task::spawn_blocking(move || {
        crate::pipeline::install_all(
            &*env.git,
            &*env.fetcher,
            &*env.builder,
            &specs,
            &env.cache_root,
            &env.user_root,
            // Uses what the user already has: deterministic, works
            // offline, no network round trip per start. `:plugin-update`
            // is the verb that goes looking for something newer.
            crate::resolve::RefreshPolicy::UseCache,
        )
    })
    .await
    {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "require: install task failed to run");
            return Vec::new();
        }
    };
    loader.apply_required(installs, &user_root, phase).await
}
