//! Plugin host — the WASM Component Model extension substrate (Phase 7).
//!
//! Design fragment: `docs/dev/architecture/plugin-host.md`. Slice plan:
//! `docs/dev/operations/slice-plans/plugin-host.md`. Spec: `design.md` §5.5.
//!
//! **PH7.1a — async runtime core.** The host now runs the canonical async
//! ABI (`design.md` §5.5, fragment §3): the engine has `async_support`, so a
//! plugin's lifecycle exports are `async` and a host call suspends the WASM
//! stack rather than pinning an OS thread. Each call runs under two hard
//! budgets — a **fuel** cap (total work) and an **epoch** deadline
//! (wall-clock) — and either, on exhaustion, traps *cleanly*: the offending
//! call returns a typed [`PluginHostError::Trap`], the [`Store`] is untouched
//! by any other plugin, and the host stays live. A background epoch-ticker
//! thread bumps the engine epoch so the wall-clock deadline actually fires.
//!
//! The lib owns no async runtime: methods are `async fn`, so the *caller*
//! (the editor's multi-thread pool — never the `current_thread` actor)
//! drives them. Running two plugins on two tasks runs them on two cores.
//!
//! **PH7.1b — module cache + lazy instantiation.** The AOT (Cranelift) compile
//! of a component is cached on disk (via wasmtime's own cache, keyed on bytes +
//! compiler config + target + wasmtime version), so a second launch reuses the
//! cached module instead of recompiling. Lazy instantiation is *structural*
//! here, not a new type: [`PluginHost::compile`] loads/caches a [`Component`]
//! without instantiating it; the [`Store`] and instance are created only by an
//! explicit [`PluginHost::instantiate`] call. When the contribution model lands
//! (PH7.3+), that call is what a plugin's *first contribution invocation* will
//! trigger.
//!
//! **PH7.2 — capability & security model.** Each plugin now instantiates
//! under a [`CapabilityGrant`] computed from its [`PluginManifest`] and
//! [`TrustTier`] (fragment §6). The grant is *enforced*, not advisory: each
//! [`Store`]'s WASI view is built with exactly its granted filesystem preopens
//! plus a private per-plugin data dir, so a plugin without an `fs:write` grant
//! cannot reach a path outside its data dir at the WASI layer (WASI has no
//! ambient authority). `net:http` / `proc:spawn` ride the grant as metadata for
//! the capability-gated `host-services` seam (PH7.3+); they are deliberately
//! *not* wired into the raw WASI view (see [`capability`]). The host also
//! issues each plugin a monotonic [`PluginId`] and stamps
//! [`SourceLayer::Plugin`] provenance from its own ground truth — a plugin
//! cannot forge provenance (`lattice_grammar::source` has no public
//! `SourceLocation` setter). See [`manifest`] and [`capability`].
//!
//! The end-to-end "a guest attempts a write and WASI denies it" proof lands at
//! PH7.4 with the real `wasm32-wasip2` `fuzzy-finder` (the guest toolchain PH7.0
//! deferred to that slice); PH7.2 proves the model at the host layer — grant
//! computation, the grant→preopen mapping, provenance issuance — with the
//! WASI-layer OS enforcement itself resting on wasmtime's tested guarantee.
//!
//! Still owned by later slices: every contribution seam (PH7.3+). The first
//! consumer of the `plugin` lifecycle world is the user's `init.rs`; the no-op
//! component the tests instantiate is the degenerate `init.rs`.

pub mod boundary;
pub mod boundary_app_effect;
pub mod boundary_config;
pub mod boundary_context;
pub mod boundary_decoration;
pub mod boundary_effect;
pub mod boundary_event;
pub mod boundary_grammar;
pub mod boundary_layout;
pub mod boundary_picker;
pub mod buffer;
pub mod capability;
pub mod completion_host;
pub mod completion_source;
pub mod completion_task;
pub mod config_host;
// TC.2 — the sticky-context producer seam. Trio mirroring `decoration_*`:
// the bindgen world, the actor bridge, the native-trait adapter.
pub mod context_host;
pub mod context_source;
pub mod context_task;
/// CR.4: the `dashboard` guest→host section seam.
pub mod dashboard_host;
pub mod media_host;
pub mod media_source;
pub use crate::media_source::WasmMediaSource;
pub mod decoration_host;
pub mod decoration_source;
pub mod decoration_task;
// OM.A1: the `scanned-excerpt-source` guest→host producer seam.
pub mod scan_host;
pub mod scan_task;
pub mod scanned_excerpt_source;
pub use crate::scanned_excerpt_source::{WasmScannedExcerptSource, normalise_extensions};
// XF.4: the fs:write gate for guest-returned effects, applied at the
// boundary where the plugin's provenance is still known.
pub mod effect_authorizer;
pub use crate::effect_authorizer::EffectAuthorizer;
pub mod error_parser_host;
pub mod event_task;
pub mod events_host;
pub mod grammar_host;
pub mod grammar_trampoline;
/// CR.3: the `help` guest→host topic-registration seam.
pub mod help_host;
pub mod media_task;
// LG.3c: the `language` guest→host registration seam.
pub mod host_services;
pub mod keymap_host;
pub mod language_host;
// AT.5 — the `llm-tools` seam: tools a plugin offers the LLM assistant. The
// bindgen world and the actor bridge; the adapter to lattice-ai's `ToolPlugin`
// lives in the plugin loader, so this crate never compiles the llm layer.
pub mod llm_tools_host;
pub mod llm_tools_task;
pub mod manifest;
pub mod mode_host;
pub mod multibuffer_view_host;
pub mod multibuffer_view_task;
pub mod output;
pub mod picker_host;
pub mod picker_source;
pub mod picker_task;
pub mod plugin_manager_host;
pub mod scan_cache;
// OR.1: the durable, plugin-scoped byte store the `host-services` `store-*`
// calls act on. One per manifest id, shared across every seam's `Store`.
pub mod plugin_store;
pub mod teardown;
// TR.2b — the `transient-source` guest→host keyed-menu seam. Trio mirroring
// `picker_*`: the bindgen world, the actor bridge, the registry-builder adapter.
pub mod transient_host;
pub mod transient_source;
pub mod transient_task;
// TC.4 — the `theme` element-registration seam. Guest imports `register-element`
// and the host inserts into the SAME registry builtins live in.
pub mod sign_host;
pub mod theme_host;
pub mod trace;
pub mod trampoline;
pub mod tree_resource;
// OR.2: the `host-services.watch` / `unwatch` seam — a debounced directory
// watch whose batches are addressed to the plugin that armed them.
mod download_host;
mod extract_host;
mod job;
mod process_host;
pub mod ui_host;
pub mod wake;
mod watch_host;

pub use boundary::WitBoundary;
pub use capability::{
    CapabilityGrant, FsGrant, GrantOutcome, PreopenSpec, TrustTier, build_wasi_ctx, grant,
};
pub use completion_source::WasmCompletionSource;
pub use completion_task::{CompletionActor, CompletionClient};
pub use context_source::WasmContextSource;
pub use context_task::{ContextActor, ContextClient};
pub use decoration_source::WasmDecorationSource;
pub use decoration_task::{DecorationActor, DecorationClient};
/// PRL.1: the hardened download core, for the host's own plugin installer.
pub use download_host::{Hosts, Limits as DownloadLimits, download_to_file, fetch_bytes};
pub use llm_tools_task::{LlmToolsActor, LlmToolsClient};
pub use manifest::{
    Capability, CapabilityParseError, ManifestError, OptionPath, PluginManifest, PluginSeam,
    SpawnOption,
};
pub use picker_source::WasmPickerSource;
pub use picker_task::{PickerActor, PickerClient};
pub use teardown::{PluginTeardown, TeardownRegistries, TeardownReport};
pub use trace::{
    Direction, HotGate, PluginTracePushed, PluginTraceRecord, PluginTracer, PluginTracerHandle,
    TraceLevel, TraceOutcome,
};
pub use transient_source::{project_transient_context, spec_from_wit, transient_builder};
pub use transient_task::{TransientActor, TransientClient};
/// OC.2: the injected timer the wake seam sleeps on. The lib owns no runtime, so
/// the caller supplies this (the loader's is backed by `tokio::time::sleep`).
pub use wake::{Sleeper, SleeperHandle};
/// The compiled component — the return type of [`PluginHost::compile`],
/// re-exported so callers (the plugin loader) can name it without a direct
/// `wasmtime` dependency.
pub use wasmtime::component::Component;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use lattice_runtime::EventBus;

use lattice_grammar::SourceLayer;
use wasmtime::component::{HasSelf, Linker};
use wasmtime::{Cache, CacheConfig, Config, Engine, Store};
use wasmtime_wasi::{ResourceTable, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

// Host bindings for the `plugin` lifecycle world, async per the canonical
// ABI. The generated `Plugin` type carries async `call_activate` /
// `call_deactivate` and an async `instantiate_async`.
wasmtime::component::bindgen!({
    world: "plugin",
    path: "../lattice-wit/wit",
    // Generate async `call_activate` / `call_deactivate` + `instantiate_async`
    // for every export. (wasmtime 46 replaced the old top-level `async: true`
    // with this per-function form; async is always available on the engine,
    // so `Config::async_support` is a no-op and intentionally not called.)
    exports: { default: async },
    // NB: the `document` resource's host trait + `with`-mapping to
    // `DocumentResource` land at PH7.3d, not here. bindgen only lets a `with`
    // entry bind a resource that a *world function signature* references, and
    // no signature takes a `document` until the picker-source `init(ctx)` seam
    // (PH7.3d/PH7.4). `use buffer.{buffer-snapshot}` (in `plugin.wit`) emits the
    // owned record mirror this slice projects into; the resource backing
    // (`buffer::DocumentResource`) is ready to be `with`-mapped then.
});

/// Fuel granted for the (trivial) instantiation step, before per-call budgets
/// take over. Generous so instantiation never trips the fuel trap; a real
/// plugin's `activate` work is bounded by [`PluginBudget::fuel`] instead.
const INSTANTIATION_FUEL: u64 = 1_000_000_000;

/// How often the epoch-ticker thread bumps the engine epoch. The epoch
/// deadline is expressed in ticks, so this is the wall-clock granularity of
/// the deadline (≈1ms).
const EPOCH_TICK_INTERVAL: Duration = Duration::from_millis(1);

/// Per-call resource budget. Both limits are hard: whichever is hit first
/// traps the call cleanly.
#[derive(Debug, Clone, Copy)]
pub struct PluginBudget {
    /// Fuel (≈ units of work) a single lifecycle call may consume before it
    /// traps with [`TrapKind::Fuel`].
    pub fuel: u64,
    /// Milliseconds of WALL CLOCK a single call may run before it traps with
    /// [`TrapKind::Epoch`].
    ///
    /// OA.0b made that literal. It used to be enforced by counting deadline-
    /// callback firings, which equals elapsed milliseconds only while the
    /// guest executes guest code continuously — one epoch checkpoint crossed
    /// per [`EPOCH_TICK_INTERVAL`]. A guest that calls host imports in a loop
    /// is suspended for most of its wall clock and crosses far fewer, so the
    /// budget stretched by the ratio of host time to guest time: an org agenda
    /// scan ran 6.8 s against this set to 1_000 and never tripped.
    ///
    /// **The new accounting is stricter, and one consequence is worth
    /// knowing.** Time the OS spends descheduling the thread now counts
    /// against the call, where firing-count quietly forgave it. That is the
    /// correct measure for the thing this guards — the editor was stalled
    /// either way — but if a sync grammar contribution ever false-trips under
    /// load, the fix is to raise [`Self::grammar`]'s deadline, NOT to go back
    /// to counting firings. Fuel is the primary bound on that path by design.
    pub epoch_deadline: u64,
}

impl Default for PluginBudget {
    fn default() -> Self {
        // Generous defaults: a well-behaved `activate` finishes far inside
        // these. PH7.5 tightens them into CI-gated budgets.
        //
        // 5s for the same reason as `event()`: this covers the ASYNC seams
        // (the scan producer, pickers, media, lifecycle `activate`), every one
        // of which blocks in host imports whose duration it cannot control, and
        // since OA.0b that time is charged to the guest. Fuel is the compute
        // bound; this only has to stop a guest that blocks forever.
        Self {
            fuel: 1_000_000_000,
            epoch_deadline: 5_000,
        }
    }
}

impl PluginBudget {
    /// The Reflex-class budget for the **synchronous** grammar trampoline
    /// (`plugin-host.md` §7). Grammar `apply` / `parse_args` run on the
    /// keystroke path, so — unlike the generous
    /// lifecycle/async [`default`](Self::default) (~1s epoch) — a plugin
    /// contribution must not stall the keystroke.
    ///
    /// **Fuel is the primary Reflex bound.** A grammar guest runs on the sync
    /// linker with no async host import, so it cannot *block* (no I/O to await) —
    /// it can only compute or spin, and both are fuel-bounded. `10M` fuel is
    /// ~one display frame of compute (Cranelift-compiled), ample for a real
    /// motion's arithmetic but a hard cap on a runaway loop; that is what keeps a
    /// plugin motion off the keystroke's critical path.
    ///
    /// **Epoch is a jitter-proof wall-clock *backstop*, not the tripwire.** The
    /// ticker granularity is 1ms ([`EPOCH_TICK_INTERVAL`]); a 2-tick deadline
    /// false-positives when the OS deschedules the dispatch thread mid-call
    /// (observed under a criterion warmup's millions of iterations). So the epoch
    /// is set generously — it must never trip on scheduling jitter, and only
    /// catch the pathological case fuel somehow misses (near-impossible for a
    /// sync compute guest). Armed before every guest call — distinct from the
    /// lifecycle/producer budget by design.
    ///
    /// **A trap of either kind ends the instance, not just the call.** The
    /// trampoline turns it into
    /// [`CommandError::Plugin`](lattice_grammar::CommandError::Plugin), never a
    /// hang, and trips the instance's `Quarantine`: a `Store` that trapped
    /// cannot be trusted again, so `PluginCrashed` fires once and every later
    /// grammar call to that instance answers "plugin quarantined" until
    /// `:plugin-reload` mints a fresh one. That is why the deadline must not
    /// false-trip, and why work that grows with a file belongs on the events
    /// seam, in bounded steps, rather than on a key.
    ///
    /// **50ms was not jitter-proof, so this is 250.** A trivial org
    /// `:org-clock-in` — read a line, rewrite it, emit an event — overran 50ms
    /// and trapped whenever the machine was saturated (reproduced with one busy
    /// loop per core). That is precisely the false-trip this deadline's own
    /// prose said must not happen, and the fix it prescribed: raise the
    /// deadline, never go back to counting firings.
    ///
    /// 250ms costs nothing real. Fuel remains the actual bound at ~one frame of
    /// compute, so a runaway still dies on fuel in milliseconds; the epoch only
    /// has to exceed the worst descheduling window, and 5× the observed failure
    /// is that with room.
    pub fn grammar() -> Self {
        Self {
            fuel: 10_000_000,
            epoch_deadline: 250,
        }
    }

    /// The budget for a plugin **event handler** (`on-event`, PH7.8c; §7 "major-
    /// mode event handler"). Unlike grammar's Reflex budget, event delivery is
    /// **off the keystroke path** (async, on the plugin's own actor task), and a
    /// handler runs on the *async* linker — so it may legitimately `await` a
    /// capability-gated `host-services` call. A tight sub-frame epoch would
    /// false-trip such a suspend, so the **epoch is a generous backstop** (~1s,
    /// the lifecycle default) and **fuel is the primary bound**: `100M` ≈ ~10
    /// frames of compute, ample for a real hook (recolour a gutter, index a
    /// symbol) yet a hard cap on a runaway loop. A trap is caught per-delivery by
    /// the [`EventActor`](crate::event_task::EventActor) → the delivery is
    /// skipped with a warn, the plugin stays subscribed, other subscribers are
    /// untouched (§8). The marshalling+dispatch overhead itself is the CI-gated
    /// `< 250µs p99` row (PH7.8d), distinct from this runaway guard.
    ///
    /// **5s, not 1s, and the reason is what the epoch measures.** Since OA.0b
    /// the deadline counts wall time including the time the guest sits BLOCKED
    /// in a host import — correct, because a guest looping over imports was
    /// otherwise unbounded (an agenda scan ran 6.8 s against a 1 s deadline
    /// without tripping). The cost is that a handler is now charged for host
    /// work it cannot make faster: org's roam scan opens with one `walk` of the
    /// corpus, and under a saturated machine that single import took 1106 ms —
    /// so a healthy plugin trapped, and since a trap kills the instance
    /// ([`Quarantine::trip`]) the whole index died with it.
    ///
    /// Raising it does not weaken what the guard is for. Fuel still caps guest
    /// COMPUTE at ~10 frames, so a spinning handler dies in milliseconds
    /// regardless; the epoch's remaining job is bounding a guest that blocks in
    /// imports forever, and 5 s bounds that just as surely as 1 s. What it buys
    /// is that legitimate work — which a guest already self-limits to 250 ms
    /// per delivery — is 20× inside the budget instead of within noise of it.
    pub fn event() -> Self {
        Self {
            fuel: 100_000_000,
            epoch_deadline: 5_000,
        }
    }

    /// The budget for a plugin **decoration producer** (`gutter-decorations`,
    /// PH7.9). Like the event budget, decoration production is **off the render
    /// path** (async, on the plugin's actor task, triggered by an edit / scroll /
    /// diagnostic change) and the producer runs on the async linker (it may
    /// `await` a `host-services` call — a git-gutter source reading the repo). So
    /// the **epoch is a generous ~1 s backstop** and **fuel is the primary bound**
    /// (`100M` ≈ ~10 frames of compute — ample for a real diff/annotate pass, a
    /// hard cap on a runaway). A trap is caught per-call by the
    /// [`DecorationActor`](crate::decoration_task::DecorationActor) → the trigger
    /// yields no decorations and the cached snapshot keeps its prior value (§8, no
    /// flicker). The §7 `< 50 µs p99` "segment update" gate is on the marshalling
    /// + dispatch overhead, distinct from this runaway guard.
    pub fn decoration() -> Self {
        Self {
            fuel: 100_000_000,
            epoch_deadline: 1_000,
        }
    }

    /// TC.2: budget for a `context-scopes` produce call. Deliberately the same
    /// shape as [`Self::decoration`] and for the same reason — both are async
    /// producers the host drives off the render path, so the guard is against a
    /// runaway, not against latency. Context is the more expensive of the two
    /// (a whole-buffer tree-sitter query rather than a per-line walk), and the
    /// budget is generous enough that a legitimate query on a large file
    /// finishes well inside it; `context.max-file-lines` is what bounds the
    /// intended work, this is what bounds the unintended.
    pub fn context() -> Self {
        Self {
            fuel: 100_000_000,
            epoch_deadline: 1_000,
        }
    }
}

/// Why a lifecycle call trapped. Fuel/epoch are the *expected* runaway-guard
/// outcomes; `Other` is any genuine wasm trap (unreachable, OOB, a guest
/// panic).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrapKind {
    /// The call exhausted its fuel budget (a compute runaway).
    Fuel,
    /// The call ran past its epoch (wall-clock) deadline.
    Epoch,
    /// CG.4: the user pressed `<C-g>` while the call was running.
    ///
    /// Deliberately NOT a crash. Fuel/epoch/other mean the plugin
    /// misbehaved and should be quarantined; this means the user changed
    /// their mind, and quarantining a plugin for that would punish it for
    /// being interruptible.
    Cancelled,
    /// Any other wasm trap (unreachable, out-of-bounds, guest panic).
    Other,
}

impl TrapKind {
    /// A short, stable machine label (`"fuel"` / `"epoch"` / `"trap"`) for the
    /// [`lattice_protocol::Event::PluginCrashed`] payload and structured logs. Distinct from the
    /// [`Display`](std::fmt::Display) impl's human sentence: subscribers match on
    /// this without parsing prose, and it never changes with copy edits.
    pub fn label(self) -> &'static str {
        match self {
            TrapKind::Fuel => "fuel",
            TrapKind::Epoch => "epoch",
            TrapKind::Cancelled => "cancelled",
            TrapKind::Other => "trap",
        }
    }
}

impl std::fmt::Display for TrapKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            TrapKind::Fuel => "out of fuel",
            TrapKind::Epoch => "epoch deadline exceeded",
            TrapKind::Cancelled => "cancelled by the user",
            TrapKind::Other => "wasm trap",
        };
        f.write_str(s)
    }
}

/// Typed error surface for the plugin host. No host path panics — every
/// failure mode is a value here (the four-artefact graceful-error clause).
/// `anyhow::Error` is wasmtime's error type; each variant carries it as
/// `#[source]`.
#[derive(Debug, thiserror::Error)]
pub enum PluginHostError {
    /// The wasmtime engine could not be built from the host config.
    #[error("failed to build the wasmtime engine")]
    Engine(#[source] anyhow::Error),

    /// The epoch-ticker background thread could not be spawned (the OS refused a
    /// thread). Surfaced rather than panicked — no host-construction path panics
    /// (the "every failure mode is a value" invariant).
    #[error("failed to spawn the epoch-ticker thread")]
    EpochTicker(#[source] std::io::Error),

    /// The component linker could not be populated with the WASI host
    /// functions (PH7.2). A host-setup failure, surfaced rather than panicked.
    #[error("failed to add WASI to the plugin component linker")]
    Linker(#[source] anyhow::Error),

    /// The on-disk module cache could not be initialised (bad directory,
    /// I/O error). A caching failure must never fail the host — callers may
    /// fall back to an uncached host — so this is surfaced, never panicked.
    #[error("failed to initialise the plugin module cache")]
    Cache(#[source] anyhow::Error),

    /// Component bytes were malformed or failed AOT compilation.
    #[error("failed to compile the plugin component")]
    Compile(#[source] anyhow::Error),

    /// The component compiled but could not be instantiated (a missing
    /// import, or fuel exhausted during the start function).
    #[error("failed to instantiate the plugin component")]
    Instantiate(#[source] anyhow::Error),

    /// A grammar plugin declared a malformed contribution spec (PH7.7c): an
    /// `arg-spec` / `latency-class` / `surface-form` that could not cross the
    /// boundary. Fails registration loudly (the spec is structurally wrong),
    /// unlike a *runtime* `apply` failure, which degrades gracefully to a no-op.
    #[error("plugin grammar spec is malformed: {0}")]
    GrammarSpec(String),

    /// A lifecycle export trapped. Fuel/epoch exhaustion and genuine wasm
    /// traps all land here as a value — the call is a no-op with a typed
    /// error and the host stays live.
    #[error("plugin lifecycle export `{func}` trapped: {kind}")]
    Trap {
        /// The export that trapped (`"activate"` / `"deactivate"`).
        func: &'static str,
        /// What caused the trap (fuel / epoch / other).
        kind: TrapKind,
        /// The underlying wasmtime trap.
        #[source]
        source: anyhow::Error,
    },

    /// A guest call was routed to a per-plugin actor task
    /// ([`picker_task`]) whose channel is closed — the task has ended and
    /// dropped its `Store` (teardown, or a fatal error unwound the loop). The
    /// call is a no-op with a typed error; the *caller* stays live. This is the
    /// bridge's graceful surface for "the plugin is gone", distinct from
    /// [`Trap`](Self::Trap) (the plugin ran but its call failed).
    #[error("plugin actor for `{func}` is no longer running")]
    PluginGone {
        /// The export the caller was trying to reach (`"spec"` / `"init"` /
        /// `"accept"`).
        func: &'static str,
    },

    /// The plugin instance is quarantined (PH7.12): a prior lifecycle / callback
    /// call trapped, tripping crash-quarantine, so this call short-circuits
    /// *before* re-entering the dead `Store`. Distinct from [`Trap`](Self::Trap)
    /// (the plugin ran and its call failed) and [`PluginGone`](Self::PluginGone)
    /// (the actor's channel is closed): the actor is still alive, but the instance
    /// is dead-until-reinstantiation. The `PluginCrashed` event already fired on
    /// the first trap; this variant is the quiet no-op every subsequent call
    /// returns until a reload (PH7.12b) mints a fresh instance.
    #[error("plugin is quarantined; `{func}` short-circuited after an earlier crash")]
    Quarantined {
        /// The export the caller was trying to reach.
        func: &'static str,
    },

    /// A value crossing the picker boundary could not be converted between its
    /// WIT mirror and the native type — a malformed record the guest returned
    /// (e.g. a non-UTF-8 path, §4.4), or a native value with no WIT
    /// representation. Carries the boundary layer's message. Never lossy: a
    /// conversion that cannot be represented is this typed error, not a silent
    /// drop.
    #[error("picker boundary conversion failed: {0}")]
    Boundary(String),
}

/// Re-arm a `Store`'s fuel + epoch budget before a call, so each call gets a
/// fresh allowance rather than sharing a running total. Shared by the
/// [`LoadedPlugin`] lifecycle path and the [`picker_task`] actor loop.
pub(crate) fn arm_store(
    store: &mut Store<PluginState>,
    budget: PluginBudget,
) -> Result<(), PluginHostError> {
    store
        .set_fuel(budget.fuel)
        .map_err(|e| PluginHostError::Instantiate(e.into()))?;

    // CG.4/CG.12: refresh the token this call may be cancelled by, ONCE, here.
    // The registry is behind a mutex; the token is a plain atomic. Taking
    // the lock per call and polling the atomic per tick is the split
    // `foreground_cancel`'s own docs prescribe.
    //
    // The token is `ForegroundCancel`'s interrupt token (CG.12): `<C-g>`
    // flips it and installs a fresh one, so a call is stopped by a press
    // made WHILE it runs — not by one made before it started, and never by
    // another task beginning (the retired `arm()` let a new search kill a
    // call that had adopted its predecessor's token).
    let state = store.data_mut();
    state.epoch_spent = 0;
    state.epoch_started = Some(std::time::Instant::now());
    state.cancel_token = state.cancel.as_ref().and_then(|c| c.current_token());

    // The deadline is re-armed ONE TICK AT A TIME so the callback runs
    // every ~1ms and can poll the token. That moves enforcement of
    // `budget.epoch_deadline` in here — wasmtime counts to 1 repeatedly,
    // we count the total. Same ceiling, checked by us.
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(move |mut ctx| {
        let state = ctx.data_mut();
        if let Some(token) = &state.cancel_token
            && token.is_cancelled()
        {
            // Traps the guest. `classify_trap` maps this back to
            // `TrapKind::Cancelled` so the caller can tell "the user
            // stopped it" from "the plugin ran away".
            return Err(wasmtime::Error::msg(CANCELLED_TRAP));
        }
        state.epoch_spent += 1;
        // OA.0b: measured against the clock, NOT against the number of times
        // this callback has run. The two agree only while the guest is
        // executing guest code continuously — one checkpoint crossed per
        // tick, one firing per tick. A guest that calls host imports in a
        // loop is suspended for most of its wall clock, and wasmtime reports
        // an exceeded deadline ONCE on re-entry however many ticks passed. So
        // the old firing count ran arbitrarily slower than real time, and the
        // budget it enforced was not a time budget at all: an org agenda scan
        // ran 6.8 s against a 1 s deadline without ever tripping it.
        if epoch_budget_exceeded(state.epoch_started, budget.epoch_deadline) {
            return Err(wasmtime::Error::msg(EPOCH_TRAP));
        }
        Ok(wasmtime::UpdateDeadline::Continue(1))
    });
    Ok(())
}

/// Has this call outrun `epoch_deadline` milliseconds since `started`?
///
/// Split out so the accounting is testable without a guest: the bug OA.0b
/// fixed lived entirely in this decision, and reproducing it end to end needs
/// a guest that blocks in a host import, which no fixture provides.
///
/// `None` (nothing armed) never trips — a call with no start time recorded is
/// not one we can time, and trapping it would be worse than letting the fuel
/// bound catch it.
fn epoch_budget_exceeded(started: Option<std::time::Instant>, deadline_ms: u64) -> bool {
    let Some(started) = started else {
        return false;
    };
    started.elapsed() >= std::time::Duration::from_millis(deadline_ms)
}

/// The most bytes one `host-services.defer` carries.
const DEFER_LIMIT: usize = 4 * 1024 * 1024;

/// Marker in the trap message for a call stopped by `<C-g>` (CG.4).
///
/// A string rather than a typed error because it has to survive
/// `wasmtime::Error`'s round-trip through the guest trap — the same
/// reason `classify_trap` matches on `wasmtime::Trap` variants rather
/// than carrying host types across.
pub(crate) const CANCELLED_TRAP: &str = "lattice: plugin call cancelled by the user";

/// Marker for a call that outran `budget.epoch_deadline` (CG.4 moved
/// this enforcement out of wasmtime's countdown and into our callback).
pub(crate) const EPOCH_TRAP: &str = "lattice: plugin call exceeded its time budget";

/// Classify a wasmtime call error into a [`TrapKind`] for reporting.
pub(crate) fn classify_trap(err: &wasmtime::Error) -> TrapKind {
    // CG.4: the epoch callback raises these two, so they arrive as plain
    // errors rather than `wasmtime::Trap` variants — checked FIRST,
    // because a callback-raised error may also carry a Trap in its
    // chain and `Interrupt` would otherwise swallow a cancellation.
    // `{:#}` renders the WHOLE anyhow chain. `to_string()` shows only the
    // outermost context, and wasmtime wraps a callback-raised error in
    // trap context — so the marker is never in the top line.
    let text = format!("{err:#}");
    if text.contains(CANCELLED_TRAP) {
        return TrapKind::Cancelled;
    }
    if text.contains(EPOCH_TRAP) {
        return TrapKind::Epoch;
    }
    match err.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::OutOfFuel) => TrapKind::Fuel,
        Some(wasmtime::Trap::Interrupt) => TrapKind::Epoch,
        _ => TrapKind::Other,
    }
}

/// Per-instance crash-quarantine, shared by every repeated-call plugin surface
/// (the four actors — event / picker / decoration / completion — and the
/// grammar apply path). A component trap taints its instance irrecoverably:
/// wasmtime offers no rollback, so a `Store` that trapped once will keep
/// failing. The first trap trips quarantine here — [`lattice_protocol::Event::PluginCrashed`]
/// fires exactly once on the bus, an `info!` records the death — and every
/// later call short-circuits (via [`is_tripped`](Self::is_tripped)) *before*
/// re-entering the dead `Store`. This turns today's "tainted instance keeps
/// re-failing, each logged" behaviour into a clean one-shot crash signal plus a
/// silent no-op. Reload (PH7.12b) mints a fresh instance with a fresh,
/// untripped `Quarantine`.
///
/// Isolation is the guarantee: tripping touches only this instance's flag and
/// publishes one event; the actor, bus, every other plugin, and the editor are
/// untouched.
pub(crate) struct Quarantine {
    plugin: PluginId,
    bus: Arc<EventBus>,
    tripped: bool,
}

impl Quarantine {
    pub(crate) fn new(plugin: PluginId, bus: Arc<EventBus>) -> Self {
        Self {
            plugin,
            bus,
            tripped: false,
        }
    }

    /// Whether a prior trap has quarantined this instance. Callers short-circuit
    /// when this is `true` rather than re-entering the dead `Store`.
    pub(crate) fn is_tripped(&self) -> bool {
        self.tripped
    }

    /// Trip quarantine on a trap. Idempotent: the first call publishes exactly
    /// one [`lattice_protocol::Event::PluginCrashed`] and logs; a second call (a race, or a caller
    /// that forgot to check [`is_tripped`](Self::is_tripped)) is a silent no-op —
    /// the instance is already known dead and the event has already fired.
    pub(crate) fn trip(&mut self, func: &'static str, kind: TrapKind) {
        // CG.4: `<C-g>` is not a crash. Fuel / epoch / other mean the
        // plugin misbehaved and the instance is dead; cancellation means
        // the USER changed their mind, and the instance is perfectly
        // healthy. Quarantining here would punish a plugin for being
        // interruptible — press `<C-g>` on a slow picker and the plugin
        // would be dead until reload.
        if kind == TrapKind::Cancelled {
            tracing::debug!(
                plugin = self.plugin.0,
                func,
                "plugin call cancelled by the user; instance stays live"
            );
            return;
        }
        // Epoch is NOT softer than fuel here, and the evidence is worth
        // keeping. An epoch overrun does say something weaker about the guest —
        // it ran long on the wall clock, which under load happens to a healthy
        // plugin — so a strike count that tolerated one overrun was tried.
        //
        // It does not work, because a wasm trap does not unwind: Rust
        // destructors never run, so a trap taken inside a
        // `RefCell::borrow_mut()` scope leaves that cell borrowed for the life
        // of the instance and every later call panics on it. Letting a second
        // delivery through produced exactly that — an `Epoch` trap followed
        // immediately by a `kind=Other` guest trap on the next event.
        //
        // So the instance really is dead however it trapped, and the only
        // useful lever is not trapping: see the budgets on `PluginBudget`.
        if self.tripped {
            return;
        }
        self.tripped = true;
        // info!, not warn!: a plugin dying is a one-shot, user-actionable event
        // (the notification / plugin-manager surface acts on it), not a
        // per-keystroke diagnostic. Later short-circuits are silent.
        tracing::info!(
            plugin = self.plugin.0,
            func,
            kind = kind.label(),
            "plugin quarantined after trap"
        );
        self.bus.publish(lattice_protocol::Event::PluginCrashed {
            plugin: self.plugin.0,
            func: func.to_string(),
            kind: kind.label().to_string(),
        });
    }
}

/// Map a raw wasmtime call result for a repeated-call actor export: on a trap,
/// trip `quarantine` (fires `PluginCrashed` once) and return a typed [`Trap`];
/// otherwise pass the value through. The paired short-circuit —
/// `if quarantine.is_tripped() { return Err(Quarantined { func }) }` at the top
/// of each export — keeps a dead instance from ever re-entering its `Store`.
/// Shared by the picker / decoration / completion actors (the event actor's
/// `deliver` is `()`-returning, so it trips inline).
///
/// [`Trap`]: PluginHostError::Trap
pub(crate) fn trip_and_map<T>(
    quarantine: &mut Quarantine,
    func: &'static str,
    result: wasmtime::Result<T>,
) -> Result<T, PluginHostError> {
    match result {
        Ok(v) => Ok(v),
        Err(source) => {
            let kind = classify_trap(&source);
            quarantine.trip(func, kind);
            Err(PluginHostError::Trap {
                func,
                kind,
                source: source.into(),
            })
        }
    }
}

/// PO.2 — the traced [`trip_and_map`]: map the guest result AND emit a boundary
/// [`PluginTraceRecord`](crate::trace::PluginTraceRecord) into `tracer` (when a
/// seam actor was wired with one). A successful call records at `Debug` — dropped
/// by the default `Info` gate, so there is no per-call noise unless the plugin is
/// raised to `debug`/`trace`; a trap records at `Error`, always kept. The seams
/// are async (off the actor thread), and emission is a cheap gated push, so this
/// stays off the editor hot path (design §4). `fuel_delta` is `0` for now — wall
/// time is the primary signal; fuel accounting is a later refinement.
pub(crate) fn trip_and_map_traced<T>(
    tracer: Option<&crate::trace::PluginTracerHandle>,
    plugin: u32,
    seam: PluginSeam,
    quarantine: &mut Quarantine,
    func: &'static str,
    start: std::time::Instant,
    result: wasmtime::Result<T>,
) -> Result<T, PluginHostError> {
    let micros = start.elapsed().as_micros() as u64;
    let mapped = trip_and_map(quarantine, func, result);
    if let Some(tracer) = tracer {
        use crate::trace::{Direction, PluginTraceRecord, TraceLevel, TraceOutcome};
        let (level, outcome) = match &mapped {
            Ok(_) => (
                TraceLevel::Debug,
                TraceOutcome::Ok {
                    micros,
                    fuel_delta: 0,
                },
            ),
            Err(PluginHostError::Trap { kind, .. }) => (
                TraceLevel::Error,
                TraceOutcome::Trap {
                    kind: kind.label().to_string(),
                    func: func.to_string(),
                },
            ),
            // A non-trap host error (e.g. a linker/encode failure) — surface it
            // at Warn without a trap classification.
            Err(_) => (
                TraceLevel::Warn,
                TraceOutcome::Ok {
                    micros,
                    fuel_delta: 0,
                },
            ),
        };
        tracer.trace(PluginTraceRecord {
            plugin,
            seam,
            direction: Direction::GuestExport,
            call: std::borrow::Cow::Borrowed(func),
            level,
            outcome,
            detail: None,
        });
    }
    mapped
}

#[cfg(test)]
mod epoch_budget_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::time::{Duration, Instant};

    /// The property the old accounting did NOT have. It counted callback
    /// firings, so the budget was spent at the rate the guest happened to
    /// cross epoch checkpoints; a guest suspended in host imports crossed
    /// them far more slowly than the clock ran. This is measured against the
    /// clock, so it holds whatever the guest was doing in between.
    #[test]
    fn the_budget_is_spent_by_the_clock() {
        let armed = Instant::now() - Duration::from_millis(1_500);
        assert!(
            epoch_budget_exceeded(Some(armed), 1_000),
            "1.5s elapsed against a 1000ms budget must trip, regardless of \
             how many times the callback happened to run"
        );
        assert!(
            !epoch_budget_exceeded(Some(Instant::now()), 1_000),
            "a call that just started has spent nothing"
        );
    }

    /// The boundary is inclusive: a call that has used exactly its budget has
    /// used it up. Stated because `>` vs `>=` here is the difference between
    /// a budget of 0 meaning "never run" and meaning "unbounded".
    #[test]
    fn the_boundary_is_inclusive_so_a_zero_budget_is_not_unbounded() {
        let armed = Instant::now() - Duration::from_millis(50);
        assert!(epoch_budget_exceeded(Some(armed), 50));
        assert!(
            epoch_budget_exceeded(Some(Instant::now()), 0),
            "a zero budget trips immediately rather than never"
        );
    }

    /// Nothing armed cannot be timed, and trapping it would be worse than
    /// leaving it to the fuel bound — which is a hard cap either way.
    #[test]
    fn an_unarmed_call_is_never_tripped_by_the_clock() {
        assert!(!epoch_budget_exceeded(None, 0));
        assert!(!epoch_budget_exceeded(None, 1_000));
    }
}

#[cfg(test)]
mod trip_and_map_traced_tests {
    #![allow(clippy::unwrap_used)]
    use std::sync::Arc;

    use super::*;
    use crate::trace::{PluginTracer, PluginTracerHandle, TraceLevel, TraceOutcome};

    fn tracer() -> PluginTracerHandle {
        // Trace-level default so per-call `Debug` records are kept in the test.
        Arc::new(PluginTracer::new(TraceLevel::Trace, 16))
    }

    fn quarantine() -> Quarantine {
        Quarantine::new(PluginId(7), Arc::new(lattice_runtime::EventBus::new()))
    }

    #[test]
    fn a_successful_call_records_a_debug_ok() {
        let t = tracer();
        let mut q = quarantine();
        let out: Result<u32, _> = trip_and_map_traced(
            Some(&t),
            7,
            PluginSeam::Grammar,
            &mut q,
            "apply-motion",
            std::time::Instant::now(),
            Ok(42u32),
        );
        assert_eq!(out.unwrap(), 42);
        let recs = t.snapshot_plugin(7);
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].call, "apply-motion");
        assert_eq!(recs[0].level, TraceLevel::Debug);
        assert!(matches!(recs[0].outcome, TraceOutcome::Ok { .. }));
        assert!(matches!(
            recs[0].direction,
            crate::trace::Direction::GuestExport
        ));
    }

    #[test]
    fn a_trap_records_an_error_trap_and_trips_quarantine() {
        let t = tracer();
        let mut q = quarantine();
        let out: Result<u32, _> = trip_and_map_traced(
            Some(&t),
            7,
            PluginSeam::PickerSource,
            &mut q,
            "init",
            std::time::Instant::now(),
            Err(wasmtime::Error::msg("boom")),
        );
        assert!(out.is_err());
        assert!(q.is_tripped(), "a trap trips the quarantine");
        let recs = t.snapshot_plugin(7);
        assert_eq!(recs[0].level, TraceLevel::Error);
        assert!(
            matches!(&recs[0].outcome, TraceOutcome::Trap { func, kind } if func == "init" && kind == "trap"),
            "a generic error classifies as a `trap`-kind Trap outcome"
        );
    }

    /// A trapped instance is dead however it trapped — including on epoch.
    ///
    /// Worth pinning, because the opposite is intuitive and was tried: an epoch
    /// overrun says only "this ran long", which under load happens to a healthy
    /// plugin, so tolerating one looks obviously right. It is not. A wasm trap
    /// does not unwind, so Rust destructors never run and a trap taken inside a
    /// `RefCell::borrow_mut()` leaves the cell borrowed for the life of the
    /// instance; the next call panics on it. Letting a second delivery through
    /// produced an `Epoch` trap followed at once by a `kind=Other` guest trap.
    ///
    /// The lever is not trapping — see the budgets on `PluginBudget`.
    #[test]
    fn an_epoch_overrun_quarantines_like_any_other_trap() {
        let mut q = quarantine();
        q.trip("on-event", TrapKind::Epoch);
        assert!(q.is_tripped());
    }

    /// Fuel is unchanged: the guest computed a runaway, and one is enough.
    #[test]
    fn a_fuel_overrun_still_quarantines_immediately() {
        let mut q = quarantine();
        q.trip("on-event", TrapKind::Fuel);
        assert!(q.is_tripped());
    }

    /// So is a real wasm trap — unreachable, out-of-bounds, a guest panic.
    /// Those say the instance's own invariants are gone.
    #[test]
    fn a_genuine_trap_still_quarantines_immediately() {
        let mut q = quarantine();
        q.trip("init", TrapKind::Other);
        assert!(q.is_tripped());
    }

    #[test]
    fn no_tracer_is_a_no_op_but_still_maps() {
        let mut q = quarantine();
        // Below-the-gate + no tracer: the mapping still happens, nothing recorded.
        let out: Result<u32, _> = trip_and_map_traced(
            None,
            7,
            PluginSeam::Grammar,
            &mut q,
            "apply-motion",
            std::time::Instant::now(),
            Ok(1u32),
        );
        assert_eq!(out.unwrap(), 1);
    }
}

/// A background thread that bumps the engine epoch on a fixed interval, so
/// per-store epoch deadlines actually fire. Stopped and joined on drop.
struct EpochTicker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl EpochTicker {
    fn spawn(engine: &Engine, interval: Duration) -> Result<Self, PluginHostError> {
        let stop = Arc::new(AtomicBool::new(false));
        let engine = engine.clone(); // `Engine` is a cheap Arc-backed handle.
        let stop_flag = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("lattice-plugin-epoch".into())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    std::thread::sleep(interval);
                    engine.increment_epoch();
                }
            })
            .map_err(PluginHostError::EpochTicker)?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for EpochTicker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            // The ticker only sleeps + bumps an epoch; the join is prompt.
            let _ = handle.join();
        }
    }
}

/// Per-`Store` host state. PH7.2 gives it the plugin's WASI view (built from
/// its [`CapabilityGrant`], §6) and the resource table WASI resources live in.
/// A plugin's `Store` reaches exactly the filesystem its grant preopened; the
/// [`WasiView`] impl is what wires the WASI host functions to this state.
///
/// Later slices grow this with the plugin's document-handle / callback
/// resource tables (PH7.3) — they share this same `ResourceTable`.
/// PMF.5: the options some loaded plugin's filesystem grant follows, and who
/// may set them.
///
/// `set-option` writes the layer `:set` does, so without this a plugin could set
/// `org.directory` to `/` and reload (PMF.4) into a grant on the whole disk.
/// Only the user may move such an option — by `:set`, their config file, or
/// their `init.rs`, which is the one plugin allowed through (`authority`).
#[derive(Debug, Default)]
pub struct GrantGuard {
    options: std::collections::HashSet<String>,
    authority: Option<String>,
    /// PMF.6: each plugin's latest option-bound grants (by manifest id), so a
    /// refusal can name the option that decides where the plugin may write.
    bound: std::collections::HashMap<String, Vec<crate::capability::OptionBoundGrant>>,
    /// PMF.4: the last value each grant-bearing option had while registered.
    ///
    /// A plugin's options exist only while it is loaded, and its grant is
    /// fixed when it is instantiated — before it registers them. A reload made
    /// *because* the user's value moved the grant unloads the plugin, which
    /// drops its options, so the next instance resolved its grant from the
    /// template default again; `init.rs` then set the user's value again, the
    /// grant moved again, and the plugin reloaded forever (seen with org on
    /// every boot, 2026-10-19). Resolving an unregistered option to the value
    /// it last had ends that after one reload.
    ///
    /// OB.2: each value carries whether the USER wrote it (`true`) or it was
    /// still the default the plugin registered (`false`). A process grant
    /// follows only the first — otherwise a directory grant bound to the same
    /// option would remember the plugin's default and launder it into a
    /// program the plugin may run.
    remembered: std::collections::HashMap<String, (lattice_config::ConfigValue, bool)>,
    /// D2: which plugin (manifest id) each grammar instance belongs to, by the
    /// host-issued id its commands carry (`SourceLayer::Plugin(id)`). Ids are
    /// never reused, so an unloaded plugin's entry cannot misattribute.
    command_owners: std::collections::HashMap<u32, String>,
    /// D2: each plugin's `exported_commands`, by manifest id.
    exported_commands: std::collections::HashMap<String, std::collections::HashSet<String>>,
}

/// Shared between the host and every plugin instance it creates.
pub type GrantGuardHandle = Arc<std::sync::RwLock<GrantGuard>>;

/// OB.3: where `post-effects` delivers. One call per post, carrying the
/// already-authorised batch (an [`lattice_grammar::Effect::Many`] for more
/// than one). The editor wires an inbound bus here; a test, a collector.
pub type PluginEffectSinkHandle = Arc<dyn Fn(lattice_grammar::Effect) + Send + Sync>;

/// Each plugin's posting generation, by name, shared by the host and every
/// store. An unload moves it on, so a store made before the unload can no
/// longer post; a reload's stores take the new one.
#[derive(Debug, Clone, Default)]
struct PostGenerationsHandle(Arc<std::sync::Mutex<std::collections::HashMap<String, u64>>>);

impl PostGenerationsHandle {
    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, u64>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn current(&self, name: &str) -> u64 {
        self.lock().get(name).copied().unwrap_or(0)
    }
}

/// OB.3c: mode id → the id of the plugin that registered it.
///
/// The mode registry keeps no provenance, and `buffer-text` needs exactly one
/// fact it would have held: whether a mode active on a buffer is the
/// caller's. Recorded only for a mode the registry ACCEPTED, so a plugin that
/// declares another's id gains nothing — the registry refused the duplicate.
pub type ModeOwnersHandle = Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>;

/// OB.3c: whether any of `active` was registered by `plugin` — the
/// `buffer-text` gate, as a pure function so the rule is tested on its own.
pub fn owns_an_active_mode(
    owners: &std::collections::HashMap<String, String>,
    plugin: &str,
    active: &[lattice_mode::ModeId],
) -> bool {
    active
        .iter()
        .any(|m| owners.get(m.as_str()).is_some_and(|p| p == plugin))
}

impl PluginState {
    /// OB.3a: the gate for what this plugin names — commands, options,
    /// programs — built from the instance's own grant and the editor's
    /// registries.
    fn command_gate(&self) -> effect_authorizer::CommandGate {
        effect_authorizer::CommandGate::new(
            self.plugin_name.clone().unwrap_or_default(),
            &self.grant,
            self.command_registry.clone(),
            self.grant_guard.clone(),
            self.config_registry.clone(),
        )
    }

    /// Which forms this plugin may settle: those where one of its own modes
    /// is active, read from the editor's live state at settle time.
    fn form_scope(&self) -> effect_authorizer::FormScope {
        effect_authorizer::FormScope::new(
            self.plugin_name.clone().unwrap_or_default(),
            self.active_modes.clone(),
            self.mode_owners.clone(),
        )
    }

    /// PMF.15: is this instance the user's `init.rs`?
    fn is_config_authority(&self) -> bool {
        let guard = self
            .grant_guard
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.authority.is_some() && guard.authority.as_deref() == self.plugin_name.as_deref()
    }
}

impl GrantGuard {
    /// Does writing `option` from plugin `writer` need refusing?
    /// PMF.6: `plugin`'s option-bound grants as last resolved.
    pub fn bound_for(&self, plugin: &str) -> Vec<crate::capability::OptionBoundGrant> {
        self.bound.get(plugin).cloned().unwrap_or_default()
    }

    /// D2: record that grammar instance `instance` is `manifest`'s, and what
    /// it exports.
    pub(crate) fn record_commands(&mut self, instance: u32, manifest: &PluginManifest) {
        self.command_owners.insert(instance, manifest.id.clone());
        self.exported_commands.insert(
            manifest.id.clone(),
            manifest.exported_commands.iter().cloned().collect(),
        );
    }

    /// D2: may plugin `caller` name `command`, which grammar instance
    /// `instance` registered? Its own, or one its owner exports. An instance
    /// with no recorded owner is nobody's to call.
    pub(crate) fn may_invoke(&self, instance: u32, caller: &str, command: &str) -> bool {
        self.command_owners.get(&instance).is_some_and(|owner| {
            owner == caller
                || self
                    .exported_commands
                    .get(owner)
                    .is_some_and(|exports| exports.contains(command))
        })
    }

    fn refuses(&self, option: &str, writer: Option<&str>) -> bool {
        self.options.contains(option) && writer.is_none_or(|w| self.authority.as_deref() != Some(w))
    }
}

struct PluginState {
    /// The scoped WASI context (granted filesystem preopens + nothing else).
    wasi: WasiCtx,
    /// The resource table WASI (and, at PH7.3d, the `document` handle)
    /// resources live in.
    table: ResourceTable,
    /// The plugin's effective capability grant (PH7.2). Carried in the `Store`
    /// state so guest→host `host-services` calls (PH7.4b) can enforce it: those
    /// run host-side with full host authority, so the grant — not the WASI
    /// sandbox — is what bounds them.
    grant: CapabilityGrant,
    /// Grammar contributions the guest declares through the `grammar` register
    /// API during `register-grammar` (PH7.7b). The `grammar::Host` impl below
    /// records into it; the host drains it after the registration export returns
    /// and builds native `*Spec`s with trampoline `apply`s (PH7.7c). Empty for a
    /// plugin that registers no grammar (picker/completion plugins, the scaffold).
    grammar_contributions: grammar_host::GrammarContributions,
    /// Event subscriptions the guest declares through the `events` `subscribe`
    /// API during `register-events` (PH7.8b). The `events::Host` impl below
    /// records into it; the host drains it after the registration export returns
    /// and wires each subscription to the native `EventBus` (PH7.8c). Empty for a
    /// plugin that observes no events.
    event_subscriptions: events_host::EventContributions,
    /// The publish-side handle for the `register-event` / `emit-event`
    /// host-services (PH7.8b.2) — the plugin's identity (for the `plugin:<id>`
    /// provenance) plus the bus it emits onto. `Some` on the two paths that are
    /// handed a bus: [`PluginHost::spawn_event_plugin`] (PH7.8b.2) and
    /// [`PluginHost::instantiate_grammar_plugin`] (OC.1 — a grammar action
    /// bridging a chord to the plugin's own async side). `None` elsewhere, in
    /// which case an `emit-event` is a warn + drop (the honest "no bus wired
    /// here" degradation).
    event_emit: Option<EventEmitCtx>,
    /// The `ConfigRegistry` a config plugin registers options into / reads via the
    /// `config` seam (PH7.10). `Some` only for a plugin spawned onto a registry
    /// ([`PluginHost::spawn_config_plugin`]); `None` otherwise, in which case a
    /// `register-option` returns `false` and `get-option` returns `none` (the
    /// honest "no registry wired" degradation — the host isn't boot-wired yet).
    config_registry: Option<Arc<lattice_config::ConfigRegistry>>,
    /// RF.2e: every buffer's resolved options, for `get-option-in-buffer`.
    /// `None` when boot wired no bus; the read then answers the global value.
    buffer_options: Option<Arc<config_host::BufferOptionsView>>,
    /// RF.4d: this plugin's tracked-range space (its numeric id), so
    /// `document.tracked-range` reads only the plugin's own ranges — the
    /// space the trampoline's `EffectAuthorizer` mints them in. Unassigned
    /// outside a grammar instance, where no range can have been tracked.
    range_space: u32,
    /// PMF.5: refuses `set-option` on an option a plugin's grant follows.
    grant_guard: GrantGuardHandle,
    /// TC.4: the theme registry a `theme` plugin's `register-element` inserts
    /// into. Wired before `register-theme-elements` runs; `None` for every
    /// other world (the call then logs and registers nothing).
    theme_registry: Option<lattice_theme::ThemeRegistryHandle>,
    /// TC.4: namespaced element names this plugin registered — the teardown
    /// tokens, mirroring `config_contributions`.
    theme_contributions: Vec<String>,
    /// SG.3a: the sign registry a `signs` plugin's `define-sign` writes into.
    /// Wired before `register-signs` runs; `None` for every other world (the
    /// call then logs and defines nothing).
    sign_registry: Option<lattice_mode::SignRegistryHandle>,
    /// SG.3a: namespaced sign names this plugin declared — the teardown
    /// tokens, mirroring `theme_contributions`.
    sign_contributions: Vec<String>,
    /// CR.4: section specs this plugin declared through
    /// `dashboard.register-section`, drained by `spawn_dashboard_sections`
    /// after the export returns. The host then instantiates one live guest
    /// per spec — a section is a function, not data.
    dashboard_contributions: Vec<dashboard_host::DashboardSectionSpec>,
    /// CR.3: topics this plugin declared through `help.register-topic`,
    /// drained by `spawn_help_plugin` after the export returns. Plain data —
    /// the loader turns them into `HelpTopic`s, so this crate never depends
    /// on `lattice-help`.
    help_contributions: Vec<help_host::HelpTopicSpec>,
    /// LG.3c: languages the guest declared, drained by the loader.
    language_contributions: Vec<language_host::LanguageSpec>,
    /// The plugin's manifest id (e.g. `"auto-pair"`). Set by every spawn/
    /// instantiate path from the manifest. Used to **auto-namespace** the
    /// plugin's config options — a `register-option("style")` registers
    /// `auto-pair.style`, and `get`/`set-option` resolve the plugin's own
    /// namespace first (falling back to the raw name so core options stay
    /// readable). `None` in the minimal test constructor (no prefixing then).
    plugin_name: Option<String>,
    /// Names of options this plugin registered via `register-option` (PH7.10),
    /// recorded so the host can report them after `register-options` returns (and
    /// as the teardown seam PH7.12 will unregister). Empty for a non-config plugin.
    config_contributions: Vec<String>,
    /// Mode declarations the guest makes through `register-mode` during
    /// `register-modes` (PH7.11a). The `modes::Host` impl records into it; the
    /// host drains it after the registration export returns and registers each
    /// into the `ModeRegistry` (`spawn_mode_plugin`). Empty for a non-mode plugin.
    mode_contributions: mode_host::ModeContributions,
    /// The keymap handle + command-registry snapshot a keymap plugin binds user
    /// keybindings against via the `keymap` seam (PL8.D.1). `Some` only for a
    /// plugin spawned via [`PluginHost::spawn_keymap_plugin`]; `None` otherwise,
    /// in which case a `register-binding` returns `false` (the honest "no keymap
    /// wired" degradation).
    keymap_ctx: Option<keymap_host::KeymapBindCtx>,
    /// The user keybindings this plugin bound via `register-binding` (PL8.D.1),
    /// recorded as teardown tokens so the loader unbinds the `KeymapLayer::User`
    /// entries on unload (PL8.D.2). Empty for a non-keymap plugin.
    keymap_contributions: Vec<keymap_host::KeymapBindingToken>,
    /// PO.5: the guest `logging` seam's routing target — the plugin id + tracer.
    /// `Some` once an async instantiate/spawn path stamps it ([`LogCtx`]); `None`
    /// for the sync grammar guest and any pre-tracer path (a `log` debug-drops).
    log_ctx: Option<LogCtx>,
    /// PR.6: what the guest `project` seam resolves through. `None` in a
    /// harness that wired no resolver; the seam then answers `none`.
    project: Option<ProjectCtx>,
    /// OA.23: resolves a composed line to the file it came from. `None` when
    /// no multibuffer owner wired one, which answers `none` rather than
    /// pretending.
    excerpt_source: Option<lattice_core::ExcerptSourceResolverHandle>,
    /// OA.27: what a provider view is currently showing. `None` when no view
    /// owner wired one, which answers an empty list rather than pretending.
    view_args: Option<lattice_core::ViewArgsResolverHandle>,
    /// OA.30: the counter `refresh-decorations` bumps. `None` in a harness that
    /// wired no editor, where the call is a no-op.
    decoration_epoch: Option<lattice_mode::DecorationEpochHandle>,
    /// OB.3: where `post-effects` sends what a plugin posts — the editor's
    /// inbound path. `None` in a harness that wired no editor, where the call
    /// refuses so the plugin knows its effects went nowhere.
    effect_sink: Option<PluginEffectSinkHandle>,
    /// The plugin's posting generation when this store was made, and the
    /// host's current ones. A post sends only while the two agree, so a call
    /// still running when its plugin unloads posts nothing after the unload.
    post_generation: (PostGenerationsHandle, u64),
    /// OB.3a: the editor's commands, for the command gate
    /// ([`effect_authorizer::CommandGate`]) — a plugin may name only one a
    /// plugin registered or one opened to plugins. `None` in a harness that
    /// wired no editor, where every command a plugin names is refused.
    command_registry: Option<lattice_grammar::CommandRegistryHandle>,
    /// CD.6b: the buffers `clamp-position` measures. `None` in a harness that
    /// wired no editor, where every buffer reads as absent.
    buffers: Option<lattice_mode::BufferStoreHandle>,
    /// OB.3c: which modes are active on a buffer, for `buffer-text`'s gate.
    /// `None` in a harness that wired no editor, where every read is refused.
    active_modes: Option<lattice_mode::ActiveModesQueryHandle>,
    /// The tabs and panes, for `layout.snapshot`. `None` in a harness that
    /// wired no editor, where every snapshot is `none`.
    layout: Option<lattice_mode::LayoutQueryHandle>,
    /// OB.3c: which plugin registered each mode, shared by every store of
    /// every plugin ([`PluginHost::mode_owners`]).
    mode_owners: ModeOwnersHandle,
    /// PH7.8c: events emitted (or deferred) while `register-events` is still
    /// running, held until this plugin's subscriptions are on the bus.
    ///
    /// `Some(_)` only inside that window; `None` — publish straight through —
    /// everywhere else, including every later `on-event`. See
    /// [`crate::event_task`]'s flush for why the window exists.
    deferred_events: Option<Vec<lattice_protocol::Event>>,
    /// True while the grammar instance runs a callback (a command, motion,
    /// operator or action), each of which a user's dispatch started: a
    /// deferral made then is one the user asked for.
    in_dispatch: bool,
    /// True while the events instance handles a deferral the user asked for
    /// (`Event::Deferred { asked: true }`), until its first post: that post
    /// carries the command's authority over the current tab.
    answering_command: bool,
    /// CG.4: the foreground-cancel registry, stamped once per store.
    /// `arm_store` takes the lock once per guest call to refresh
    /// [`Self::cancel_token`]; the epoch callback never touches it.
    cancel: Option<lattice_mode::ForegroundCancelHandle>,
    /// CG.4: the token the epoch callback polls — a plain atomic, read
    /// once per millisecond inside a running guest call. Refreshed by
    /// `arm_store`, so each call is cancelled by the operation that was
    /// armed when it STARTED, not by one armed after it finished.
    cancel_token: Option<lattice_protocol::CancellationToken>,
    /// CG.4: how many times the deadline callback has fired this call.
    ///
    /// Diagnostic only since OA.0b. It used to BE the time budget — the
    /// callback counted its own firings and trapped at
    /// `budget.epoch_deadline` — which silently assumed the guest crosses
    /// an epoch checkpoint every tick. A guest that spends its wall clock
    /// inside HOST imports does not: wasmtime notices the deadline once on
    /// re-entry however many ticks elapsed, so the counter undercounts by
    /// exactly the ratio of host time to guest time. See `epoch_started`.
    epoch_spent: u64,
    /// OA.0b: when the current call was armed. The time budget is enforced
    /// against this, so `PluginBudget::epoch_deadline`'s documented unit —
    /// milliseconds — is what it actually means, for every guest rather
    /// than only for a compute-bound one. Reset per call by `arm_store`.
    epoch_started: Option<std::time::Instant>,
    /// OC.3 / ML.6: what the `ui` seam's modeline calls act on — the element
    /// registry plus the bus content updates publish onto. `Some` on the async
    /// spawn paths that are handed a modeline; `None` on the sync grammar store.
    ///
    /// That `None` is the guarantee, not an oversight. The plan for OC.3 said
    /// the seam would be "wired on the async linker only", which does not
    /// survive the Component Model — a plugin's import set is fixed for the
    /// whole component and the same artefact instantiates against the grammar
    /// linker too, so an import missing there fails the WHOLE plugin (TC.6 /
    /// CR.3 / LG.3c / OM.11, and org has been broken exactly this way once).
    /// So `ui` is linked on both and the modeline is kept off the keystroke path
    /// here instead, where it is testable.
    ui: Option<ui_host::UiCtx>,
    /// OC.2: the plugin's armed periodic wakes. `Some` only on a store whose
    /// actor can fire them — [`PluginHost::spawn_event_plugin`], and only when a
    /// [`SleeperHandle`] was installed. `None` everywhere else, in which case
    /// `wake-every` answers `0` and logs; a guest that treats a `0` as armed
    /// simply never hears back, which is a visible nothing rather than a
    /// plausible wrong answer.
    ///
    /// Notably `None` on the sync grammar store: `events` is not on the grammar
    /// linker, so the seam is unreachable from the keystroke path structurally,
    /// and this field is the second, redundant answer to the same question.
    wake: Option<wake::WakeCtx>,
    /// OR.1: the plugin's durable byte store, shared with every other seam
    /// instance of the SAME manifest id. `None` for a store built without a
    /// manifest name (the degenerate `instantiate` path and internal harnesses)
    /// — there is no id to scope a store to, so `store-get` answers `none` and
    /// `store-put` says why.
    ///
    /// Stamped for every store here rather than per-spawn-path, on the
    /// `project` / `ui` reasoning: the handle needs no plugin id allocation and
    /// nothing to wait for, so no path can forget it. Forgetting it is exactly
    /// the failure this seam exists to prevent — a picker seam holding a store
    /// the grammar seam cannot see is the drift, not a degradation of it.
    store: Option<plugin_store::PluginStoreHandle>,
    /// OR.5b: the picker sources this guest declared during
    /// `register-picker-sources`. Drained by `spawn_picker_source` after the
    /// export returns — the `grammar_contributions` shape.
    picker_contributions: picker_host::PickerContributions,
    /// MV.1: the views a guest declared through `register-multibuffer-view`.
    multibuffer_view_contributions: multibuffer_view_host::MultibufferViewContributions,
    /// OR.2: the directory watches this guest armed, keyed by the path it named.
    ///
    /// **On the `Store`, not in a host-side registry**, and that is the whole
    /// teardown story: a watch's lifetime is exactly this plugin instance's, so
    /// dropping the `Store` — on unload, on quarantine, on the event actor's
    /// channel closing — stops every watch with no bookkeeping anyone can
    /// forget to write. `unwatch` is then a `remove` on this map.
    watches: std::collections::HashMap<PathBuf, watch_host::Watch>,
    /// LH.0.4: the editor's language-server registrar, stamped per store.
    /// `None` on a host nothing wired one into — `register-server` then
    /// refuses, by name.
    language_servers: Option<lattice_mode::LanguageServerRegistrarHandle>,
    /// LH.0.5: the editor's plugin-output store, stamped per store. `None` on
    /// a host nothing wired one into — the `output-*` calls then refuse.
    output: Option<crate::output::PluginOutputHandle>,
    /// LH.0.4: the servers this guest registered.
    ///
    /// On the `Store`, as `watches` are: dropping a registration withdraws it,
    /// so a plugin that is unloaded or quarantined leaves no server pointing
    /// into an install tree nobody manages any more.
    server_registrations: Vec<ServerRegistration>,
    /// LH.0: the host jobs this guest started that may still be running.
    ///
    /// On the `Store` for `watches`' reason — dropping a guard cancels its
    /// job, so unload and quarantine stop a download with nothing to remember.
    /// Finished guards are pruned as new ones are added.
    jobs: Vec<job::JobGuard>,
    /// LH.0: jobs requested while `register-events` is still running, held
    /// unstarted until this plugin's subscriptions are on the bus —
    /// `deferred_events`' window, for what a guest can START. A transfer from
    /// a local mirror can finish in less time than the wiring takes.
    deferred_jobs: Vec<job::PendingJob>,
    /// PM.7: plugins this guest declared via `plugin-manager.require` during
    /// `register-plugins`. Recorded here, drained by
    /// [`PluginHost::spawn_plugin_manager_plugin`] after the export returns —
    /// the host resolves/builds/loads them off-thread, never inside the guest
    /// call. Empty for every world that does not import `plugin-manager`.
    require_contributions: plugin_manager_host::RequireContributions,
}

/// The bus-publish handle a plugin needs to emit custom events (PH7.8b.2). Set
/// on [`PluginState`] by [`PluginHost::spawn_event_plugin`] once the plugin's
/// identity is allocated. The subscribe side already threads the concrete
/// [`EventBus`] into the host ([`event_task`](crate::event_task)), so the emit
/// side stores it directly rather than behind a closure indirection.
struct EventEmitCtx {
    /// The host-issued identity — the `plugin:<id>` provenance stamped on every
    /// event this plugin declares via `register-event`.
    plugin_id: PluginId,
    /// The bus `emit-event` publishes `Event::Plugin` onto.
    bus: Arc<EventBus>,
    /// LH.0.7: who a host job started here reports to — one number per
    /// PLUGIN, shared by every seam instance of it
    /// ([`PluginHost::job_owner`]).
    ///
    /// Not `plugin_id`, which is per *instance*: a plugin with a grammar seam
    /// and an events seam is two stores with two ids. A job started from an
    /// ex-command runs on the grammar store, and its outcome has to reach
    /// `on-event`, which is the other one.
    job_owner: u32,
}

/// PO.5: what the guest `logging` seam needs to route a `log` call — the plugin's
/// host-issued id (keys the trace record) + the shared tracer. Set on
/// [`PluginState`] by each async instantiate/spawn path
/// ([`PluginHost::log_ctx_for`]); the `EventEmitCtx` analog for Layer 2.
struct LogCtx {
    /// The host-issued id stamped on every `PluginTraceRecord` from this plugin.
    plugin: u32,
    /// The sink the guest's log lines land in (the same tracer as the boundary
    /// trace, so the two interleave in `*plugin-trace*`).
    tracer: crate::trace::PluginTracerHandle,
}

impl WasiView for PluginState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

/// Host impl of the `host-services` guest→host seam (PH7.4b, §5). The generated
/// `Host::walk` returns the WIT `result<list<string>, string>` directly as
/// `Result<Vec<String>, String>` — a sync host func that cannot trap, so bindgen
/// omits the outer `wasmtime::Result`. Walk logic + the capability gate live in
/// [`host_services::walk_within_grant`]; the impl just forwards with the Store's
/// grant.
/// LH.0.4: one registered language server. Dropping it withdraws the
/// registration.
struct ServerRegistration {
    token: u64,
    registrar: lattice_mode::LanguageServerRegistrarHandle,
}

impl Drop for ServerRegistration {
    fn drop(&mut self) {
        self.registrar.unregister(self.token);
    }
}

impl PluginState {
    /// LH.0.5: the output store and the name this plugin writes under, for the
    /// `output-*` call `func`. A buffer is owned by plugin NAME, which a
    /// reload keeps, so a store with no name stamped cannot own one.
    fn output_target(
        &self,
        func: &str,
    ) -> Result<(crate::output::PluginOutputHandle, String), String> {
        let Some(output) = self.output.clone() else {
            return Err(format!(
                "{func} failed: this editor has no plugin-output store wired"
            ));
        };
        let Some(plugin) = self.plugin_name.clone() else {
            return Err(format!("{func} failed: this plugin instance has no name"));
        };
        Ok((output, plugin))
    }

    /// LH.0: start a validated host job and return its id — or, inside
    /// `register-events`, hold it until the subscriptions that will hear its
    /// outcome are on the bus (the spawn starts it; see `deferred_jobs`).
    fn launch_job(&mut self, pending: job::PendingJob) -> u64 {
        let id = pending.id();
        if self.deferred_events.is_some() {
            self.deferred_jobs.push(pending);
        } else {
            self.jobs.retain(|j| !j.is_done());
            self.jobs.push(pending.start());
        }
        id
    }
}

impl crate::lattice::plugin_host::host_services::Host for PluginState {
    /// OA.23: where a line of a multibuffer came from.
    ///
    /// Forwards to the wired resolver and projects its answer. `none` on every
    /// way of not knowing — no resolver, not a composed buffer, a line that is
    /// not source text, a source with no path — because a guest asks about the
    /// cursor's line and a cursor can be anywhere. A non-UTF-8 path is `none`
    /// too: it cannot cross as a `string`, and that is the boundary's rule
    /// everywhere else.
    fn excerpt_source(
        &mut self,
        buffer: u64,
        line: u32,
    ) -> Option<crate::lattice::plugin_host::host_services::SourceLocation> {
        let resolver = self.excerpt_source.as_ref()?;
        let found = resolver.excerpt_source(lattice_core::BufferId(buffer as u32), line)?;
        Some(crate::lattice::plugin_host::host_services::SourceLocation {
            path: found.path.to_str()?.to_string(),
            line: found.line,
            buffer: found.source.0,
        })
    }

    /// OA.23b: forwards to the wired resolver. `none` with no resolver, and
    /// `none` for a `buffer` no view owns — a guest can only have got the id
    /// from `excerpt-source`, and a view can close between the two calls.
    fn source_line(&mut self, buffer: u32, line: u32) -> Option<String> {
        self.excerpt_source
            .as_ref()?
            .source_line(lattice_core::BufferId(buffer), line)
    }

    /// OB.3c `buffer-text`: the buffer's text, if one of this plugin's modes is
    /// active on it. Every refusal is `none` — the WIT's contract — and logged
    /// at debug, since a plugin asking about a buffer it has left is ordinary.
    fn buffer_text(&mut self, buffer: u32) -> Option<String> {
        let id = lattice_core::BufferId(buffer);
        let plugin = self.plugin_name.as_deref()?;
        let active = self.active_modes.as_ref()?.active_on(id);
        let owned = match self.mode_owners.lock() {
            Ok(owners) => owns_an_active_mode(&owners, plugin, &active),
            Err(_) => {
                tracing::warn!("buffer-text: mode-owner table poisoned; refusing");
                false
            }
        };
        if !owned {
            tracing::debug!(
                plugin,
                buffer,
                "buffer-text refused: none of this plugin's modes is active there"
            );
            return None;
        }
        let handle = self.buffers.as_ref()?.handle_for(id)?;
        Some(handle.snapshot().buffer.as_string())
    }

    /// OA.27 `view-args`: forwards to the wired resolver.
    ///
    /// An EMPTY LIST rather than an `option` on the wire, and the WIT says why:
    /// every way of not knowing — no resolver, not a provider view, a view the
    /// host holds no state for — means "no arguments", which is exactly what a
    /// fresh view has and what a guest parses a default from. An `option` would
    /// offer a distinction with no different action behind it.
    fn view_args(&mut self, buffer: u64) -> Vec<String> {
        self.view_args
            .as_ref()
            .and_then(|r| r.view_args(lattice_core::BufferId(buffer as u32)))
            .unwrap_or_default()
    }

    /// OA.30 `refresh-decorations`: bump the counter the refresh pump compares.
    ///
    /// No result and no error. There is nothing a guest could do with either:
    /// the call is advisory, the work happens on the host's next tick, and an
    /// unwired counter means this editor runs no decoration producers at all —
    /// so the guest's marks were never going to paint regardless.
    fn refresh_decorations(&mut self) {
        if let Some(epoch) = self.decoration_epoch.as_ref() {
            epoch.bump();
        }
    }

    fn walk(&mut self, root: String) -> Result<Vec<String>, String> {
        host_services::walk_within_grant(&self.grant, &root)
    }

    /// `list-dir`: one directory's files, `walk`'s gate without its picker
    /// policy. Gate + logic in [`host_services::list_within_grant`].
    fn list_dir(&mut self, dir: String) -> Result<Vec<String>, String> {
        host_services::list_within_grant(&self.grant, &dir)
    }

    /// `make-dir`: a directory and its missing ancestors, gated on the
    /// writable grant. Gate + logic in [`host_services::make_dir_within_grant`].
    fn make_dir(&mut self, path: String) -> Result<(), String> {
        host_services::make_dir_within_grant(&self.grant, &path)
    }

    /// OC.5a `read-file`: the read that works on every seam, including the
    /// synchronous grammar dispatch path where the guest's own WASI view
    /// panics rather than reads. Gate + logic in
    /// [`host_services::read_within_grant`].
    fn read_file(&mut self, path: String) -> Result<String, String> {
        host_services::read_within_grant(&self.grant, &path)
    }

    /// CD.3 `delete-file`: `read-file`'s peer, gated on `fs:write`. Gate +
    /// logic in [`host_services::delete_within_grant`].
    fn delete_file(&mut self, path: String) -> Result<(), String> {
        host_services::delete_within_grant(&self.grant, &path)
    }

    /// `write-file`: `delete-file`'s peer, gated on `fs:write`, refused
    /// over a buffer with unsaved changes. Gate + logic in
    /// [`host_services::write_within_grant`]; this supplies the buffer lookup.
    fn write_file(&mut self, path: String, text: String) -> Result<(), String> {
        let buffers = self.buffers.clone();
        host_services::write_within_grant(&self.grant, &path, &text, |p| {
            let store = buffers.as_ref()?;
            let id = store.find_by_path(p)?;
            store
                .handle_for(id)?
                .dirty()
                .then(|| format!("buffer {}", id.0))
        })
    }

    /// CD.3b `can-write-file`: the boundary's own grant test plus the
    /// applier's checks, as a query. See
    /// [`host_services::can_write_within_grant`].
    fn can_write_file(&mut self, path: String) -> Result<(), String> {
        host_services::can_write_within_grant(&self.grant, &path)
    }

    /// CD.6b `clamp-position`: `at`, moved inside `buffer` as it is now.
    /// `none` when no buffer has that id, or no store is wired. Logic in
    /// [`host_services::clamp_position`].
    fn clamp_position(
        &mut self,
        buffer: u32,
        at: crate::lattice::plugin_host::types::Position,
    ) -> Option<crate::lattice::plugin_host::types::Position> {
        let handle = self
            .buffers
            .as_ref()?
            .handle_for(lattice_core::BufferId(buffer))?;
        let (line, byte) =
            host_services::clamp_position(&handle.snapshot().buffer, at.line, at.byte);
        Some(crate::lattice::plugin_host::types::Position { line, byte })
    }

    /// `register-event` (PH7.8b.2): declare a plugin-defined event into the
    /// runtime registry under this plugin's `plugin:<id>` provenance. Returns
    /// `false` on a built-in-shadow (the registry refuses it) OR when no emit
    /// context is wired (a plugin not spawned onto a bus — degrade gracefully to
    /// "not registered" rather than panic; the host isn't boot-wired yet).
    fn register_event(&mut self, name: String, doc: String) -> bool {
        match &self.event_emit {
            Some(ctx) => host_services::register_plugin_event(ctx.plugin_id, &name, &doc),
            None => {
                tracing::warn!(
                    event = %name,
                    "register-event ignored: plugin has no event bus wired"
                );
                false
            }
        }
    }

    /// `emit-event` (PH7.8b.2): publish a plugin-defined event on the bus. A
    /// plugin with no emit context wired (not spawned onto a bus) degrades to a
    /// warn + drop — never a panic (the four-artefact graceful-failure clause).
    fn emit_event(&mut self, name: String, payload: Vec<u8>) {
        // PH7.8c: inside the `register-events` window this plugin has no bus
        // subscription yet, so publishing now would deliver to everyone EXCEPT
        // the guest that asked. Hold it; the spawn flushes once the
        // subscriptions are wired.
        if let Some(pending) = self.deferred_events.as_mut() {
            pending.push(lattice_protocol::Event::Plugin { name, payload });
            return;
        }
        match &self.event_emit {
            Some(ctx) => host_services::emit_plugin_event(&ctx.bus, name, payload),
            None => {
                tracing::warn!(
                    event = %name,
                    "emit-event dropped: plugin has no event bus wired"
                );
            }
        }
    }

    /// `defer`: publish this plugin's own `Event::Deferred`, addressed by its
    /// job-owner number, which every seam instance of it shares, so the
    /// events instance hears what the grammar instance deferred.
    fn defer(&mut self, payload: Vec<u8>) -> Result<(), String> {
        if payload.len() > DEFER_LIMIT {
            return Err(format!(
                "defer refused: {} bytes is more than the {DEFER_LIMIT} a deferral carries",
                payload.len()
            ));
        }
        let Some(ctx) = &self.event_emit else {
            return Err(
                "defer refused: this seam has no event bus, so nothing would hear it".to_string(),
            );
        };
        let event = lattice_protocol::Event::Deferred {
            plugin: ctx.job_owner,
            payload,
            asked: self.in_dispatch,
        };
        // Inside `register-events` the plugin's own subscription is not on
        // the bus yet: held with the emitted events, and released with them.
        match self.deferred_events.as_mut() {
            Some(pending) => pending.push(event),
            None => ctx.bus.publish(event),
        }
        Ok(())
    }

    /// OB.3 `post-effects`: effects from a seam that cannot return them,
    /// converted and authorised exactly as returned ones are
    /// ([`grammar_trampoline::effect_from_guest`]), then handed to the
    /// editor's sink as one batch.
    fn post_effects(
        &mut self,
        effects: Vec<crate::lattice::plugin_host::types::Effect>,
    ) -> Result<(), String> {
        let Some(sink) = self.effect_sink.clone() else {
            tracing::warn!(
                plugin = ?self.plugin_name,
                "post-effects refused: no effect sink wired on this seam"
            );
            return Err("post-effects: this editor wired nowhere to post effects to".to_string());
        };
        let plugin = self.plugin_name.clone().unwrap_or_default();
        let bound = self
            .grant_guard
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .bound_for(&plugin);
        // One post answers the command: a handler that posts again later is
        // acting on its own.
        let answering = std::mem::take(&mut self.answering_command);
        let authorizer = std::sync::Arc::new(
            EffectAuthorizer::new(&self.grant, plugin.clone())
                .with_option_bound(bound)
                .with_range_space(self.range_space)
                .with_command_gate(self.command_gate())
                .with_form_scope(self.form_scope())
                .answering_command(answering),
        );
        let native = grammar_trampoline::effect_from_guest(&authorizer, effects).map_err(|e| {
            tracing::warn!(plugin = %plugin, error = %e, "post-effects: unreadable effect");
            format!("post-effects: {e}")
        })?;
        // OB.3a: and then held to what a background post may carry.
        let effect = authorizer.restrict_posted(native);
        // Sent under the generations lock, which an unload takes to move the
        // generation on and send the withdraw: so this post lands either
        // before the withdraw or not at all.
        let (generations, mine) = &self.post_generation;
        let current = generations.lock();
        if current.get(&plugin).copied().unwrap_or(0) != *mine {
            tracing::debug!(plugin = %plugin, "post-effects dropped: the plugin has unloaded");
            return Ok(());
        }
        sink(effect);
        drop(current);
        Ok(())
    }

    /// OC.4 `local-utc-offset-seconds`: the host's current offset from UTC.
    /// Ungated, and resolved per call so DST is correct — see
    /// [`host_services::local_utc_offset_seconds`].
    fn local_utc_offset_seconds(&mut self) -> i32 {
        host_services::local_utc_offset_seconds()
    }

    /// OR.3 `new-uuid`: a fresh uppercase v4 id, mintable from every seam —
    /// including the synchronous grammar linker, which is the only reason it is
    /// host-side. See [`host_services::new_uuid`].
    fn new_uuid(&mut self) -> Result<String, String> {
        host_services::new_uuid()
    }

    /// OR.2 `watch`. Gated on the same `fs:read` grant `walk` and `read-file`
    /// check — a watch reveals filesystem activity, so it is the same
    /// authorization question, answered by the same function.
    ///
    /// Requires an event bus on this seam, because a watch with nowhere to
    /// deliver is not a degraded watch, it is a thread that runs forever and
    /// tells nobody. The refusal names that, so a plugin author arming one from
    /// the grammar seam learns why it is silent rather than assuming the
    /// watcher is broken.
    fn watch(&mut self, path: String) -> Result<(), String> {
        let Some(ctx) = &self.event_emit else {
            tracing::warn!(
                path = %path,
                "watch refused: plugin has no event bus wired on this seam"
            );
            return Err(format!(
                "fs watch denied: '{path}' — this seam has no event bus, so a watch could \
                 never be delivered (arm it from the plugin's events seam)"
            ));
        };
        let key = PathBuf::from(&path);
        if self.watches.contains_key(&key) {
            // Idempotent: re-arming would leave the first watch orphaned and
            // double every batch.
            return Ok(());
        }
        let watch =
            watch_host::watch_within_grant(&self.grant, ctx.bus.clone(), ctx.plugin_id.0, &path)?;
        self.watches.insert(key, watch);
        Ok(())
    }

    /// OR.2 `unwatch`. Dropping the entry stops the OS watch and ends its
    /// coalescing thread. Unwatching what is not watched is `ok` — a disarm is
    /// idempotent, because the alternative is a guest that must track host
    /// state to avoid an error.
    fn unwatch(&mut self, path: String) -> Result<(), String> {
        self.watches.remove(&PathBuf::from(&path));
        Ok(())
    }

    /// LH.0.1 `http-download`. Validates against the grant and returns a job
    /// id; the transfer runs on its own thread and reports through
    /// `job-progress` / `job-finished`, addressed to this plugin.
    ///
    /// Refused without an event bus for `watch`'s reason: the outcome could
    /// never be delivered, and a download nobody hears about is a file that
    /// appears on disk with no way to know it is complete.
    fn http_download(&mut self, url: String, sha256: String, dest: String) -> Result<u64, String> {
        let Some(ctx) = &self.event_emit else {
            tracing::warn!(
                url = %url,
                "http-download refused: plugin has no event bus wired on this seam"
            );
            return Err(format!(
                "http download denied: '{url}' — this seam has no event bus, so the \
                 outcome could never be delivered"
            ));
        };
        let pending = download_host::prepare(
            &self.grant,
            Arc::clone(&ctx.bus),
            ctx.job_owner,
            &url,
            &sha256,
            &dest,
        )?;
        Ok(self.launch_job(pending))
    }

    /// LH.0.2 `extract-archive`. A job, like `http-download`, and refused
    /// without an event bus for the same reason.
    fn extract_archive(
        &mut self,
        src: String,
        dest: String,
        format: crate::lattice::plugin_host::host_services::ArchiveFormat,
    ) -> Result<u64, String> {
        use crate::lattice::plugin_host::host_services::ArchiveFormat;
        let Some(ctx) = &self.event_emit else {
            tracing::warn!(
                src = %src,
                "extract-archive refused: plugin has no event bus wired on this seam"
            );
            return Err(format!(
                "extract denied: '{src}' — this seam has no event bus, so the outcome \
                 could never be delivered"
            ));
        };
        let format = match format {
            ArchiveFormat::Gz => extract_host::Format::Gz,
            ArchiveFormat::TarGz => extract_host::Format::TarGz,
        };
        let pending = extract_host::prepare(
            &self.grant,
            Arc::clone(&ctx.bus),
            ctx.job_owner,
            &src,
            &dest,
            format,
        )?;
        Ok(self.launch_job(pending))
    }

    /// LH.0.3 `spawn-process`. A job; gated on `proc:spawn`, which only the
    /// bundled tier is ever granted.
    fn spawn_process(
        &mut self,
        command: String,
        args: Vec<String>,
        cwd: String,
    ) -> Result<u64, String> {
        let Some(ctx) = &self.event_emit else {
            tracing::warn!(
                command = %command,
                "spawn-process refused: plugin has no event bus wired on this seam"
            );
            return Err(format!(
                "spawn denied: '{command}' — this seam has no event bus, so the outcome \
                 could never be delivered"
            ));
        };
        let pending = process_host::prepare(
            &self.grant,
            Arc::clone(&ctx.bus),
            ctx.job_owner,
            &command,
            args,
            &cwd,
            false,
        )?;
        Ok(self.launch_job(pending))
    }

    /// OB.14 `spawn-interactive`: `spawn-process` with stdin left open.
    /// The same gate, the same job; only the pipe differs.
    fn spawn_interactive(
        &mut self,
        command: String,
        args: Vec<String>,
        cwd: String,
    ) -> Result<u64, String> {
        let Some(ctx) = &self.event_emit else {
            tracing::warn!(
                command = %command,
                "spawn-interactive refused: plugin has no event bus wired on this seam"
            );
            return Err(format!(
                "spawn denied: '{command}' — this seam has no event bus, so the outcome \
                 could never be delivered"
            ));
        };
        let pending = process_host::prepare(
            &self.grant,
            Arc::clone(&ctx.bus),
            ctx.job_owner,
            &command,
            args,
            &cwd,
            true,
        )?;
        Ok(self.launch_job(pending))
    }

    /// OB.14 `write-job-stdin`. Owned by the plugin as `cancel-job` is: by
    /// `job_owner`, so any instance of the spawning plugin may write.
    fn write_job_stdin(&mut self, id: u64, data: Vec<u8>) -> Result<(), String> {
        let Some(ctx) = &self.event_emit else {
            return Err(process_host::no_input(id));
        };
        process_host::write_stdin(ctx.job_owner, id, data)
    }

    /// OB.14 `close-job-stdin`.
    fn close_job_stdin(&mut self, id: u64) -> Result<(), String> {
        let Some(ctx) = &self.event_emit else {
            return Err(process_host::no_input(id));
        };
        process_host::close_stdin(ctx.job_owner, id)
    }

    /// LH.0.4 `register-server`. Gated on `proc:spawn`: registering a command
    /// the editor will run IS spawning it, one buffer-open later.
    fn register_server(
        &mut self,
        config: crate::lattice::plugin_host::host_services::ServerConfig,
    ) -> Result<u64, String> {
        if !self.grant.proc_spawn {
            // info!: user-actionable (a plugin was denied a capability).
            tracing::info!(
                server = %config.id,
                "host-services register-server denied: plugin has no proc:spawn grant"
            );
            return Err(format!(
                "register-server denied: '{}' — registering a server makes the editor run \
                 its command, which needs the `proc:spawn` grant (bundled plugins only)",
                config.id
            ));
        }
        for (field, value) in [
            ("id", &config.id),
            ("command", &config.command),
            ("language-id", &config.language_id),
        ] {
            if value.is_empty() {
                return Err(format!("register-server failed: `{field}` is empty"));
            }
        }
        if config.file_patterns.is_empty() {
            return Err(format!(
                "register-server failed: '{}' has no file patterns, so no buffer would \
                 ever start it",
                config.id
            ));
        }
        let Some(registrar) = self.language_servers.clone() else {
            return Err(format!(
                "register-server failed: '{}' — this editor has no language-server \
                 support wired",
                config.id
            ));
        };
        let token = registrar
            .register(lattice_mode::LanguageServerSpec {
                id: config.id,
                command: PathBuf::from(config.command),
                args: config.args,
                env: config.env,
                root_markers: config.root_markers,
                file_patterns: config.file_patterns,
                language_id: config.language_id,
                initialization_options: config.initialization_options,
            })
            .map_err(|e| format!("register-server failed: {e}"))?;
        self.server_registrations
            .push(ServerRegistration { token, registrar });
        Ok(token)
    }

    /// LH.0.4 `unregister-server`. Only a registration THIS instance made: the
    /// token is looked up in this store, so one plugin cannot withdraw
    /// another's server by guessing a number.
    fn unregister_server(&mut self, token: u64) {
        // The drop is the unregister.
        self.server_registrations.retain(|r| r.token != token);
    }

    /// LH.0.6 `host-platform`. `std::env::consts`, so it names the platform
    /// the editor was BUILT for — which is the one a downloaded binary has to
    /// run on.
    fn host_platform(&mut self) -> crate::lattice::plugin_host::host_services::Platform {
        crate::lattice::plugin_host::host_services::Platform {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
        }
    }

    /// LH.0.6 `data-dir`. `None` for a path that is not UTF-8 — it cannot
    /// cross as a `string`.
    fn data_dir(&mut self) -> Option<String> {
        self.grant
            .data_dir
            .as_deref()
            .and_then(Path::to_str)
            .map(str::to_string)
    }

    /// `config-dir`. `None` for a path that is not UTF-8.
    fn config_dir(&mut self) -> Option<String> {
        lattice_config::lattice_home()
            .as_deref()
            .and_then(Path::to_str)
            .map(str::to_string)
    }

    /// LH.0.5 `output-append`.
    fn output_append(&mut self, name: String, lines: Vec<String>) -> Result<(), String> {
        let (output, plugin) = self.output_target("output-append")?;
        output
            .append(&plugin, &name, lines)
            .map_err(|e| format!("output-append failed: {e}"))
    }

    /// LH.0.5 `output-status`.
    fn output_status(
        &mut self,
        name: String,
        state: crate::lattice::plugin_host::host_services::OutputState,
        text: String,
    ) -> Result<(), String> {
        use crate::lattice::plugin_host::host_services::OutputState;
        let (output, plugin) = self.output_target("output-status")?;
        let state = match state {
            OutputState::Running => crate::output::OutputState::Running,
            OutputState::Succeeded => crate::output::OutputState::Succeeded,
            OutputState::Failed => crate::output::OutputState::Failed,
        };
        output
            .set_status(&plugin, &name, crate::output::OutputStatus { state, text })
            .map_err(|e| format!("output-status failed: {e}"))
    }

    /// LH.0.5 `output-reset`.
    fn output_reset(&mut self, name: String) -> Result<(), String> {
        let (output, plugin) = self.output_target("output-reset")?;
        output
            .reset(&plugin, &name)
            .map_err(|e| format!("output-reset failed: {e}"))
    }

    /// LH.0.2 `set-executable`. Immediate; gated on `fs:write`.
    fn set_executable(&mut self, path: String) -> Result<(), String> {
        extract_host::set_executable(&self.grant, &path)
    }

    /// LH.0 `cancel-job`. Scoped to this plugin's own jobs by the host-issued
    /// id, so a guessed id cannot stop another plugin's work.
    fn cancel_job(&mut self, id: u64) {
        // Still held for the registration window: it never started, but the
        // guest holds its id and is owed exactly one outcome.
        if let Some(at) = self.deferred_jobs.iter().position(|j| j.id() == id) {
            self.deferred_jobs.swap_remove(at).cancel_unstarted();
            return;
        }
        if let Some(ctx) = &self.event_emit {
            job::cancel(ctx.job_owner, id);
        }
    }

    /// OR.1 `store-put`. Gated on `state:write`; `err` names which of the three
    /// refusals happened, because "the put failed" sends a plugin author
    /// nowhere.
    fn store_put(&mut self, key: String, value: Vec<u8>) -> Result<(), String> {
        match self.writable_store()? {
            Some(mut store) => store.put(&key, value),
            None => Err(
                "store put failed: this plugin has no store (loaded without a manifest id)".into(),
            ),
        }
    }

    /// OR.1 `store-get`. `none` for every absent case — nothing stored, no
    /// grant, no store — because a reader for whom absence is ordinary cannot
    /// act differently on any of them.
    fn store_get(&mut self, key: String) -> Option<Vec<u8>> {
        self.readable_store()?.get(&key)
    }

    /// OR.1 `store-delete`. Deleting what is not there is `ok`.
    fn store_delete(&mut self, key: String) -> Result<(), String> {
        match self.writable_store()? {
            Some(mut store) => store.delete(&key),
            None => Err(
                "store delete failed: this plugin has no store (loaded without a manifest id)"
                    .into(),
            ),
        }
    }

    /// OR.1 `store-keys`. Empty for an ungranted or storeless plugin.
    fn store_keys(&mut self, prefix: String) -> Vec<String> {
        self.readable_store()
            .map(|s| s.keys(&prefix))
            .unwrap_or_default()
    }

    /// OR.1 `store-generation`. `0` for an ungranted or storeless plugin — a
    /// number that never moves, so a reader polling it simply never rebuilds
    /// rather than rebuilding forever.
    fn store_generation(&mut self) -> u64 {
        self.readable_store().map(|s| s.generation()).unwrap_or(0)
    }
}

impl PluginState {
    /// The store for a READ (`store-get` / `store-keys` / `store-generation`),
    /// or `None` when this plugin has none or was not granted `state:write`.
    ///
    /// Reads are gated on the same grant as writes. A plugin that may not
    /// persist has nothing of its own to read back, and letting it read would
    /// only expose what an earlier, granted version of itself had left there.
    fn readable_store(&self) -> Option<std::sync::MutexGuard<'_, plugin_store::PluginStore>> {
        if !self.grant.state_write {
            return None;
        }
        // Poisoning is recovered rather than propagated: a panic in another
        // thread's guest call must not turn every later store read into a
        // panic on the keystroke path. The bytes are unaffected — the map is
        // only ever mutated through methods that cannot leave it half-updated.
        Some(
            self.store
                .as_ref()?
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    /// The store for a WRITE. `Err` when the grant is missing (named, so the
    /// author fixes their manifest); `Ok(None)` when there is no store at all.
    #[allow(clippy::type_complexity)]
    fn writable_store(
        &self,
    ) -> Result<Option<std::sync::MutexGuard<'_, plugin_store::PluginStore>>, String> {
        if !self.grant.state_write {
            // info!: user-actionable (a plugin was denied persistence), the
            // level `walk` / `read-file` denials use.
            tracing::info!("host-services store denied: the plugin has no `state:write` grant");
            return Err(
                "store denied: this plugin did not request the `state:write` capability".into(),
            );
        }
        Ok(self
            .store
            .as_ref()
            .map(|s| s.lock().unwrap_or_else(|poisoned| poisoned.into_inner())))
    }
}

/// Host impl of the `ui` guest→host contribution seam (OC.3 / ML.6, §5). Three
/// sync, non-trapping functions — the `host-services` shape — over a plugin's
/// own modeline element. Every id is namespaced with the plugin's name before it
/// reaches the registry, so one plugin cannot address another's element or a
/// built-in. Logic + the namespacing live in [`ui_host`] so they are testable
/// without a `Store`; this impl is the wiring and the absent-context arm.
/// OR.5b: the `picker-registry` guest→host seam — where a plugin declares its
/// picker sources.
///
/// The `grammar::register_*` shape: a sync host func that only records into
/// `PluginState`, drained by the spawn path after the registration export
/// returns. A spec that will not cross the boundary is dropped with a `warn`
/// rather than failing the whole registration — one malformed source must not
/// cost a plugin its other ones.
impl crate::picker_host::bindings::lattice::plugin_host::picker_registry::Host for PluginState {
    fn register_picker_source(
        &mut self,
        spec: crate::lattice::plugin_host::types::PickerSourceSpec,
    ) {
        match <lattice_picker::source::PickerSourceSpec as WitBoundary>::from_wit(spec) {
            Ok(spec) => self.picker_contributions.push(spec),
            Err(error) => {
                tracing::warn!(%error, "register-picker-source refused: spec did not cross");
            }
        }
    }
}

/// MV.1 — the registry a view plugin declares its views through.
///
/// The `register_picker_source` shape exactly: a sync host func that only
/// records into `PluginState`, drained by the spawn after the registration
/// export returns. Unlike the picker's, the spec does NOT convert here — a
/// `MultibufferViewSpec` is host-side data the provider consumes directly, so
/// there is nothing to fail at this point. Refusals that need the other
/// claimant's name (an id a native provider already owns) happen where both are
/// visible, in `providers::plugin_view`.
impl crate::multibuffer_view_host::bindings::lattice::plugin_host::multibuffer_view_registry::Host
    for PluginState
{
    fn register_multibuffer_view(
        &mut self,
        spec: crate::lattice::plugin_host::types::MultibufferViewSpec,
    ) {
        if spec.id.trim().is_empty() || spec.buffer_name.trim().is_empty() {
            // Both are names the host will look a view up by; an empty one is
            // unreachable rather than merely odd. Dropped with a warning so one
            // malformed view does not cost the plugin its others.
            tracing::warn!(
                id = %spec.id,
                buffer = %spec.buffer_name,
                "register-multibuffer-view refused: id and buffer-name must be non-empty"
            );
            return;
        }
        self.multibuffer_view_contributions.declare(spec);
    }

    /// OA.15a: `refresh-view` — re-open one of this guest's views.
    ///
    /// A REQUEST, exactly like `enable-mode`: the opener needs the `&mut`
    /// `ModeActivator` and a plugin store cannot reach it, so this publishes
    /// and the Editor applies on its next tick. The typed event carries its own
    /// wake, so the re-scan reaches the screen without a keystroke — a plain
    /// `Event` variant would have landed only on the next keypress, which is
    /// the "works, but only after I hit something" class this codebase has paid
    /// for repeatedly.
    ///
    /// Validated here only for emptiness, which is the one thing that is wrong
    /// no matter what is registered. Whether `view` names a live provider is
    /// checked by the drain, where the registry is visible — the same division
    /// `register-multibuffer-view` already makes with `providers::plugin_view`.
    fn refresh_view(&mut self, view: String, args: Vec<String>) {
        if view.trim().is_empty() {
            tracing::warn!("refresh-view refused: view name must be non-empty");
            return;
        }
        match &self.event_emit {
            Some(ctx) => {
                ctx.bus
                    .publish_typed(lattice_mode::provider_view::ProviderViewRefreshRequested {
                        provider: view,
                        args,
                    })
            }
            // The "not boot-wired yet" case, like `emit-event` and
            // `enable-mode`: a warn and a drop, never a trap. A guest calling
            // this from a test harness with no bus is not misbehaving.
            None => tracing::warn!(
                %view,
                "refresh-view dropped: no bus wired (plugin not spawned onto a bus)"
            ),
        }
    }
}

impl crate::lattice::plugin_host::ui::Host for PluginState {
    fn register_segment(
        &mut self,
        id: String,
        zone: crate::lattice::plugin_host::types::UiZone,
        priority: i32,
    ) -> bool {
        let id = ui_host::namespaced_id(self.plugin_name.as_deref(), &id);
        let Some(ctx) = self.ui.as_ref() else {
            tracing::warn!(
                element = %id,
                "register-segment ignored: no modeline wired on this seam"
            );
            return false;
        };
        match ui_host::register_segment(ctx, id.clone(), zone, priority) {
            // No teardown token is recorded here: unload reverses this plugin's
            // elements by NAMESPACE (`PluginTeardown::modeline_namespace`), so a
            // segment registered later in the plugin's life is covered too.
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(element = %id, %error, "register-segment refused");
                false
            }
        }
    }

    fn emit_segment(&mut self, id: String, text: String) {
        let id = ui_host::namespaced_id(self.plugin_name.as_deref(), &id);
        match self.ui.as_ref() {
            Some(ctx) => ui_host::emit_segment(ctx, id, text),
            None => {
                tracing::warn!(
                    element = %id,
                    "emit-segment dropped: no modeline wired on this seam"
                );
            }
        }
    }

    fn clear_segment(&mut self, id: String) {
        let id = ui_host::namespaced_id(self.plugin_name.as_deref(), &id);
        if let Some(ctx) = self.ui.as_ref() {
            ui_host::clear_segment(ctx, id);
        }
    }

    fn notify(&mut self, note: crate::lattice::plugin_host::types::UiNotification) {
        ui_host::notify(self.ui.as_ref(), self.plugin_name.as_deref(), note);
    }
}

/// Host impl of the `plugin-manager` guest→host seam (PM.7).
///
/// `require` **records and returns**. It performs no resolution, no clone, no
/// build and no load — see the module docs for why that split is load-bearing
/// rather than merely tidy.
///
/// A rejected spec returns `false` instead of trapping: one bad entry in a
/// user's `init.rs` must not take the whole config down, which is the same
/// graceful-degradation clause every other seam here follows.
impl crate::plugin_manager_host::bindings::lattice::plugin_host::plugin_manager::Host
    for PluginState
{
    fn require(
        &mut self,
        spec: crate::plugin_manager_host::bindings::lattice::plugin_host::plugin_manager::PluginSpec,
    ) -> bool {
        use crate::plugin_manager_host::bindings::lattice::plugin_host::plugin_manager::PluginSource as WitSource;
        if !plugin_manager_host::is_safe_plugin_name(&spec.name) {
            tracing::warn!(
                name = %spec.name,
                "require ignored: plugin name is not a single safe path component"
            );
            return false;
        }
        let source = match spec.source {
            WitSource::Local(path) => plugin_manager_host::RequiredSource::Local(path),
            WitSource::Git(g) => plugin_manager_host::RequiredSource::Git {
                url: g.url,
                rev: g.rev,
            },
            WitSource::Prebuilt(url) => plugin_manager_host::RequiredSource::Prebuilt { url },
        };
        tracing::debug!(name = %spec.name, "require recorded");
        self.require_contributions
            .record(plugin_manager_host::RequiredPlugin {
                name: spec.name,
                source,
                enable_mode: spec.enable_mode,
                pinned: spec.pinned,
            });
        true
    }

    /// PRL.5: `require`'s peer for a released component. Records, never
    /// fetches: the loader installs it off-thread (`PluginSource::Release`).
    fn require_release(
        &mut self,
        spec: crate::plugin_manager_host::bindings::lattice::plugin_host::plugin_manager::ReleaseSpec,
    ) -> bool {
        if !plugin_manager_host::is_safe_plugin_name(&spec.name) {
            tracing::warn!(
                name = %spec.name,
                "require-release ignored: plugin name is not a single safe path component"
            );
            return false;
        }
        tracing::debug!(name = %spec.name, repo = %spec.repo, "require-release recorded");
        self.require_contributions
            .record(plugin_manager_host::RequiredPlugin {
                name: spec.name,
                source: plugin_manager_host::RequiredSource::Release {
                    repo: spec.repo,
                    version: spec.version,
                    sha256: spec.sha256,
                },
                enable_mode: spec.enable_mode,
                // A release is downloaded, never built: there is no rebuild to
                // skip.
                pinned: false,
            });
        true
    }
}

/// PR.6: what the guest `project` seam needs to answer.
///
/// Both halves are required: the resolver turns a path into a project, and
/// the buffer store turns a `buffer` id into that path. Bundled so
/// `PluginState` carries one `Option` rather than two that could disagree
/// about whether the seam is wired.
#[derive(Clone)]
pub(crate) struct ProjectCtx {
    pub(crate) resolver: lattice_core::ProjectResolverHandle,
    pub(crate) buffers: lattice_mode::BufferStoreHandle,
}

/// PR.6: host impl of the `project` guest→host seam.
///
/// Design: `docs/dev/architecture/project-resolution.md` §6. The host answers,
/// the guest asks — core never depends on a plugin being alive.
///
/// Both funcs return `option`, unlike the total native
/// `ProjectResolver::for_path`, and the two `none`s mean different things:
/// `root-for-buffer` returns it for an id the host does not know (untrusted
/// input from the guest), `root-for-path` only when no resolver is wired at all
/// (a stripped harness). A buffer that *exists* always resolves — one with no
/// path on disk reports the working directory with `kind = pwd`.
///
/// Sync host funcs. Resolution can walk the filesystem on a cache miss, but it
/// runs on the plugin's own store and task — never the UI or actor thread.
impl crate::lattice::plugin_host::project::Host for PluginState {
    fn root_for_buffer(
        &mut self,
        buffer: u64,
    ) -> Option<crate::lattice::plugin_host::project::ProjectInfo> {
        let ctx = self.project.as_ref()?;
        // A guest-supplied id is untrusted: `path_for` returning `None` is
        // ambiguous between "no such buffer" and "buffer has no path", so ask
        // the store whether it knows the buffer at all first.
        //
        // `contains_buffer`, NOT `name_for`. This used to ask `name_for(id)?`
        // on the belief that it "answers for every registered buffer, pathless
        // ones included" — the opposite of what it does. `name` is the
        // synthetic-name slot, so it is `None` for every buffer opened from a
        // file, and this seam therefore refused to resolve exactly the buffers
        // a user edits. The `project` plugin's `document-opened` handler got
        // `none` for every real file, remembered nothing, and
        // `:project-switch` reported "no projects remembered yet" no matter how
        // long the editor had been running.
        let id = lattice_core::BufferId(buffer as u32);
        if !ctx.buffers.contains_buffer(id) {
            return None;
        }
        let path = ctx.buffers.path_for(id);
        Some(to_wire(match path {
            Some(path) => ctx.resolver.for_path(&path),
            // Pathless (scratch, terminal): an empty relative path resolves
            // against the resolver's own pwd, so the answer stays consistent
            // with `:cd` rather than reading the process cwd.
            None => ctx.resolver.for_path(std::path::Path::new("")),
        }))
    }

    fn root_for_path(
        &mut self,
        path: String,
    ) -> Option<crate::lattice::plugin_host::project::ProjectInfo> {
        let ctx = self.project.as_ref()?;
        Some(to_wire(ctx.resolver.for_path(std::path::Path::new(&path))))
    }
}

/// The `layout` guest→host seam: the tabs and panes as the last publish
/// left them. A sync read of a shared snapshot, so it never waits on the
/// editor; `none` where no editor is wired or nothing has been published.
impl crate::lattice::plugin_host::layout::Host for PluginState {
    fn snapshot(&mut self) -> Option<crate::lattice::plugin_host::layout::LayoutSnapshot> {
        let snapshot = self.layout.as_ref()?.snapshot()?;
        match crate::boundary_layout::snapshot_to_wit(&snapshot) {
            Ok(wire) => Some(wire),
            Err(err) => {
                tracing::warn!(plugin = ?self.plugin_name, %err, "layout snapshot did not cross");
                None
            }
        }
    }
}

/// Native [`lattice_core::Project`] → the wire record.
fn to_wire(p: lattice_core::Project) -> crate::lattice::plugin_host::project::ProjectInfo {
    use crate::lattice::plugin_host::project as wit;
    let (kind, marker) = match &p.kind {
        lattice_core::ProjectKind::Marker(m) => (wit::ProjectKind::Marker, m.clone()),
        // Empty rather than a sentinel word: a guest checking `kind` has the
        // answer already, and a guest rendering `marker` should show nothing
        // rather than the string "pwd".
        lattice_core::ProjectKind::Pwd => (wit::ProjectKind::Pwd, String::new()),
    };
    wit::ProjectInfo {
        root: p.root.display().to_string(),
        kind,
        marker,
    }
}

/// Host impl of the `logging` guest→host seam (PO.5, Layer 2). Routes each guest
/// `log(level, context, message)` into the plugin's tracer as a
/// [`Direction::HostImport`](crate::trace::Direction::HostImport) record with
/// `seam = logging`, so the guest's own narrative interleaves with the boundary
/// trace in `*plugin-trace*`. The `context` becomes the record's `call` (the
/// guest's category) and the `message` its `detail`; `tracer.trace` gates it by
/// the plugin's level, exactly like a boundary record. A plugin with no `log_ctx`
/// wired (the sync grammar guest, or a pre-tracer path) degrades to a debug-drop —
/// never a panic (the graceful-failure clause). Sync host func (only a ring push),
/// so bindgen omits the outer `wasmtime::Result`.
impl crate::lattice::plugin_host::logging::Host for PluginState {
    fn log(
        &mut self,
        level: crate::lattice::plugin_host::logging::Level,
        context: String,
        message: String,
    ) {
        use crate::trace::{Direction, PluginTraceRecord, TraceOutcome};
        let Some(ctx) = &self.log_ctx else {
            tracing::debug!(%context, %message, "plugin log dropped: no tracer wired");
            return;
        };
        ctx.tracer.trace(PluginTraceRecord {
            plugin: ctx.plugin,
            seam: PluginSeam::Logging,
            direction: Direction::HostImport,
            // The guest's chosen category rides in `call`; the formatter renders
            // `logging <context>: <message>` for Layer-2 records.
            call: std::borrow::Cow::Owned(context),
            level: map_log_level(level),
            // Logging carries no timing/fuel — the outcome is a nominal Ok; the
            // formatter shows the message, not the outcome, for logging records.
            outcome: TraceOutcome::Ok {
                micros: 0,
                fuel_delta: 0,
            },
            detail: Some(message),
        });
    }
}

/// Map a `wasi:logging`-shaped [`Level`](crate::lattice::plugin_host::logging::Level)
/// to a host [`TraceLevel`](crate::trace::TraceLevel). `critical` folds into
/// `Error` (the tracer has no separate critical tier).
fn map_log_level(level: crate::lattice::plugin_host::logging::Level) -> crate::trace::TraceLevel {
    use crate::lattice::plugin_host::logging::Level;
    use crate::trace::TraceLevel;
    match level {
        Level::Trace => TraceLevel::Trace,
        Level::Debug => TraceLevel::Debug,
        Level::Info => TraceLevel::Info,
        Level::Warn => TraceLevel::Warn,
        Level::Error | Level::Critical => TraceLevel::Error,
    }
}

/// Host impl of the `grammar` guest→host register API (PH7.7b, §4.1). The guest
/// calls these (from its `register-grammar` export) to contribute vim grammar;
/// each records the declaration into the Store's [`grammar_host::GrammarContributions`]
/// so the host can drain it after registration and build native `*Spec`s with
/// trampoline `apply`s (PH7.7c). Sync + infallible (they only push — recording
/// cannot trap; name collisions / registry errors surface at drain time, not
/// here), so bindgen omits the outer `wasmtime::Result`. The bodies forward to
/// the accumulator (the `host_services` `walk` shape).
impl crate::grammar_host::bindings::lattice::plugin_host::grammar::Host for PluginState {
    fn register_motion(
        &mut self,
        name: String,
        doc: String,
        spec: crate::lattice::plugin_host::types::MotionSpec,
        callback: u32,
    ) {
        self.grammar_contributions
            .record_motion(name, doc, spec, callback);
    }

    fn register_operator(
        &mut self,
        name: String,
        doc: String,
        spec: crate::lattice::plugin_host::types::OperatorSpec,
        callback: u32,
    ) {
        self.grammar_contributions
            .record_operator(name, doc, spec, callback);
    }

    fn register_text_object(
        &mut self,
        name: String,
        doc: String,
        spec: crate::lattice::plugin_host::types::TextObjectSpec,
        callback: u32,
    ) {
        self.grammar_contributions
            .record_text_object(name, doc, spec, callback);
    }

    fn register_action(
        &mut self,
        name: String,
        doc: String,
        spec: crate::lattice::plugin_host::types::ActionSpec,
        callback: u32,
    ) {
        self.grammar_contributions
            .record_action(name, doc, spec, callback);
    }

    fn register_ex_command(
        &mut self,
        name: String,
        doc: String,
        spec: crate::lattice::plugin_host::types::ExCommandSpec,
        parse_callback: u32,
        apply_callback: u32,
    ) {
        self.grammar_contributions.record_ex_command(
            name,
            doc,
            spec,
            parse_callback,
            apply_callback,
        );
    }

    fn register_completion_values(&mut self, source: String, values: Vec<String>) {
        self.grammar_contributions
            .record_completion_values(source, values);
    }
}

/// Host impl of the `buffer` `document` resource (AP.0.1). A grammar action
/// receives a `borrow<document>`; each method here resolves the borrowed handle
/// out of the Store's `ResourceTable` to the [`DocumentResource`](crate::buffer::DocumentResource)
/// the trampoline minted and forwards to its (already unit-tested) reader. Bulk
/// rope text never crosses — `get-text-range` slices only the requested span.
/// The interface-level `buffer` host trait — no free functions (the interface is
/// only the `document` resource + the `buffer-snapshot` record), so it is a
/// marker `add_to_linker` requires alongside [`HostDocument`].
impl crate::grammar_host::bindings::lattice::plugin_host::buffer::Host for PluginState {}

impl crate::grammar_host::bindings::lattice::plugin_host::buffer::HostDocument for PluginState {
    fn get_text_range(
        &mut self,
        self_: wasmtime::component::Resource<crate::buffer::DocumentResource>,
        r: crate::lattice::plugin_host::types::Range,
    ) -> Result<String, String> {
        let native = lattice_protocol::position::Range::from_wit(r)?;
        let doc = self
            .table
            .get(&self_)
            .map_err(|e| format!("document handle: {e}"))?;
        doc.get_text_range(native)
    }

    fn line_count(
        &mut self,
        self_: wasmtime::component::Resource<crate::buffer::DocumentResource>,
    ) -> u32 {
        self.table.get(&self_).map(|d| d.line_count()).unwrap_or(0)
    }

    fn byte_len(
        &mut self,
        self_: wasmtime::component::Resource<crate::buffer::DocumentResource>,
    ) -> u64 {
        self.table.get(&self_).map(|d| d.byte_len()).unwrap_or(0)
    }

    fn line(
        &mut self,
        self_: wasmtime::component::Resource<crate::buffer::DocumentResource>,
        n: u32,
    ) -> Option<String> {
        self.table.get(&self_).ok().and_then(|d| d.line_at(n))
    }

    fn path(
        &mut self,
        self_: wasmtime::component::Resource<crate::buffer::DocumentResource>,
    ) -> Option<String> {
        self.table.get(&self_).ok().and_then(|d| d.path())
    }

    fn tracked_range(
        &mut self,
        self_: wasmtime::component::Resource<crate::buffer::DocumentResource>,
        id: u32,
    ) -> Option<crate::lattice::plugin_host::types::TrackedRange> {
        let native = crate::effect_authorizer::plugin_range_id(self.range_space, id);
        let (range, collapsed) = self.table.get(&self_).ok()?.tracked_range(native)?;
        Some(crate::lattice::plugin_host::types::TrackedRange {
            range: range.to_wit().ok()?,
            collapsed,
        })
    }

    fn drop(
        &mut self,
        rep: wasmtime::component::Resource<crate::buffer::DocumentResource>,
    ) -> wasmtime::Result<()> {
        // The host lends `borrow<document>` handles and reclaims the owned table
        // entry itself in the trampoline, so a guest never owns one to drop; this
        // fires only if that invariant changes. Delete defensively, ignore a
        // missing entry (already reclaimed) — never a trap on teardown.
        let _ = self.table.delete(rep);
        Ok(())
    }
}

// TS.1: the `tree-sitter` interface `Host` — the marker bindgen requires
// alongside `HostTreeSnapshot` / `HostNode` (the `buffer::Host` shape), plus
// OT.2's one free function.
impl crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::Host for PluginState {
    /// OT.2: parse an off-buffer file and mint a `tree-snapshot` for it.
    ///
    /// Every failure is `None`, never a trap — see the WIT for why the caller
    /// cannot usefully tell them apart. Each arm logs at the level its cause
    /// deserves: a denied grant is user-actionable (`info!`, matching
    /// `read-file`'s and `walk`'s level), everything else is diagnostic
    /// (`debug!`) because a project walk hitting unparseable files is the
    /// ordinary case, not a problem, and `info!` here would flood
    /// `*messages*` on a refile over a large tree.
    fn parse_file(
        &mut self,
        path: String,
    ) -> Option<wasmtime::component::Resource<crate::tree_resource::TreeSnapshotResource>> {
        // The capability gate first: cheapest, and the one that is a policy
        // answer rather than a fact about the file.
        if !self
            .grant
            .editor
            .contains(lattice_mode::CapabilitySet::TREE_SITTER)
        {
            tracing::info!(
                %path,
                "parse-file denied: plugin lacks the tree-sitter capability"
            );
            return None;
        }
        // Then the fs grant — the SAME check `read-file` makes, so a plugin
        // cannot reach further with a parse than it can with a read.
        let source = match host_services::read_within_grant(&self.grant, &path) {
            Ok(text) => text,
            Err(error) => {
                tracing::debug!(%path, %error, "parse-file: read failed");
                return None;
            }
        };
        // Resolve the language exactly as a buffer's would — native arms first,
        // then the plugin registry — so a plugin gets a tree for its own
        // registered extension for the same reason the editor would.
        let lang = lattice_syntax::Lang::detect_from_path(Some(std::path::Path::new(&path)));
        let mut syntax = match lattice_syntax::Syntax::for_language(lang) {
            Ok(Some(syntax)) => syntax,
            // `Plain`, or a language whose grammar is not loadable here.
            Ok(None) => {
                tracing::debug!(%path, ?lang, "parse-file: no grammar for this extension");
                return None;
            }
            Err(error) => {
                tracing::debug!(%path, ?lang, %error, "parse-file: grammar load failed");
                return None;
            }
        };
        syntax.parse(&source);
        let snapshot = std::sync::Arc::new(syntax.snapshot_owned());
        // A snapshot can exist with no tree behind it. Minting a handle whose
        // every method answers nothing would be worse than `none`, which says
        // so — the same filter the buffer path applies.
        if snapshot.tree().is_none() {
            tracing::debug!(%path, ?lang, "parse-file: parsed to no tree");
            return None;
        }
        match self
            .table
            .push(crate::tree_resource::TreeSnapshotResource::new(snapshot))
        {
            Ok(resource) => Some(resource),
            Err(error) => {
                tracing::debug!(%path, %error, "parse-file: resource table push failed");
                None
            }
        }
    }
}

impl crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::HostTreeSnapshot
    for PluginState
{
    fn root(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::TreeSnapshotResource>,
    ) -> wasmtime::component::Resource<crate::tree_resource::NodeResource> {
        let node = self
            .table
            .get(&self_)
            .expect("tree-snapshot handle live for the call")
            .root();
        self.table.push(node).expect("node resource table push")
    }

    fn node_at(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::TreeSnapshotResource>,
        pos: crate::lattice::plugin_host::types::Position,
    ) -> Option<wasmtime::component::Resource<crate::tree_resource::NodeResource>> {
        let pos = lattice_protocol::position::Position::from_wit(pos).ok()?;
        let node = self.table.get(&self_).ok()?.node_at(pos)?;
        self.table.push(node).ok()
    }

    fn enclosing(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::TreeSnapshotResource>,
        pos: crate::lattice::plugin_host::types::Position,
        kinds: Vec<String>,
    ) -> Option<wasmtime::component::Resource<crate::tree_resource::NodeResource>> {
        let pos = lattice_protocol::position::Position::from_wit(pos).ok()?;
        let node = self.table.get(&self_).ok()?.enclosing(pos, &kinds)?;
        self.table.push(node).ok()
    }

    fn language(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::TreeSnapshotResource>,
    ) -> String {
        self.table
            .get(&self_)
            .map(|ts| ts.language())
            .unwrap_or_default()
    }

    fn compile_query(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::TreeSnapshotResource>,
        source: String,
    ) -> Result<wasmtime::component::Resource<crate::tree_resource::QueryResource>, String> {
        let query = self
            .table
            .get(&self_)
            .map_err(|e| format!("tree-snapshot handle: {e}"))?
            .compile_query(&source)?;
        self.table
            .push(query)
            .map_err(|e| format!("query resource push: {e}"))
    }

    fn language_query(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::TreeSnapshotResource>,
        name: String,
    ) -> Option<wasmtime::component::Resource<crate::tree_resource::QueryResource>> {
        let query = self.table.get(&self_).ok()?.language_query(&name)?;
        // A table that refuses the push answers `none`, as a missing query
        // does: the guest falls back the same way, and the host says why.
        self.table
            .push(query)
            .map_err(|e| tracing::warn!("language-query resource push: {e}"))
            .ok()
    }

    fn run_query(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::TreeSnapshotResource>,
        q: wasmtime::component::Resource<crate::tree_resource::QueryResource>,
        within: Option<crate::lattice::plugin_host::types::Range>,
    ) -> Vec<crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::Capture> {
        let within = within.and_then(|r| lattice_protocol::position::Range::from_wit(r).ok());
        // Collect the (owned) NodeResource captures while borrowing the table,
        // then release the borrows and push each into the table (a mutable
        // borrow) as an owned `node` handle the guest receives + drops.
        let results = {
            let (Ok(ts), Ok(qr)) = (self.table.get(&self_), self.table.get(&q)) else {
                return Vec::new();
            };
            ts.run_query(qr, within)
        };
        results
            .into_iter()
            .filter_map(|(name, node)| {
                let node = self.table.push(node).ok()?;
                Some(
                    crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::Capture {
                        name,
                        node,
                    },
                )
            })
            .collect()
    }

    fn run_query_ranges(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::TreeSnapshotResource>,
        q: wasmtime::component::Resource<crate::tree_resource::QueryResource>,
        within: Option<crate::lattice::plugin_host::types::Range>,
    ) -> Vec<crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::CaptureRange> {
        let within = within.and_then(|r| lattice_protocol::position::Range::from_wit(r).ok());
        // No second pass over the table: a range is a value, so unlike
        // `run_query` this never needs a mutable table borrow to mint handles.
        let (Ok(ts), Ok(qr)) = (self.table.get(&self_), self.table.get(&q)) else {
            return Vec::new();
        };
        ts.run_query_ranges(qr, within)
            .into_iter()
            // A range that will not convert is dropped rather than trapping:
            // one unrepresentable capture must not fail the whole query.
            .filter_map(|(name, match_index, range)| {
                Some(
                    crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::CaptureRange {
                        name,
                        match_index,
                        range: range.to_wit().ok()?,
                    },
                )
            })
            .collect()
    }

    fn drop(
        &mut self,
        rep: wasmtime::component::Resource<crate::tree_resource::TreeSnapshotResource>,
    ) -> wasmtime::Result<()> {
        // The trampoline lends `borrow<tree-snapshot>` and reclaims the owned
        // entry itself (the `document` discipline); a guest never owns one. Delete
        // defensively, ignore a missing entry — never a trap on teardown.
        let _ = self.table.delete(rep);
        Ok(())
    }
}

impl crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::HostNode for PluginState {
    fn kind(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) -> String {
        self.table.get(&self_).map(|n| n.kind()).unwrap_or_default()
    }

    fn is_named(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) -> bool {
        self.table
            .get(&self_)
            .map(|n| n.is_named())
            .unwrap_or(false)
    }

    fn is_error(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) -> bool {
        self.table
            .get(&self_)
            .map(|n| n.is_error())
            .unwrap_or(false)
    }

    fn byte_range(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) -> crate::lattice::plugin_host::types::Range {
        let r = self.table.get(&self_).map(|n| n.byte_range()).unwrap_or(
            lattice_protocol::position::Range {
                start: lattice_protocol::position::Position { line: 0, byte: 0 },
                end: lattice_protocol::position::Position { line: 0, byte: 0 },
            },
        );
        crate::lattice::plugin_host::types::Range {
            start: crate::lattice::plugin_host::types::Position {
                line: r.start.line,
                byte: r.start.byte,
            },
            end: crate::lattice::plugin_host::types::Position {
                line: r.end.line,
                byte: r.end.byte,
            },
        }
    }

    fn parent(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) -> Option<wasmtime::component::Resource<crate::tree_resource::NodeResource>> {
        let node = self.table.get(&self_).ok()?.parent()?;
        self.table.push(node).ok()
    }

    fn named_child_count(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) -> u32 {
        self.table
            .get(&self_)
            .map(|n| n.named_child_count())
            .unwrap_or(0)
    }

    fn named_child(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
        index: u32,
    ) -> Option<wasmtime::component::Resource<crate::tree_resource::NodeResource>> {
        let node = self.table.get(&self_).ok()?.named_child(index)?;
        self.table.push(node).ok()
    }

    fn child_by_field(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
        name: String,
    ) -> Option<wasmtime::component::Resource<crate::tree_resource::NodeResource>> {
        let node = self.table.get(&self_).ok()?.child_by_field(&name)?;
        self.table.push(node).ok()
    }

    fn next_named_sibling(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) -> Option<wasmtime::component::Resource<crate::tree_resource::NodeResource>> {
        let node = self.table.get(&self_).ok()?.next_named_sibling()?;
        self.table.push(node).ok()
    }

    fn prev_named_sibling(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) -> Option<wasmtime::component::Resource<crate::tree_resource::NodeResource>> {
        let node = self.table.get(&self_).ok()?.prev_named_sibling()?;
        self.table.push(node).ok()
    }

    fn walk(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) -> wasmtime::component::Resource<crate::tree_resource::CursorResource> {
        let cursor = self
            .table
            .get(&self_)
            .expect("node handle live for the call")
            .walk();
        self.table.push(cursor).expect("cursor resource table push")
    }

    fn drop(
        &mut self,
        rep: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) -> wasmtime::Result<()> {
        // Nodes ARE owned by the guest (unlike the lent snapshot handle); the
        // guest's generated RAII wrapper drops them when they leave scope. Delete
        // the table entry, ignoring a missing one — never a trap.
        let _ = self.table.delete(rep);
        Ok(())
    }
}

// TS.2: the `query` resource is opaque — no methods beyond the implicit drop.
impl crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::HostQuery for PluginState {
    fn drop(
        &mut self,
        rep: wasmtime::component::Resource<crate::tree_resource::QueryResource>,
    ) -> wasmtime::Result<()> {
        // Guest-owned (returned by `compile-query`); dropped by the guest's RAII
        // wrapper. Delete defensively, ignore a missing entry — never a trap.
        let _ = self.table.delete(rep);
        Ok(())
    }
}

impl crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::HostTreeCursor
    for PluginState
{
    fn current_node(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::CursorResource>,
    ) -> wasmtime::component::Resource<crate::tree_resource::NodeResource> {
        let node = self
            .table
            .get(&self_)
            .expect("cursor handle live for the call")
            .current_node();
        self.table.push(node).expect("node resource table push")
    }

    fn current_field(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::CursorResource>,
    ) -> Option<String> {
        self.table.get(&self_).ok().and_then(|c| c.current_field())
    }

    fn goto_first_named_child(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::CursorResource>,
    ) -> bool {
        self.table
            .get_mut(&self_)
            .map(|c| c.goto_first_named_child())
            .unwrap_or(false)
    }

    fn goto_next_named_sibling(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::CursorResource>,
    ) -> bool {
        self.table
            .get_mut(&self_)
            .map(|c| c.goto_next_named_sibling())
            .unwrap_or(false)
    }

    fn goto_parent(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::CursorResource>,
    ) -> bool {
        self.table
            .get_mut(&self_)
            .map(|c| c.goto_parent())
            .unwrap_or(false)
    }

    fn reset(
        &mut self,
        self_: wasmtime::component::Resource<crate::tree_resource::CursorResource>,
        n: wasmtime::component::Resource<crate::tree_resource::NodeResource>,
    ) {
        // Read the target node's path (releasing that borrow) before mutating the
        // cursor — the two live in the same table.
        let Some(path) = self.table.get(&n).ok().map(|nr| nr.path().to_vec()) else {
            return;
        };
        if let Ok(cursor) = self.table.get_mut(&self_) {
            cursor.reset_to_path(path);
        }
    }

    fn drop(
        &mut self,
        rep: wasmtime::component::Resource<crate::tree_resource::CursorResource>,
    ) -> wasmtime::Result<()> {
        let _ = self.table.delete(rep);
        Ok(())
    }
}

/// Host impl of the `events` guest→host subscription API (PH7.8b, §5). The guest
/// calls `subscribe` (from its `register-events` export) to observe editor
/// events; each records the `(filter, handler)` pair into the Store's
/// [`events_host::EventContributions`] so the host can drain it after
/// registration and wire each subscription to the native `EventBus` (PH7.8c).
/// Sync + infallible (it only pushes — recording cannot trap), so bindgen omits
/// the outer `wasmtime::Result` (the `grammar` / `host_services` shape). The
/// filter stays WIT-typed here and projects to native at wire time.
impl crate::events_host::bindings::lattice::plugin_host::events::Host for PluginState {
    fn subscribe(&mut self, filter: crate::lattice::plugin_host::types::EventFilter, handler: u32) {
        self.event_subscriptions.record(filter, handler);
    }

    /// OC.2 `wake-every`: arm a periodic wake, answered by `on-wake(id)` on this
    /// plugin's own actor task. Returns `0` when no wake context is wired — a
    /// store whose actor cannot fire one, or a host with no [`SleeperHandle`]
    /// installed. Degrading rather than trapping is the four-artefact
    /// graceful-failure clause; the `warn!` is what makes the nothing visible.
    fn wake_every(&mut self, ms: u32) -> u32 {
        let plugin = self.event_emit.as_ref().map_or(0, |c| c.plugin_id.0);
        match self.wake.as_mut() {
            Some(ctx) => ctx.arm(plugin, ms),
            None => {
                tracing::warn!(ms, "wake-every refused: no wake mechanism on this seam");
                0
            }
        }
    }

    /// OC.2 `cancel-wake`: disarm. Idempotent by contract, including on a store
    /// with no wake context at all.
    fn cancel_wake(&mut self, id: u32) {
        let plugin = self.event_emit.as_ref().map_or(0, |c| c.plugin_id.0);
        if let Some(ctx) = self.wake.as_mut() {
            ctx.cancel(plugin, id);
        }
    }
}

/// Host impl of the `config` guest→host option seam (PH7.10, §5). The guest calls
/// `register-option` (from its `register-options` export) to declare options and
/// `get-option` to read any option's current string value. Both are sync +
/// non-trapping, so bindgen omits the outer `wasmtime::Result` (the
/// `host-services` `walk` shape). `register-option` maps the WIT `option-type` to
/// a native `OptionType` and registers into the SAME `ConfigRegistry` core
/// options use ([`config_host::register_plugin_option`]); a plugin with no
/// registry wired degrades to `false` / `none` (never a panic — the
/// four-artefact graceful-failure clause).
impl crate::theme_host::bindings::lattice::plugin_host::theme::Host for PluginState {
    fn register_element(
        &mut self,
        name: String,
        doc: String,
        default: crate::theme_host::bindings::lattice::plugin_host::theme::StyleSpec,
    ) -> Result<(), String> {
        let Some(registry) = self.theme_registry.clone() else {
            // Graceful, not a trap: a harness with no theme service wired is a
            // test shape, not a plugin error. The element simply does not
            // exist and rows fall back to their default style.
            tracing::warn!(
                element = %name,
                "register-element ignored: plugin has no theme registry wired"
            );
            return Ok(());
        };
        // Auto-namespaced by manifest id, exactly like `register-option`, so a
        // plugin cannot squat a bare name or shadow a builtin. An internal
        // caller with no manifest id gets no prefix.
        let Some(plugin_id) = self.plugin_name.clone() else {
            return Err("register-element requires a plugin identity".to_string());
        };
        let spec = crate::theme_host::style_spec_from_wit(default);
        let full =
            crate::theme_host::register_plugin_element(&*registry, &plugin_id, &name, &doc, spec);
        self.theme_contributions.push(full);
        Ok(())
    }

    /// TK.5: an override for an element this plugin owns, above the theme.
    ///
    /// `register-element` supplies a default, which sits BELOW the active
    /// theme — so a plugin could not express "the user configured this and it
    /// must win" without this.
    fn set_element_override(
        &mut self,
        name: String,
        style: crate::theme_host::bindings::lattice::plugin_host::theme::StyleSpec,
    ) -> Result<(), String> {
        let Some(registry) = self.theme_registry.clone() else {
            // Same graceful shape as `register_element`: a harness with no
            // theme service is a test shape, not a plugin error.
            tracing::warn!(
                element = %name,
                "set-element-override ignored: plugin has no theme registry wired"
            );
            return Ok(());
        };
        let Some(plugin_id) = self.plugin_name.clone() else {
            return Err("set-element-override requires a plugin identity".to_string());
        };
        let spec = crate::theme_host::style_spec_from_wit(style);
        crate::theme_host::set_plugin_element_override(&*registry, &plugin_id, &name, spec)
    }
}

/// SG.3a: the `signs` seam's single host func.
///
/// Namespacing and the copy-on-write registry write live in [`sign_host`] as
/// free functions so they are unit-testable without a `Store` (the
/// `theme_host` precedent). This body is the thin part: derive the namespace
/// from the manifest id the HOST holds — never from anything the guest passed
/// — and record the teardown token.
impl crate::sign_host::bindings::lattice::plugin_host::signs::Host for PluginState {
    fn define_sign(
        &mut self,
        name: String,
        spec: crate::sign_host::bindings::lattice::plugin_host::signs::SignSpec,
    ) -> Result<(), String> {
        let Some(registry) = self.sign_registry.clone() else {
            // Graceful, not a trap: a harness with no sign registry wired is a
            // test shape, not a plugin error. The sign simply does not exist,
            // and a placement naming it paints nothing rather than something
            // wrong.
            tracing::warn!(
                sign = %name,
                "define-sign ignored: plugin has no sign registry wired"
            );
            return Ok(());
        };
        // Auto-namespaced by manifest id, exactly like `register-element`, so a
        // plugin cannot squat a bare name or shadow a native producer's sign.
        let Some(plugin_id) = self.plugin_name.clone() else {
            return Err("define-sign requires a plugin identity".to_string());
        };
        let full = crate::sign_host::define_plugin_sign(&registry, &plugin_id, &name, spec);
        self.sign_contributions.push(full);
        Ok(())
    }
}

/// CR.3: the `help` seam's single host func.
///
/// Validation and namespacing live in [`help_host`] as free functions so they
/// are unit-testable without a `Store` (the `config_host` / `theme_host`
/// precedent). This body is the thin part: derive the namespace from the
/// manifest id the HOST holds — never from anything the guest passed — and
/// record.
///
/// A rejection is an `Err` back to the guest, not a trap. One malformed page
/// costs itself; the plugin's other pages still register, and the load still
/// succeeds. That matches how every other declaration seam here treats bad
/// guest data.
impl crate::help_host::bindings::lattice::plugin_host::help::Host for PluginState {
    fn register_topic(
        &mut self,
        name: String,
        summary: String,
        body: String,
        related_commands: Vec<String>,
    ) -> Result<(), String> {
        let plugin_id = self.plugin_name.clone().unwrap_or_default();
        match crate::help_host::validate_topic(&plugin_id, &name, &summary, &body, related_commands)
        {
            Ok(spec) => {
                self.help_contributions.push(spec);
                Ok(())
            }
            Err(err) => {
                tracing::warn!(topic = %name, %err, "register-topic rejected");
                Err(err)
            }
        }
    }
}

/// LG.3c: the `language` seam's declaration host func.
///
/// Records the guest's bytes and query sources; compiling the grammar is the
/// loader's job, after this store is gone (see `language_host`). A rejection
/// is an `Err` back to the guest, not a trap — one malformed language costs
/// itself, the plugin's others still register, and the load still succeeds.
impl crate::language_host::bindings::lattice::plugin_host::language::Host for PluginState {
    fn register_language(
        &mut self,
        spec: crate::language_host::bindings::lattice::plugin_host::language::LanguageSpec,
    ) -> Result<(), String> {
        let declared = spec.name.clone();
        match crate::language_host::validate_language(spec) {
            Ok(spec) => {
                self.language_contributions.push(spec);
                Ok(())
            }
            Err(err) => {
                tracing::warn!(language = %declared, %err, "register-language rejected");
                Err(err)
            }
        }
    }
}

/// CR.4: the `dashboard` seam's declaration host func.
///
/// Records only — the host instantiates the live per-section guests after the
/// export returns. Section ids are NOT namespaced (see `dashboard.wit`):
/// replacing a built-in section by id is a supported capability, so the
/// namespace that defuses `help`'s collisions would defeat this seam's.
impl crate::dashboard_host::bindings::lattice::plugin_host::dashboard::Host for PluginState {
    fn register_section(
        &mut self,
        id: String,
        order: i32,
        default_enabled: bool,
    ) -> Result<(), String> {
        match crate::dashboard_host::validate_section(&id, order, default_enabled) {
            Ok(spec) => {
                self.dashboard_contributions.push(spec);
                Ok(())
            }
            Err(err) => {
                tracing::warn!(section = %id, %err, "register-section rejected");
                Err(err)
            }
        }
    }
}

impl crate::config_host::bindings::lattice::plugin_host::config::Host for PluginState {
    fn register_option(
        &mut self,
        name: String,
        ty: crate::config_host::bindings::lattice::plugin_host::config::OptionType,
        default: String,
        doc: String,
    ) -> bool {
        use crate::config_host::PluginOptionKind;
        use crate::config_host::bindings::lattice::plugin_host::config::OptionType as WitOptionType;
        let kind = match ty {
            WitOptionType::Boolean => PluginOptionKind::Boolean,
            WitOptionType::Integer => PluginOptionKind::Integer,
            WitOptionType::String => PluginOptionKind::String,
        };
        // Auto-namespace the plugin's OWN option by its manifest id: a plugin
        // registering `style` contributes `auto-pair.style`, so plugins can't
        // collide in the global option namespace. No prefix for an internal
        // caller with no manifest id.
        let full = match &self.plugin_name {
            Some(id) => format!("{id}.{name}"),
            None => name,
        };
        // The `&self.config_registry` borrow ends with the match (the result is a
        // plain `bool`), so the `config_contributions` push below doesn't overlap.
        let registered = match &self.config_registry {
            Some(registry) => {
                config_host::register_plugin_option(registry, &full, kind, &default, &doc)
            }
            None => {
                tracing::warn!(
                    option = %full,
                    "register-option ignored: plugin has no config registry wired"
                );
                false
            }
        };
        if registered {
            // A value the user's configuration held for it was applied by the
            // registry as it registered (PMF.16).
            self.config_contributions.push(full);
        }
        registered
    }

    fn get_option(&mut self, name: String) -> Option<String> {
        let registry = self.config_registry.as_ref()?;
        // The plugin's OWN namespace first (`style` → `auto-pair.style`), then the
        // raw name — so a plugin reads its options with short names AND can still
        // read a core option (`tabstop`) that isn't in its namespace.
        if let Some(id) = &self.plugin_name
            && let Some(opt) = registry.lookup(&format!("{id}.{name}"))
        {
            return Some(opt.get_formatted());
        }
        registry.lookup(&name).map(|opt| opt.get_formatted())
    }

    fn get_option_in_buffer(&mut self, buffer: u64, name: String) -> Option<String> {
        let registry = self.config_registry.as_ref()?;
        let resolved = u32::try_from(buffer)
            .ok()
            .zip(self.buffer_options.as_ref())
            .and_then(|(id, view)| view.get(lattice_core::BufferId(id)));
        // `get-option`'s resolution: the plugin's OWN namespace first.
        let own = self
            .plugin_name
            .as_ref()
            .map(|id| format!("{id}.{name}"))
            .filter(|full| registry.lookup(full).is_some());
        registry.format_resolved(own.as_deref().unwrap_or(&name), resolved.as_deref())
    }

    /// OC.11c: `option-diagnostic` — did the last assignment to this option
    /// fail, and what did it say?
    ///
    /// The seam exists because a failed assignment is a NO-OP: the option
    /// keeps its previous value, so a plugin reading it back cannot tell "the
    /// user configured this and it did not parse" from "the user never
    /// configured this". org-capture filed notes through a legacy fallback for
    /// exactly that reason.
    ///
    /// Own namespace first, then the raw name — `get-option`'s resolution, so
    /// a plugin asks about its own option with the short name it declared.
    fn option_diagnostic(
        &mut self,
        name: String,
    ) -> Option<crate::config_host::bindings::lattice::plugin_host::config::ConfigDiagnostic> {
        let registry = self.config_registry.as_ref()?;
        let found = self
            .plugin_name
            .as_ref()
            .and_then(|id| registry.failed_assignment(&format!("{id}.{name}")))
            .or_else(|| registry.failed_assignment(&name))?;
        Some(
            crate::config_host::bindings::lattice::plugin_host::config::ConfigDiagnostic {
                message: found.message,
                // Empty rather than optional across the boundary: WIT has
                // `option<string>` but an absent source and an empty one mean
                // the same thing to every caller — "not from a file" — and one
                // representation is one fewer thing for a guest to get wrong.
                source: found
                    .source
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
            },
        )
    }

    /// `accept-contributions`: let other plugins contribute to one of this
    /// plugin's OWN options.
    ///
    /// Own namespace only, with no fallback to the raw name: accepting
    /// contributions for someone else's option would let a plugin open
    /// another's configuration to strangers. And never an option a
    /// capability grant follows, because a contribution would then widen
    /// what a plugin may touch without the user writing it.
    fn accept_contributions(&mut self, name: String) -> bool {
        let (Some(registry), Some(id)) = (self.config_registry.as_ref(), self.plugin_name.as_ref())
        else {
            return false;
        };
        let full = format!("{id}.{name}");
        if registry.lookup(&full).is_none() {
            tracing::warn!(option = %full, "accept-contributions: not one of this plugin's options");
            return false;
        }
        if self
            .grant_guard
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .refuses(&full, None)
        {
            tracing::warn!(
                option = %full,
                "accept-contributions refused: a capability grant follows `{full}`, \
                 and only your configuration may widen what a plugin can reach"
            );
            return false;
        }
        registry.accept_contributions(&full)
    }

    /// `contribute-option`: add to, or withdraw from, ANOTHER plugin's option,
    /// under this plugin's manifest id.
    ///
    /// A plugin's own option is refused: it is the owner and sets the value.
    /// Allowing it would make the plugin both writer and contributor of one
    /// option, and its contribution would outlive nothing.
    fn contribute_option(
        &mut self,
        name: String,
        value: Option<crate::config_host::bindings::lattice::plugin_host::config::ConfigValue>,
    ) -> bool {
        let (Some(registry), Some(id)) = (self.config_registry.as_ref(), self.plugin_name.as_ref())
        else {
            return false;
        };
        if name.starts_with(&format!("{id}.")) {
            tracing::warn!(option = %name, "contribute-option refused: a plugin sets its own options");
            return false;
        }
        let value = match value
            .as_ref()
            .map(crate::boundary_config::value_from_wit)
            .transpose()
        {
            Ok(v) => v,
            Err(error) => {
                tracing::warn!(option = %name, %error, "contribute-option: malformed value");
                return false;
            }
        };
        match registry.contribute(&name, id, value) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(option = %name, plugin = %id, %error, "contribute-option refused");
                false
            }
        }
    }

    /// `option-contributions`: what other plugins contributed to one of this
    /// plugin's own options. Own namespace only, as `accept-contributions`.
    fn option_contributions(
        &mut self,
        name: String,
    ) -> Vec<crate::config_host::bindings::lattice::plugin_host::config::OptionContribution> {
        let (Some(registry), Some(id)) = (self.config_registry.as_ref(), self.plugin_name.as_ref())
        else {
            return Vec::new();
        };
        registry
            .contributions(&format!("{id}.{name}"))
            .into_iter()
            .map(|c| {
                crate::config_host::bindings::lattice::plugin_host::config::OptionContribution {
                    plugin: c.contributor,
                    value: crate::boundary_config::value_to_wit(&c.value),
                }
            })
            .collect()
    }

    /// TC.3: `register-structured-option` — declare an option whose value has
    /// structure. The schema-taking peer of `register-option`, with the same
    /// namespacing and the same collision rule.
    ///
    /// `false` on: a malformed arena (a bad index or a cycle — see
    /// `boundary_config`), a `default` that does not fit the declared `schema`,
    /// or a name collision. In every case NOTHING is registered: an option that
    /// exists and cannot hold a legal value is worse than one that does not
    /// exist, because the plugin's own reads then fall back to a default it
    /// never chose.
    fn register_structured_option(
        &mut self,
        name: String,
        schema: crate::config_host::bindings::lattice::plugin_host::config::ConfigSchema,
        default: crate::config_host::bindings::lattice::plugin_host::config::ConfigValue,
        doc: String,
    ) -> bool {
        let Some(registry) = self.config_registry.as_ref() else {
            tracing::warn!(
                option = %name,
                "register-structured-option ignored: plugin has no config registry wired"
            );
            return false;
        };
        // Auto-namespaced exactly like `register-option`: the host owns the
        // namespace so plugins cannot collide, and a user sets it as
        // `:set org.capture-templates=…`.
        let full = match &self.plugin_name {
            Some(id) => format!("{id}.{name}"),
            None => name.clone(),
        };
        let schema = match crate::boundary_config::schema_from_wit(&schema) {
            Ok(s) => s,
            Err(error) => {
                tracing::warn!(option = %full, %error, "register-structured-option: bad schema");
                return false;
            }
        };
        let default = match crate::boundary_config::value_from_wit(&default) {
            Ok(v) => v,
            Err(error) => {
                tracing::warn!(option = %full, %error, "register-structured-option: bad default");
                return false;
            }
        };
        match crate::config_host::register_structured_option(registry, &full, schema, default, &doc)
        {
            Ok(()) => {
                self.config_contributions.push(full);
                true
            }
            Err(error) => {
                tracing::warn!(option = %full, %error, "register-structured-option rejected");
                false
            }
        }
    }

    /// TC.3: `get-option-value` — an option's current value as a tree.
    ///
    /// Works for scalar options too, a scalar being a degenerate schema, so a
    /// guest that wants typed reads everywhere uses this one call rather than
    /// choosing per option.
    fn get_option_value(
        &mut self,
        name: String,
    ) -> Option<crate::config_host::bindings::lattice::plugin_host::config::ConfigValue> {
        let registry = self.config_registry.as_ref()?;
        // Own namespace first, then the raw name — `get-option`'s resolution,
        // because a guest that switches to typed reads must not also have to
        // change every name it passes.
        if let Some(id) = &self.plugin_name
            && let Some(opt) = registry.lookup(&format!("{id}.{name}"))
        {
            return Some(crate::boundary_config::value_to_wit(&opt.get_value()));
        }
        registry
            .lookup(&name)
            .map(|opt| crate::boundary_config::value_to_wit(&opt.get_value()))
    }

    /// TC.3: `set-option-value` — set an option from a tree.
    ///
    /// Validated against the option's declared schema, so a bad field is
    /// refused with a PATH rather than by whatever message the plugin would
    /// have written. `false` on an unknown option / a value that does not fit /
    /// no registry — never a trap, `set-option`'s contract.
    fn set_option_value(
        &mut self,
        name: String,
        value: crate::config_host::bindings::lattice::plugin_host::config::ConfigValue,
    ) -> bool {
        let Some(registry) = self.config_registry.as_ref() else {
            tracing::warn!(
                option = %name,
                "set-option-value ignored: plugin has no config registry wired"
            );
            return false;
        };
        let target = self
            .plugin_name
            .as_ref()
            .map(|id| format!("{id}.{name}"))
            .filter(|full| registry.lookup(full).is_some())
            .unwrap_or(name);
        // PMF.5: an option a plugin's file access follows is the user's to set.
        if self
            .grant_guard
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .refuses(&target, self.plugin_name.as_deref())
        {
            tracing::warn!(
                option = %target,
                plugin = ?self.plugin_name,
                "set-option-value refused: `{target}` decides what a plugin may access or run, \
                 so only your configuration (`:set`, lattice.toml, init.rs) can change it"
            );
            return false;
        }
        let value = match crate::boundary_config::value_from_wit(&value) {
            Ok(v) => v,
            Err(error) => {
                tracing::warn!(option = %target, %error, "set-option-value: malformed value");
                return false;
            }
        };
        // `set-option`'s rule for a value with structure: what `init.rs` sets is
        // held, so a plugin that declares the option later — `init.rs` loads
        // before every user plugin — or again after a reload starts with it.
        // It is checked against the plugin's schema when the option registers.
        // Only `init.rs`: another plugin naming an option that does not exist
        // is still refused below.
        if self.is_config_authority() {
            registry.hold_tree(&target, value.clone(), lattice_config::HeldSource::Init);
            if registry.lookup(&target).is_none() {
                tracing::debug!(
                    option = %target,
                    "set-option-value held until the plugin that owns it registers it"
                );
                return true;
            }
        }
        let Some(opt) = registry.lookup(&target) else {
            tracing::warn!(option = %target, "set-option-value failed: unknown option");
            return false;
        };
        match opt.set_value(&value) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(option = %target, %error, "set-option-value rejected");
                false
            }
        }
    }

    /// `set-option` (CI.7): override an existing option's value via the SAME
    /// `parse_and_set_command` path `:set name=value` uses (coerce + validate +
    /// publish `OptionChanged`). `false` on an unknown option / invalid value /
    /// no registry — a logged no-op, never a trap.
    /// `set-option-in-buffer`: the `:setlocal` front-end for a guest.
    ///
    /// Publishes a host-internal request rather than writing, for
    /// `enable-mode`'s reason: the buffer-local override layer lives on the
    /// Editor (`buffer_local_overrides`), and the plugin host holds a
    /// `ConfigRegistry` handle — which is the GLOBAL layer and the wrong scope
    /// entirely. Writing there is what `set-option` already does.
    ///
    /// Returns `false` only for what can be judged HERE: no bus, or an option
    /// name the registry does not know. Validity of the value is the Editor's
    /// to judge when it parses, so a `true` means "the request was sent and
    /// names a real option", not "the value stuck".
    fn set_option_in_buffer(&mut self, buffer: u64, name: String, value: String) -> bool {
        // Namespace resolution matches `set-option`: the plugin's OWN option
        // wins on a short name, so a config can still reach a core option by
        // its full name.
        let target = match self.config_registry.as_ref() {
            Some(registry) => {
                let namespaced = self
                    .plugin_name
                    .as_ref()
                    .map(|id| format!("{id}.{name}"))
                    .filter(|full| registry.lookup(full).is_some());
                match namespaced {
                    Some(full) => full,
                    None if registry.lookup(&name).is_some() => name,
                    None => {
                        tracing::warn!(
                            option = %name,
                            "set-option-in-buffer ignored: no option by that name"
                        );
                        return false;
                    }
                }
            }
            None => {
                tracing::warn!(
                    option = %name,
                    "set-option-in-buffer ignored: plugin has no config registry wired"
                );
                return false;
            }
        };
        match &self.event_emit {
            Some(ctx) => {
                ctx.bus
                    .publish(lattice_protocol::Event::BufferOptionOverrideRequested {
                        buffer: lattice_protocol::ids::BufferId::new(buffer),
                        option: format!("{target}={value}"),
                    });
                true
            }
            None => {
                tracing::warn!(
                    option = %target,
                    "set-option-in-buffer dropped: no bus wired (plugin not spawned onto a bus)"
                );
                false
            }
        }
    }

    fn set_option(&mut self, name: String, value: String) -> bool {
        let Some(registry) = self.config_registry.as_ref() else {
            tracing::warn!(
                option = %name,
                "set-option ignored: plugin has no config registry wired"
            );
            return false;
        };
        // The plugin's OWN option if it exists in its namespace (`style` →
        // `auto-pair.style`), else the raw name — so a plugin sets its own option
        // with a short name AND can set a core option by its full name.
        let target = self
            .plugin_name
            .as_ref()
            .map(|id| format!("{id}.{name}"))
            .filter(|full| registry.lookup(full).is_some())
            .unwrap_or(name);
        // PMF.5: an option a plugin's file access follows is the user's to set.
        if self
            .grant_guard
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .refuses(&target, self.plugin_name.as_deref())
        {
            tracing::warn!(
                option = %target,
                plugin = ?self.plugin_name,
                "set-option refused: `{target}` decides what a plugin may access or run, \
                 so only your configuration (`lattice.toml`, `init.rs`, `:set`) can change it"
            );
            return false;
        }
        // PMF.15/16: what the user's `init.rs` sets is held by the registry, so
        // a plugin that registers the option later — `init.rs` loads before
        // every user plugin — or registers it again after a reload starts with
        // it (`ConfigRegistry::hold`). Not registered yet: that is the whole
        // answer. Only `init.rs`: another plugin naming an option that does not
        // exist is still refused below.
        if self.is_config_authority() {
            registry.hold(&target, &value, lattice_config::HeldSource::Init);
            if registry.lookup(&target).is_none() {
                tracing::debug!(
                    option = %target,
                    "set-option held until the plugin that owns it registers it"
                );
                return true;
            }
        }
        match registry.parse_and_set_command(&format!("{target}={value}")) {
            Ok(_) => true,
            Err(err) => {
                tracing::warn!(
                    option = %target,
                    %value,
                    %err,
                    "set-option failed (unknown option or invalid value)"
                );
                false
            }
        }
    }
}

/// Host impl of the `modes` guest→host mode-declaration seam (PH7.11a, §5). The
/// guest calls `register-mode` (from its `register-modes` export) to declare a
/// minor mode; each records the declaration into the Store's
/// [`mode_host::ModeContributions`] so the host can drain it after registration
/// and register each into a `&mut ModeRegistry` (`spawn_mode_plugin`).
/// Sync + infallible (it only pushes — recording cannot trap; the register
/// outcome surfaces at drain time), so bindgen omits the outer `wasmtime::Result`
/// (the `grammar` / `config` shape). The WIT declaration projects to the native
/// [`mode_host::PluginModeDecl`] here (kind / policy / capability flags → native).
impl crate::keymap_host::bindings::lattice::plugin_host::keymap::Host for PluginState {
    fn register_binding(
        &mut self,
        binding_mode: crate::keymap_host::bindings::lattice::plugin_host::keymap::BindingMode,
        chord: String,
        command: String,
    ) -> bool {
        // Clone the wired context out first so the immutable borrow ends before
        // the `keymap_contributions` push (the `config_host` register-option
        // borrow-split precedent).
        let Some(ctx) = self.keymap_ctx.as_ref() else {
            tracing::warn!(
                chord,
                command,
                "register-binding skipped: no keymap wired (degraded — host not spawned onto a keymap)"
            );
            return false;
        };
        let keymap = ctx.keymap.clone();
        let commands = std::sync::Arc::clone(&ctx.commands);
        let plugin_id = ctx.plugin_id.0;
        let mode = crate::keymap_host::project_binding_mode(binding_mode);

        let bound = crate::keymap_host::bind_user_keybinding(
            &keymap, &commands, plugin_id, mode, &chord, &command,
        );
        if bound {
            self.keymap_contributions
                .push(crate::keymap_host::KeymapBindingToken { mode, chord });
        }
        bound
    }
}

impl crate::mode_host::bindings::lattice::plugin_host::modes::Host for PluginState {
    fn register_mode(
        &mut self,
        decl: crate::mode_host::bindings::lattice::plugin_host::modes::ModeDeclaration,
    ) {
        use crate::mode_host::bindings::lattice::plugin_host::modes::{
            ActivationPolicy as WitPolicy, BindingMode as WitBindingMode, FormKind as WitFormKind,
            ModeCapabilities as WitCaps, ModeKind as WitKind,
            OverridePriority as WitOverridePriority,
        };
        use crate::mode_host::{
            PluginKeymapBinding, PluginModeDecl, PluginModeKind, PluginModeOverride,
        };
        use lattice_keymap::BindingMode;
        use lattice_mode::{ActivationPolicy, CapabilitySet, ModeId, OverridePriority};

        let kind = match decl.kind {
            WitKind::Major => PluginModeKind::Major,
            WitKind::Minor => PluginModeKind::Minor,
        };
        let policy = match decl.activation_policy {
            WitPolicy::Manual => ActivationPolicy::Manual,
            WitPolicy::Global => ActivationPolicy::Global,
            WitPolicy::Universal => ActivationPolicy::Universal,
            WitPolicy::Majors(ids) => {
                ActivationPolicy::Majors(ids.iter().map(|m| ModeId::new(m)).collect())
            }
        };
        // WIT `flags` project to the native bitflags one bit at a time (the
        // generated flags type is distinct from `CapabilitySet`).
        let mut caps = CapabilitySet::empty();
        caps.set(
            CapabilitySet::BUFFER_URI,
            decl.capabilities.contains(WitCaps::BUFFER_URI),
        );
        caps.set(CapabilitySet::LSP, decl.capabilities.contains(WitCaps::LSP));
        caps.set(
            CapabilitySet::TREE_SITTER,
            decl.capabilities.contains(WitCaps::TREE_SITTER),
        );
        caps.set(
            CapabilitySet::FOLDS,
            decl.capabilities.contains(WitCaps::FOLDS),
        );
        caps.set(
            CapabilitySet::WRITABLE,
            decl.capabilities.contains(WitCaps::WRITABLE),
        );
        caps.set(
            CapabilitySet::DIAGNOSTICS,
            decl.capabilities.contains(WitCaps::DIAGNOSTICS),
        );

        // Project the keymap bindings (PH7.11b): WIT `binding-mode` → native
        // `BindingMode`; chord + command names cross as strings (resolved against
        // the `CommandRegistry` at bind time in `spawn_mode_plugin`).
        let keymap = decl
            .keymap
            .into_iter()
            .map(|b| PluginKeymapBinding {
                mode: match b.binding_mode {
                    WitBindingMode::Normal => BindingMode::Normal,
                    WitBindingMode::Insert => BindingMode::Insert,
                    WitBindingMode::Visual => BindingMode::Visual,
                    WitBindingMode::Select => BindingMode::Select,
                    WitBindingMode::Replace => BindingMode::Replace,
                    WitBindingMode::Command => BindingMode::Command,
                    WitBindingMode::Search => BindingMode::Search,
                },
                chord: b.chord,
                command: b.command,
            })
            .collect();

        // MO.1: option overrides. Name and value cross as strings and are
        // resolved against the `ConfigRegistry` at drain — the same shape the
        // keymap's command names take, and for the same reason: the registry
        // they must agree with is native, and a declaration is only data.
        let options = decl
            .options
            .into_iter()
            .map(|o| PluginModeOverride {
                name: o.name,
                value: o.value,
                priority: match o.priority {
                    WitOverridePriority::Low => OverridePriority::Low,
                    WitOverridePriority::Normal => OverridePriority::Normal,
                    WitOverridePriority::High => OverridePriority::High,
                },
            })
            .collect();

        self.mode_contributions.record(PluginModeDecl {
            id: decl.id,
            kind,
            policy,
            caps,
            keymap,
            // OM.2: crosses as a plain string; `register_plugin_mode` decides
            // whether it means anything (majors only) and the registry
            // indexes it.
            target_language: decl.target_language,
            options,
            // Names cross as strings and are checked against the
            // `CommandRegistry` at drain, as the keymap's are.
            form: decl.form.map(|f| lattice_mode::FormSpec {
                kind: match f.kind {
                    WitFormKind::Compose => lattice_mode::FormKind::Compose,
                    WitFormKind::View => lattice_mode::FormKind::View,
                },
                submit: f.submit.into(),
                discard: f.discard.map(Into::into),
            }),
            refresh_action: decl.refresh_action,
            fold_toggle_action: decl.fold_toggle_action,
            // Ids cross as strings and are checked against the registry and
            // the plugin's own minors at drain.
            implies: decl.implies,
        });
    }

    /// `enable-mode` (CI.4): request the Editor enable a minor mode globally. The
    /// guest can't reach the activator, so this publishes
    /// `Event::ModeEnablementRequested` onto the bus; the Editor flips the
    /// registry + re-activates open buffers. Degrades to a `warn` when no bus is
    /// wired (the "not boot-wired yet" case, like `emit-event`), never a trap.
    fn enable_mode(&mut self, id: String) {
        self.request_mode_enablement(id, true);
    }

    /// `disable-mode` (CI.4): the inverse of [`enable_mode`](Self::enable_mode).
    fn disable_mode(&mut self, id: String) {
        self.request_mode_enablement(id, false);
    }
}

impl PluginState {
    /// Shared body of `enable-mode` / `disable-mode` (CI.4): publish the
    /// host-internal enablement request onto the plugin's bus (the same
    /// `event_emit` handle `emit-event` uses).
    ///
    /// Only the user's `init.rs` may ask (review, 2026-11-23). This is the
    /// user-enablement path, and from any other plugin it was a way to turn
    /// a mode on that the user had switched off (`org.babel.enabled =
    /// false`, which the grant guard keeps a plugin from setting), or to
    /// turn another plugin's mode off.
    fn request_mode_enablement(&mut self, mode: String, enabled: bool) {
        if !self.is_config_authority() {
            // `info!`: one-shot and user-actionable, as a refused option is.
            tracing::info!(
                plugin = ?self.plugin_name,
                %mode,
                enabled,
                "enable-mode/disable-mode refused: only init.rs may turn modes on or off"
            );
            return;
        }
        match &self.event_emit {
            Some(ctx) => ctx
                .bus
                .publish(lattice_protocol::Event::ModeEnablementRequested { mode, enabled }),
            None => tracing::warn!(
                %mode,
                enabled,
                "enable-mode/disable-mode dropped: no bus wired (plugin not spawned onto a bus)"
            ),
        }
    }
}

/// A host-issued plugin identity. Monotonic, allocated by the [`PluginHost`] at
/// instantiation — never supplied by the guest. It is the `u32` inside
/// [`SourceLayer::Plugin`], so every contribution a plugin registers (PH7.3+)
/// traces back to a provenance the guest cannot forge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PluginId(pub u32);

/// The default on-disk module-cache directory,
/// `<config-home>/lattice/cache/plugin-modules/` — wasmtime's AOT-compiled
/// components, keyed by wasmtime on the component bytes and its own version.
/// Under the config home like every other lattice path, in the `cache`
/// subdirectory that says it is safe to delete. Falls back to the temp dir
/// when no config home resolves.
///
/// Was `dirs::cache_dir()/lattice/plugin-cache/`; [`migrate_cache_dirs`]
/// carries an existing one over so the first launch after an upgrade does not
/// recompile every plugin.
fn default_cache_dir() -> PathBuf {
    lattice_config::cache_home()
        .unwrap_or_else(std::env::temp_dir)
        .join("plugin-modules")
}

/// The pre-0.9.2 cache directory, read once by [`migrate_cache_dirs`].
fn legacy_cache_dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|d| d.join("lattice").join("plugin-cache"))
}

/// Carry the module cache under the config home, once. Returns whether
/// anything moved. A cache that cannot be moved is simply rebuilt.
pub fn migrate_cache_dirs() -> bool {
    let Some(legacy) = legacy_cache_dir() else {
        return false;
    };
    lattice_config::migrate_path(&legacy, &default_cache_dir())
}

/// The default per-plugin data-dir base, `<config-home>/lattice/plugins/` —
/// `~/.config/lattice/plugins/` on Linux AND macOS (honouring
/// `$XDG_CONFIG_HOME`), `%APPDATA%\lattice\plugins` on Windows. Each plugin's
/// private dir is `<base>/<plugin-name>/data/` (fragment §6), beside the
/// plugin itself: that is the tree `require`d plugins are built into, so one
/// directory is a plugin's whole home. Falls back to the temp dir if no config
/// home resolves.
///
/// **It used to be `dirs::data_dir()/lattice/plugins/`, and that lost data.**
/// On Linux `dirs::data_dir()` is `~/.local/share`, which is also where
/// `install.sh` puts the bundled plugins under its default `--prefix ~/.local`
/// — and the installer upgrades by replacing that directory and `rm -rf`-ing
/// the old one. Every reinstall therefore deleted every plugin's store.
/// Reproduced against the published v0.9.0 archive, 2026-09-22.
/// [`migrate_plugin_data`] carries surviving directories to the new base.
fn default_data_dir_base() -> PathBuf {
    data_dir_base_from(lattice_config::config_home().as_deref())
}

/// The pure resolver behind [`default_data_dir_base`], split out so the
/// layout is testable without touching the process environment.
pub fn data_dir_base_from(config_home: Option<&Path>) -> PathBuf {
    config_home
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir)
        .join("lattice")
        .join("plugins")
}

/// The pre-2026-09-22 data-dir base, `dirs::data_dir()/lattice/plugins/`.
/// Read once at boot by [`migrate_plugin_data`]; nothing else should use it.
pub fn legacy_data_dir_base() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("lattice")
        .join("plugins")
}

/// Move each `<old>/<name>/data` directory to `<new>/<name>/data`, returning
/// how many moved. Idempotent, and safe to call when `old` does not exist.
///
/// **Only the `data` subdirectory moves.** On Linux the old base doubles as
/// the install tree, so its `<name>/` directories also hold the bundled
/// plugins' components and manifests; moving a whole `<name>` directory would
/// uninstall the plugin. A `data` directory already present at the
/// destination is left alone and the old one stays put — whatever a newer
/// lattice wrote wins over the copy this is carrying.
///
/// Failures are logged and skipped: a plugin whose data cannot be moved (a
/// cross-device rename, a permission error) still starts, with its old state
/// where it was, rather than taking the editor down at boot.
pub fn migrate_plugin_data(old: &Path, new: &Path) -> usize {
    if old == new {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(old) else {
        return 0;
    };
    let mut moved = 0;
    for entry in entries.flatten() {
        let from = entry.path().join("data");
        if !from.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let to = new.join(&name).join("data");
        if to.exists() {
            tracing::debug!(plugin = %name, "plugin data already migrated; leaving the old copy");
            continue;
        }
        if let Some(parent) = to.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            tracing::warn!(plugin = %name, error = %e, "could not create the plugin data directory");
            continue;
        }
        match std::fs::rename(&from, &to) {
            Ok(()) => {
                tracing::info!(plugin = %name, to = %to.display(), "moved plugin data beside the plugin");
                moved += 1;
            }
            Err(e) => {
                tracing::warn!(plugin = %name, error = %e, "could not move plugin data; leaving it in place");
            }
        }
    }
    moved
}

/// The wasmtime engine, the (import-free) component linker, the on-disk module
/// cache, and the epoch ticker. One host per editor process; construct it once
/// (the engine owns Cranelift).
pub struct PluginHost {
    engine: Engine,
    linker: Linker<PluginState>,
    // A second linker for the SYNCHRONOUS grammar seam (PH7.7c). The shared
    // `linker` wires WASI *async* (picker/completion suspend at host calls); the
    // grammar trampoline calls the guest *synchronously* on the dispatch thread,
    // so its guest must never reach an async host import. This linker wires WASI
    // *sync* (`add_to_linker_sync`) + the sync `grammar` register import, so a
    // grammar guest's sync `instantiate` + `apply` calls have no async import to
    // invoke — the sync path is correct by construction, not by luck. Same
    // engine (shared AOT cache), just a different import table.
    grammar_linker: Linker<PluginState>,
    // A clone of the cache handed to the engine config; kept so callers can
    // read hit/miss stats. `Cache` is a cheap Arc-backed handle.
    cache: Cache,
    // Base dir under which each plugin's private data dir is created:
    // `<data_dir_base>/<plugin-id>/data/` (PH7.2, fragment §6).
    data_dir_base: PathBuf,
    // OR.1: one durable byte store per MANIFEST ID, handed to every
    // `PluginState` built for that id.
    //
    // Keyed by id rather than by instance, and that is the slice's whole point
    // rather than a caching detail. The picker seam, the grammar seam and the
    // event seam are separate `wasmtime::Store`s with separate memory; a store
    // per instance would mean N copies drifting, with find-node offering a node
    // `<CR>` cannot open and nothing reporting an error. Sharing the handle
    // makes a write on one seam visible to a read on another immediately —
    // before any flush, and without a reload.
    stores: Mutex<std::collections::HashMap<String, plugin_store::PluginStoreHandle>>,
    // Monotonic source of host-issued `PluginId`s. `&self` methods allocate,
    // so this is atomic.
    next_id: AtomicU32,
    // LH.0.7: one job-owner number per plugin NAME. See `job_owner`.
    job_owners: Mutex<std::collections::HashMap<String, u32>>,
    // PO.5: the boundary tracer, so each instantiate/spawn path can stamp a
    // plugin's `PluginState.log_ctx` (the guest `logging` seam routes into it).
    // Set once by the loader (`set_tracer`) after it builds the tracer — the host
    // is constructed first (`install.rs`), so `OnceLock` gives set-once storage
    // through the shared `Arc<PluginHost>` without a constructor reorder. `None`
    // (unset) → a guest `log` degrades to a debug-drop, like `event_emit`.
    tracer: std::sync::OnceLock<crate::trace::PluginTracerHandle>,
    // PR.6: what the guest `project` seam answers from. Set once by boot
    // (`set_project_context`) after the resolver is registered; the host is
    // constructed first, so `OnceLock` gives set-once storage through the
    // shared `Arc<PluginHost>` without a constructor reorder — the `tracer`
    // precedent above. Unset → `root-for-*` returns `none`, which a real
    // editor never does and a stripped harness always does.
    project: std::sync::OnceLock<ProjectCtx>,
    // CG.4: the foreground-cancel registry `<C-g>` fires. Set once by
    // boot, like `tracer` / `project`; unset → guest calls run to their
    // budget and cannot be interrupted early, which is the pre-CG.4
    // behaviour.
    cancel: std::sync::OnceLock<lattice_mode::ForegroundCancelHandle>,
    // OC.2: the timer the wake seam sleeps on. Injected rather than owned
    // because this crate deliberately has no runtime — `tokio` is a
    // dev-dependency and `futures` was chosen over `tokio::sync` to keep it
    // that way. Set once by boot, like `tracer` / `project` / `cancel`; unset
    // → `wake-every` answers `0`, which is what every harness that never wires
    // one gets.
    sleeper: std::sync::OnceLock<wake::SleeperHandle>,
    // OA.14d: the option registry EVERY store reads through, stamped in
    // `new_store` like `project` rather than per spawn path.
    //
    // It used to be wired only by the seams that were noticed to need it, and
    // the seams that were not noticed simply answered `none` — `get-option`
    // inside `register-theme-elements` returned nothing at all, so org's
    // per-keyword colours were derived from the compiled default no matter what
    // anyone configured. That is the reported `todo-keyword-styles` bug, and it
    // is a wiring gap rather than an ordering one, so no event could have fixed
    // it. Reading configuration needs no plugin id and has nothing to wait for,
    // so like `project` there is no path that can forget it.
    config: std::sync::OnceLock<Arc<lattice_config::ConfigRegistry>>,
    /// RF.2e: see [`config_host::BufferOptionsView`]. Host-level like
    /// `config`, so every store can answer `get-option-in-buffer`.
    buffer_options: std::sync::OnceLock<Arc<config_host::BufferOptionsView>>,
    /// PMF.5: see [`GrantGuard`].
    grant_guard: GrantGuardHandle,
    // OA.23: answers "which file did this composed line come from". Abstract
    // for `project`'s reason — the plugin host cannot depend on
    // `lattice-multibuffer`, which sits above it. Unset answers `none`, which
    // is the honest degradation: a guest asking about an excerpt in a host
    // with no multibuffers is asking about something that is not there.
    excerpt_source: std::sync::OnceLock<lattice_core::ExcerptSourceResolverHandle>,
    /// OA.27: what a provider view is showing, for the `view-args` seam.
    view_args: std::sync::OnceLock<lattice_core::ViewArgsResolverHandle>,
    /// OA.30: the decoration-refresh counter, for `refresh-decorations`.
    decoration_epoch: std::sync::OnceLock<lattice_mode::DecorationEpochHandle>,
    /// OB.3: see [`PluginHost::set_effect_sink`].
    effect_sink: std::sync::OnceLock<PluginEffectSinkHandle>,
    /// Each plugin's posting generation, by name; see
    /// [`PluginHost::withdraw_placement_rules`].
    post_generations: PostGenerationsHandle,
    /// OB.3a: see [`PluginHost::set_command_registry`].
    commands: std::sync::OnceLock<lattice_grammar::CommandRegistryHandle>,
    /// CD.6b: the buffer store, for `clamp-position`.
    buffers: std::sync::OnceLock<lattice_mode::BufferStoreHandle>,
    /// OB.3c: see [`PluginHost::set_active_modes_query`].
    active_modes: std::sync::OnceLock<lattice_mode::ActiveModesQueryHandle>,
    /// See [`PluginHost::set_layout_query`].
    layout: std::sync::OnceLock<lattice_mode::LayoutQueryHandle>,
    /// OB.3c: mode id → the plugin that registered it, recorded by
    /// `spawn_mode_plugin` for each mode the registry accepted.
    mode_owners: ModeOwnersHandle,
    // LH.0.4: the editor's language-server registrar, when it has one. Set-once
    // through the shared `Arc`, like its neighbours.
    language_servers: std::sync::OnceLock<lattice_mode::LanguageServerRegistrarHandle>,
    // LH.0.5: the plugin-output store the `output-*` calls write into.
    output: std::sync::OnceLock<crate::output::PluginOutputHandle>,
    // OC.3 / ML.6: what the `ui` seam acts on — the modeline element registry
    // and the bus content updates publish onto. Both halves are required (a
    // registry with no bus registers descriptors nothing ever repaints), so
    // they are set together like `project`'s resolver + buffer store. Unset →
    // `register-segment` returns false and `emit-segment` warns and drops.
    ui: std::sync::OnceLock<ui_host::UiCtx>,
    // Dropped last; keeps the ticker alive for the host's lifetime and stops
    // it on drop.
    _epoch_ticker: EpochTicker,
}

impl PluginHost {
    /// Build a host with the default module-cache directory
    /// ([`default_cache_dir`]) and per-plugin data-dir base
    /// ([`default_data_dir_base`]). This is the production constructor.
    pub fn new() -> Result<Self, PluginHostError> {
        let base = default_data_dir_base();
        // Once, at boot: the module cache moved under the config home too, and
        // carrying it saves recompiling every plugin on the first launch.
        migrate_cache_dirs();
        // Once, at boot: carry plugin state written under the old base
        // (`dirs::data_dir()/lattice/plugins`) beside the plugins. A no-op
        // after the first run, and on a machine that never used it.
        migrate_plugin_data(&legacy_data_dir_base(), &base);
        Self::with_dirs(default_cache_dir(), base)
    }

    /// Build a host caching compiled components under `cache_dir`, with the
    /// default per-plugin data-dir base. Kept as the narrow constructor the
    /// cache tests already use.
    pub fn with_cache_dir(cache_dir: impl Into<PathBuf>) -> Result<Self, PluginHostError> {
        Self::with_dirs(cache_dir, default_data_dir_base())
    }

    /// Build a host with an explicit module-cache directory *and* per-plugin
    /// data-dir base. Capability tests point both at per-test tempdirs so the
    /// data-dir mounts and provenance are hermetic.
    ///
    /// The AOT (Cranelift) compile of a component is cached on disk by
    /// wasmtime, keyed on the component bytes, the compiler configuration, the
    /// target, and the wasmtime version — so a **second launch reuses the
    /// cached module** instead of recompiling (design.md §15 Q17). wasmtime
    /// owns the keying and invalidation; the host owns only the location.
    ///
    /// The linker is populated with the WASI (preview2) host functions once
    /// here; each plugin's *view* onto them is scoped per-`Store` from its
    /// grant (PH7.2). Components that import no WASI (the hand-written
    /// lifecycle fixtures) instantiate fine against the populated linker.
    pub fn with_dirs(
        cache_dir: impl Into<PathBuf>,
        data_dir_base: impl Into<PathBuf>,
    ) -> Result<Self, PluginHostError> {
        let cache_dir = cache_dir.into();
        std::fs::create_dir_all(&cache_dir).map_err(|e| PluginHostError::Cache(e.into()))?;
        let mut cache_config = CacheConfig::new();
        cache_config.with_directory(cache_dir);
        let cache = Cache::new(cache_config).map_err(|e| PluginHostError::Cache(e.into()))?;

        let mut config = Config::new();
        // Async is always available on the engine in wasmtime 46; the generated
        // exports are async (see the `bindgen!` above). Fuel + epoch give the
        // two hard per-call budgets.
        config.consume_fuel(true);
        config.epoch_interruption(true);
        // Transparent AOT artifact cache: `Component::new` (in `compile`) skips
        // recompilation on a cache hit.
        config.cache(Some(cache.clone()));

        let engine = Engine::new(&config).map_err(|e| PluginHostError::Engine(e.into()))?;
        let mut linker = Linker::new(&engine);
        // Wire the WASI host functions to `PluginState`'s `WasiView`. Async to
        // match the canonical ABI — a WASI host call suspends the guest stack,
        // never pins the caller's thread.
        wasmtime_wasi::p2::add_to_linker_async(&mut linker)
            .map_err(|e| PluginHostError::Linker(e.into()))?;
        // The `host-services` guest→host seam (PH7.4b). Sync host funcs are fine
        // in the async linker; `walk` is bounded, so it does not need to suspend.
        crate::lattice::plugin_host::host_services::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // OR.5b: the `picker-registry` seam a picker plugin declares its sources
        // through. A sync host func that only records into `PluginState`; inert
        // for every world that does not import it.
        crate::picker_host::bindings::lattice::plugin_host::picker_registry::add_to_linker::<
            _,
            HasSelf<_>,
        >(&mut linker, |state: &mut PluginState| state)
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // MV.1: the `multibuffer-view-registry` seam a view plugin declares
        // its views through. Same shape and same inertness.
        crate::multibuffer_view_host::bindings::lattice::plugin_host::multibuffer_view_registry::add_to_linker::<
            _,
            HasSelf<_>,
        >(&mut linker, |state: &mut PluginState| state)
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // PM.7: the `plugin-manager` (`require`) seam. A sync host func — it
        // only records into `PluginState` — and inert for every world that
        // does not import `plugin-manager`, which is all of them but the
        // config/init world.
        crate::plugin_manager_host::bindings::lattice::plugin_host::plugin_manager::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // The `events` guest→host subscription seam (PH7.8b). Wired into the
        // ASYNC linker — the events-plugin world's `on-event` delivery is async
        // (off the keystroke path), unlike the sync grammar seam. `subscribe` is
        // a sync host func (it only records into `PluginState`) and is inert for
        // worlds that don't import `events` (picker/completion/the scaffold).
        crate::events_host::bindings::lattice::plugin_host::events::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // The `config` guest→host option seam (PH7.10). Sync host funcs
        // (`register-option` / `get-option` only touch the `ConfigRegistry`),
        // inert for worlds that don't import `config`.
        crate::config_host::bindings::lattice::plugin_host::config::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // TC.4: the `theme` guest->host element-declaration seam. Sync host
        // func (`register-element` only touches the theme registry), inert for
        // worlds that don't import `theme`.
        crate::theme_host::bindings::lattice::plugin_host::theme::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // SG.3a: the `signs` guest→host sign-declaration seam. Sync host func
        // (`define-sign` only writes the sign registry), inert for worlds that
        // don't import `signs` — but wired UNCONDITIONALLY, because an
        // unwired import fails instantiation of the WHOLE component, not just
        // the call.
        crate::sign_host::bindings::lattice::plugin_host::signs::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // CR.3: the `help` guest→host topic-registration seam. Sync host func
        // (`register-topic` only records into `PluginState`), inert for worlds
        // that don't import `help`.
        crate::help_host::bindings::lattice::plugin_host::help::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // LG.3c: the `language` seam. Sync host func (`register-language`
        // only records into `PluginState`), inert for worlds that don't
        // import `language`.
        crate::language_host::bindings::lattice::plugin_host::language::add_to_linker::<
            _,
            HasSelf<_>,
        >(&mut linker, |state: &mut PluginState| state)
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // CR.4: the `dashboard` declaration seam. `register-section` only
        // records into `PluginState`, so it is sync and safe on either
        // linker; inert for worlds that don't import `dashboard`.
        crate::dashboard_host::bindings::lattice::plugin_host::dashboard::add_to_linker::<
            _,
            HasSelf<_>,
        >(&mut linker, |state: &mut PluginState| state)
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // The `modes` guest→host mode-declaration seam (PH7.11a). Sync host func
        // (`register-mode` only records into `PluginState`), inert for worlds that
        // don't import `modes`.
        crate::mode_host::bindings::lattice::plugin_host::modes::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // The `keymap` guest→host binding-registration seam (PL8.D.1). Sync host
        // func (`register-binding` resolves + binds into `KeymapLayer::User`,
        // recording a teardown token — no await), inert for worlds that don't
        // import `keymap`. Async linker: registration is off the keystroke path
        // (binding *resolution* stays native).
        crate::keymap_host::bindings::lattice::plugin_host::keymap::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // The `logging` guest→host seam (PO.5, Layer 2). Sync host func (`log`
        // only pushes into the `PluginTracer` ring), wired into the ASYNC linker —
        // logging is off the keystroke path (NOT in the sync grammar linker, so a
        // grammar guest can never reach it). Inert for worlds that don't import
        // `logging`. Shared across the async-seam worlds via the bindgen
        // `with`-reuse of this one generated module.
        crate::lattice::plugin_host::logging::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // PR.6: the `project` guest→host seam. Sync host funcs (a cached
        // directory walk), wired here beside `logging` and inert for worlds
        // that don't import it. Shared across the async-seam worlds via the
        // bindgen `with`-reuse of this one generated module.
        crate::lattice::plugin_host::project::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // The `layout` seam: a sync read of the published snapshot, inert for
        // worlds that don't import it.
        crate::lattice::plugin_host::layout::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // OC.3 / ML.6: the `ui` modeline-contribution seam. Sync host funcs (a
        // registry write and a bus publish), wired here beside `logging` /
        // `project` and inert for worlds that don't import it.
        crate::lattice::plugin_host::ui::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // Multi-seam support (AP.1 spike): a single plugin `.wasm` may `provide`
        // grammar AND async seams (auto-pair: grammar + modes + config). Its
        // import set is fixed, so the async linker (used for the mode/config
        // drains) must ALSO satisfy the grammar + buffer imports. Both are sync
        // host funcs (register-* only record; `document` reads are table lookups),
        // so they are inert here for the async-only worlds and correct for a
        // combined component. Symmetric to grammar-linker below.
        crate::grammar_host::bindings::lattice::plugin_host::grammar::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        crate::grammar_host::bindings::lattice::plugin_host::buffer::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // TS.1: the `tree-sitter` `tree-snapshot` / `node` resources, on the
        // async linker too (superset symmetry with `buffer`) — a combined plugin
        // instantiated here for its async drains still imports `tree-sitter` via
        // `apply-action`. The reads are sync host-table lookups; inert for worlds
        // that don't import it.
        crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::add_to_linker::<
            _,
            HasSelf<_>,
        >(&mut linker, |state: &mut PluginState| state)
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // The grammar seam's SYNC linker (PH7.7b/c). The `grammar` register API
        // (`register-*`) is guest→host sync host funcs (they only record into
        // `PluginState`). It is wired into a SECOND linker whose WASI is `sync`
        // — so a grammar guest instantiated here has no async host import, and
        // the trampoline's synchronous `apply` calls on the dispatch thread are
        // correct by construction (the PH7.7 fork). Same `engine`, so the AOT
        // cache is shared; only the import table differs from the async `linker`.
        let mut grammar_linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut grammar_linker)
            .map_err(|e| PluginHostError::Linker(e.into()))?;
        crate::grammar_host::bindings::lattice::plugin_host::grammar::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // AP.0.1: the `buffer` `document` resource, so a grammar action's
        // `borrow<document>` param resolves. On the SYNC grammar linker only —
        // the reads are synchronous host-table lookups (no I/O), correct for the
        // dispatch-thread trampoline.
        crate::grammar_host::bindings::lattice::plugin_host::buffer::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // TS.1: the `tree-sitter` resources on the SYNC grammar linker, so a
        // grammar action's `option<borrow<tree-snapshot>>` param resolves. Reads
        // are synchronous host-table lookups + parse-free tree walks (no I/O, no
        // parse — the tree is already there), correct for the dispatch-thread
        // trampoline.
        crate::grammar_host::bindings::lattice::plugin_host::tree_sitter::add_to_linker::<
            _,
            HasSelf<_>,
        >(&mut grammar_linker, |state: &mut PluginState| state)
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // OR.5b: `picker-registry` on the SYNC grammar linker too. Org provides
        // both `grammar` and `picker-source`, and a component's import set must
        // resolve on EVERY linker it is instantiated against — an import absent
        // here fails the WHOLE component, not one seam. That is the OC.2 scar,
        // and this is the fifth seam to be wired on both for it.
        crate::picker_host::bindings::lattice::plugin_host::picker_registry::add_to_linker::<
            _,
            HasSelf<_>,
        >(&mut grammar_linker, |state: &mut PluginState| state)
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // MV.1: `multibuffer-view-registry` on the SYNC grammar linker too, for
        // the reason directly above and with the same consequence for getting
        // it wrong. Org will provide `grammar` AND `multibuffer-view-source`,
        // and a component's import set must resolve on EVERY linker it is
        // instantiated against — an import absent here fails the WHOLE
        // component, silently, not just the one seam. That is the OC.2 scar:
        // one `logging::log` call once took org down entirely.
        crate::multibuffer_view_host::bindings::lattice::plugin_host::multibuffer_view_registry::add_to_linker::<
            _,
            HasSelf<_>,
        >(&mut grammar_linker, |state: &mut PluginState| state)
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // Multi-seam support (AP.1 spike): a combined plugin instantiated here for
        // its GRAMMAR drain still imports its `modes` / `config` seams, so the sync
        // grammar linker must satisfy them too. `register-mode` /
        // `register-option` are sync host funcs that only record into
        // `PluginState` and run during the registration exports, on the async
        // drains. The reads (`get-option`, RF.2e's `get-option-in-buffer`) DO
        // run inside grammar callbacks — `:refactor-split` reads the buffer's
        // indent — and each is a registry lookup plus at most one snapshot
        // `Arc` clone: no I/O, nothing proportional to the buffer. All are
        // inert for grammar-only guests. `logging` is
        // deliberately NOT added — the combined `auto-pair` world omits it, so the
        // "no logging reachable from the grammar hot path" invariant holds.
        crate::config_host::bindings::lattice::plugin_host::config::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // TC.6: a multi-seam component that provides BOTH `grammar` and `theme`
        // (treesitter-context) is instantiated against this sync linker for its
        // grammar seam, and instantiation must satisfy EVERY import the world
        // declares — not only the ones that seam uses. Registering an element
        // touches the theme registry and nothing else, so it is safe on the
        // sync path; leaving it out simply made the whole component fail to
        // load, which is how this was found.
        crate::theme_host::bindings::lattice::plugin_host::theme::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // SG.3a, for the TC.6 reason above, and found the same way: org
        // provides BOTH `grammar` and `signs` (OA.30's agenda marks declare
        // the `>` they paint), so its component is instantiated against this
        // sync linker for its grammar seam — and instantiation must satisfy
        // EVERY import the world declares, not only the ones that seam uses.
        // `define-sign` writes the sign registry and nothing else, so it is
        // safe here; leaving it out made the WHOLE org plugin fail to load
        // with "instance export `define-sign` has the wrong type", which
        // reads like a WIT mismatch rather than a missing linker entry.
        crate::sign_host::bindings::lattice::plugin_host::signs::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // CR.3, for the TC.6 reason above: a multi-seam component providing
        // BOTH `grammar` and `help` is instantiated against this sync linker
        // for its grammar seam, and instantiation must satisfy EVERY import
        // the world declares, not only the ones that seam uses. Recording a
        // topic touches `PluginState` and nothing else, so it is safe here;
        // leaving it out would make the whole component fail to load.
        crate::help_host::bindings::lattice::plugin_host::help::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // LG.3c, for the same TC.6 reason: a multi-seam component providing
        // BOTH `grammar` and `language` instantiates against this sync linker
        // for its grammar seam, and instantiation must satisfy EVERY import
        // the world declares. Recording a language touches `PluginState` and
        // nothing else, so it is safe here.
        crate::language_host::bindings::lattice::plugin_host::language::add_to_linker::<
            _,
            HasSelf<_>,
        >(&mut grammar_linker, |state: &mut PluginState| state)
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // CR.4: and on the sync linker, which is the one `dashboard-plugin`
        // actually instantiates against — `render-section` runs inside the
        // compositor and must not suspend.
        crate::dashboard_host::bindings::lattice::plugin_host::dashboard::add_to_linker::<
            _,
            HasSelf<_>,
        >(&mut grammar_linker, |state: &mut PluginState| state)
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        crate::mode_host::bindings::lattice::plugin_host::modes::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // PC.4, for the same TC.6 reason: the `project` plugin provides BOTH
        // `grammar` (its `:project-*` ex-commands) and imports `project` (it
        // READS roots and never supplies one), so its component is instantiated
        // against this sync linker for the grammar seam and instantiation must
        // satisfy EVERY import the world declares — not only the ones that seam
        // uses. Without this the WHOLE component fails to load with
        // "`root-for-buffer` has the wrong type / function implementation is
        // missing", which is how it was found.
        //
        // Safe here, and `project.wit` already promises it: "Sync, and available
        // in every world. It may walk the filesystem on a cache miss, but it
        // runs on the plugin's own store and task — never the UI or actor
        // thread." The host impl is a sync `fn` over a cached resolver, so there
        // is nothing to suspend on.
        crate::lattice::plugin_host::project::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // `layout`, for the same reason: a grammar plugin that also contributes
        // through another world may read the panes.
        crate::lattice::plugin_host::layout::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // OM.11, for the same TC.6 reason: org provides BOTH `grammar` and
        // `picker-source` (refile's target list), and a picker source needs
        // `walk`. Instantiation must satisfy every import the world declares,
        // so without this the whole component fails to load on the grammar
        // seam — which is how this was found, and what the `multiseam` fixture
        // now pins (it imports `host-services` for exactly this reason).
        //
        // `walk` and `read-file` are sync, bounded host funcs. What this does
        // NOT wire is `logging`, still deliberately absent, so "no logging
        // reachable from the grammar hot path" stays structural.
        //
        // **This comment used to claim the guest could already read files here
        // through WASI, and that was wrong.** `add_to_linker_sync` does give the
        // guest a filesystem view, but `wasmtime-wasi`'s sync filesystem shim
        // blocks on a runtime internally, and this thread is already inside one
        // — so a grammar action calling `std::fs::read_to_string` panics with
        // "Cannot start a runtime from within a runtime" rather than reading
        // anything. Found by org's capture trying exactly that (OC.5a).
        //
        // That is why `read-file` exists on `host-services`: a host-side read,
        // capability-gated like `walk`, is the only read reachable from this
        // seam. Async seams (picker / completion, on the async `linker` above)
        // are unaffected and use WASI directly — org's picker source does.
        crate::lattice::plugin_host::host_services::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // OC.3 / ML.6, for the same TC.6 reason, and the plan for that slice
        // predicted otherwise — it said `ui` would be "wired on the async linker
        // only, so the modeline is structurally unreachable from the keystroke
        // path". That mechanism does not survive the Component Model. A
        // component's import set is fixed for the whole artefact, and org — the
        // plugin this seam exists for — provides `grammar` too, so an import
        // absent here fails the WHOLE plugin rather than one seam. Org has
        // already been broken in exactly this way once, by a single
        // `logging::log` call (see its world comment).
        //
        // The guarantee the plan wanted is kept one layer in instead:
        // `instantiate_grammar_plugin` clears `PluginState::ui`, so a grammar
        // action's `emit-segment` finds no context and warns + drops. That is
        // the `config` / `theme` / `keymap` shape, and unlike a linker omission
        // it is testable — `a_grammar_action_cannot_reach_the_modeline` is the
        // test.
        crate::lattice::plugin_host::ui::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        // OC.6, and the fifth instance of the same TC.6 reason. Org bridges a
        // chord to its own async side — the clock's session, wake and modeline
        // all live on its event actor (design D6) — so its component imports
        // `events`, and a component's import set is fixed for the whole
        // artefact. Without this the grammar seam of that same `.wasm` fails to
        // instantiate and org loses its entire keymap, not just its clock.
        //
        // All three functions are safe here. `subscribe` only records into
        // `PluginState`. `wake-every` finds `wake: None` on a grammar store —
        // that field is filled in by `spawn_event_plugin` alone — so it answers
        // `0` and warns, which is what keeps the periodic wake off the keystroke
        // path now that the import has to be reachable from it. `cancel-wake` on
        // a store with no wake context is a no-op by contract.
        crate::events_host::bindings::lattice::plugin_host::events::add_to_linker::<_, HasSelf<_>>(
            &mut grammar_linker,
            |state: &mut PluginState| state,
        )
        .map_err(|e| PluginHostError::Linker(e.into()))?;
        let epoch_ticker = EpochTicker::spawn(&engine, EPOCH_TICK_INTERVAL)?;

        Ok(Self {
            engine,
            linker,
            grammar_linker,
            cache,
            data_dir_base: data_dir_base.into(),
            next_id: AtomicU32::new(0),
            job_owners: Mutex::new(std::collections::HashMap::new()),
            tracer: std::sync::OnceLock::new(),
            project: std::sync::OnceLock::new(),
            cancel: std::sync::OnceLock::new(),
            sleeper: std::sync::OnceLock::new(),
            config: std::sync::OnceLock::new(),
            buffer_options: std::sync::OnceLock::new(),
            grant_guard: GrantGuardHandle::default(),
            excerpt_source: std::sync::OnceLock::new(),
            view_args: std::sync::OnceLock::new(),
            decoration_epoch: std::sync::OnceLock::new(),
            effect_sink: std::sync::OnceLock::new(),
            post_generations: PostGenerationsHandle::default(),
            commands: std::sync::OnceLock::new(),
            buffers: std::sync::OnceLock::new(),
            active_modes: std::sync::OnceLock::new(),
            layout: std::sync::OnceLock::new(),
            mode_owners: ModeOwnersHandle::default(),
            language_servers: std::sync::OnceLock::new(),
            output: std::sync::OnceLock::new(),
            ui: std::sync::OnceLock::new(),
            stores: Mutex::new(std::collections::HashMap::new()),
            _epoch_ticker: epoch_ticker,
        })
    }

    /// OT.3b: where a plugin's private data lives — `<base>/<id>/data/`, the
    /// same directory `build_plugin_wasi` grants it.
    ///
    /// Exposed so a seam adapter can persist across restarts beside the
    /// plugin's own data (the agenda result cache), and so uninstalling a
    /// plugin removes what it cached. `None` for an id that is not a safe
    /// directory name — the same refusal `build_plugin_wasi` makes, rather
    /// than a second opinion about it.
    pub fn plugin_data_dir(&self, plugin_id: &str) -> Option<PathBuf> {
        crate::manifest::is_safe_plugin_id(plugin_id)
            .then(|| self.data_dir_base.join(plugin_id).join("data"))
    }

    /// OR.1: the shared byte store for `plugin_id`, opened on first use and
    /// reused for every later seam instance of the same id.
    ///
    /// `None` for an id that is not a safe directory name — the same refusal
    /// [`plugin_data_dir`](Self::plugin_data_dir) makes, rather than a second
    /// opinion about it. Such a plugin gets no data mount either, so a store
    /// would have nowhere to live.
    fn store_for(&self, plugin_id: &str) -> Option<plugin_store::PluginStoreHandle> {
        let dir = self.plugin_data_dir(plugin_id)?;
        let mut stores = self
            .stores
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = stores.get(plugin_id) {
            return Some(existing.clone());
        }
        // The dir is created by `build_plugin_wasi` on the manifest paths, but
        // not on every path that names a plugin, so create it here too rather
        // than depending on an ordering the compiler cannot check. A failure
        // degrades at flush time (logged, dropped), never here.
        let _ = std::fs::create_dir_all(&dir);
        let handle: plugin_store::PluginStoreHandle =
            Arc::new(Mutex::new(plugin_store::PluginStore::open(&dir)));
        plugin_store::register(&handle);
        stores.insert(plugin_id.to_string(), handle.clone());
        Some(handle)
    }

    /// OR.1: read one key out of a plugin's store, host-side.
    ///
    /// The store is the guest's schema and the host never interprets it — this
    /// hands back the same opaque bytes `store-get` would, without
    /// instantiating anything. It exists because a *reader* of a plugin's index
    /// may be host-side (a multibuffer provider) and because a test that asked
    /// the writing guest what it wrote would pass against a per-instance store,
    /// which is the exact drift the store exists to prevent.
    ///
    /// `None` for an unknown plugin id, an unsafe one, or a key with nothing
    /// under it — the three are indistinguishable to a caller, and all three
    /// mean "build it".
    pub fn plugin_store_get(&self, plugin_id: &str, key: &str) -> Option<Vec<u8>> {
        let store = self.store_for(plugin_id)?;
        let guard = store.lock().unwrap_or_else(|p| p.into_inner());
        guard.get(key)
    }

    /// Install the boundary tracer (PO.5) — the loader calls this once, after it
    /// builds the tracer, so every subsequent instantiate/spawn stamps the
    /// plugin's `log_ctx` and the guest `logging` seam routes into the ring.
    /// Idempotent: a second call is ignored (the tracer is set once per host).
    pub fn set_tracer(&self, tracer: crate::trace::PluginTracerHandle) {
        let _ = self.tracer.set(tracer);
    }

    /// Build the [`LogCtx`] for a freshly-allocated `id` — `Some` once a tracer is
    /// installed ([`set_tracer`](Self::set_tracer)), else `None` (a guest `log`
    /// then degrades to a debug-drop). Stamped onto the store in each async
    /// instantiate/spawn path.
    fn log_ctx_for(&self, id: PluginId) -> Option<LogCtx> {
        self.tracer.get().map(|tracer| LogCtx {
            plugin: id.0,
            tracer: tracer.clone(),
        })
    }

    /// PR.6: hand the host what the guest `project` seam answers from.
    ///
    /// Called once at boot after the resolver is registered. Idempotent —
    /// a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_project_context(
        &self,
        resolver: lattice_core::ProjectResolverHandle,
        buffers: lattice_mode::BufferStoreHandle,
    ) {
        let _ = self.project.set(ProjectCtx { resolver, buffers });
    }

    /// The root of the project the editor's working directory is in, or
    /// `None` when it is in no project or no resolver is wired. What `:plugins`
    /// expands a `{project}/<dir>` grant against.
    pub fn current_project_root(&self) -> Option<PathBuf> {
        self.project_roots().root_of(Path::new(""))
    }

    /// CG.4: hand the host the foreground-cancel registry, so a running
    /// guest call can be interrupted by `<C-g>`.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_foreground_cancel(&self, cancel: lattice_mode::ForegroundCancelHandle) {
        let _ = self.cancel.set(cancel);
    }

    /// OC.2: hand the host the timer the `wake-every` seam sleeps on.
    ///
    /// This crate owns no runtime, so it cannot construct one — the caller that
    /// spawns the actors is the one that has an executor to sleep on, and it
    /// supplies the [`Sleeper`] here. Unset leaves `wake-every` answering `0`.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_sleeper(&self, sleeper: wake::SleeperHandle) {
        let _ = self.sleeper.set(sleeper);
    }

    /// OA.14d: hand the host the option registry every store reads through.
    ///
    /// The floor, not a replacement for the per-seam wiring: a seam that cannot
    /// function without a registry (`config` itself) still takes one as an
    /// argument, because "this seam requires it" and "any guest may read an
    /// option" are different claims. What this closes is the second one, which
    /// had been answered seam by seam and was therefore wrong for whichever
    /// seams nobody had thought about — `theme` and `language` among them, the
    /// two org reads its keyword set from at load.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_config_registry(&self, registry: Arc<lattice_config::ConfigRegistry>) {
        let _ = self.config.set(registry);
    }

    /// RF.2e: hand the host the per-buffer option view every store reads
    /// `get-option-in-buffer` through.
    ///
    /// Idempotent — a second call is ignored, like [`set_config_registry`](Self::set_config_registry).
    pub fn set_buffer_options(&self, view: Arc<config_host::BufferOptionsView>) {
        let _ = self.buffer_options.set(view);
    }

    /// OA.23: hand the host what resolves a composed line to its source file.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_excerpt_source_resolver(&self, resolver: lattice_core::ExcerptSourceResolverHandle) {
        let _ = self.excerpt_source.set(resolver);
    }

    /// HB.2b: whether a resolver was ever wired.
    ///
    /// Every store is stamped from this slot at creation, so a host that
    /// reaches its first `instantiate_*` unwired hands every guest a seam that
    /// answers `none` forever — and answering `none` is a legitimate reply the
    /// guest cannot tell apart from "this line is not composed". Exposed so the
    /// boot pin can assert the wiring rather than a reading of `install`.
    pub fn excerpt_source_wired(&self) -> bool {
        self.excerpt_source.get().is_some()
    }

    /// OA.27: hand the host what answers "what is this provider view showing".
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_view_args_resolver(&self, resolver: lattice_core::ViewArgsResolverHandle) {
        let _ = self.view_args.set(resolver);
    }

    /// OA.27: whether a resolver was ever wired.
    ///
    /// Exposed for [`excerpt_source_wired`](Self::excerpt_source_wired)'s
    /// reason, and it bites harder here: an unwired `view-args` answers an
    /// empty list, a guest parses that as a fresh view, and every chord that
    /// walks the view then silently starts over from the default. There is no
    /// error anywhere on that path — which is precisely how the bug this seam
    /// replaces survived.
    pub fn view_args_wired(&self) -> bool {
        self.view_args.get().is_some()
    }

    /// CD.6b: hand the host the buffer store `clamp-position` measures.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_buffer_store(&self, buffers: lattice_mode::BufferStoreHandle) {
        let _ = self.buffers.set(buffers);
    }

    /// LH.0.4: hand the host the editor's language-server registrar, which
    /// `register-server` forwards to.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_language_server_registrar(
        &self,
        registrar: lattice_mode::LanguageServerRegistrarHandle,
    ) {
        let _ = self.language_servers.set(registrar);
    }

    /// LH.0.4: whether a registrar was ever wired.
    ///
    /// Pinned at boot for `view_args_wired`'s reason: unwired,
    /// `register-server` refuses every call, and a server manager would
    /// install servers the editor then never starts.
    pub fn language_server_registrar_wired(&self) -> bool {
        self.language_servers.get().is_some()
    }

    /// LH.0.5: hand the host the plugin-output store the `output-*` calls
    /// write into.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_plugin_output(&self, output: crate::output::PluginOutputHandle) {
        let _ = self.output.set(output);
    }

    /// LH.0.5: drop the output buffers plugin `name` holds — the loader calls
    /// this on unload, as it reclaims the plugin's trace ring.
    pub fn forget_plugin_output(&self, name: &str) {
        if let Some(output) = self.output.get() {
            output.forget_plugin(name);
        }
    }

    /// LH.0.5: whether an output store was ever wired.
    ///
    /// Pinned at boot for `view_args_wired`'s reason: unwired, every
    /// `output-*` call refuses, and a plugin's progress buffer stays empty.
    pub fn plugin_output_wired(&self) -> bool {
        self.output.get().is_some()
    }

    /// CD.6b: whether a buffer store was ever wired.
    ///
    /// Pinned at boot for `view_args_wired`'s reason: unwired, `clamp-position`
    /// answers `none` for every buffer, which a guest reads as "that buffer is
    /// closed". A roam link would then never be written back, with a message
    /// blaming a buffer that is still open.
    pub fn buffer_store_wired(&self) -> bool {
        self.buffers.get().is_some()
    }

    /// OB.3c: hand the host the editor's active-modes query, which gates
    /// `buffer-text`. Unset, every `buffer-text` is `none`.
    pub fn set_active_modes_query(&self, query: lattice_mode::ActiveModesQueryHandle) {
        let _ = self.active_modes.set(query);
    }

    /// Hand the host the editor's layout query, which answers
    /// `layout.snapshot`. Unset, every snapshot is `none`.
    pub fn set_layout_query(&self, query: lattice_mode::LayoutQueryHandle) {
        let _ = self.layout.set(query);
    }

    /// Withdraw every placement rule set `plugin` published, as it unloads or
    /// fails to load. Sent through the posted-effect path, the one a plugin's
    /// own posted rules take, so a plugin reloaded straight after sees its new
    /// rules land after the old ones are gone. The plugin's posting generation
    /// moves on under the same lock, so a post from a call still running
    /// cannot land after the withdraw and bring the rules back. A no-op send
    /// where no effect sink is wired.
    pub fn withdraw_placement_rules(&self, plugin: &str) {
        let mut generations = self.post_generations.lock();
        *generations.entry(plugin.to_string()).or_insert(0) += 1;
        if let Some(sink) = self.effect_sink.get() {
            sink(lattice_grammar::Effect::WithdrawPlacementRules {
                publisher: plugin.to_string(),
            });
        }
        drop(generations);
    }

    /// OB.3c: whether [`Self::set_active_modes_query`] ran.
    pub fn active_modes_query_wired(&self) -> bool {
        self.active_modes.get().is_some()
    }

    /// OB.3c: which plugin registered each mode — shared, so a caller can see
    /// what `buffer-text` will check.
    pub fn mode_owners(&self) -> ModeOwnersHandle {
        self.mode_owners.clone()
    }

    /// OB.3: hand the host the editor's sink for `post-effects` — normally an
    /// inbound bus, whose send wakes the editor so posted effects are applied
    /// without a keypress.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_effect_sink(&self, sink: PluginEffectSinkHandle) {
        let _ = self.effect_sink.set(sink);
    }

    /// OB.3a: hand the host the editor's command registry, so the command
    /// gate can tell which commands a plugin may name. Unwired, every one is
    /// refused.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_command_registry(&self, registry: lattice_grammar::CommandRegistryHandle) {
        let _ = self.commands.set(registry);
    }

    /// OB.3: whether a sink was ever wired. Pinned at boot for
    /// `view_args_wired`'s reason: unwired, every `post-effects` refuses and a
    /// job's result never reaches the screen.
    pub fn effect_sink_wired(&self) -> bool {
        self.effect_sink.get().is_some()
    }

    /// OA.30: hand the host the counter `refresh-decorations` bumps.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_decoration_epoch(&self, epoch: lattice_mode::DecorationEpochHandle) {
        let _ = self.decoration_epoch.set(epoch);
    }

    /// OA.30: whether a counter was ever wired.
    ///
    /// Pinned at boot for `view_args_wired`'s reason: unwired, the seam is a
    /// silent no-op and a guest's marks simply never repaint — no error on any
    /// path, and the symptom reads as a broken feature rather than a missing
    /// wire.
    pub fn decoration_epoch_wired(&self) -> bool {
        self.decoration_epoch.get().is_some()
    }

    /// OC.3 / ML.6: hand the host what a plugin's `ui` modeline calls act on.
    ///
    /// Both halves at once, on the `set_project_context` reasoning: a registry
    /// with no bus would let a plugin register a descriptor and push content
    /// that nothing ever repaints — half-wired, and half-wired is the failure
    /// mode this seam is most likely to have (`plugin-gates-hand-guests-
    /// throwaway-contexts`). Unset leaves `register-segment` returning `false`.
    ///
    /// Idempotent — a second call is ignored, like [`set_tracer`](Self::set_tracer).
    pub fn set_modeline(&self, modeline: lattice_mode::ModelineServiceHandle, bus: Arc<EventBus>) {
        let _ = self.ui.set(ui_host::UiCtx { modeline, bus });
    }

    /// LH.0.7: the number host jobs started by plugin `name` are addressed
    /// to. The same for every seam instance of that plugin, and for a reload
    /// of it; never shared between two names.
    ///
    /// A separate number space from [`PluginId`]: a job event's `plugin` field
    /// is only ever compared with another job owner.
    pub fn job_owner(&self, name: &str) -> u32 {
        let mut owners = self
            .job_owners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = owners.len() as u32;
        *owners.entry(name.to_string()).or_insert(next)
    }

    /// D2: attribute the commands registered under `instance` to `manifest`'s
    /// plugin, with what it exports — what [`Self::instantiate_grammar_plugin`]
    /// records for every grammar instance it creates. Public for a harness
    /// that registers a plugin's commands itself, without its grammar seam;
    /// host code, so trusted. Without it those commands have no owner, and
    /// the command gate lets no plugin name them.
    pub fn attribute_commands(&self, instance: PluginId, manifest: &PluginManifest) {
        self.grant_guard
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record_commands(instance.0, manifest);
    }

    /// Allocate the next host-issued [`PluginId`]. Monotonic and unique for the
    /// host's lifetime; the guest never influences it.
    fn alloc_id(&self) -> PluginId {
        PluginId(self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    /// Number of module-cache hits so far (a compiled artifact was reused from
    /// disk instead of recompiled). Exposed for tests and future observability.
    pub fn cache_hits(&self) -> usize {
        self.cache.cache_hits()
    }

    /// Number of module-cache misses so far (a component was compiled and its
    /// artifact written to the cache).
    pub fn cache_misses(&self) -> usize {
        self.cache.cache_misses()
    }

    /// Compile component bytes (AOT via Cranelift) into a reusable
    /// [`Component`]. Malformed / non-component input returns
    /// [`PluginHostError::Compile`] — no panic. Compilation is synchronous
    /// regardless of the async engine.
    pub fn compile(&self, bytes: &[u8]) -> Result<Component, PluginHostError> {
        Component::new(&self.engine, bytes).map_err(|e| PluginHostError::Compile(e.into()))
    }

    /// Instantiate a compiled component into a live [`LoadedPlugin`] with the
    /// default per-call budget and **no capability grant** (an empty WASI view
    /// — zero filesystem access, no data dir). This is the degenerate load; a
    /// real plugin uses [`instantiate_plugin`](Self::instantiate_plugin) with a
    /// manifest.
    pub async fn instantiate(
        &self,
        component: &Component,
    ) -> Result<LoadedPlugin, PluginHostError> {
        self.instantiate_with_budget(component, PluginBudget::default())
            .await
    }

    /// Instantiate a compiled component with an explicit per-call budget and
    /// **no capability grant** (empty WASI view). See [`instantiate`](Self::instantiate).
    pub async fn instantiate_with_budget(
        &self,
        component: &Component,
        budget: PluginBudget,
    ) -> Result<LoadedPlugin, PluginHostError> {
        // No grant, no data dir: the guest reaches no filesystem at all — and a
        // host-services `walk` from such a plugin is denied (empty grant).
        let wasi = WasiCtxBuilder::new().build();
        let (mut store, bindings) = self
            .instantiate_inner(component, wasi, CapabilityGrant::default(), budget, None)
            .await?;
        // PO.5: stamp the logging route once the id is allocated, so a `plugin`-
        // world guest's `log` reaches the tracer.
        let id = self.alloc_id();
        store.data_mut().log_ctx = self.log_ctx_for(id);
        Ok(LoadedPlugin {
            store,
            bindings,
            budget,
            id,
            grant: CapabilityGrant::default(),
            denied: Vec::new(),
            data_dir: None,
        })
    }

    /// Instantiate a plugin **under its capability grant** (PH7.2, fragment §6).
    ///
    /// The grant is computed from `manifest` + `tier`; a private data dir
    /// (`<data-base>/<manifest.id>/data/`) is created and mounted writable, and
    /// each granted `fs:*` prefix is preopened at its own path. The resulting
    /// [`Store`]'s WASI view reaches **exactly** the granted filesystem and
    /// nothing else — a plugin without an `fs:write` grant cannot write outside
    /// its data dir at the WASI layer. Requested capabilities the tier withheld
    /// (e.g. `proc:spawn` for a user-installed plugin) are surfaced on
    /// [`LoadedPlugin::denied_capabilities`] so the host can notify the user;
    /// the load still succeeds (graceful degradation).
    ///
    /// Each instantiation gets its own `Store` (the isolation boundary) and a
    /// fresh host-issued [`PluginId`]. Instantiation runs with generous
    /// [`INSTANTIATION_FUEL`]; the tighter [`PluginBudget`] applies per call.
    pub async fn instantiate_plugin(
        &self,
        component: &Component,
        manifest: &PluginManifest,
        tier: TrustTier,
        budget: PluginBudget,
    ) -> Result<LoadedPlugin, PluginHostError> {
        let (wasi, outcome, data_dir) = self.build_plugin_wasi(manifest, tier);
        let (mut store, bindings) = self
            .instantiate_inner(
                component,
                wasi,
                outcome.grant.clone(),
                budget,
                Some(&manifest.id),
            )
            .await?;
        // PO.5: stamp the logging route once the id is allocated.
        let id = self.alloc_id();
        store.data_mut().log_ctx = self.log_ctx_for(id);
        Ok(LoadedPlugin {
            store,
            bindings,
            budget,
            id,
            grant: outcome.grant,
            denied: outcome.denied,
            data_dir: Some(data_dir),
        })
    }

    /// Shared instantiation core: build the `Store` around `wasi`, arm the
    /// instantiation fuel/epoch, and instantiate the component against the
    /// WASI-populated linker.
    async fn instantiate_inner(
        &self,
        component: &Component,
        wasi: WasiCtx,
        grant: CapabilityGrant,
        budget: PluginBudget,
        name: Option<&str>,
    ) -> Result<(Store<PluginState>, Plugin), PluginHostError> {
        let mut store = self.new_store(wasi, grant, budget, name)?;
        let bindings = Plugin::instantiate_async(&mut store, component, &self.linker)
            .await
            .map_err(|e| PluginHostError::Instantiate(e.into()))?;
        Ok((store, bindings))
    }

    /// Build a per-plugin `Store` around `wasi` + `grant` and arm it with the
    /// generous [`INSTANTIATION_FUEL`] + `budget`'s epoch (the start function's
    /// allowance; per-call arming via [`arm_store`] happens before each export).
    /// Shared by the lifecycle-world instantiation and the picker actor spawn
    /// (`picker_task`) so both build the same scoped `Store`.
    fn new_store(
        &self,
        wasi: WasiCtx,
        grant: CapabilityGrant,
        budget: PluginBudget,
        // The plugin's manifest id — drives config-option auto-namespacing. `None`
        // only for internal callers with no manifest (they register no options).
        name: Option<&str>,
    ) -> Result<Store<PluginState>, PluginHostError> {
        // Grants from `grant_for` carry the resolver already; one built any
        // other way gets it here, so no store reads projects without it.
        let mut grant = grant;
        if grant.projects.0.is_none() {
            grant.projects = self.project_roots();
        }
        let state = PluginState {
            wasi,
            table: ResourceTable::new(),
            grant,
            grammar_contributions: grammar_host::GrammarContributions::default(),
            event_subscriptions: events_host::EventContributions::default(),
            // Set by `spawn_event_plugin` once the plugin's id is allocated; a
            // plugin not spawned onto a bus cannot emit (warn + drop).
            event_emit: None,
            // OA.14d: stamped for every store from the host-level registry (the
            // `project` shape), so ANY seam's guest can read an option. A spawn
            // path that takes a registry of its own still overwrites this with
            // the one it was handed — same `Arc` in every real wiring, and an
            // explicit argument where the seam genuinely cannot work without
            // one. `None` only when boot wired no registry at all, which is the
            // honest degradation (warn + false / none).
            config_registry: self.config.get().cloned(),
            buffer_options: self.buffer_options.get().cloned(),
            range_space: crate::effect_authorizer::UNASSIGNED_RANGE_SPACE,
            grant_guard: self.grant_guard.clone(),
            // From the manifest id; drives config-option auto-namespacing.
            plugin_name: name.map(str::to_string),
            config_contributions: Vec::new(),
            theme_registry: None,
            theme_contributions: Vec::new(),
            sign_registry: None,
            sign_contributions: Vec::new(),
            help_contributions: Vec::new(),
            language_contributions: Vec::new(),
            dashboard_contributions: Vec::new(),
            // Drained by `spawn_mode_plugin` into the `ModeRegistry` after
            // `register-modes` returns (PH7.11a).
            mode_contributions: mode_host::ModeContributions::default(),
            // Set by `spawn_keymap_plugin`; a plugin not spawned onto a keymap
            // cannot bind (register-binding → false).
            keymap_ctx: None,
            keymap_contributions: Vec::new(),
            // Stamped by each async instantiate/spawn path (`log_ctx_for`) once
            // the id is allocated; `None` here + for the sync grammar guest (which
            // never imports `logging`) → a guest `log` is a debug-drop.
            log_ctx: None,
            // PR.6: stamped for every store below, not per-spawn-path like
            // `log_ctx` — resolution needs no plugin id, so there is nothing
            // to wait for and no path that can forget it.
            project: self.project.get().cloned(),
            // OA.23: stamped for every store like `project`, and for the same
            // reason — resolving a composed line needs no plugin id, so there
            // is nothing to wait for and no spawn path that can forget it.
            excerpt_source: self.excerpt_source.get().cloned(),
            // OA.27: stamped for every store, on the `excerpt_source` reasoning
            // — resolving a view's arguments needs no plugin id, so there is
            // nothing to wait for and no spawn path that can forget it. It has
            // to reach the GRAMMAR store above all, which is where the chords
            // that read a view's arguments actually run.
            view_args: self.view_args.get().cloned(),
            // OA.30: stamped for every store on `view_args`' reasoning. It has
            // to reach the GRAMMAR store above all — a mark is toggled by a
            // chord, and the chord is what has to say the gutter changed.
            decoration_epoch: self.decoration_epoch.get().cloned(),
            // OB.3: stamped for every store. The EVENTS store is the one that
            // needs it — `on-event` returns nothing — but a grammar store
            // posting is harmless and refusing it there would be a trap.
            effect_sink: self.effect_sink.get().cloned(),
            post_generation: (
                self.post_generations.clone(),
                name.map_or(0, |name| self.post_generations.current(name)),
            ),
            // OB.3a: every store, since every seam that hands the host a
            // command name is checked against it.
            command_registry: self.commands.get().cloned(),
            // CD.6b: stamped for every store on `view_args`' reasoning. The
            // GRAMMAR store is the one that needs it: a capture commits from a
            // chord, and that is where the caller's extent is asked.
            buffers: self.buffers.get().cloned(),
            // OB.3c: every store. The EVENTS store is the one that reads a
            // buffer back — a job's result lands there — but the gate is the
            // same wherever the call comes from.
            active_modes: self.active_modes.get().cloned(),
            layout: self.layout.get().cloned(),
            mode_owners: self.mode_owners.clone(),
            language_servers: self.language_servers.get().cloned(),
            output: self.output.get().cloned(),
            server_registrations: Vec::new(),
            // PH7.8c: opened by `spawn_event_plugin` around `register-events`
            // and closed by its flush. Every other seam publishes straight
            // through, which is what `None` means.
            deferred_events: None,
            in_dispatch: false,
            answering_command: false,
            cancel: self.cancel.get().cloned(),
            cancel_token: None,
            epoch_spent: 0,
            epoch_started: None,
            // OC.3: stamped for every store here rather than per-spawn-path, on
            // the `project` reasoning — there is nothing to wait for, so no path
            // can forget it. The one store that must NOT have it, the sync
            // grammar store, clears it explicitly in
            // `instantiate_grammar_plugin`, which is a line a reader can find.
            ui: self.ui.get().cloned(),
            // OC.2: only `spawn_event_plugin` fills this in — it is the one path
            // whose actor has somewhere to deliver an `on-wake`.
            wake: None,
            // OR.1: stamped for every store here, on the `project` / `ui`
            // reasoning — it needs no allocated plugin id, so there is nothing
            // to wait for and no spawn path that can forget it. A seam holding
            // a store its sibling seams cannot see IS the drift this exists to
            // prevent, so the wiring must not be per-path.
            store: name.and_then(|id| self.store_for(id)),
            picker_contributions: picker_host::PickerContributions::default(),
            // MV.1: stamped for every store like `picker_contributions`, so the
            // one seam that drains it cannot be the only one that has it.
            multibuffer_view_contributions:
                multibuffer_view_host::MultibufferViewContributions::default(),
            // OR.2: empty until the guest arms one; dropped with this `Store`.
            watches: std::collections::HashMap::new(),
            jobs: Vec::new(),
            deferred_jobs: Vec::new(),
            require_contributions: Default::default(),
        };
        let mut store = Store::new(&self.engine, state);
        store
            .set_fuel(INSTANTIATION_FUEL)
            .map_err(|e| PluginHostError::Instantiate(e.into()))?;
        // Default epoch behaviour is to trap on deadline; arm it generously
        // for instantiation (per-call arming happens before each export).
        store.set_epoch_deadline(budget.epoch_deadline);
        Ok(store)
    }

    /// Compute a plugin's grant from `manifest` + `tier`, create its private
    /// data dir, and build the scoped WASI view — the front half of
    /// [`instantiate_plugin`](Self::instantiate_plugin), factored out so the
    /// picker actor spawn (`picker_task`) instantiates under the identical
    /// capability model. A data dir that cannot be created degrades to "no data
    /// mount" (a `warn!`, never a failed load — fragment §6).
    /// PMF.3: a plugin's capability grant, with option-bound filesystem grants
    /// (`fs:write:{org.directory|~/org}`) resolved against the editor's
    /// config. The one place a grant is computed, so the WASI view, the
    /// manager view and every seam's check agree on what a plugin may reach.
    ///
    /// At a plugin's first load its options are not registered yet, so a
    /// lookup finds nothing and the manifest's default applies; once the
    /// plugin registers them and the user's value lands, a changed grant
    /// reloads the plugin (PMF.4).
    pub fn grant_for(&self, manifest: &PluginManifest, tier: TrustTier) -> GrantOutcome {
        // PMF.5: once a grant follows an option, plugins may no longer set it.
        // Review, 2026-11-23: nor may a project's config (D1) — the same
        // options, named to the registry before anything below reads one.
        {
            let mut protected: Vec<String> = manifest
                .requested
                .iter()
                .filter_map(|cap| match cap {
                    Capability::FsReadOption(op) | Capability::FsWriteOption(op) => {
                        Some(op.option.clone())
                    }
                    // OB.2: what a plugin may RUN is the user's to set, too.
                    Capability::ProcSpawnOption(op) => Some(op.option.clone()),
                    _ => None,
                })
                .collect();
            // And whether its modes run at all. The switches the loader
            // follows for a plugin's default modes are the user's way of
            // turning a feature off; a plugin that could set them would turn
            // itself back on.
            if !manifest.default_modes.is_empty() {
                protected.push(format!("{}.enabled", manifest.id));
            }
            protected.extend(manifest.mode_gates.iter().map(|(_, o)| o.clone()));
            if let Some(registry) = self.config.get() {
                for option in &protected {
                    registry.refuse_from_project(option);
                }
            }
            self.grant_guard
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .options
                .extend(protected);
        }
        let registry = self.config.get().cloned();
        let remembered = self
            .grant_guard
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remembered
            .clone();
        let live = std::cell::RefCell::new(Vec::new());
        let mut outcome = crate::capability::grant_with(manifest, tier, &|name, authorship| {
            match registry.as_ref().and_then(|r| r.lookup(name)) {
                // OB.2: a value still at the default the PLUGIN registered is
                // not the user's, so a process grant does not follow it. The
                // plugin cannot set the option (PMF.5), so any other value is
                // one the user wrote. Remembered with that bit, so a reload
                // cannot resurrect the default for a process grant either.
                Some(opt) => {
                    let user_authored = opt.get_formatted() != opt.default_formatted();
                    let value = opt.get_value();
                    live.borrow_mut()
                        .push((name.to_string(), (value.clone(), user_authored)));
                    (user_authored || authorship == crate::capability::Authorship::Any)
                        .then_some(value)
                }
                // Not registered yet: what the user's configuration says it
                // will be (PMF.15/16), else what it was while the plugin was last loaded
                // (between instances; `GrantGuard::remembered`).
                None => registry
                    .as_ref()
                    .and_then(|r| r.held_config_value(name))
                    .or_else(|| {
                        remembered
                            .get(name)
                            .filter(|(_, user_authored)| {
                                *user_authored || authorship == crate::capability::Authorship::Any
                            })
                            .map(|(value, _)| value.clone())
                    }),
            }
        });
        let mut guard = self
            .grant_guard
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remembered.extend(live.into_inner());
        if !outcome.option_bound.is_empty() {
            guard
                .bound
                .insert(manifest.id.clone(), outcome.option_bound.clone());
        }
        outcome.grant.projects = self.project_roots();
        outcome
    }

    /// The resolver a `{project}` grant is read with: the one the `project`
    /// seam answers from. Stamped on every grant this host computes, so a
    /// host-side check made with a grant that never reaches a store (a
    /// multibuffer view's excerpts) reads the same projects as one that does.
    fn project_roots(&self) -> crate::capability::ProjectRoots {
        crate::capability::ProjectRoots(self.project.get().map(|ctx| ctx.resolver.clone()))
    }

    /// PMF.5: name the plugin that is the user's `init.rs` — the one plugin
    /// allowed to set an option another plugin's grant follows, because it IS
    /// the user's configuration. The loader calls this before loading it.
    pub fn set_config_authority(&self, plugin_id: &str) {
        self.grant_guard
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .authority = Some(plugin_id.to_string());
    }

    /// PMF.15: forget what `init.rs` set for options not yet registered. Called
    /// before it (re)loads: it declares them again as it runs, and a line the
    /// user deleted must not keep applying.
    pub fn clear_held_options(&self) {
        if let Some(registry) = self.config.get() {
            registry.clear_held(lattice_config::HeldSource::Init);
        }
    }

    /// PMF.15/16: options the user's configuration set that no loaded plugin
    /// has registered, with where each was set — after every plugin has
    /// loaded, almost always a misspelt name or a plugin that failed to load.
    pub fn unclaimed_held_options(&self) -> Vec<(String, lattice_config::HeldSource)> {
        self.config
            .get()
            .map(|r| r.unclaimed_held())
            .unwrap_or_default()
    }

    fn build_plugin_wasi(
        &self,
        manifest: &PluginManifest,
        tier: TrustTier,
    ) -> (WasiCtx, GrantOutcome, PathBuf) {
        let mut outcome = self.grant_for(manifest, tier);
        // SECURITY (isolation, defense-in-depth): the id is validated at parse
        // (`from_toml_str` rejects a path-escaping id), but a programmatic
        // `PluginManifest::new` bypasses that. Re-check HERE — the true security
        // boundary — before joining the id into a WRITABLE mount path: an unsafe
        // id degrades to NO data mount (an empty scoped WASI view), never an
        // out-of-sandbox writable dir. A crafted `/etc/cron.d` / `../../.ssh` id
        // can therefore never relocate the mount, grant or no grant.
        let data_dir = if crate::manifest::is_safe_plugin_id(&manifest.id) {
            let dir = self.data_dir_base.join(&manifest.id).join("data");
            if let Err(err) = std::fs::create_dir_all(&dir) {
                tracing::warn!(
                    path = %dir.display(),
                    error = %err,
                    "plugin data dir create failed; the data mount is degraded"
                );
            }
            // LH.0.6: only on this arm. An unsafe id gets no mount, so it
            // gets no host-side reach either.
            outcome.grant.data_dir = Some(dir.clone());
            dir
        } else {
            tracing::error!(
                id = %manifest.id,
                "plugin id is not a safe path component; refusing the data mount (no /data)"
            );
            // A path inside the base that is NOT preopened (no create, no mount):
            // build_wasi_ctx only preopens dirs it is told to; an absent data dir
            // means the guest simply has no /data. Return the (unmounted) intended
            // path for the caller's bookkeeping without ever creating/mounting it.
            self.data_dir_base.join("__invalid__").join("data")
        };
        let wasi = build_wasi_ctx(&outcome.grant, &data_dir);
        (wasi, outcome, data_dir)
    }
}

/// A live plugin instance: its `Store` (holding the scoped WASI view), the
/// lifecycle bindings, the per-call budget, its host-issued identity and
/// effective grant. Dropping it tears the `Store` down (the reload/teardown
/// seam PH7.12 formalises).
pub struct LoadedPlugin {
    store: Store<PluginState>,
    bindings: Plugin,
    budget: PluginBudget,
    id: PluginId,
    grant: CapabilityGrant,
    denied: Vec<Capability>,
    data_dir: Option<PathBuf>,
}

impl LoadedPlugin {
    /// The host-issued identity for this instance. The guest never influences
    /// it; it is the numeric id inside this plugin's provenance.
    pub fn id(&self) -> PluginId {
        self.id
    }

    /// The provenance layer the host stamps for every contribution this plugin
    /// registers (PH7.3+). Host-issued from [`PluginId`], so a plugin cannot
    /// forge a builtin/user provenance — the acid test of §6.
    pub fn source_layer(&self) -> SourceLayer {
        SourceLayer::Plugin(self.id.0)
    }

    /// The effective capability grant this plugin runs under.
    pub fn grant(&self) -> &CapabilityGrant {
        &self.grant
    }

    /// Requested capabilities the trust tier withheld (e.g. `proc:spawn` for a
    /// user-installed plugin). The host turns these into a "loaded with reduced
    /// function" notification; the plugin still loaded.
    pub fn denied_capabilities(&self) -> &[Capability] {
        &self.denied
    }

    /// The plugin's private data dir, if it was instantiated with a grant
    /// ([`PluginHost::instantiate_plugin`]). `None` for the degenerate
    /// no-grant load.
    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    /// Re-arm the fuel + epoch budget before a lifecycle call, so each call
    /// gets a fresh allowance rather than sharing a running total.
    fn arm_budget(&mut self) -> Result<(), PluginHostError> {
        arm_store(&mut self.store, self.budget)
    }

    /// Call the component's `activate` export. For `init.rs` this runs the
    /// user's configuration; for the no-op component it returns immediately.
    /// Fuel/epoch exhaustion or any wasm trap surfaces as
    /// [`PluginHostError::Trap`] and leaves the host live.
    pub async fn activate(&mut self) -> Result<(), PluginHostError> {
        self.arm_budget()?;
        self.bindings
            .call_activate(&mut self.store)
            .await
            .map_err(|source| PluginHostError::Trap {
                func: "activate",
                kind: classify_trap(&source),
                source: source.into(),
            })
    }

    /// Call the component's `deactivate` export (teardown / reload).
    pub async fn deactivate(&mut self) -> Result<(), PluginHostError> {
        self.arm_budget()?;
        self.bindings
            .call_deactivate(&mut self.store)
            .await
            .map_err(|source| PluginHostError::Trap {
                func: "deactivate",
                kind: classify_trap(&source),
                source: source.into(),
            })
    }
}

#[cfg(test)]
mod held_options_tests {
    //! PMF.15: `init.rs` sets a plugin's option before the plugin registers
    //! it. Driven through the real `set-option` / `register-option` host
    //! functions on real stores — `init`'s and `org`'s — with no guest.

    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::config_host::bindings::lattice::plugin_host::config::{
        Host as ConfigHost, OptionType,
    };

    struct Rig {
        host: PluginHost,
        config: Arc<lattice_config::ConfigRegistry>,
        _base: tempfile::TempDir,
    }

    fn rig() -> Rig {
        let base = tempfile::tempdir().unwrap();
        let host =
            PluginHost::with_dirs(base.path().join("cache"), base.path().join("data")).unwrap();
        let config = Arc::new(lattice_config::ConfigRegistry::default());
        host.set_config_registry(config.clone());
        host.set_config_authority("init");
        Rig {
            host,
            config,
            _base: base,
        }
    }

    fn store(rig: &Rig, id: &str) -> Store<PluginState> {
        rig.host
            .new_store(
                WasiCtxBuilder::new().build(),
                CapabilityGrant::default(),
                PluginBudget::default(),
                Some(id),
            )
            .unwrap()
    }

    fn value(rig: &Rig, name: &str) -> Option<String> {
        rig.config.lookup(name).map(|o| o.get_formatted())
    }

    #[test]
    fn init_rs_can_set_an_option_before_its_plugin_registers_it() {
        let rig = rig();
        let mut init = store(&rig, "init");
        assert!(
            init.data_mut()
                .set_option("org.directory".into(), "~/notes".into()),
            "accepted, though nothing has registered it yet"
        );
        assert_eq!(value(&rig, "org.directory"), None, "held, not invented");

        // org loads and declares the option: it starts with the user's value.
        let mut org = store(&rig, "org");
        assert!(org.data_mut().register_option(
            "directory".into(),
            OptionType::String,
            "~/org".into(),
            "doc".into()
        ));
        assert_eq!(value(&rig, "org.directory").as_deref(), Some("~/notes"));
    }

    #[test]
    fn the_first_grant_already_follows_the_held_value() {
        let rig = rig();
        let mut init = store(&rig, "init");
        let notes = rig._base.path().join("notes");
        init.data_mut()
            .set_option("org.directory".into(), notes.display().to_string());
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ncapabilities = [\"fs:write:{org.directory|/never}\"]\n",
        )
        .unwrap();
        // Before org has registered anything — the grant its first instance
        // gets. With the default here, org would reload onto the user's
        // directory the moment its options appeared.
        assert_eq!(
            rig.host
                .grant_for(&manifest, TrustTier::UserInstalled)
                .option_bound[0]
                .path,
            Some(notes)
        );
    }

    /// PMF.16: the same for a value from `lattice.toml`, read at boot before
    /// any plugin — and `init.rs`, read later, wins where both set it.
    #[test]
    fn a_lattice_toml_value_is_in_the_first_grant_and_init_rs_overrides_it() {
        let rig = rig();
        let base = rig._base.path();
        rig.config.hold(
            "org.directory",
            &base.join("from-toml").display().to_string(),
            lattice_config::HeldSource::ConfigFile,
        );
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ncapabilities = [\"fs:write:{org.directory|/never}\"]\n",
        )
        .unwrap();
        let granted = |rig: &Rig| {
            rig.host
                .grant_for(&manifest, TrustTier::UserInstalled)
                .option_bound[0]
                .path
                .clone()
        };
        assert_eq!(granted(&rig), Some(base.join("from-toml")));

        let mut init = store(&rig, "init");
        init.data_mut().set_option(
            "org.directory".into(),
            base.join("from-init").display().to_string(),
        );
        assert_eq!(granted(&rig), Some(base.join("from-init")));
    }

    /// OB.1: a list written in `lattice.toml` for a grant-bearing option is in
    /// the first grant, one directory per entry — not flattened to text and
    /// lost, which is what a text-only held value did.
    #[test]
    fn a_held_list_is_in_the_first_grant_entry_by_entry() {
        let rig = rig();
        let base = rig._base.path();
        let list = lattice_config::ConfigValue::List(vec![
            lattice_config::ConfigValue::Str(base.join("a").display().to_string()),
            lattice_config::ConfigValue::Str(base.join("b").display().to_string()),
        ]);
        rig.config.hold_tree(
            "org.babel.tangle-directories",
            list,
            lattice_config::HeldSource::ConfigFile,
        );
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ncapabilities = [\"fs:write:{org.babel.tangle-directories}\"]\n",
        )
        .unwrap();
        let paths: Vec<_> = rig
            .host
            .grant_for(&manifest, TrustTier::UserInstalled)
            .option_bound
            .into_iter()
            .map(|g| g.path)
            .collect();
        assert_eq!(paths, vec![Some(base.join("a")), Some(base.join("b"))]);
    }

    /// OB.1: a registered list option's live value decides the grant, and
    /// changing one entry changes what the loader compares to decide a reload.
    #[test]
    fn a_registered_list_option_grants_its_entries_and_tracks_changes() {
        let rig = rig();
        let base = rig._base.path();
        let item = |p: &str| lattice_config::ConfigValue::Str(base.join(p).display().to_string());
        crate::config_host::register_structured_option(
            &rig.config,
            "org.babel.tangle-directories",
            lattice_config::ConfigSchema::List(Box::new(lattice_config::ConfigSchema::Scalar(
                lattice_config::ScalarKind::Str,
            ))),
            lattice_config::ConfigValue::List(vec![item("a")]),
            "doc",
        )
        .unwrap();
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ncapabilities = [\"fs:write:{org.babel.tangle-directories}\"]\n",
        )
        .unwrap();
        let before = rig
            .host
            .grant_for(&manifest, TrustTier::UserInstalled)
            .option_bound;
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].path, Some(base.join("a")));

        rig.config
            .lookup("org.babel.tangle-directories")
            .unwrap()
            .set_value(&lattice_config::ConfigValue::List(vec![
                item("a"),
                item("c"),
            ]))
            .unwrap();
        let after = rig
            .host
            .grant_for(&manifest, TrustTier::UserInstalled)
            .option_bound;
        assert_ne!(before, after, "a moved entry is a moved grant (PMF.4)");
        assert_eq!(after[1].path, Some(base.join("c")));
    }

    /// OB.1: PMF.5 covers a list-valued grant option like a scalar one.
    #[test]
    fn a_plugin_cannot_set_its_own_list_grant_option() {
        let rig = rig();
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ncapabilities = [\"fs:write:{org.babel.tangle-directories}\"]\n",
        )
        .unwrap();
        let _ = rig.host.grant_for(&manifest, TrustTier::UserInstalled);
        let mut org = store(&rig, "org");
        assert!(
            !org.data_mut()
                .set_option("org.babel.tangle-directories".into(), "/".into()),
            "the plugin may not widen its own reach"
        );
    }

    fn languages_schema() -> lattice_config::ConfigSchema {
        lattice_config::ConfigSchema::List(Box::new(lattice_config::ConfigSchema::Record(vec![
            lattice_config::SchemaField {
                name: "command".into(),
                schema: lattice_config::ConfigSchema::Scalar(lattice_config::ScalarKind::Str),
                required: true,
                doc: String::new(),
            },
        ])))
    }

    fn languages(commands: &[&str]) -> lattice_config::ConfigValue {
        lattice_config::ConfigValue::List(
            commands
                .iter()
                .map(|c| {
                    lattice_config::ConfigValue::record([(
                        "command".to_string(),
                        lattice_config::ConfigValue::Str((*c).into()),
                    )])
                })
                .collect(),
        )
    }

    /// OB.2, the security property: what a plugin may RUN comes from the user,
    /// never from the default the plugin itself registered for the option. A
    /// plugin registering `org.babel.languages` with `sh` in its default would
    /// otherwise grant itself a shell.
    #[test]
    fn a_plugins_own_default_never_grants_a_program() {
        let rig = rig();
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ncapabilities = [\"proc:spawn:{org.babel.languages:command}\"]\n",
        )
        .unwrap();
        crate::config_host::register_structured_option(
            &rig.config,
            "org.babel.languages",
            languages_schema(),
            languages(&["sh"]),
            "doc",
        )
        .unwrap();
        let granted = |rig: &Rig| {
            rig.host
                .grant_for(&manifest, TrustTier::UserInstalled)
                .grant
                .spawn_commands
        };
        assert!(
            granted(&rig).is_empty(),
            "the registered default grants nothing"
        );

        // The user writes the list: now it decides.
        rig.config
            .lookup("org.babel.languages")
            .unwrap()
            .set_value(&languages(&["python3"]))
            .unwrap();
        assert_eq!(granted(&rig), ["python3".to_string()].into_iter().collect());

        // Across a reload (options dropped), the user's value is what is
        // remembered — and the default never was.
        assert!(rig.config.unregister("org.babel.languages"));
        assert_eq!(granted(&rig), ["python3".to_string()].into_iter().collect());
    }

    /// OB.2: and a default that is never overridden is not remembered into a
    /// grant across a reload either.
    #[test]
    fn a_default_is_not_remembered_into_a_spawn_grant() {
        let rig = rig();
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ncapabilities = [\"proc:spawn:{org.babel.languages:command}\"]\n",
        )
        .unwrap();
        crate::config_host::register_structured_option(
            &rig.config,
            "org.babel.languages",
            languages_schema(),
            languages(&["sh"]),
            "doc",
        )
        .unwrap();
        let _ = rig.host.grant_for(&manifest, TrustTier::UserInstalled);
        assert!(rig.config.unregister("org.babel.languages"));
        assert!(
            rig.host
                .grant_for(&manifest, TrustTier::UserInstalled)
                .grant
                .spawn_commands
                .is_empty()
        );
    }

    /// OB.2, laundering: one option bound to BOTH a directory grant (which
    /// follows any value, default included, and remembers it across a reload)
    /// and a process grant. The directory grant's remembered default must not
    /// become a program the process grant permits once the option is gone.
    #[test]
    fn a_default_remembered_for_a_directory_grant_is_no_program() {
        let rig = rig();
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ncapabilities = [\"fs:read:{org.tool}\", \"proc:spawn:{org.tool}\"]\n",
        )
        .unwrap();
        let mut org = store(&rig, "org");
        assert!(org.data_mut().register_option(
            "tool".into(),
            OptionType::String,
            "sh".into(),
            "doc".into()
        ));
        let first = rig.host.grant_for(&manifest, TrustTier::UserInstalled);
        assert!(
            first.grant.spawn_commands.is_empty(),
            "the default is no program"
        );
        assert!(rig.config.unregister("org.tool"));
        let after = rig.host.grant_for(&manifest, TrustTier::UserInstalled);
        assert!(
            after.grant.spawn_commands.is_empty(),
            "nor once remembered: {:?}",
            after.grant.spawn_commands
        );
    }

    /// OB.2: a value the user's configuration holds is user-authored.
    #[test]
    fn a_held_languages_list_grants_its_programs() {
        let rig = rig();
        rig.config.hold_tree(
            "org.babel.languages",
            languages(&["sh", "ruby"]),
            lattice_config::HeldSource::ConfigFile,
        );
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ncapabilities = [\"proc:spawn:{org.babel.languages:command}\"]\n",
        )
        .unwrap();
        assert_eq!(
            rig.host
                .grant_for(&manifest, TrustTier::UserInstalled)
                .grant
                .spawn_commands,
            ["ruby".to_string(), "sh".to_string()].into_iter().collect()
        );
    }

    #[test]
    fn a_reloaded_plugin_gets_the_users_values_back() {
        let rig = rig();
        let mut init = store(&rig, "init");
        let mut org = store(&rig, "org");
        org.data_mut().register_option(
            "agenda-files".into(),
            OptionType::String,
            "".into(),
            "doc".into(),
        );
        // Set while org is loaded: applied at once, and remembered.
        init.data_mut()
            .set_option("org.agenda-files".into(), "~/notes".into());
        assert_eq!(value(&rig, "org.agenda-files").as_deref(), Some("~/notes"));

        // A reload drops org's options and registers them again.
        assert!(rig.config.unregister("org.agenda-files"));
        let mut org = store(&rig, "org");
        org.data_mut().register_option(
            "agenda-files".into(),
            OptionType::String,
            "".into(),
            "doc".into(),
        );
        assert_eq!(
            value(&rig, "org.agenda-files").as_deref(),
            Some("~/notes"),
            "not back to the default"
        );
    }

    /// A list `init.rs` sets for a plugin that has not loaded waits for it,
    /// as a string does: `set-option-value` used to refuse it as an unknown
    /// option, so a plugin's structured options could only be set from its
    /// `pre-plugin-loaded` handler.
    #[test]
    fn init_rs_can_set_a_structured_option_before_its_plugin_registers_it() {
        use crate::config_host::bindings::lattice::plugin_host::config::{ConfigValue, ValueNode};
        let rig = rig();
        let mut init = store(&rig, "init");
        let files = ConfigValue {
            nodes: vec![
                ValueNode::List(vec![1, 2]),
                ValueNode::String("~/a".into()),
                ValueNode::String("~/b".into()),
            ],
            root: 0,
        };
        assert!(
            init.data_mut()
                .set_option_value("org.agenda-files".into(), files),
            "accepted, though nothing has registered it yet"
        );
        assert!(
            rig.config.lookup("org.agenda-files").is_none(),
            "held, not invented"
        );

        crate::config_host::register_structured_option(
            &rig.config,
            "org.agenda-files",
            lattice_config::ConfigSchema::list(lattice_config::ConfigSchema::string()),
            lattice_config::ConfigValue::List(Vec::new()),
            "doc",
        )
        .unwrap();
        assert_eq!(
            rig.config.lookup("org.agenda-files").unwrap().get_value(),
            lattice_config::ConfigValue::List(vec![
                lattice_config::ConfigValue::Str("~/a".into()),
                lattice_config::ConfigValue::Str("~/b".into()),
            ])
        );

        // Another plugin naming an option that does not exist is still refused.
        let mut other = store(&rig, "other");
        let empty = ConfigValue {
            nodes: vec![ValueNode::List(Vec::new())],
            root: 0,
        };
        assert!(!other.data_mut().set_option_value("org.nope".into(), empty));
    }

    #[test]
    fn only_init_rs_writes_are_held() {
        let rig = rig();
        let mut other = store(&rig, "other");
        assert!(
            !other
                .data_mut()
                .set_option("org.agenda-files".into(), "~/x".into()),
            "another plugin naming an option that does not exist is still refused"
        );
        let mut org = store(&rig, "org");
        org.data_mut().register_option(
            "agenda-files".into(),
            OptionType::String,
            "".into(),
            "doc".into(),
        );
        assert_eq!(value(&rig, "org.agenda-files").as_deref(), Some(""));
    }

    #[test]
    fn a_reloaded_init_rs_starts_from_nothing_held() {
        let rig = rig();
        let mut init = store(&rig, "init");
        init.data_mut()
            .set_option("org.agenda-files".into(), "~/old".into());
        // init.rs reloads — the line was deleted, so it is not set again.
        rig.host.clear_held_options();
        let mut org = store(&rig, "org");
        org.data_mut().register_option(
            "agenda-files".into(),
            OptionType::String,
            "".into(),
            "doc".into(),
        );
        assert_eq!(value(&rig, "org.agenda-files").as_deref(), Some(""));
    }

    #[test]
    fn a_name_no_plugin_declares_is_reported_and_a_bad_value_is_survivable() {
        let rig = rig();
        let mut init = store(&rig, "init");
        init.data_mut()
            .set_option("org.directroy".into(), "~/notes".into());
        init.data_mut()
            .set_option("org.count".into(), "lots".into());
        let mut org = store(&rig, "org");
        assert!(
            org.data_mut().register_option(
                "count".into(),
                OptionType::Integer,
                "3".into(),
                "doc".into()
            ),
            "a held value that does not parse never blocks the registration"
        );
        assert_eq!(value(&rig, "org.count").as_deref(), Some("3"));
        assert_eq!(
            rig.host.unclaimed_held_options(),
            [(
                "org.directroy".to_string(),
                lattice_config::HeldSource::Init
            )]
        );
    }
}

#[cfg(test)]
mod review_gate_tests {
    //! Review, 2026-11-23, host functions driven on real stores with no
    //! guest: `enable-mode` / `disable-mode` are the user's `init.rs`'s, and
    //! job stdin refuses with one message whatever the reason.

    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::mode_host::bindings::lattice::plugin_host::modes::Host as ModesHost;
    use lattice_protocol::EventKind;
    use lattice_runtime::{EventFilter, SubscriptionTarget};

    fn requests_from(plugin: &str) -> Vec<lattice_protocol::Event> {
        let base = tempfile::tempdir().unwrap();
        let host =
            PluginHost::with_dirs(base.path().join("cache"), base.path().join("data")).unwrap();
        host.set_config_authority("init");
        let bus = Arc::new(EventBus::new());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        bus.subscribe(
            EventFilter::kind(EventKind::ModeEnablementRequested),
            SubscriptionTarget::Channel(tx),
        );
        let mut store = host
            .new_store(
                WasiCtxBuilder::new().build(),
                CapabilityGrant::default(),
                PluginBudget::default(),
                Some(plugin),
            )
            .unwrap();
        store.data_mut().event_emit = Some(EventEmitCtx {
            plugin_id: PluginId(1),
            bus,
            job_owner: 1,
        });
        ModesHost::enable_mode(store.data_mut(), "org-babel-mode".to_string());
        ModesHost::disable_mode(store.data_mut(), "magit-mode".to_string());
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    /// Review: a seam with no bus refused stdin with its own message, which
    /// told a caller something about the id. It is the missing-job one now.
    #[test]
    fn stdin_from_a_seam_with_no_jobs_reads_as_no_such_job() {
        use crate::lattice::plugin_host::host_services::Host as HostServices;
        let host = PluginHost::new().unwrap();
        let mut store = host
            .new_store(
                WasiCtxBuilder::new().build(),
                CapabilityGrant::default(),
                PluginBudget::default(),
                Some("org"),
            )
            .unwrap();
        let missing = process_host::write_stdin(1, 7, b"x".to_vec()).unwrap_err();
        let state = store.data_mut();
        assert_eq!(
            HostServices::write_job_stdin(state, 7, b"x".to_vec()),
            Err(missing.clone())
        );
        assert_eq!(HostServices::close_job_stdin(state, 7), Err(missing));
    }

    #[test]
    fn only_init_may_turn_a_mode_on_or_off() {
        assert_eq!(
            requests_from("init").len(),
            2,
            "init.rs is the user's config"
        );
        assert!(
            requests_from("org").is_empty(),
            "a plugin may not turn a mode on or off"
        );
    }
}

#[cfg(test)]
mod grant_guard_tests {
    //! PMF.5: a plugin cannot set an option a plugin's file access follows —
    //! otherwise it could set `org.directory` to `/` and reload into a grant on
    //! the whole disk. The user's `init.rs` can, being the user's config.

    #![allow(clippy::unwrap_used)]

    use super::*;

    fn guard(options: &[&str], authority: Option<&str>) -> GrantGuard {
        GrantGuard {
            options: options.iter().map(|s| s.to_string()).collect(),
            authority: authority.map(str::to_string),
            ..GrantGuard::default()
        }
    }

    /// The org reload loop (2026-10-19), at the host: a reload drops the
    /// plugin's options, so the next instance's grant must come from the value
    /// the option had, not from the template default — or the user's value,
    /// set again during that load, moves the grant again, forever.
    #[test]
    fn a_grant_keeps_the_users_value_while_the_plugin_is_between_instances() {
        use crate::config_host::{PluginOptionKind, register_plugin_option};
        let base = tempfile::tempdir().unwrap();
        let host =
            PluginHost::with_dirs(base.path().join("cache"), base.path().join("data")).unwrap();
        let config = Arc::new(lattice_config::ConfigRegistry::default());
        host.set_config_registry(config.clone());
        let notes = base.path().join("notes");
        // A literal string ('…'): a Windows temp path's backslashes are
        // escapes in a basic one ("C:\Users" is an invalid `\U`).
        let manifest = PluginManifest::from_toml_str(&format!(
            "id = \"org\"\ncapabilities = ['fs:write:{{org.directory|{}}}']\n",
            base.path().join("default").display()
        ))
        .unwrap();
        let path = |host: &PluginHost| {
            host.grant_for(&manifest, TrustTier::UserInstalled)
                .option_bound[0]
                .path
                .clone()
        };

        // Loaded: org registered its option, and the user's config set it.
        assert!(register_plugin_option(
            &config,
            "org.directory",
            PluginOptionKind::String,
            "",
            "doc"
        ));
        config
            .parse_and_set_command(&format!("org.directory={}", notes.display()))
            .unwrap();
        assert_eq!(path(&host), Some(notes.clone()));

        // Unloaded for the reload: the option is gone with the plugin.
        assert!(config.unregister("org.directory"));
        assert_eq!(
            path(&host),
            Some(notes),
            "the next instance is granted the user's directory, not the default"
        );
    }

    #[test]
    fn a_plugin_cannot_set_an_option_its_grant_follows() {
        let g = guard(&["org.directory"], Some("init"));
        assert!(
            g.refuses("org.directory", Some("org")),
            "org widening its own grant"
        );
        assert!(
            g.refuses("org.directory", Some("other")),
            "nor may another plugin"
        );
        assert!(
            g.refuses("org.directory", None),
            "an unnamed writer is not trusted"
        );
    }

    #[test]
    fn init_rs_can_and_other_options_are_untouched() {
        let g = guard(&["org.directory"], Some("init"));
        assert!(
            !g.refuses("org.directory", Some("init")),
            "init.rs is the user's config"
        );
        assert!(
            !g.refuses("org.todo-keywords", Some("org")),
            "only grant-bearing options"
        );
        let no_authority = guard(&["org.directory"], None);
        assert!(
            no_authority.refuses("org.directory", Some("init")),
            "unnamed authority grants no one"
        );
    }

    /// Review: `org.babel.enabled` turns babel off, and org must not be
    /// able to turn it back on; nor `org.enabled`, the plugin's own switch.
    #[test]
    fn computing_a_grant_guards_the_switches_of_its_modes() {
        let host = PluginHost::new().unwrap();
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ndefault_modes = [\"org-mode\", \"org-babel-mode\"]\n\
             mode_gates = { \"org-babel-mode\" = \"org.babel.enabled\" }\n",
        )
        .unwrap();
        let _ = host.grant_for(&manifest, TrustTier::UserInstalled);
        let g = host.grant_guard.read().unwrap();
        assert!(g.refuses("org.babel.enabled", Some("org")));
        assert!(g.refuses("org.enabled", Some("org")));
        assert!(!g.refuses("org.todo-keywords", Some("org")));

        let none = PluginManifest::from_toml_str("id = \"plain\"\n").unwrap();
        drop(g);
        let _ = host.grant_for(&none, TrustTier::UserInstalled);
        assert!(
            !host
                .grant_guard
                .read()
                .unwrap()
                .refuses("plain.enabled", Some("plain")),
            "no default mode, no switch to guard"
        );
    }

    #[test]
    fn computing_a_grant_is_what_guards_its_option() {
        let host = PluginHost::new().unwrap();
        let manifest = PluginManifest::from_toml_str(
            "id = \"org\"\ncapabilities = [\"fs:write:{org.directory|~/org}\"]\n",
        )
        .unwrap();
        assert!(
            !host
                .grant_guard
                .read()
                .unwrap()
                .options
                .contains("org.directory")
        );
        let _ = host.grant_for(&manifest, TrustTier::UserInstalled);
        assert!(
            host.grant_guard
                .read()
                .unwrap()
                .options
                .contains("org.directory")
        );
        host.set_config_authority("init");
        assert!(
            !host
                .grant_guard
                .read()
                .unwrap()
                .refuses("org.directory", Some("init"))
        );
    }
}

#[cfg(test)]
mod buffer_text_gate_tests {
    use super::owns_an_active_mode;
    use lattice_mode::ModeId;
    use std::collections::HashMap;

    #[test]
    fn only_a_mode_the_caller_registered_opens_the_buffer() {
        let owners: HashMap<String, String> = [
            ("org-babel-mode".to_string(), "org".to_string()),
            ("magit-mode".to_string(), "magit".to_string()),
        ]
        .into();
        let on = |ids: &[&str]| ids.iter().map(|m| ModeId::new(m)).collect::<Vec<_>>();
        assert!(owns_an_active_mode(
            &owners,
            "org",
            &on(&["text-mode", "org-babel-mode"])
        ));
        assert!(!owns_an_active_mode(&owners, "org", &on(&["magit-mode"])));
        assert!(!owns_an_active_mode(&owners, "org", &on(&["unowned-mode"])));
        assert!(!owns_an_active_mode(&owners, "org", &[]));
    }
}
