# Plugin Host — WASM Component Model extension substrate

> **Status:** built. Sequencing and history: [slice plan](../operations/slice-plans/archive/plugin-host.md) (and [`plugin-loader.md`](../operations/slice-plans/archive/plugin-loader.md)). Deferred: live-eval, the post-1.0 WIT freeze policy, before-class event veto, inline decorations (§12).

This fragment is the detailed "what/why" behind `design.md` §5.5 (Plugin Subsystem), §9 (Plugin API), §10 (extension tiers), §3.1 (core-vs-plugin split) and §14 (risks). It covers the host runtime, the capability/security model, how the WIT seams are organised and the rules they follow, and the lifecycle. Sibling fragments own the loader ([`plugin-manager.md`](plugin-manager.md)), observability ([`plugin-observability.md`](plugin-observability.md)) and each seam's own design (§5 links them). A conformance review of the host against the paramount goals is `docs/dev/audit/plugin-host-architecture.md`.

The design spine is the **exercised-trait → WIT mirror**: every WIT interface is derived from a real, object-safe Rust trait that ships and is exercised natively, because that is exactly the mitigation `design.md` §14 names for "WIT design proves wrong." WIT-first and layered framings were rejected for that reason.

---

## 1. Thesis: the boundary is a seam we already built, not a wall we bolt on

`design.md` §3.1 is the load-bearing principle and this fragment's spine:

> **Fast path stays in core. Configuration / orchestration / authoring goes to plugins.
> The trait surface between them is the extensibility seam.**

The WASM Component Model boundary has real, measured cost (typed-call p99 < 500ns; round-trip < 5μs). Anything that fires per-keystroke or holds keystroke-hot-path state would pay that cost on every input event and erode the one-frame keystroke→glyph ceiling (8.3ms @120Hz). So extensibility is earned *around* the hot-path state machines via traits, never *inside* them via WASM dispatch. The provider traits the host grew natively are object-safe for exactly this purpose; the plugin host ships against that concrete, exercised set rather than a speculative API.

The native crates reserve the slots a plugin fills. The host fills them rather than inventing a parallel universe:

| Slot | Owner | What it carries |
|---|---|---|
| `SourceLayer::Plugin(u32)` | `lattice-grammar` (`source.rs`) | Host-issued plugin-id provenance for registered commands |
| `Args::Bytes(Vec<u8>)` | `lattice-grammar` (`args.rs`) | Untyped escape hatch; typed calls use the WIT `args` variant |
| `CandidateData::Extension { kind_id, payload }` | `lattice-completion` (`candidate.rs`) | msgpack escape hatch for plugin candidates |
| `SubscriptionTarget::Plugin { plugin, handler, sink }` | `lattice-runtime` (`events.rs`) | Bus subscription whose sink is a plugin's channel |
| `Mode::required_capabilities() -> CapabilitySet` | `lattice-mode` (`mode.rs`) | Capability declaration on the mode trait |
| `KeymapCapability::MinorMode` | `lattice-keymap` (`registry.rs`) | Write-gate: plugins may write `MinorMode`/`Buffer` layers only |

---

## 2. Paramount-goal alignment (the whole-doc frame)

Every subsequent design choice is mapped locally; the frame:

> **UX (higher court):** a plugin must never stall a keystroke, never crash the editor,
> never paint the wrong pixel. Crash isolation, fuel limits, and the async ABI make "good
> UX is the reliable outcome" a structural property, not a discipline. A trapping plugin
> yields a notification, not a dead editor.
> **Paramount #1 (performance):** protected by the fast-path/orchestration split — WASM is
> off the keystroke hot path by construction; per-call budgets are CI-gated. Sacrifices
> nothing on the hot path because nothing hot crosses the boundary.
> **Paramount #2 (extensibility):** the reason this subsystem exists. WIT is the canonical API;
> the interface set is sized against exercised traits so it is honest on day one.
> **Paramount #3 (vim grammar):** the grammar-extension WIT mirrors `register_motion` /
> `register_text_object` / `register_operator` / `register_ex_command` exactly — plugin
> motions are first-class grammar citizens, not a bolt-on command layer.
> **Paramount #4 (asynchronicity):** each plugin owns its `wasmtime::Store`, runs as tokio
> task(s), suspends at every host call. Many plugins execute in parallel across cores; the
> UI thread never invokes WASM directly.

---

## 3. Host runtime architecture

The `lattice-plugin-host` crate owns the wasmtime engine and the per-plugin lifecycle.

- **Runtime:** `wasmtime` + Component Model + WASI (preview2). `wit-bindgen` generates the guest bindings; `wasmtime::component::bindgen!` generates the host side. WIT files live in `wit/` (canonical, one file per interface — §5).
- **Store-per-plugin.** Each plugin instance owns its own `wasmtime::Store<PluginState>`. Stores are independent; there is no global plugin lock. `PluginState` holds the plugin's capability grant, its WASI context (scoped fs), its resource tables (document handles, callback registries), and its fuel meter.
- **Task-per-Store.** Each Store is driven by one or more tokio tasks on the multi-thread runtime. Two plugins doing CPU work run on two cores. A Store is `!Send` *while executing* but yields at every host call, so no OS thread is pinned. The editor actor is `current_thread`; plugin tasks run on the shared multi-thread runtime, never on the actor thread (paramount #4 + the no-UI-thread-work rule).
- **Async ABI is canonical *for every seam except grammar*.** Host functions are async; a plugin host call suspends the WASM stack and releases the OS thread. That makes "no plugin can stall the UI, ever" hold *by construction* for picker, completion, events, decorations, ui, and config: there is no synchronous path from UI input to those. **The one exception is the grammar seam** (§4.1): a motion/operator/text-object `apply` must resolve *synchronously* on the dispatch thread to compose with its operator and to keep dot-repeat and macros synchronous (async grammar would break operator∘motion atomicity and the keystroke contract). It is bounded by a sub-frame fuel + epoch budget so a runaway traps well inside the frame. The renderer never calls WASM regardless. See audit I2 / F1.
- **AOT compile at install; module cache on disk.** Cranelift compiles the component ahead of time; the artifact is cached under `<config-home>/lattice/cache/plugin-modules/` (`${XDG_CACHE_HOME}` on Linux, Application Support on macOS, LocalAppData on Windows) so a second launch reuses it. Re-installs and editor upgrades reuse artifacts. Per-instantiation cost is linear-memory allocation + import resolution, not codegen. The host sets only the directory of wasmtime's built-in cache (`Config::cache` + `CacheConfig::with_directory`), which owns keying and invalidation (bytes + compiler config + target + wasmtime version) and needs no `unsafe`. Rejected: a hand-rolled `sha256(bytes + wasmtime_version + target + wit_revision)` key with `Component::serialize`/`deserialize` — it would need `unsafe`, breaking the workspace `unsafe_code = "deny"` gate (paramount #2/security), and re-implements invalidation upstream already maintains (heuristic #1). Plugin-vs-host API drift is caught separately by the WIT ABI fingerprint the loader checks ([`wit-ownership.md`](wit-ownership.md)).
- **Instantiate at load.** The loader instantiates a plugin when it loads it (discovery, `:plugin-load`, reload), not on first use: `activate` runs there and registers the plugin's contributions, which must exist before anything can invoke them. Cost is bounded by the module cache, and a plugin that is not declared or discovered is never loaded. Cold-start budget for 50 plugins: < 30ms total.
- **Fuel + epoch limits.** Every plugin call runs under a fuel budget (wasmtime fuel) and a wall-clock epoch deadline (`PluginBudget`). Fuel is the compute bound; the epoch only stops a guest that blocks in host imports. Defaults:

  | Budget | Fuel | Epoch | Covers |
  |---|---|---|---|
  | `default` | 1e9 | 5 s | lifecycle and every async seam (scan producer, pickers, media, `activate`) |
  | `grammar` | 10M | 250 ms | the synchronous grammar trampoline |
  | `decoration` / `context` | 1e8 | 1 s | decoration and context producers |

  The grammar epoch is a jitter-proof backstop, not the tripwire: a tighter deadline false-trips when the OS deschedules the dispatch thread, and fuel (~one frame of compiled compute) is the real Reflex-class bound. If a sync contribution ever false-trips under load, the fix is to raise the grammar deadline, never to count epoch firings (the epoch is measured as wall clock because firing-count stretches by the ratio of host time to guest time). Exhaustion traps cleanly: the offending task is killed, a `PluginCrashed` event fires, the plugin is quarantined, and *every other plugin, the document actor, the UI, and the LSP clients keep running*. Because a trap ends the instance and not just the call, work that grows with a file belongs on the events seam in bounded steps, not on a key.

> **Heuristic #1 (long-term fit, on merit):** Store-per-plugin + task-per-Store is more work than a single shared interpreter Store, but it is the genuinely-better design — it is the only shape that delivers crash isolation *and* cross-core parallelism (paramount #4) *and* per-plugin capability/fuel scoping. A shared Store would couple failure domains and serialize plugin CPU. Chosen on merit, not novelty.
> **Heuristic #2 (paramount, not other editors):** wasmtime Component Model is chosen because it gives capability sandboxing + fuel + cross-language WIT on our async substrate — not because "editor X embeds WASM." Lua/Scheme/Rhai are rejected in §11 on paramount grounds.

---

## 4. The boundary-crossing problem (the crux)

The exercised traits are object-safe (`Arc<dyn Trait>`) — the shape that wraps cleanly as a WASM-backed `Box<dyn Trait>`. But four kinds of trait content **cannot cross a WASM boundary as-is**. How each is resolved is where the design earns or loses paramount #1 vs #2.

### 4.1 Closures → callback-id + exported guest function

The grammar specs and the picker/completion providers carry **boxed Rust closures** (`Box<dyn Fn(&Ctx) -> Result<...>>`). A WASM component cannot hand the host a Rust closure. Every closure seam in `lattice-grammar` (`registry.rs`):

| Spec | closure field(s) | inputs → output |
|---|---|---|
| `MotionSpec` | `apply` | `MotionContext` → `MotionResult` |
| `OperatorSpec` | `apply` | `&mut OperatorContext` → `Effect` |
| `TextObjectSpec` | `apply` | `TextObjectContext` → `ProtoRange` |
| `ExCommandSpec` | `parse_args` | `(rest: string, bang: bool)` → `Args` |
| `ExCommandSpec` | `apply` | `ExCommandContext` → `Effect` |
| `ActionSpec` | `apply` | `ActionContext` → `Effect` |

**Resolution:** registration returns a stable id (`MotionId`/`ExCommandId`/…). The WIT mirror turns "spec carries a closure" into "the guest component *exports* a function; the host stores `(command_id → guest_export_ref)` and, on dispatch, calls the export by id." The host constructs the native spec with an `apply` closure that is a thin shim: it projects the dispatch context into an owned WIT record, calls the guest export **synchronously** (fuel + epoch bounded), and maps the returned WIT `effect` back to the native `Effect`. From the dispatcher's view nothing changes — it still looks up an entry by `CommandId` and calls a boxed `Fn`; the `Fn` just happens to trampoline into WASM.

> **UX (higher court):** the trampoline is synchronous on the dispatch thread and fuel/epoch-bounded. A slow/looping plugin motion cannot freeze the keystroke because the grammar budget (§3) traps it well inside the frame — the motion is a no-op with a logged warning, never a hang. A sub-frame budget is required, distinct from the lifecycle/async budget: the 5 s default would let a plugin motion stall a keystroke.
> **Paramount #1:** grammar round-trip budget < 5μs p99 is the CI gate on the *boundary marshalling* (measured ~40ns); the guest's own compute is bounded by the grammar fuel/epoch budget, not this gate. Built-in motions stay native (`lattice-grammar`) and never pay either.
> **Paramount #3:** because registration is the *same* `insert_*` path with a host-supplied `SourceLayer::Plugin(id)`, a plugin motion is indistinguishable from a builtin to the grammar — first-class.

### 4.2 Borrows of live host state → owned snapshot projection

`PickerContext<'a>`, `ActiveBufferSnapshot<'a>`, `GenerateContext<'a>`, and the grammar contexts carry `&'a Buffer`, `&'a Path`, `&'a str`. The rope especially cannot cross. The host adapter projects each context into an **owned, WIT-serializable snapshot** at the call boundary. Bulk text never rides the snapshot: the guest gets a `document` **resource handle** and calls back (`get-text-range(doc, range)`) for the slices it needs — zero-copy at the slice level (`design.md` §5.5.2 "resource handles, not copies").

> **Heuristic #3 (third option):** the naive options were (A) copy the whole rope into the snapshot — violates paramount #1 on large buffers; (B) expose `&Buffer` as a raw pointer — unsound across the sandbox. The chosen (C) — owned metadata snapshot + resource-handle callbacks for text — is neither.

### 4.3 `Future`/`Stream` carriers → host-owned async adapters

`PickerInitResult::Future(Pin<Box<dyn Future>>)` and `::Stream(mpsc::UnboundedReceiver)` are host-runtime objects, not serializable. The WIT mirror expresses async results as **guest returns batches; host owns the plumbing**: for one-shot the guest export is `async` and the host awaits it; the `Future`/`mpsc` stays host-side and the guest never names a tokio type. The streaming shape (guest-push sink vs host-poll `next-batch`) is open (§13).

The same discipline extends to **`accept`**, which the native `PickerSourceGenerator::accept` declares synchronous — fine for a native source (a pure routing→outcome translation) but not for a guest, whose `accept` export is `async` and bound to its actor task. A generic seam, `accept_async(&self, ctx, routing) -> Option<AcceptFuture>` (default `None`, so native sources are untouched), is spawned and drained the way `init`'s `Future` is: the host owns the plumbing, the guest returns one outcome. There is no synchronous path from a keystroke to plugin `accept`, so a slow or hostile accept cannot freeze the actor thread. Rejected: blocking the actor on the guest call (violates the §3 guarantee) and pre-resolving accept during `init` (O(N) guest calls, and it carries the init-time context, not the accept-time one).

### 4.4 The `Effect` closed enum → WIT variant mirror; partial-serde fields → explicit records

`Effect` is a **closed enum of well over a hundred variants** in `lattice-grammar` (`effect.rs`), deliberately "the host boundary vocabulary." The WIT mirror declares an `effect` variant covering it whole; operator/ex-command/action guest exports return it, and the host maps back 1:1. The partially-`#[serde(skip)]` candidate fields (`accept_action`, `annotations`, `display_spans`) and the non-serde `Annotation` enum get **explicit WIT records** — they do not ride the existing serde path. `RoutingPayload::InvokeCommand` / `PickerAcceptOutcome::InvokeCommand` carry `Args`; the WIT maps `Args` to a typed variant (retiring the `Args::Bytes` escape hatch for typed calls).

> **Heuristic #1:** mirroring the *whole* closed `Effect` enum is more upfront WIT surface than a "generic opaque effect blob," but it is the honest design: a typed variant is introspectable, versioned, and lets the host reject malformed effects at the boundary rather than at apply-time. The blob would smuggle an untyped seam into the one place `design.md` §14 flags as highest-risk. Rejected.

### 4.5 In-place mutation → pass-in / return-out

`CandidateRanker::rank(&mut Vec<..>)` and `CandidateAnnotator::annotate(&mut RenderedCandidate)` mutate host-owned data by reference. Across WIT the host passes the data in and takes the reordered/annotated data out. `OperatorContext` holds `&mut Document`; document mutation becomes host calls (`apply-edits(doc, edits)`), never a `&mut` handle.

---

## 5. The WIT interface set (exercised-trait → WIT mirror)

**Organisation.** One `.wit` file per interface under `wit/`, each naming the native trait it mirrors. A **world per plugin shape** — the base `plugin` world carries only the lifecycle exports (`activate` / `deactivate`); every seam a plugin opts into is its own world (`events-plugin`, picker, completion, grammar, …). A world's exports are mandatory, so hanging a seam's export off the base world would force every component, including minimal scaffolds, to implement it. **Capability gating** sits in two places: the WASI view (filesystem only, §6) and the `host-services` calls, which run host-side with full host authority and so re-check the plugin's `CapabilityGrant` themselves. **Sync vs async:** the grammar seam runs on a synchronous linker on the dispatch thread; every other seam is async and off-keystroke. `host-services` is imported on *both* linkers, so any function on it must be safe to call from a synchronous grammar action. The complete, generated seam reference is [`docs/dev/reference/plugin-api/`](../reference/plugin-api.md); it cannot drift from the WIT.

### 5.1 Seam groups

| Group | Interfaces | What a plugin does | Design |
|---|---|---|---|
| Lifecycle and worlds | `plugin`, worlds | `activate` / `deactivate`; opt into seams by world | [worlds](../reference/plugin-api/worlds.md), [`plugin-manager.md`](plugin-manager.md) |
| Document access | `buffer`, `tree-sitter`, `context` | read a buffer by resource handle; query syntax; get scope context | [buffer](../reference/plugin-api/buffer.md), [tree-sitter](../reference/plugin-api/tree-sitter.md), [`plugin-treesitter-seam.md`](plugin-treesitter-seam.md), [`treesitter-context.md`](treesitter-context.md) |
| Grammar and commands | `grammar`, `grammar-callbacks`, `command`, `keymap` | contribute motions / operators / text objects / ex commands / actions; invoke commands | [grammar](../reference/plugin-api/grammar.md), [command](../reference/plugin-api/command.md), [keymap](../reference/plugin-api/keymap.md) |
| Modes and options | `modes`, `config` | declare a mode and its bindings; declare typed options | [modes](../reference/plugin-api/modes.md), [config](../reference/plugin-api/config.md), [`plugin-mode-options.md`](plugin-mode-options.md) |
| Pickers and completion | `picker-source`, `picker-registry`, `completion-source` | register a picker source; supply async completion candidates | [picker-source](../reference/plugin-api/picker-source.md), [completion-source](../reference/plugin-api/completion-source.md) |
| Multibuffer views | `multibuffer-view-source`, `multibuffer-view-registry`, `scanned-excerpt-source` | own a view; contribute excerpts by pull or by scan | [`plugin-multibuffer-views.md`](plugin-multibuffer-views.md) |
| Events and presentation | `events`, `decorations`, `signs`, `ui`, `theme`, `transient-source`, `media`, `dashboard`, `help` | observe editor events; produce gutter decorations and signs; contribute UI data, transients and theme elements | [events](../reference/plugin-api/events.md), [decorations](../reference/plugin-api/decorations.md), [`plugin-transients.md`](plugin-transients.md), [`plugin-inline-decorations.md`](plugin-inline-decorations.md) (designed, not built), [`conceal.md`](conceal.md) |
| Host services | `host-services` | capability-gated reads, durable storage, watches, host jobs, host facts | [host-services](../reference/plugin-api/host-services.md), [`lighthouse.md`](lighthouse.md), [`plugin-data-location.md`](plugin-data-location.md) |
| Subsystem plugins | `language`, `llm-tools`, `error-parser`, `logging`, `plugin-manager`, `project` | feed a native subsystem (LSP servers, assistant tools, error parsing, project switching) | [reference index](../reference/plugin-api.md), [`plugin-observability.md`](plugin-observability.md) |

### 5.2 Registration reaches the same registries

**Registration is into the *same* registries, never a parallel plugin registry.** Boot assembles `EventBus`, `CommandRegistry`, `ModeRegistry`, `ServiceRegistry`, `CompletionRegistry`, `PickerRegistry`, `ConfigRegistry` in `Editor::boot`, and native subsystems contribute into them through one abstract surface: the `SubsystemBoot` trait (`lattice-mode`, implemented by the host's `BootContext`). Each native subsystem installs through a single call (`lattice_lsp::install(&mut boot)`, …). `SubsystemBoot` exposes `commands_mut` / `modes_mut` / `register_service` / `service` / `inbound` / `wake_on_event` / `tick_callback` / the event bus — the complete generic contribution vocabulary.

**A plugin is just another subsystem that installs through the same `install(boot)` seam.** The plugin host walks each loaded component's declared contributions and, for each, wraps the WASM export as the corresponding `Arc<dyn Trait>` and calls the existing insert path. No new registry, no new contribution vocabulary — the acid test (a new plugin adds ZERO `Editor::` methods) holds because plugins reach exactly the surface native subsystems reach. (Register and look up services with the *same* `T`; see the `ServiceRegistry` Arc/TypeId note in `subsystem_boot.rs`.) The per-seam insert paths:

- **Picker:** `PickerRegistry::register_generator(Arc<dyn PickerSourceGenerator>)`.
- **Completion:** the `pub(crate) insert_*` seam that takes `Arc<dyn Trait>` + explicit `SourceLocation`; the public `register_*` takes `impl Trait` (monomorphized) and is not reachable by a dyn plugin wrapper.
- **Grammar/command:** the `pub(crate) insert_*` path with a host-constructed `SourceLayer::Plugin(id)` (§4.1). The guest never supplies its own provenance.
- **Events:** the host fills `SubscriptionTarget::Plugin { plugin, handler, sink }`. The `sink` is a **type-erased** `Arc<dyn Fn(Event) -> bool>` (`lattice_runtime::PluginEventSink`) the plugin host builds over its own `futures` mpsc, so the bus stays channel-agnostic (no plugin-host dependency in `lattice-runtime`). The bus calls it in the lock-dropped dispatch phase so a slow handler never delays the publisher or another subscriber; a `false` return prunes a closed sink. A per-plugin `EventActor` drains the channel off the keystroke path and drives the guest `on-event` export. A guest subscribes with a self-chosen `handler` id (the grammar `callback` precedent); the declarative filter crosses, and a custom predicate is the guest filtering inside `on-event`. A component trap taints its instance, so a trapping plugin's later deliveries also fail — the guarantee is cross-plugin and host isolation.
- **Modes:** `ModeRegistry::register(Arc<dyn DynMode>)`. Each plugin mode also gets an auto-generated `:<mode-name>` toggle ex-command, built by the helper boot uses for native modes (`mode_toggle_ex_command_spec`) and registered under `SourceLayer::Plugin(id)`, so unload reverses it. A plugin mode is togglable and shows in completion / `:describe-*` / `:list-*` exactly like a native one.
- **Config:** `ConfigRegistry::register_with_typeid::<T>`. Option **values round-trip as strings** (the `OptionType` `parse`/`format` contract), so the config WIT carries only `name + string-value + type_label + default-string` and the host synthesizes the `OptionType`. Options register into the store core options live in, so `:set`, `:describe-option` and `:customize` treat them uniformly.

**The command and mode registries are runtime-mutable and read *live*.** Both are `arc_swap::ArcSwap` handles: a plugin's contributions RCU-drain into them at load and reverse on unload. Every consumer reads the live handle, so a plugin's contributions are visible everywhere native ones are — the dispatcher, `:`-command-name completion, and every introspection command. Completion caches its candidate list, so `CommandRegistry` carries a `generation()` counter bumped on every register/unregister and the `:`-command generator keys its cache on it. A plugin-contributed command or mode is indistinguishable from a native one at every user surface.

> **Standing-rule check (mode ownership):** every seam keeps *both* the contribution (spec/keymap) *and* the handler body with the plugin that owns it — the host stays a thin bridge exposing generic primitives. No `Editor::do_<plugin_x>` method, no new `Action` variant per plugin.

### 5.3 Seam design rules

Rules the seams share. Each was settled by a real failure or a real fork; the per-entry history is in the slice plan.

**Every seam that spawns its own Store must be handed the config registry.** `new_store` starts with `config_registry: None`, and a guest calling `config.get-option` / `set-option` from a seam that was not handed one hits a `warn!` and a no-op return: nothing traps, nothing surfaces, `:set <opt>?` keeps reporting the compiled default, and the symptom is "my config does not apply" behind a working-looking plugin. Every seam whose guest can touch an option takes `config: Option<&Arc<ConfigRegistry>>` and sets it on the store before driving any guest export (`config`, `context`, `transient`, `grammar` via the trampoline, `events`). A test for a new seam that exposes `config` must set an option through it and read the value back off the *live registry*, not merely observe that the guest call returned.

**Host-side service, not guest WASI, whenever a synchronous seam can reach it.** A grammar action runs on the sync linker, where `wasmtime-wasi`'s sync shim blocks on a runtime internally and panics on a thread already inside one: a guest `remove_file`, `read_file` or `wasi:random` call works on an async seam and takes the plugin down on the grammar seam. So file reads/deletes, UUID minting and the like are `host-services` functions. A test for one must run it *through the sync trampoline*; a test from an async seam passes against the broken implementation.

**A new function on `host-services`, not a new interface.** A component's import set is fixed for the whole artefact and must resolve on *every* linker it is instantiated against, including the sync grammar one. A new interface is a new import each world must declare and both linkers must wire, and a miss fails the *whole component* at instantiation rather than degrading one seam. `host-services` is already imported and wired everywhere, so the function-name prefix buys structural impossibility where a separate interface would have bought a nicer name.

**Gated or ungated by what it reaches.** A call that names a path or reaches a resource is gated on the matching capability. A call that names neither — `local-utc-offset-seconds`, `new-uuid`, `host-platform` — is ungated, because gating it would make a plugin with no filesystem grant render every timestamp in the wrong zone or fail to give its own records identities. Environment facts are resolved per call, never cached (a DST boundary or a changed system zone must take effect in a session left open overnight).

**Degradation posture: an unwired or ungranted call answers honestly, never traps.** Unwired contexts answer `0` / `none` / empty and log; an ungranted `state:write` gets `err` naming the capability. The exception is a value that is *written* into the user's data (a minted id): that returns `result`, never a degraded value, because an empty string written into a file outlives the session and nothing would say so. Never a panic either — a host function unwinding through wasm frames aborts the process.

**Function or effect case: pick by when the answer is needed.** An `effect` case is host-applied after the guest's action returns; a `host-services` function runs *during* the action. Pick by that: `invoke-command` is an effect because "delete the draft only once the entry is filed" must run after a write whose failure stops the batch; `can-write-file` and `clamp-position` are functions because the guest needs the answer *before* it decides what to return. New cases and record fields are appended last, so existing indices do not move, and optional fields default to the previous behaviour.

**An effect that opens a buffer can seed it.** The `modes` seam is declaration-only, so a plugin mode has no `on_activate` hook to fill its buffer. `open-synthetic-buffer` and `open-buffer-at` therefore carry `content`, `cursor` and `activate-minor`: content applies before the buffer is shown (the first painted frame is the finished one) and is ignored when the buffer already exists (a re-open must not overwrite what the user typed); for a file it applies only when nothing is on disk. A guest can also `focus-buffer` a buffer it knows by id; a stale id is a `debug!` no-op because a buffer closing between action and effect is a race, not a guest bug. A picker opens pre-narrowed via `open-picker-payload.query`, which wins over a live source's own initial query.

**Style crosses as a name, not a style value.** A `Style` is a closed enum plus an interned element id and neither crosses an ABI. Picker `display-spans` and a conceal rule's `slot` carry a *slot name* resolved host-side: builtin categories first (a plugin cannot redefine `keyword` editor-wide), then the theme registry — the same vocabulary and active colourscheme as the buffer. Spans are validated at the boundary and an invalid one (including a non-UTF-8-boundary offset) is **dropped, not clamped**: clamping paints a run the guest never asked for, and slicing mid-codepoint would panic.

**Durable storage is scoped by manifest id, not by instance.** There is no single guest instance — each seam builds a separate `Store` with separate linear memory — so state "kept in the guest" is N drifting copies, each internally consistent. The host holds one `PluginStore` per manifest id and hands the same handle to every `PluginState`; `store-generation` is the host-side freshness signal for one-writer/many-readers. Keys are opaque bytes under guest-chosen strings and are never paths (so there is no traversal to defend). Gated on its own `state:write` capability, because it answers a different question than `fs:write` (reach over the user's files). Failure policy: temp-file-and-rename, a schema version that refuses an older shape, a size cap that clears wholesale, degradation to *empty* on any corruption, never to a partial read. Writes are not left to `Drop` (process-wide runtimes are `static` and never dropped): a change is written when the last write is at least a second old, and the binary flushes on exit.

**Directory watch is a watcher, not a save hook.** The corpus a plugin indexes is edited from outside lattice (another editor, `git pull`, a sync daemon); a save hook sees none of that and the symptom reads as data loss. Gated on the same `fs:read`/`fs:write` grant `walk` checks. Delivery is the `files-changed` arm of `event` on the plugin's own actor, off the keystroke path; the event carries the host-issued plugin id and the actor drops any batch not its own (the bus is a broadcast, a watch is a capability). Each watch owns one thread that coalesces a 300 ms quiet window into one deduplicated batch; the batch cap bounds event size, not coverage (an over-large burst spills into the next batch rather than dropping paths). A watch lives on the guest's `PluginState`, so unload, quarantine and channel close each stop it with no teardown wiring. A removal is reported as a change. A watch that cannot be armed is a typed `Err` naming which refusal happened (outside the grant, no bus on this seam, missing path, platform refusal); the plugin degrades to indexing on boot plus explicit resync.

**Periodic wakes live on the events actor.** `wake-every(ms)` / `cancel-wake` / `on-wake` let a plugin whose display changes without the buffer changing say so, without waiting for the next keystroke. A wake is a future on the actor's `FuturesUnordered`, so it inherits the actor's budget, quarantine and abort teardown, and is structurally unreachable from the keystroke path (`events` is not on the sync linker). A trapping `on-wake` quarantines exactly as a trapping `on-event` does. The timer is *injected* (a `Sleeper` trait object the loader supplies) because the crate owns no runtime; an unwired harness answers `0`. Rejected: a host-owned scheduler thread (extra thread and teardown story) and a real `tokio` dependency (breaks the no-runtime invariant for one function).

**Host jobs: a request, not a call.** Any host-service whose work outlasts the call returns an id and works on its own thread; the outcome is the `job-finished` arm of `event` (with coalesced `job-progress`/`job-output`), addressed to the requesting plugin. A blocking call would run on the dispatch thread from the grammar seam and outlive the per-call budget from any other. There is one event vocabulary for every kind of job (an arm per job kind would spend an ABI generation each); exactly one `job-finished` per id, a cancelled job included. The cancel-on-drop guard lives on the starting `PluginState` (unload and quarantine stop the job); `cancel-job(id)` goes through a process-wide table scoped by the plugin's *job owner* (one number per plugin name), because the cancelling instance is routinely not the starting one. A job started from `register-events` is held until its subscriptions are on the bus. Full rationale: [`lighthouse.md`](lighthouse.md). The concrete jobs:
- **Download** (`http-download`): enforces the `net:http:<host>` grant. Refusals a manifest can fix are synchronous; redirects are followed by the host, one grant-checked hop at a time, exact host match, `https` only bar loopback. The body streams to `<dest>.part` while hashed and is renamed only on a matching SHA-256, so "the file exists" implies "it was verified".
- **Unpack** (`extract-archive`, `set-executable`): an archive is untrusted input, confined three ways (relative path with no `..`; nothing written *through* a symlink an earlier entry made; a symlink's target inside the tree). All-or-nothing via a sibling `.part`.
- **Subprocess** (`spawn-process`): enforces `proc:spawn`. No shell: argv is passed as given. A cancel signals the process group, so grandchildren die.
- **Output buffers** (`output-append` / `output-status` / `output-reset`): a bounded per-name ring owned by plugin *name* (stable across reload) that `plugin-output-mode` tails off-thread; no capability.
- **Language servers** (`register-server`): gated on `proc:spawn`, not the `LSP` editor capability, because registering is spawning at one remove. The host does not depend on `lattice-lsp`: the seam forwards to a `LanguageServerRegistrar` service the LSP subsystem registers. The registration is a guard on the guest's `Store`, so it is withdrawn with the instance and a guessed token cannot withdraw another plugin's server.
- **Host facts** (`host-platform`, `data-dir`): the host-side path checks accept anything under the plugin's own data directory with no `fs:` capability — no new reach, since WASI already mounts it writable.

**A plugin picker source can supply rows with identity.** `raw-candidate` carries `display-spans` because a row that is not a line of a file (an org-roam node title) has nothing for the host to re-derive styling from.

**Completion: the round is a fan-out, and the guest decides applicability.** The host spawns one task per enabled async source; each reports independently and each round *replaces* only its own sender's rows, so a fast source never waits on a slow one. LSP is one participant among N, and its preconditions drop LSP from a round, not the round. `generate-context` carries `line-before-cursor` and `language` alongside `prefix`; a source that fires only in certain syntax decides for itself and declines with `ok([])`, never `err` (an `err` is logged as a broken source). `raw-candidate.insert-text` is what lands on accept when it differs from the matched `text`, and `accepts-non-word-query` keeps the popup alive past a space. The replacement region `[anchor, cursor]` is host-computed and a source cannot widen it; a source that means to replace more must check `line-before-cursor` and decline otherwise.

**Multibuffer views: two input models, because they are different cost models.** A plugin declares N views (each its own `id`, `buffer-name`, `view-mode` and input model) and the host registers an opener per declaration. Pick by whether answering requires reading many files' contents:

| | discovery | who reads the file | guest capability | ordering |
|---|---|---|---|---|
| `pull` | the guest already knows (an index, a computed set) | nobody, or the guest under its own grant | `fs:read` only if it wants text | the guest returns FINAL order |
| `scan` | the host walks by the extensions the scan sources declare | the host, once, handing over text **+ tree** | **none at all** | the host stable-sorts on the guest's `sort-key` |

Ordering differs because of *who can see the whole set*: a scan guest holds one file and cannot know where its rows interleave; a pull guest computes the entire set in one call, and forcing a key on it would lose non-numeric orderings. The scan model's advantage is measured: reading and parsing once buys the guest a 1–2 ms parse for a 217 ns copy (`benches/agenda_scan_input.rs`) and needs no filesystem capability; `pull` for a scan-shaped question costs a capability and ~50 µs/file of boundary traffic. The host keeps the buffer, excerpt machinery, walk, batched reads, sort, group runs, and the capability gate on every path an excerpt names (authorised against the plugin's `fs:read` grant, symlinks resolved first). Whether a view is the right shape at all: *do you act on the rows in place, or do you go somewhere?* In-place edits propagating to source is a multibuffer; "take me there" is a picker. Design: [`plugin-multibuffer-views.md`](plugin-multibuffer-views.md).

### 5.4 Plugin-API introspection catalog

The WIT package *is* the plugin API. Rather than re-document it by hand, a **derived catalog** answers "what CAN a plugin do" for in-editor users (`:describe-plugin-api`) and plugin authors (the generated reference). The contract:

- **Single source of truth = `wit/`, parsed at build time.** A `wit-parser` build step walks the package into a `PluginApiCatalog { interfaces, worlds }`; each `ApiInterface` carries name + doc + functions. The catalog cannot drift from the interface it documents. Runtime component reflection was rejected: it needs boot-wiring and only sees *loaded* plugins, not the static "what's possible" surface.
- **Two fields the parser cannot infer, host-authored:** *direction* (`GuestExport` / `GuestImport` / `Both` / `TypesOnly`, world-derived and descriptive only, since `use foo.{ty}` is indistinguishable from a callable import) and *capability* (`Fs` / `Net` / `Proc` / `None`, one annotation row per interface; a test asserts the annotation covers *every* parsed interface, so a new seam forces a deliberate capability decision).
- **Crate placement = a wasmtime-free leaf `lattice-plugin-api`.** `wit-parser` is a build dependency, so `lattice-host` depends on the catalog for the introspection ex-commands without pulling the WASM runtime into the host — the no-per-frame-WASM invariant (§7) is preserved structurally. The test-only `trampoline-fixture` world is excluded from the catalog.

---

## 6. Capability & security model

- **Manifest-declared capabilities.** Each plugin ships a manifest declaring requested capabilities: `fs:read:<prefix>`, `fs:write:<prefix>`, `net:http:<host-allowlist>`, `proc:spawn`, `state:write`, plus editor capabilities via the existing `CapabilitySet` (`Mode::required_capabilities`). See [`plugin-manifest.md`](plugin-manifest.md).
  - **WASI-layer enforcement covers filesystem only.** Each `Store`'s `WasiCtx` is built from the grant's `fs:*` preopens (data dir writable + each granted prefix at its declared perms); a path outside the grant is unreachable because WASI has no ambient authority. `net:http` and `proc:spawn` ride the `CapabilityGrant` as metadata and are serviced (allowlist-/tier-checked) by the capability-gated `host-services` calls, which read the *same* grant. Enabling raw `wasi:sockets` or subprocess spawning for those grants would leak authority the host-services check exists to contain.
  - **`~` in an `fs:` prefix expands at parse** (through `lattice_core::home::expand_tilde`; a Windows host resolves `%USERPROFILE%`). A grant is matched by prefix against a *canonicalized* target and `~/org` canonicalizes to nothing, so an unexpanded tilde does not narrow a grant, it voids it — and the refusal ("outside the plugin's granted paths") reads exactly like a capability the user never declared. `~user` is left verbatim rather than expanded against the running user's home, which would silently grant a path the manifest never asked for.
- **`HOME` is the one environment variable a guest gets.** Otherwise the WASI context is import-free — no stdio, no `PATH`, no `USER`, no shell. `HOME` is supplied because a guest reads *path options the user wrote* (`org.roam-directory = "~/notes"`) and with no environment cannot expand the tilde: the path reaches the host verbatim, resolves to nothing, and the feature reports an empty corpus. This concedes no authority — `HOME` is a string, knowing a path does not mount it, and every filesystem access still goes through the preopens.
- **Per-plugin data dir.** `${XDG_CONFIG_HOME}/lattice/plugins/<plugin-name>/data/` is mounted — beside the plugin itself, never inside an install prefix (see [`plugin-data-location.md`](plugin-data-location.md)); writes outside it require an explicit broader grant.
- **Trust tiers.** *Bundled* plugins inherit the editor's trust (capabilities pre-granted at build time, no prompt). *User-installed* plugins prompt for consent on first install. Unbound `proc:spawn` is bundled-only: user plugins ship pre-built binary recipes, not source-build spawn paths. The option-bound form `proc:spawn:{<option>[:<field>]}` ([`org-babel.md`](org-babel.md) §4) is granted at either tier: it permits exactly the programs the user listed in the plugin's own option, compared as written, re-read on every grant computation, reloading the plugin when the option moves, and closed to the plugin's own `set-option`.
- **Only the user's own configuration decides a plugin's reach.** The options a grant follows, and the switches the loader follows for a plugin's default modes (`<id>.enabled`, each `mode_gates` option), are set from `lattice.toml`, `init.rs` and `:set`, never from a project's `.lattice/config.toml`. A project file arrives with a cloned repository; were its `org.babel.languages = [{ command = "sh" }]` honoured, opening the clone would choose what the user's plugins may run. The config registry keeps the project file's values as their own held source (`HeldSource::ProjectFile`), so refusing one leaves the user's value beside it intact, and `grant_for` names the protected options to the registry (`refuse_from_project`) before it reads any. A project value for one is not read for the grant, not applied when the option registers, and refused with a warning naming the key when the file is read again. The same names sit in the `GrantGuard`, so a plugin cannot set them either, and `enable-mode` / `disable-mode` answer only to the config authority.
- **Keymap write-gate.** `KeymapCapability::MinorMode` permits writes only to `KeymapLayer::MinorMode(_)`/`Buffer`, denies `Builtin`/`MajorMode`/`User`. A plugin cannot shadow universal vim grammar.
- **Provenance is host-issued.** No public API accepts a `SourceLocation`; the host stamps `SourceLayer::Plugin(id)` for every plugin contribution. A plugin cannot forge a builtin/user provenance.
- **What a plugin names for the host to run is gated.** An effect loses its provenance at the boundary by design (§4.4), so a command it names would run with the user's whole authority and make every grant decorative (`invoke-command { id: "shell-command" }` with no `proc:spawn`; a `set` that moves an option a grant follows; a command whose *name* is ex syntax such as `g/x/d`). The check therefore lives where the plugin is still known — `EffectAuthorizer`'s `CommandGate`, built from the instance's grant, the editor's `CommandRegistry` and the `GrantGuard` — and covers every place a plugin names a command: `invoke-command`, `confirm`'s `yes-action`, `open-prompt`'s `on-submit-action`, `open-picker`'s `fill-action`, a code action's `otherwise`, a picker row's routing and accept outcome, a picker's `delete-command`, a transient row. The rules:
  - **Default closed.** A plugin may name its own command, a command another plugin lists in its manifest's `exported_commands`, or a native one its owner opened (`CommandRegistry::allow_plugin_invocation` — `llm`, whose tool calls ask the user first, and the agenda's view-mode toggle). A native command that forgets to say is refused with a warning, never silently reachable. "Its own" is by manifest id, not by the `SourceLayer::Plugin(id)` a command carries: that id is the registering *instance's*, and one plugin's seams are separate instances. The host records instance → plugin wherever plugin commands are registered, in the `GrantGuard` (`attribute_commands`); a command whose instance has no recorded owner is nobody's to call.
  - **Names, never lines.** A registered name, or an ex alias of one (`terminal`, `Tree`), resolved by `CommandRegistry::resolve` on both sides: the gate checks the command the name resolves to, and `Editor::invoke_command_named` runs *that* command with its args parsed as its args (`excommand::parse_named`), never as a line, so the check and the run see the same command. No `ex:` guess, no line syntax.
  - **A command whose arguments are a program.** `:terminal` and `:tabterminal` are opened bare (`allow_plugin_invocation_spawning`, `PluginAccess::SpawnsWithArgs`): without arguments they open the user's own shell, which `spawn-terminal` already lets any plugin do; with arguments they run them, so the gate asks for `proc:spawn`, as `spawn-terminal` with a command line does. Where the plugin does not say what the arguments will be (a prompt's answer, a picker row's), they count as some. The viewers (`ex:filetree`, `ex:oil`, `ex:messages`, `ex:help`, `ex:lsp-log`, `ex:lsp-trace-log`, `ai-log`) are opened outright: each opens a buffer a plugin can already ask for by effect.
  - **Options and programs.** `set-option` / `set-local-option` / `set-global-option` naming an option the `GrantGuard` holds — by name, by `no`-form, or by an alias the plugin registered — is refused. A `spawn-terminal` with a `cmd-line` needs the unbound `proc:spawn`.
  - **`init.rs` is exempt** — it is the user's own code.
  - **Not gated: a mode's keymap bindings.** They name a command with no arguments and fire on the user's key, so they cannot hand `shell-command` a command line. Revisit if bindings ever carry args.
- **Posted effects are an allowlist.** `post-effects` arrives unprompted, so it carries only what a background result needs — `apply-edit`, `write-to-file` (still under `fs:write`), `track-range` / `untrack-range`, `open-synthetic-buffer`, `echo` — after the command gate. Anything else is a warning naming the variant, and ends the batch.
- **A project's links do not lend another grant.** A path spelled inside a `{project}/<dir>` grant's directory is judged by that grant alone, in every gate (read, list, make-dir, write, delete, and a posted write). A repository can commit `.lattice/layouts` as a link to `~/.config/lattice/layouts`; checked against all of the plugin's grants, a write through it would pass on the `{config}` grant, and a project's layout would land among the user's own, which run their commands without asking. The plugin still reaches that directory by its own name. `CapabilityGrant::project_link_escapes` is the check.
- **A deferral is the plugin's own, by address.** `host-services.defer` lets a command hand work it must not do on the keystroke (a file write on a slow disk can outrun the grammar seam's wall-clock budget, and would hold the key while it ran) to the plugin's own `on-event`, as `event.deferred(payload)`. The host publishes it addressed to the plugin's job-owner number, which all its seam instances share, and the delivery actor drops it at every other plugin, as it drops another plugin's job events. No plugin can publish one (`emit-event` makes `event.plugin`, which is broadcast and carries no sender), so a handler that acts on its deferrals acts only on what it handed itself. A broadcast plugin event was the rejected alternative: any plugin could forge a request another acts on.
- **Reading a buffer back is gated on the plugin's own modes.** `buffer-text` hands over a whole buffer's text (the read a job's result needs from `on-event`, which has no `document`), but only while a mode that plugin registered is active on that buffer. The host records which plugin registered each mode (only for a mode the registry accepted, so declaring another plugin's id buys nothing). Any other buffer, a closed one, or a host with no active-modes query wired is `none`.

> **UX (higher court):** capability prompts are the one place plugins touch consent UX; they must be legible ("git-gutter wants: read files under this repo") and never block boot — a denied capability degrades the plugin gracefully, it does not fail the editor.

---

## 7. Performance contract & CI gates

The budgets (`design.md` §5.5.2), each gated in CI with a ratchet that only moves down (`lattice-plugin-host/tests/perf_ratchet.rs`, benches in `benches/`):

| Call class | p50 | p99 |
|---|---|---|
| Typed host function call | < 100ns | < 500ns |
| Grammar-extension round-trip | < 1μs | < 5μs |
| Status / gutter segment update | < 10μs | < 50μs |
| Picker filter pass per item | < 500ns | < 2μs |
| Major-mode event handler | < 50μs | < 250μs |

Plus the cold-start budget (50 plugins < 30ms; first-paint plugin work < 5ms).

**Open gap — the picker row is un-gated.** No ratchet drives the guest→host picker path: the one that did went away with the original picker validation plugin and was never re-pointed at the surviving `tests/fixtures/picker-guest`. The other rows gate in `perf_ratchet.rs`. Re-pointing a ratchet at `picker-guest` is the fix.

The **no-per-frame-WASM rule** is absolute: the renderer never calls into a plugin on the UI tick. Plugins compute on triggers; the renderer reads cached results (the same rule that governs `gutter_decorations` — the host builds the decoration snapshot off the render path and the renderer reads per-line values).

---

## 8. Lifecycle & error handling

- **Activate / deactivate** are the `plugin` world's two lifecycle exports (`plugin.wit`, mirrors `design.md` §9.4). `on-event` is not part of it: it is exported by the `events-plugin` world (`events.wit`), which a plugin opts into by subscribing.
- **Crash isolation.** A trap (panic, fuel exhaustion, epoch deadline, capability violation) kills only the offending Store's task, fires `PluginCrashed { plugin }` on the event bus, and quarantines the plugin (no auto-restart). The editor, actor, other plugins, LSP, and UI are untouched. This is the `design.md` §7.5 "plugin crashes mid-render" contract applied to all plugin work.
- **Graceful degradation everywhere:** unknown-source / init-error → echo, picker stays closed; grammar apply trap → motion is a no-op, logged; event handler fuel-exhaust → skipped, save/quit proceeds; capability denied → plugin loads with reduced function + a notification. Never a panic on the hot path, never a silent swallow.
- **Teardown reverses every contribution by provenance.** On unload the host RCU-snapshots the command / mode / picker / decoration registries and reverses this plugin's entries. `CommandRegistry::unregister_plugin(id)` runs **unconditionally** — it removes every `SourceLayer::Plugin(id)` command in one pass (grammar contributions and the `:<mode>` toggle ex-commands), with no per-seam "did I register a command?" gate: the provenance *is* the token. Modes reverse via `ModeRegistry::unregister` + their gated keymap layer; options / subscriptions / picker + decoration sources by their returned tokens. Every reversal is idempotent, so a double-unload (or unload after a partial crash) is safe.
- **Reload.** The host supports instance teardown + re-instantiate (guard-`Drop` semantics model mode teardown). This is the hook `init.rs` reload ([`config-and-init.md`](config-and-init.md)) and the plugin manager ([`plugin-manager.md`](plugin-manager.md)) consume; plugin-defined modes reload with it.

---

## 9. Reference validation: the picker-source seam

The picker seam is validated by the `picker-guest` fixture (`crates/lattice-plugin-host/tests/fixtures/picker-guest`) and, in production, by the bundled `project` plugin's project picker (`plugins/project/src/picker.rs`). Both register a picker source through the `picker-source` WIT interface and exercise component instantiation, the owned-snapshot projection (§4.2), the async result carrier (§4.3), the typed `PickerAcceptOutcome` (§4.4), and MRU-for-free (the MRU pipeline keys off `RoutingPayload` identity regardless of source origin). **Success = a WASM-registered source behaves exactly like a native one, and every picker test plus the overhead benches pass with zero host changes.** If any primitive is painful to write, the WIT needs to grow (`design.md` §5.5's second principle: the API grows from real plugins).

---

## 10. Testing strategy (four-artefact discipline)

- **Unit:** WIT type round-trips (native ↔ WIT record ↔ native), capability-set enforcement, fuel-exhaustion trapping, cache-key invalidation.
- **Integration:** a WASM picker source (`picker-guest`) end-to-end through `Editor::boot` — register, open, filter, accept, MRU-record — asserting parity with the native picker's tests.
- **Bench (CI-gated ratchet):** every row in §7, plus cold-start with N synthetic plugins. Runtime-responsiveness coverage (not just throughput): assert plugin work lands on the multi-thread runtime, never the `current_thread` actor.
- **Property/fuzz:** malformed component bytes, malformed WIT payloads, adversarial fuel/epoch timing — the host must reject/quarantine, never crash.

---

## 11. Rejected alternatives

- **A second in-process scripting language (Lua/Scheme/Rhai).** Doubles the API surface and binding maintenance, splits the ecosystem into "plugin-shaped" vs "script-shaped." Rejected on paramount #2 (`design.md` §10). One substrate, one toolchain.
- **Per-frame WASM (renderer calls plugins on the UI tick).** Direct paramount-#1 violation; forbidden by `design.md` §5.5.2 rule 7. Plugins emit data, the renderer reads it.
- **Copying the rope across the boundary.** Violates paramount #1 on large buffers; resource handles + slice callbacks instead (§4.2).
- **A generic opaque `effect` blob instead of mirroring the closed `Effect` enum.** Smuggles an untyped seam into the highest-risk area; rejected for a typed variant (§4.4).
- **A parallel plugin registry.** Would split every surface into native-vs-plugin code paths, violating "everything is a buffer / one dispatch." Plugins register into the *same* registries via the existing `Arc<dyn>` insert seams (§5.2).
- **Letting the guest supply its own `SourceLocation`.** Forgeable provenance; the host stamps `SourceLayer::Plugin(id)` (§6).
- **A single shared `Store` for all plugins.** Couples failure domains, serializes plugin CPU, breaks per-plugin capability/fuel scoping (§3).
- **Async grammar.** Would break operator∘motion atomicity and synchronous dot-repeat/macros; the grammar seam is the one bounded synchronous-on-keystroke seam (§3, §4.1).

---

## 12. Deferred

Genuinely open. Each gets its own design fragment when it is taken up.

- **WIT stability and the post-1.0 freeze policy.** The WIT was to stay unstable until at least three real plugins had exercised it (`design.md` §15 Q7). That bar is cleared — six bundled plugins and org — so the WIT now changes under a versioned plugin API: a breaking change bumps the crates and the WIT package, and a build-time ABI fingerprint makes the loader refuse a plugin built against another ([`wit-ownership.md`](wit-ownership.md)). It is still pre-1.0: a breaking change costs a version, not a deprecation cycle. When the WIT freezes, and what a post-1.0 break must do, is open.
- **Live-eval** (`*scratch:rust*` → `rustc` → dynamic load) — `design.md` §10.
- **Before-class event veto/mutation** — the native bus is observation-only, so a plugin sees events but cannot veto or mutate them.
- **Inline decorations** (`inline-decorations`: byte-range styling with the same producer/cache shape as `decorations`) — designed in [`plugin-inline-decorations.md`](plugin-inline-decorations.md), not built.
- **`ui` emit producer** — the `ui` seam is a type-mirror; a guest cannot yet emit status/gutter segments through it.

---

## 13. Open questions

- **The streaming-result WIT shape** — guest-push `result-sink` resource vs host-poll `next-batch` — is settled when a picker `Stream` path lands (§4.3).
- **Component-Model versioning policy** (`design.md` §15 Q7) — see §12.

Decided:

- **Live reload of plugin-defined modes** (Q9): reload tears down and re-instantiates the instance, and modes reverse by provenance (§8), because the teardown is idempotent and keyed by the registering id.
- **Tree-sitter query API shape** (Q15): the `tree-sitter` seam compiles a query once and runs it with host-side predicates, reusable across snapshots, because that keeps parsing and caching host-side ([`plugin-treesitter-seam.md`](plugin-treesitter-seam.md)).
- **Async-task host primitive** (Q16): long-running host work is a host job (a request returning an id, outcome as an event), not a guest-visible `spawn-task`, because `host-services` is on the synchronous linker too (§5.3).
- **AOT cache invalidation key** (Q17): wasmtime's built-in module cache owns the key (§3); the WIT ABI fingerprint covers plugin-vs-host drift.

---

## 14. Cross-references

- Spec: `design.md` §3.1 (core/plugin split), §5.5 (subsystem), §5.10 (events), §5.12 (config), §9 (WIT sketch), §10 (tiers), §11 (layout), §13 (roadmap), §14 (risks), §15 (open Qs).
- Exercised trait seams: `lattice-picker/src/source.rs`, `lattice-completion/src/{traits,candidate,registry}.rs`, `lattice-grammar/src/{registry,dispatcher,command,effect,args,source}.rs`, `lattice-runtime/src/events.rs`, `lattice-mode/src/{mode,contributions,services,registry}.rs`, `lattice-keymap/src/{trie,registry,contribution}.rs`, `lattice-config/src/{registry,option}.rs`.
- Boot composition + subsystem-install seam: `lattice-host/src/editor_boot.rs` (`Editor::boot`), `lattice-host/src/boot_context.rs` (`BootContext`), `lattice-mode/src/subsystem_boot.rs` (`SubsystemBoot` — the surface plugins install through). See [`boot-composition.md`](boot-composition.md).
- Generated seam reference: [`docs/dev/reference/plugin-api.md`](../reference/plugin-api.md).
- Slice sequencing: `docs/dev/operations/slice-plans/archive/plugin-host.md`.
