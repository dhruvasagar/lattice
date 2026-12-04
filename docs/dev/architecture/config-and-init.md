---
summary: "The configuration + init lifecycle: lattice.toml and init.rs as two front-ends, init.rs loaded before every user plugin, plugin config deferred via typed plugin-lifecycle events (with-eval-after-load), and the available-vs-enabled minor-mode model. Replaced the init.rs-as-async-discovered-plugin lifecycle."
related: [init, config, plugin, events, modes, lifecycle, enable-mode, plugin-loaded]
---

# Configuration & init lifecycle

How a user's configuration reaches the editor, and — the load-bearing part —
how config that targets a **plugin not yet loaded** still applies at the right
time. This fragment settles the init.rs lifecycle, the plugin-lifecycle event, and
the available-vs-enabled minor-mode model as one coherent story.

> **Status:** built. `init.rs` loads before every user plugin, awaited, and
> plugin-lifecycle events drive deferred config. It replaced the earlier
> arrangement where `init.rs` loaded async, after other plugins, like any
> discovered plugin. Slice plan: [`../operations/slice-plans/archive/config-and-init.md`](../operations/slice-plans/archive/config-and-init.md).

## 1. Why — two problems

**P1 — Config authority + lifecycle.** `init.rs` is the user's config, not a
third-party extension. Loading it through the async plugin-discovery path (after
boot, after other plugins) means its config races a live editor — a mode
activates a frame late, an option flips after a subsystem already read it. The
re-activation complexity this forces is a *symptom*.

**P2 — Config precedes the plugin it configures.** The vim/emacs muscle memory is
to configure a plugin *before* it loads — `let g:plugin_x = 1` / `(setq …)` /
`(with-eval-after-load 'pkg …)`. An **imperative** call (`enable-mode("auto-pair-mode")`)
has nowhere to land if auto-pair isn't loaded yet. This is the crux; it defeats a
"init.rs pokes live state" model.

## 2. The model — init-first, event-deferred, reactive

`init.rs` loads **before any user plugin**, does **immediate** config for
targets that exist (native options, builtin keymaps, custom commands), and
registers **deferred** handlers for targets that don't exist yet — keyed to a
typed **plugin-load event**. When a plugin finishes loading, its `plugin-loaded`
event fires and the matching handlers run, calling the plugin's now-present APIs.

```
[core services up] → [core plugins] → [init.rs, awaited]  → [first render]
                                         · immediate: set-option, keymaps  │
                                         · deferred:  on-plugin-loaded ─┐  │
                                                                        │  ▼
[user plugins load ASYNC, off the boot thread, never blocking] ────────┘ each finishes →
      org, a git-gutter, …                                       Event::PluginLoaded{name}
                                                                     │
                                                                     ▼
                                              matching deferred handler runs →
                                              enable-mode / set-option / bind-key
```

This is `with-eval-after-load` / vim's lazy autocmd, built on the event bus the
design already unifies (§5.10, "hooks ≡ autocmds ≡ typed event subscriptions").
The handler **calls APIs, never `:` command strings** (`event-handlers-call-apis-not-commands`).

> **Diagram names are conceptual — the literal API is the seam modules.** Above,
> `set-option` / `enable-mode` / `on-plugin-loaded` name the *operations*, not
> function names. In real `init.rs`: immediate config is `config::set_option(…)`
> in the `register_options` export; a deferred handler is a `PluginLoaded`
> subscription in `register_events` + a `match` in `on_event` calling
> `modes::enable_mode(…)` / `config::set_option(…)`. See §6's example and
> [`../../user/init.md`](../../user/init.md).

**Why this is the right shape:**
- **Async plugin loading is preserved** — plugins still load off the boot thread;
  `init.rs` registered handlers and returned. The first frame is never blocked on
  a plugin's cold-start (the plugins.md principle survives).
- **P2 dissolves** — the handler runs *when the plugin loads*, so every call hits a
  present target. (Plain option values written in `lattice.toml` for a plugin not yet
  loaded do not need a handler: they wait in the held layer, §4.1.)
- **Graceful by construction** — a plugin that fails or isn't installed never fires
  `plugin-loaded`, so its handler never runs. No error path to write.
- **init.rs is clean** — immediate config at top level, deferred config in
  `on-plugin-loaded` handlers. The emacs init.el shape exactly.

## 3. Boot lifecycle + ordering (the one constraint)

`init.rs` MUST load — and its subscriptions register — **before any user plugin**
fires `plugin-loaded`, or a handler could miss its event. The loader's install
sequence (`lattice-plugin-loader/src/install.rs`) is:

1. Core services up (event bus, the option / mode / command / keymap registries).
2. Apply `lattice.toml` (static values) into the config registry; options of
   plugins not yet loaded are held (§4.1). Its `[plugins]` declarations are lowered
   into the `require` queue.
3. Load the **core plugins** (prebuilt runtime root, `Bundled` tier). They are
   enabled by a config option (`<plugin>.enabled`), not by `init.rs`, so loading them
   first is safe: no `init.rs` handler targets them.
4. Build `init.rs` if its source changed, then **load it**
   (`<config>/lattice/init/`) — runs its top level, registering immediate config +
   `plugin-loaded` subscriptions. Awaited before step 5.
5. Run the boot phase of `require`: this resolves, builds and **stages** the plugins
   `init.rs` and `[plugins]` asked for, without loading them.
6. Scan and load the **user plugins** (`<config>/lattice/plugins/`) async — each
   fires `plugin-loaded` on completion → the deferred handlers run.
7. Apply the `enable_mode` requests from `require`, then report any option value
   that no plugin claimed (`report_unclaimed_options`).

The invariant is that `init.rs` precedes every *user* plugin, so its subscriptions
cannot miss a user plugin's event.

`init.rs` still loads before the first render for its *immediate* config; its
*deferred* (plugin) config lands as each plugin's cold-start completes — an
**eventual-consistency** window (a frame or two, CLAUDE.md-sanctioned: "absent
then present", never a flicker of *wrong* state).

## 4. Plugin-lifecycle events (the new primitive)

`Event::PluginLoaded { name, id }` and `Event::PluginUnloaded { name, id }` —
mirroring the existing `Event::PluginCrashed` (enum variant + `EventKind` + the
WIT `event` / `event-kind` mirror + a `plugin-loaded` events-seam subscription).

**Contract:** `plugin-loaded` fires **after a plugin's full drain** — every seam
registered (its modes, options, commands all exist) — so a handler observes a
*fully-loaded* plugin. Published by the loader at `load_discovered` completion.
`plugin-unloaded` fires after teardown reverses a plugin's contributions (the
`:plugin-unload` / crash-teardown path), so a handler can tear down its own
dependent setup.

A general primitive: lazy-loading, per-plugin setup, and plugin dependency
ordering all ride it later — not auto-pair scaffolding.

### 4.1 `pre-plugin-loaded` — for options the plugin reads while loading

`plugin-loaded` is deliberately late: it fires once every seam has registered,
which is what makes a handler's target reliably present. That is the right
contract for *doing* something to a loaded plugin, and the wrong one for
*configuring* one — because a plugin may read its own options during the load
itself.

org does. `register-theme-elements` derives one theme element per TODO keyword
from `org.todo-keywords`, and `register-languages` generates a highlight-query
rule per keyword from the same option. Both run at load. A `plugin-loaded`
handler setting `org.todo-keywords` therefore changed a value that had already
been consumed, and every keyword past the compiled `TODO | DONE` default
rendered unstyled — the reported bug, with correct-looking config in the file.

Neither existing home could reach it. `lattice.toml` is applied on the boot
thread, before plugin loading (which is deliberately spawned off it), so an
`org.*` key names an option that does not exist yet. It is not dropped: a key in a
namespace nothing has registered is **held** (`awaits_plugin` in
`lattice-config/src/loader.rs`; `HeldSource` in `ConfigRegistry`) and applied when
the plugin registers the option. An option no plugin claims is reported at the end
of boot (`unclaimed_held`, `report_unclaimed_options`); an unknown name inside a
namespace that *is* registered is a typo and is reported at once. The held value
still lands at registration, which is after a plugin that reads the option during
load has read it — the case this event exists for. `init.rs`'s `register_options`
runs before user plugins by design. `plugin-loaded` runs after. The window
between "org declared its options" and "org read them" had no door.

`Event::PrePluginLoaded { name }` is that door.

**Contract:** fires **once per load**, after the plugin's `config` seam has
drained — so every option it declares exists and can be set — and before the
first seam that might read one. Delivery is **awaited**: the loader publishes it
via `EventBus::publish_awaited` and does not continue the load until every guest
handler has returned. It is the only event on the bus with that property, and
without it the handler would simply race the export it exists to precede — a
race that is invisible when lost, because the export produces a plausible wrong
answer rather than an error.

The seam boundary is enforced by `PluginSeam::drain_rank`, where `config` now
ranks strictly below `theme` and `language`. They previously tied, so the order
came from the stable sort — i.e. from the order a **guest-authored** manifest
happened to list them in, which is the class of invariant `drain_rank` exists to
remove.

`name` is carried rather than the event firing anonymously: the handler runs for
every plugin on the disk and must configure exactly one, and a handler that
cannot tell which plugin is loading is a handler that cannot be written.

**A wiring gap sat behind the ordering one, and it was the larger half.** The
`theme` and `language` stores carried no config registry at all, so `get-option`
inside those exports answered `none` regardless of ordering — org's keyword set
came from the compiled default by construction. `PluginHost` now stamps the
registry onto **every** store it mints (the `project` shape, set once at wiring)
rather than leaving it to each seam's spawn signature, which had been answered
correctly only for the seams somebody had thought about.

**The rule for `init.rs`, stated once:** set a plugin's options from
`pre-plugin-loaded`; do things that need the plugin fully loaded — `enable_mode`
above all, which needs the mode registered — from `plugin-loaded`.

## 5. Config front-ends + read discipline

`lattice.toml` (static option overrides, declarative) and `init.rs` (programmatic:
logic, loops, conditionals, keymaps, custom commands, deferred handlers) are two
front-ends over the SAME config registry — the "static settings stay declarative,
logic stays code, one toolchain" split (CLAUDE.md). TOML covers what it can
express; `init.rs` is the escape hatch. TOML may also declare **release** plugins
(`[plugins.<id>]`), lowered to the same `require` queue `init.rs` fills, so a
user with no Rust toolchain still gets plugins ([`plugin-toml.md`](plugin-toml.md)).
Both **set** option values through the
same path: TOML at boot, `init.rs` via the config-seam **`set-option`** (CI.7),
which wraps the `:set name=value` machinery (coerce + validate + `OptionChanged`).
Without `set-option`, `init.rs` could only *declare* options, not override values
— so it's load-bearing for the "two value-setting front-ends" claim.

**Read discipline (the plugin contract):** a config consumer reads its options at
**use time**, or **subscribes** to `OptionChanged` — it does NOT cache-at-load.
Because config may be applied around or after a plugin loads (a `plugin-loaded`
handler runs just after the plugin registered its options), a cache-at-load
consumer would miss it. auto-pair already complies (it reads `auto-pair.style`
per keystroke, not at load).

## 6. Minor-mode enablement — available vs enabled

The user, not the plugin author, owns which extension modes are live (the emacs
global-minor-mode model: a package *provides* `electric-pair-mode`; you *enable*
it). Today a plugin declaring `ActivationPolicy::Global` auto-activates on every
document buffer with no consent — wrong for a third-party contribution.

**Declaration ≠ enablement:**
- A plugin-declared minor mode is **registered but inert**. `ActivationPolicy` now
  describes only its *eligible scope* (where it applies *when on*), not whether it
  self-activates. `auto_activatable_minors` returns a minor iff
  `admits(major, kind) AND enabled(id)`.
- **Native modes are unchanged** — `ModeRegistry::register` auto-enables them
  (snippet / LSP / help stay first-party, intrinsic, on). A new
  `register_available` (used by `register_plugin_mode`) registers **without**
  enabling — so plugin modes are available-but-off.
- **`enable-mode(id)` / `disable-mode(id)`** (modes seam) flip enablement (RCU on
  the mode-registry handle). Called from an `on-plugin-loaded` handler in init.rs,
  or a future `:mode-enable`. **Only from init.rs**, the config authority: from any
  other plugin the call is dropped, since it would override the user's choice of
  which modes run (review, 2026-11-23; `plugin-host.md`, D1).
- **Re-activation:** because plugins load async *after* render, enabling a mode
  must activate it on **buffers already open** — bounded (O(open buffers) whose
  major admits it). The one piece of real machinery here; legitimate anyway
  (`:reload-config`, `:mode-enable` need it too).

> **Superseded for core plugins (2026-07-20, PM.3/PM.4).** auto-pair is now a
> **core plugin**: it ships prebuilt, is discovered at boot, and is enabled by a
> config gate — its manifest declares `default_mode = "auto-pair-mode"`, and the
> loader auto-registers `auto-pair.enabled` (default `true`) that turns the mode
> on out of the box. So auto-pair needs **no** `init.rs` to enable it; the user
> *configures* it (`config::set_option("auto-pair.enabled", "false")` /
> `"auto-pair.style"` in `register_options`) at the top level, and `:set
> auto-pair.enabled=false`
> toggles it live. Beyond the config gate, every registered plugin mode also gets
> the auto-generated `:<mode-name>` toggle ex-command (built by the shared
> `mode_toggle_ex_command_spec`, registered under `SourceLayer::Plugin(id)` by
> `drain_mode`), so `:auto-pair-mode` toggles it on the active buffer and it
> resolves in `:describe-command` / `:apropos` / `:`-completion exactly like a
> native mode. See [`plugin-manager.md`](plugin-manager.md) §7. The
> `on-plugin-loaded → enable-mode` pattern below remains the tool for **user**
> plugins with off-by-default modes (and for any deferred config of a
> not-yet-loaded plugin).

A **user** plugin that declares no default mode is available-but-off; the user's
`init.rs` turns it on when it loads. There is **no `setup()` / `on_plugin_loaded()`
/ `set_option()`** — those are the *model*; the real API is the wit-bindgen `Guest`
trait (`register_events` / `on_event`) plus the seam modules (`modes::enable_mode`,
`config::set_option`). You subscribe to `PluginLoaded` in `register_events` and
react in `on_event`:

```rust
// init.rs — a combined world providing `events`, importing `modes` + `config`.
use lattice::plugin_host::types::{Event, EventFilter, EventKind};
use lattice::plugin_host::{config, events, modes};

impl Guest for Component {
    fn register_events() {
        events::subscribe(
            &EventFilter {
                kinds: Some(vec![EventKind::PluginLoaded]),
                path_globs: None,
                major_modes: None,
            },
            1, // your handler id
        );
    }

    fn on_event(handler: u32, ev: Event) {
        if let (1, Event::PluginLoaded(p)) = (handler, ev) {
            if p.name == "my-linter" {
                modes::enable_mode("my-linter-mode");
                config::set_option("my-linter.strict", "true"); // optional
            }
        }
    }
}
```

The full annotated shape (imports, the manifest embedded by
`lattice_plugin_sdk::manifest!` at the top of `src/lib.rs`, the combined world) is in the
user guide, [`../../user/init.md`](../../user/init.md); `lattice --scaffold-init`
writes a compilable starter.

## 6a. Reloading — `:reload-config` re-reads everything

`:reload-config` re-applies the whole configuration, in boot's order:

1. `lattice.toml`, then the project's `.lattice/config.toml`, into the config
   registry (read off the editor thread);
2. the host re-derives what it caches from them — the theme, the option cache,
   the `[lsp]` tree, `completion.per-language` — and publishes
   `ConfigFilesReloaded` so every other owner of a table re-reads its own
   (`[llm]` today);
3. the `[plugins]` table is reconciled and `init.rs` rebuilt and reloaded.

`init.rs` runs last, as at boot, so it still wins a conflict with the file.

**A deleted line reverts.** The registry remembers, per option, the value a
config file applied. On a reload, an option the files used to set and no longer
mention goes back to its registered default — but only if it still holds the
file's value. A value changed since by `:set` (or by `init.rs`, which re-applies
its own next) is the user's newer word and is left alone. An assignment that
now fails to parse is not "no longer mentioned": the option keeps its value, as
a failed `:set` does, and the warning says why. Plugin options already behave
this way through the held layer (`clear_held`); this extends the same rule to
built-in ones, so the editor matches the file the user is looking at.

**What a reload does not redo.** Anything that took its value at startup and
never reads it again — the GUI window's decorations, MCP servers already
running — keeps what it started with; the reload says so in `*messages*`
rather than leaving the user to wonder. The owner of such an option marks it
(`ConfigRegistry::mark_startup_only`), since only the owner knows it reads the
value once; a reading that changes a marked option lists it in
`LoadOutcome::startup_only_changed`.

Rejected: **re-apply only** (vim `:source`, emacs `load-file`) — a deleted line
keeps applying until restart and the editor drifts from the file, while plugin
options already revert. **Reset everything, then re-apply** — also wipes values
the user `:set` in the session for options the file never mentions.

Ownership: the config registry owns the record of what a file applied
(`lattice-config`); the host owns the order and its own caches; each other
table's owner re-reads it on `ConfigFilesReloaded`. No subsystem learns about
another's table. Slice plan:
[`../operations/slice-plans/archive/config-reload.md`](../operations/slice-plans/archive/config-reload.md).

## 7. Paramount-goal alignment

- **#2 Extensibility** — init.rs (and any plugin) reacts to any plugin's lifecycle
  via typed events; configuring a plugin never requires it present when init.rs
  runs.
- **#4 Async** — async plugin loading preserved (no boot block); the event bus is
  the async coupling; eventual-consistency is the accepted, bounded compromise.
- **#1 Performance** — init.rs registers handlers and returns; zero per-frame /
  per-keystroke cost; deferred config runs off the hot path.
- **UX (higher court)** — matches vim/emacs muscle memory; no surprise
  auto-activation of third-party behavior; "absent then present", never wrong.

## 8. Rejected alternatives

- **Pending-value config store** (buffer config for not-yet-registered options,
  adopt on register) — first rejected as premature, since the event-deferred handler
  covers imperative refs (keymaps, commands) as well as option values. It shipped
  anyway, as the held layer, because `lattice.toml` has no handler to defer to: a
  plugin option written there must wait for the plugin. The held layer serves
  declarative values only; `init.rs` keeps the event-deferred model.
- **Blocking boot** (load all bundled plugins + init.rs before first render so
  every reference resolves) — rejected: sacrifices fast startup and violates "no
  plugin cold-start delays startup". The event model keeps async loading.
- **init.rs as a normal async-discovered plugin** (loaded after other plugins) —
  rejected: its subscriptions must precede the events it reacts to, so it loads
  first; and it's config authority, not a discovered extension.
- **Imperative `enable-mode` at init.rs top level** (against a maybe-absent plugin)
  — rejected: the target may not exist; the deferred `on-plugin-loaded` handler is
  the fix.

## 9. API / seam surface touched

- **events** — new `plugin-loaded` (+ `plugin-unloaded`) `event-kind` / `event`
  arm; `init.rs` subscribes with a name filter.
- **modes** — `enable-mode(id)` / `disable-mode(id)`; `register_available`
  (host-side) for plugin modes.
- **config** — `set-option(name, value)` (CI.7): the value-setting front-end that
  makes `init.rs` symmetric with `lattice.toml`. Backed by the SAME
  `ConfigRegistry::parse_and_set_command` path `:set name=value` uses (type-coerce
  + validate + publish `OptionChanged`); `false` on unknown option / invalid value
  / no registry. Without it `init.rs` could only *declare* options, not set values
  — a crippled front-end; it's the missing half, not a bolt-on.
- **loader** — publishes `plugin-loaded` / `plugin-unloaded`; loads `init.rs`
  after the core plugins and before user-plugin discovery (§3).
- **world** — lattice ships no combined "init" world (a mega-world would force a
  user to implement every `register-*` export even for a keymap-only config). A
  multi-seam `init.rs` declares its OWN combined world listing exactly the seams
  it uses — the AP.1.0 multi-seam pattern; `provides` names the seams it
  contributes into (`config`/`keymap`/`events`/`grammar`), while a seam it only
  *calls* (`modes`, for `enable-mode`) is imported but not provided.
