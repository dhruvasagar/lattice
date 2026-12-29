---
summary: "Configuring lattice in Rust/WASM with init.rs: where it lives, how it loads and reloads, and worked examples for event handlers, custom grammar (commands / motions / text-objects / operators / ex-commands), keybindings, and options."
related: [init, config, configuration, plugin, wasm, autocmd, keymap, event, command, motion]
---

# Configuring lattice with `init.rs`

lattice has **one** extension substrate — WebAssembly. There is no vimscript, no
Lua, no elisp. Your configuration is a small Rust program, `init.rs`, compiled to
a `wasm32-wasip2` component and loaded at boot. It registers keymaps, custom
commands, new motions and text objects, options, and event handlers through the
*same* seams a plugin uses — your config is simply the first plugin the editor
loads.

TOML covers static option *values* (`ui.nerd_fonts = true`); anything
programmable — a keybind, a custom `:command`, a new motion, an event hook —
lives in `init.rs`. Static settings stay declarative; logic stays code; one
toolchain.

> **Prerequisite:** this is the how-to for *users*. The full plugin substrate
> (the capability/fuel/crash-isolation model, every seam, the introspection
> commands) is documented in [`plugins`](help:plugins) and the
> [authoring guide](../dev/guides/plugin-authoring.md). If you've written a
> plugin, `init.rs` is the same thing pointed at your config directory.

---

## What you need

**The editor needs nothing.** A release archive, the `.deb`, the AppImage or
`install.sh` gives you a complete lattice — the seven bundled plugins are
already compiled, and none of what follows applies until you want a
programmable config.

**`init.rs` needs a Rust toolchain on the machine that runs the editor.** Your
config is Rust source, and lattice compiles it locally — on first start, and
again on every `:reload-config`. That takes:

| Requirement | Why | Get it |
|---|---|---|
| **Rust** (`cargo` on `PATH`) — current stable; 1.85 is the floor | compiles `init.rs` | [rustup.rs](https://rustup.rs): `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh` (Windows: `rustup-init.exe`) |
| The **`wasm32-wasip2`** target | your config is a WebAssembly component, not a native binary | `rustup target add wasm32-wasip2` |
| **Network access**, for the first build only | cargo downloads `wit-bindgen` and its dependencies from crates.io | — |

Nothing else: no `wasm-tools`, no `cargo-component`, no checkout of lattice.
The API definitions your config compiles against are embedded in the editor
and written into your config directory for you.

[`lattice --scaffold-init`](#scaffold-it-lattice-scaffold-init) checks all of
this when it runs. It adds the `wasm32-wasip2` target itself if you have
`rustup`; if Rust is missing altogether it prints the commands above and
leaves the install to you.

Three things that are easy to get wrong:

- **Installing Rust is not enough.** A fresh rustup install has only your
  native target. Forgetting `rustup target add wasm32-wasip2` is the commonest
  reason a first config does not load.
- **Open a new shell after installing Rust.** rustup puts `cargo` on `PATH`
  through your shell profile; a lattice started from a shell that predates the
  install cannot see it.
- **Rust from a distribution package** (`apt install cargo`, Homebrew's
  `rust`) has no `rustup`, and usually no `wasm32-wasip2` standard library
  either. Either install the target from the same place — some distributions
  package it separately — or use rustup instead.

The same requirements apply to any plugin you install **from source**
(`plugin_manager::require(...)`, or a `--scaffold-plugin` project). A plugin
installed from its release (`plugin_manager::require_release(...)`, see
[installing plugins](#installing-plugins)) is downloaded ready-built and needs
none of it — though the `init.rs` that names it is still compiled.

When a config does not load, **`:plugins` says why**: `init` appears under
*Failed to load* (or *Build failed*, if a previous build is still running)
with the full error, highlighted — see
[`plugins-mode`](help:plugins-mode#when-something-is-wrong).
[Troubleshooting](help:troubleshooting) has the common cases.

---

## Where it lives and how it loads

Your compiled config is a plugin directory at:

```
<config>/lattice/init/
├── Cargo.toml       # your config is a small cargo crate…
├── src/lib.rs       # …and this is the file you edit (its manifest at the top)
├── wit/init.wit     # your world: the seams you use — yours to edit
├── wit/*.wit        # the editor's API, written for you before each build
└── init.wasm        # the compiled component (built for you, cached)
```

`<config>` is `~/.config` on **both Linux and macOS** (honoring
`$XDG_CONFIG_HOME`), and `%APPDATA%` on Windows — a consistent
`~/.config/lattice/` tree across Unix, not the macOS-native Application Support.
Your on-disk plugins live alongside it at `~/.config/lattice/plugins/`.

- **Loaded at boot**, *after* the built-in vim grammar and modes register (so your
  keymaps, commands, and options **layer on top of** the defaults — your
  `<leader>f` sits above the builtin grammar; your `:mycmd` joins the same command
  registry as `:write`) but *before* the plugins in `~/.config/lattice/plugins/`,
  so your `PrePluginLoaded` / `PluginLoaded` handlers are subscribed and ready
  when those plugins load
  (see [Configuring plugins that load after you](#configuring-user-plugins-that-load-after-you)).
- **Loaded with boot capabilities** — `init.rs` is your own trusted config, so
  it gets the pre-granted (`Bundled`) trust tier, not the consent-prompted tier
  a downloaded plugin gets.
- **Built for you.** When `src/lib.rs` is newer than `init.wasm` — or there is
  no `init.wasm` yet — lattice runs the build itself, off the UI thread, and
  caches the result. An unchanged config costs nothing at start: no toolchain
  is invoked at all. The first build is the slow one (about a minute, mostly
  downloading and compiling `wit-bindgen`); later ones take a few seconds.
- **Reload without restarting** with `:reload-config` — it re-reads
  `lattice.toml` first ([options](help:options)), then recompiles
  `src/lib.rs`, unloads the old config (reversing every keymap, command,
  option, and subscription it added) and instantiates the new one in a fresh,
  clean sandbox. Edit, `:reload-config`, done. If the build fails, the previous
  config keeps running and the compiler's error is in `:plugins`, under
  *Build failed* — the view updates by itself if it is open.

An absent `<config>/lattice/init/` is the normal "no custom config" case — the
editor boots with defaults, silently.

## The model: config is a plugin, each capability is a *seam*

Every kind of configuration maps to a **seam** — a typed interface mirroring a
native editor subsystem:

| You want to… | Seam | WIT world you implement |
|---|---|---|
| bind a key (`<leader>f` → a command) | `keymap` | `keymap-plugin` |
| add a `:command`, motion, text object, operator | `grammar` | `grammar-plugin` |
| declare a typed option (`:set my.opt=…`) | `config` | `config-plugin` |
| observe editor events (save, mode change, …) | `events` | `events-plugin` |
| define a minor mode | `modes` | `modes-plugin` |
| install plugins (`require`, `require_release`) | `plugin-manager` | `plugin-manager-plugin` |

> **One component, one world — spanning as many seams as you use.** A component
> has a single world type, so your config writes one: `wit/init.wit`'s
> `world init`, which imports the host APIs you call and exports the
> `register-*` functions of the seams you register into. The scaffold's covers
> `config`, `keymap`, `events` and `plugin-manager`; add a seam by adding its
> imports and exports there and its name to the manifest's `provides` (the
> [annotated example](#a-complete-annotated-init-rs) shows one such world).
> The per-seam worlds in the table are what a one-seam plugin uses instead.
>
> **Commands, motions, text objects, operators, and ex-commands are all the
> _same_ seam** (`grammar`), so one component can define all of them together
> (the big example below).

The manifest at the top of `src/lib.rs` declares which seam(s) the component
provides — it is embedded in the component, so there is no separate file. (A
config scaffolded before 0.9.11 has it in a `plugin.toml` beside `Cargo.toml`
instead; that keeps working.)

```toml
id = "init"                 # required; the :reload-config target
provides = ["grammar"]      # the seam this component implements
doc = "My lattice config."
```

Everything else in the manifest (`capabilities`, `editor_capabilities`) is the
sandbox grant — see [the safety model](#the-safety-model) and
[`plugins`](help:plugins#the-security-model).

---

## Event handlers

**Observe editor state transitions** — a document saved, the modal mode changed,
a major mode entered. This is the `:autocmd` / `add-hook` equivalent, unified
into one typed event bus.

> **Handlers act via APIs, not command strings** — but only the APIs their
> **world imports**. A standalone `events-plugin` imports `events` + `host-services`
> + `logging`, so its handler can `walk` the fs, emit its own plugin event, or log
> — nothing more. To call `enable-mode` / `set-option` / `register-binding` from a
> handler, your world must *also* import `modes` / `config` / `keymap` — a
> **combined world** (see the [complete annotated example](#a-complete-annotated-init-rs)).
> A handler never runs a `:` command string or returns an effect (the standing
> `event-handlers-call-apis-not-commands` rule: `:` commands are user-facing
> front-ends; a handler calls the underlying API). Direct **buffer mutation** and
> **before-class veto** (a handler that rewrites content or aborts a save) are
> still deferred.

You implement the `events-plugin` world: subscribe your handlers in
`register_events`, then dispatch them in `on_event`.

### The event catalog

Subscribe with an `EventFilter` — any combination of event **kinds**, path
**globs**, and major-**modes** (all `None` ⇒ every event):

| `EventKind` | Payload | Fires when |
|---|---|---|
| `DocumentOpened` | `{ id, path?, version, text }` | a buffer opens (path `None` for scratch) |
| `DocumentClosed` | `id` | a buffer closes |
| `BeforeSave` | `{ id, path }` | just before a write |
| `DocumentSaved` | `{ id, path }` | after a write |
| `DocumentChanged` | `{ id, path?, version }` | buffer content changed |
| `SelectionsChanged` | `{ … }` | cursor/selection moved |
| `ModalModeChanged` | `{ from_state, to_state }` | Normal↔Insert↔Visual↔… |
| `BeforeQuit` | — | `:q` on the last window |
| `OptionChanged` | `{ name, old?, new_value }` | a `:set` landed |
| `MajorEntered` / `MajorExiting` | `{ buffer, mode }` | major mode lifecycle |
| `MinorActivated` / `MinorDeactivated` | `{ buffer, mode }` | minor mode lifecycle |
| `PrePluginLoaded` | `{ name }` | a plugin is about to run its load-time code — the hook for **that plugin's options** (see below). The load waits for your handler |
| `PluginLoaded` / `PluginUnloaded` | `{ name, id }` | a plugin finished loading / was unloaded — the hook for **deferred plugin config** (see below) |
| `Plugin` | `{ name, payload }` | a plugin-defined event (filter by `name` yourself) |

### A worked event-handler config

```rust
// init.rs — an events-plugin. Manifest: provides = ["events"]
wit_bindgen::generate!({ world: "events-plugin", path: "wit" });

use lattice::plugin_host::events;
use lattice::plugin_host::host_services;
use lattice::plugin_host::types::{EventFilter, EventKind};

struct Component;

// Handler ids are yours to choose — they route deliveries in `on_event`. Give
// them names so the dispatch reads clearly.
const ON_SAVE: u32 = 1;
const ON_MODE: u32 = 2;
const ON_RUST_OPEN: u32 = 3;

impl Guest for Component {
    // Called once at load. Subscribe each handler with a filter.
    fn register_events() {
        // Every save, any file.
        events::subscribe(
            &EventFilter { kinds: Some(vec![EventKind::DocumentSaved]), path_globs: None, major_modes: None, minor_modes: None },
            ON_SAVE,
        );
        // Modal transitions (Normal↔Insert↔…).
        events::subscribe(
            &EventFilter { kinds: Some(vec![EventKind::ModalModeChanged]), path_globs: None, major_modes: None, minor_modes: None },
            ON_MODE,
        );
        // A document opening, narrowed to Rust files by a path glob.
        events::subscribe(
            &EventFilter {
                kinds: Some(vec![EventKind::DocumentOpened]),
                path_globs: Some(vec!["**/*.rs".into()]),
                major_modes: None,
                minor_modes: None,
            },
            ON_RUST_OPEN,
        );

        // Declare a plugin-defined event other plugins can observe (optional).
        host_services::register_event("myconfig.saved", "Fired after every save.");
    }

    // Deliver one matching event. Dispatch on the handler id you registered.
    fn on_event(handler: u32, ev: Event) {
        match handler {
            ON_SAVE => {
                if let Event::DocumentSaved(doc) = ev {
                    log(&format!("saved {}", doc.path));
                    // Fan out a plugin event carrying the path (any consumer of
                    // "myconfig.saved" — another plugin — receives it).
                    host_services::emit_event("myconfig.saved", doc.path.as_bytes());
                }
            }
            ON_MODE => {
                if let Event::ModalModeChanged(m) = ev {
                    log(&format!("mode {} -> {}", m.from_state, m.to_state));
                }
            }
            ON_RUST_OPEN => {
                if let Event::DocumentOpened(doc) = ev {
                    log(&format!("opened rust file (version {})", doc.version));
                }
            }
            _ => {}
        }
    }
}

// The only side effect a handler can have without extra capabilities: write to
// its own private, always-writable `/data` dir. (An `fs:read:<prefix>` grant in
// the manifest also lets a handler read outside it via the gated `walk`.)
fn log(line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open("/data/events.log") {
        let _ = writeln!(f, "{line}");
    }
}

export!(Component);
```

A handler that traps (panics, overruns its fuel budget) is **quarantined** — the
host logs it, skips that one delivery, and every other subscriber is untouched.
Return early on the arms you don't handle; never panic to signal "not for me."

### Core plugins: configure, don't enable

**Core plugins ship with lattice and are on by default** — you don't enable them.
`auto-pair` is a core plugin: `auto-pair-mode` is active out of the box, gated by
a bool option `auto-pair.enabled` (default `true`). To configure or disable it,
set options at the **top level** of `init.rs` — the option exists as soon as the
core plugin loads (before your other config runs). (You can also flip the mode live
on a single buffer with `:auto-pair-mode` — the toggle command every registered
mode gets; `auto-pair.enabled` is the editor-wide default.)

```rust
fn setup() {
    // auto-pair is ON by default. Turn it off:
    config::set_option("auto-pair.enabled", "false");

    // …or keep it on and switch to the manual close-key style:
    config::set_option("auto-pair.style", "manual");
}

// The manual close key is `<C-j>`. It is a binding, not an option: to close
// with another key, bind it like any other — in your `register_keymap`
// (see "Keybindings" below), insert mode, to the plugin's action:
//
//     keymap::register_binding(BindingMode::Insert, "<C-l>", "auto-pair-close-manual");
```

You can equally set these in `lattice.toml` (`auto-pair.enabled = false`) or live
with `:set`. See [`core-plugins`](help:core-plugins) for the full list and each
plugin's options.

### Configuring *user* plugins that load after you

Your `init.rs` loads **first** — before the *user* plugins in
`~/.config/lattice/plugins/`. That splits what you configure in two.

**A plugin's options: set them anywhere, at the top level included** — or
in `lattice.toml` (`[org]` / `directory = "~/notes"`), which does the same for
a value that needs no code. An
option a plugin will declare does not exist yet when your `init.rs` runs, so
lattice holds the value and applies it when the plugin registers the option —
and again if the plugin reloads. Setting them up front, from `register_options`,
is the simplest place, and the best one for an option a plugin's file access
follows (`org.directory`): the plugin's very first load is already granted your
directory, where setting it later costs a reload.

```rust
fn register_options() {
    config::set_option("org.directory", "~/notes");
    config::set_option("org.roam-directory", "~/notes/roam");
}
```

A list or a record (org's capture templates) works the same way, with
`set_option_value`: see [setting a structured
option](../dev/guides/plugin-patterns.md#setting-a-structured-option-from-init-rs).

Full names (`org.directory`): a bare `directory` would mean an option of
`init`'s own. A name no plugin ends up declaring — usually a typo — is reported
in `*messages*` once every plugin has loaded. (This is `init.rs` only: another
plugin setting an option that does not exist is still refused.)

**Everything else — enable its mode, bind keys to its commands — needs the
plugin there.** Subscribe and react when it arrives — the
`with-eval-after-load` / lazy-autocmd pattern. There are two moments, and which
one you want depends on what you are doing:

```rust
fn on_event(handler: u32, ev: Event) {
    // OPTIONS — before the plugin has read any of them.
    if let (1, Event::PrePluginLoaded(name)) = (handler, &ev) {
        if name == "my-plugin" {
            config::set_option("my-plugin.option", "value");
        }
    }
    // EVERYTHING ELSE — once the plugin is fully loaded.
    if let (2, Event::PluginLoaded(p)) = (handler, ev) {
        if p.name == "my-plugin" {
            modes::enable_mode("my-plugin-mode");
        }
    }
}
```

**`PrePluginLoaded` for options you must compute, `PluginLoaded` for everything
else.** Most options are just set up front, as above. `PrePluginLoaded` is for a
value you can only work out once the plugin is there — one that depends on
another of its options, say. A plugin may read its own options *while it is
loading* — org builds a theme element and a highlight-query rule per TODO keyword
out of `org.todo-keywords` before its load finishes — and by `PluginLoaded` those
reads have already happened. So an option set there is set too late, silently:
the plugin keeps its default and nothing reports a problem. `PrePluginLoaded`
fires after the plugin has declared its options and before it reads any, and
**the load waits for your handler**, so the value is in place when the plugin
looks for it. Conversely `enable-mode` cannot go there — the mode is not
registered yet.

Both fire for *every* plugin, so check the name.

Why a handler at all, rather than a top-level `enable_mode(...)`:

- **User-plugin minor modes are available-but-off.** A user plugin *provides* a
  mode; **you** enable it — the plugin author doesn't turn it on for you (the emacs
  global-minor-mode model). `enable-mode` flips it on globally and activates it on
  your open buffers immediately. (Core plugins differ: their `<id>.enabled` gate
  turns their default mode on for you — see above.)
- **The target must exist when you configure it.** `PluginLoaded` fires *after*
  the plugin's seams all registered, so `enable-mode` always hits a present
  target. (`set-option` is the exception, above: it waits for its option.)
- **Graceful by construction.** If a plugin never loads (not installed, failed to
  compile), its `PluginLoaded` never fires and your handler never runs — no error,
  no guard to write. Config for a plugin you removed simply goes dormant.

Plugins still load asynchronously (they never block startup), so an enabled mode
becomes active a frame or two after that plugin's cold-start finishes — the same
"absent, then present" you feel on emacs/vim startup, never a flicker of wrong
state.

---

## Custom grammar: commands, motions, text objects, operators, ex-commands

The `grammar` seam is where you *extend the editing language itself*. A motion
you add composes with operators (`d` + your-motion), repeats with counts, and is
recordable in macros — because a plugin-contributed motion is registered into the
*same* `CommandRegistry` a builtin lives in and is indistinguishable to the
dispatcher.

You implement two halves of the `grammar-plugin` world:

- `register_grammar` — declare each contribution (name, doc, spec) with a
  **callback id** you choose;
- the `grammar-callbacks` exports — the behavior, dispatched by that callback id.

> **Grammar is the one _synchronous_ seam.** A motion/operator/text-object
> `apply` runs *on the keystroke* (so `d{motion}` stays atomic and dot-repeat
> works). Keep it cheap arithmetic over the projected context — it runs under a
> tight fuel budget, and a runaway call is trapped. No I/O, no long loops.

### One config with several grammar contributions

```rust
// init.rs — a grammar-plugin. Manifest: provides = ["grammar"]
wit_bindgen::generate!({ world: "grammar-plugin", path: "wit" });

use exports::lattice::plugin_host::grammar_callbacks::Guest as Callbacks;
use lattice::plugin_host::buffer::Document;
use lattice::plugin_host::grammar;
use lattice::plugin_host::tree_sitter::TreeSnapshot;
use lattice::plugin_host::types::{
    ActionContext, ActionSpec, Args, EchoLevel, EchoPayload, Effect, ExCommandContext,
    ExCommandSpec, LatencyClass, MotionContext, MotionResult, MotionSpec, OperatorContext,
    OperatorSpec, Position, Range, SurfaceForm, TextObjectContext, TextObjectSpec,
};

struct Component;

// Callback ids — your own dispatch keys, one per contribution.
const MOT_DOWN5: u32 = 1;
const TXO_TO_BOL: u32 = 2;
const OP_SHOUT: u32 = 3;
const ACT_HELLO: u32 = 4;
const EXC_GREET_PARSE: u32 = 5;
const EXC_GREET_APPLY: u32 = 6;

impl Guest for Component {
    fn register_grammar() {
        // 1. A MOTION: `gld` jumps 5 lines down. Composes with operators — `dgld`
        //    deletes 5 lines. `jump: true` records it in the jump list.
        grammar::register_motion(
            "leap-down",
            "Jump five lines down",
            &MotionSpec { jump: true, exclusive: false, args_schema: Vec::new() },
            MOT_DOWN5,
        );

        // 2. A TEXT OBJECT: "to beginning of line" — usable as an operator target
        //    (`d{txo}`), resolves to a range the operator consumes.
        grammar::register_text_object(
            "to-bol",
            "From the cursor back to the start of the line",
            &TextObjectSpec { args_schema: Vec::new() },
            TXO_TO_BOL,
        );

        // 3. An OPERATOR: acts on a range (from a following motion/text object)
        //    and returns Effects. `repeatable: true` ⇒ dot-repeatable.
        grammar::register_operator(
            "shout",
            "Uppercase the operated range (demo: echoes instead)",
            &OperatorSpec {
                repeatable: true,
                args_schema: Vec::new(),
                blockwise_per_row: false,
                post_motion_char: false,
                chord: None,
                doubled: None,
            },
            OP_SHOUT,
        );

        // 4. An ACTION: a standalone command bound to a chord/`:` with no motion —
        //    it just runs and returns Effects.
        grammar::register_action(
            "say-hello",
            "Echo a greeting",
            &ActionSpec { args_schema: Vec::new() },
            ACT_HELLO,
        );

        // 5. An EX-COMMAND: `:greet <name>` — two callbacks, one to parse the
        //    argument string into typed Args, one to apply.
        grammar::register_ex_command(
            "greet",
            "Greet someone: :greet <name>",
            &ExCommandSpec {
                latency_class: LatencyClass::Reflex,
                accepts_bang: false,
                accepts_range: false,
                args_schema: Vec::new(),
                surface_form: SurfaceForm::Keyword,
            },
            EXC_GREET_PARSE,
            EXC_GREET_APPLY,
        );
    }
}

impl Callbacks for Component {
    // A motion returns the target position (+ whether it's linewise). Pure
    // arithmetic over the projected context — cursor is `ctx.from`, count is
    // `ctx.count` (honor `2gld` → 10 lines). Every callback also receives the
    // buffer (`doc`, to read text) and its parse tree, when there is one.
    fn apply_motion(
        callback: u32,
        ctx: MotionContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<MotionResult, String> {
        match callback {
            MOT_DOWN5 => Ok(MotionResult {
                target: Position { line: ctx.from.line + 5 * ctx.count.max(1), byte: 0 },
                linewise: true,
            }),
            other => Err(format!("no motion {other}")),
        }
    }

    // A text object returns the range it resolved (here: line start → cursor).
    fn apply_text_object(
        callback: u32,
        ctx: TextObjectContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Range, String> {
        match callback {
            TXO_TO_BOL => Ok(Range {
                start: Position { line: ctx.at.line, byte: 0 },
                end: ctx.at,
            }),
            other => Err(format!("no text object {other}")),
        }
    }

    // An operator receives the resolved `ctx.range` and returns Effects. (This
    // demo just echoes; a real one would emit edit Effects over the range.)
    fn apply_operator(
        callback: u32,
        ctx: OperatorContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        match callback {
            OP_SHOUT => Ok(vec![Effect::Echo(EchoPayload {
                level: EchoLevel::Info,
                text: format!("SHOUT over {} lines", ctx.range.end.line - ctx.range.start.line + 1),
            })]),
            other => Err(format!("no operator {other}")),
        }
    }

    fn apply_action(
        callback: u32,
        _ctx: ActionContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        match callback {
            ACT_HELLO => Ok(vec![Effect::Echo(EchoPayload {
                level: EchoLevel::Info,
                text: "hello from init.rs".into(),
            })]),
            other => Err(format!("no action {other}")),
        }
    }

    // Parse `:greet <rest>` — the raw string after the command word — into Args.
    fn parse_ex_args(callback: u32, rest: String, _bang: bool) -> Result<Args, String> {
        match callback {
            EXC_GREET_PARSE => Ok(Args::String(rest.trim().to_string())),
            other => Err(format!("no parser {other}")),
        }
    }

    // Apply `:greet` — read the parsed Args from the context, return Effects.
    fn apply_ex_command(
        callback: u32,
        ctx: ExCommandContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        match callback {
            EXC_GREET_APPLY => {
                let who = match ctx.args { Args::String(s) if !s.is_empty() => s, _ => "world".into() };
                Ok(vec![Effect::Echo(EchoPayload { level: EchoLevel::Info, text: format!("Hello, {who}!") })])
            }
            other => Err(format!("no ex-command {other}")),
        }
    }
}

export!(Component);
```

An `apply` that returns `Err(..)` is a graceful no-op (logged, the dispatcher
commits nothing) — distinct from a trap. Return errors as values.

Bind your new motion/action to a key with a companion `keymap` config (next), or
invoke a command directly (`:greet Dhruva`).

---

## Keybindings

The `keymap` seam binds a chord to an **existing** command (a builtin, or one
your grammar config added), landing in the user keymap layer — above the builtin
vim grammar, so your bindings win.

```rust
// init.rs — a keymap-plugin. Manifest: provides = ["keymap"]
wit_bindgen::generate!({ world: "keymap-plugin", path: "wit" });

use lattice::plugin_host::keymap;
use lattice::plugin_host::keymap::BindingMode;

struct Component;

impl Guest for Component {
    fn register_keymap() {
        // <C-s> in Normal → :write. The command is named by its registry name.
        keymap::register_binding(BindingMode::Normal, "<C-s>", "ex:write");
        // <leader>g → the :greet command a grammar config added.
        keymap::register_binding(BindingMode::Normal, "<leader>g", "greet");
    }
}

export!(Component);
```

A binding to an unregistered command, or an unparseable chord, is skipped
(logged) — it binds nothing rather than mis-binding.

## Options

The `config` seam does two things: **`register-option`** declares a *new* typed
option into the *same* registry `:set`, `:describe-option`, and `:customize` read
(no special-casing), and **`set-option(name, value)`** overrides an *existing*
option's value — exactly what `:set name=value` does (the value is type-coerced +
validated, and `OptionChanged` fires). So `init.rs` is a value-setting config
front-end alongside `lattice.toml`: `lattice.toml` for static values, `init.rs`
for values you compute or set conditionally (per filetype, on a plugin loading).
`set-option` returns `false` (a logged no-op) for an unknown option or an invalid
value — it never mis-sets.

```rust
// init.rs — a config-plugin. Manifest: provides = ["config"]
wit_bindgen::generate!({ world: "config-plugin", path: "wit" });

use lattice::plugin_host::config;
use lattice::plugin_host::config::OptionType;

struct Component;

impl Guest for Component {
    fn register_options() {
        // Now `:set myconfig.greeting=hi` works, and :describe-option shows it.
        config::register_option("myconfig.greeting", OptionType::String, "hello", "Default greeting.");
        config::register_option("myconfig.max-items", OptionType::Integer, "50", "Cap on items.");
    }
}

export!(Component);
```

## Placement rules

A placement rule says where the editor puts a buffer it opens itself: the file
tree, `*compilation*`, help. Write fixed rules in `layouts/rules.toml`, which
needs no code: see [Layouts](help:layouts#say-where-the-editor-opens-things),
and `:help layout` for the full format and every `source`. Publish them
from `init.rs` when you would rather compute them.

They are published by posting an effect, so `wit/init.wit` needs one more
import than the scaffold has, `import host-services;`. Nothing is added to
`provides`.

```rust
use lattice::plugin_host::host_services;
use lattice::plugin_host::types::{
    Edge, Effect, Placement, PlacementRule, RuleMatch, RuleTier, SetPlacementRulesPayload,
    SidePlacement, Size,
};

fn register_events() {
    // `*compilation*` along the bottom, focus staying where you are typing.
    let compilation = PlacementRule {
        matches: RuleMatch {
            source: Some("compilation".to_string()),
            major: None,
            name: None,
            path: None,
        },
        place: Placement::Side(SidePlacement {
            edge: Edge::Bottom,
            size: Some(Size::Fraction(0.3)), // or Size::Cells(12)
        }),
        focus: Some(false),
        reuse: true,
    };
    let rules = Effect::SetPlacementRules(SetPlacementRulesPayload {
        tier: RuleTier::User, // always published as init.rs's own, whatever this says
        rules: vec![compilation],
    });
    if let Err(why) = host_services::post_effects(&[rules]) {
        eprintln!("init: placement rules not published: {why}");
    }
}
```

Each publish replaces the set before it, so send the whole list every time. A
set with a rule the editor cannot read (a bad glob, a rule that matches
nothing) is refused whole, and the message says which rule. A project's
`rules.toml` and yours are tried before these, and the editor's defaults after.
`:layout-rules` lists the files' rules, not these.

## Installing plugins

`register_plugins` names the plugins your config wants; lattice installs them
after `init.rs` loads and loads them at every start. Ready-built, from a
plugin's GitHub release:

```rust
fn register_plugins() {
    use lattice::plugin_host::plugin_manager::{self, ReleaseSpec};
    plugin_manager::require_release(&ReleaseSpec {
        name: "org".to_string(),
        repo: "dhruvasagar/lattice-org-plugin".to_string(),
        version: None,      // the newest release built for this editor; or Some("v0.2.0")
        sha256: None,       // optionally pin the exact bytes
        enable_mode: None,
    });
}
```

or built from source with `plugin_manager::require` and a git or local
`PluginSource`. `:reload-config` applies a change; `:plugin-update <name>`
moves an unpinned plugin to its newest release or commit.

A released plugin needs no `init.rs` at all: `[plugins.org] release =
"owner/name"` in `lattice.toml` installs it the same way
([`plugins`](help:plugins#installing-plugins-from-lattice-toml)). If both
files name a plugin, the `init.rs` declaration wins.

The scaffold already has this seam, with the example commented out. A config
scaffolded before 0.9.11 needs `import plugin-manager;` and
`export register-plugins: func();` in `wit/init.wit`, and `"plugin-manager"`
in its manifest's `provides`. Every field, pinning, updating, removing and
the messages you may see are in
[`plugins`](help:plugins#installing-plugins-from-init-rs).

---

## A complete annotated `init.rs`

A realistic config that uses several seams at once. Because it's multi-seam, you
declare **one combined world** with the seams you use (the same pattern a bundled
plugin like `auto-pair` uses) — put this in your own `wit/init.wit`:

```wit
// wit/init.wit — no `package` line: the world belongs to the editor's API
// package beside it, so its seams are named bare (`config`, not
// `lattice:plugin-host/config`).
world init {
    // Seams you contribute into (you implement their register-* export):
    export register-options: func();   // config
    export register-keymap: func();    // keymap
    export register-events: func();    // events
    export on-event: func(handler: u32, ev: event);
    // Host functions you call — `config`/`keymap`/`events` you both provide AND
    // call; `modes` you only CALL (`enable-mode`), so it's imported, not provided:
    import config; import keymap; import events; import modes;
    use types.{event};
}
```

The manifest: `provides = ["config", "keymap", "events"]` — the seams you
register into. (`modes` is *not* listed: you don't declare a mode, you only call
`enable-mode` on one another plugin declared.) Read the guest top to bottom —
**immediate** config runs when `init.rs` loads; a plugin's **options** run from
the `PrePluginLoaded` handler; the rest of its **deferred** config runs from the
`PluginLoaded` one.

```rust
wit_bindgen::generate!({ world: "init", path: "wit" });

use lattice::plugin_host::keymap::BindingMode;
use lattice::plugin_host::types::{Event, EventFilter, EventKind};
use lattice::plugin_host::{config, events, keymap, modes};

struct Component;

impl Guest for Component {
    // ── IMMEDIATE: override option values (the config front-end; also settable
    //    in lattice.toml, but here you might compute them) ──────────────────────
    fn register_options() {
        config::set_option("tabstop", "4");
        config::set_option("plugin.trace-level", "info");
        // CORE plugins (auto-pair) are on by default — configure them here at the
        // top level; their options exist as soon as the core plugin loads.
        config::set_option("auto-pair.style", "manual"); // manual close-key pairing
        // config::set_option("auto-pair.enabled", "false"); // …or turn it off
        // set-option returns false (a logged no-op) for an unknown option or an
        // invalid value — it never mis-sets.
    }

    // ── IMMEDIATE: keybindings above the builtin grammar ─────────────────────
    fn register_keymap() {
        // <C-s> in Normal → :write ; gd → an LSP command (if lsp is loaded).
        keymap::register_binding(BindingMode::Normal, "<C-s>", "ex:write");
        keymap::register_binding(BindingMode::Normal, "gd", "lsp-definition");
    }

    // ── Subscribe the DEFERRED + event-flow hooks ────────────────────────────
    fn register_events() {
        events::subscribe(&kind(EventKind::PrePluginLoaded), 1); // a plugin's OPTIONS
        events::subscribe(&kind(EventKind::PluginLoaded), 2);    // everything else
        events::subscribe(&kind(EventKind::DocumentOpened), 3);  // options by filetype
    }

    fn on_event(handler: u32, ev: Event) {
        match (handler, &ev) {
            // OPTIONS: a plugin's options exist by now and it has not read any
            // of them yet — and the load WAITS for this handler, so a value set
            // here reaches an option the plugin consumes while loading.
            (1, Event::PrePluginLoaded(name)) => {
                if name == "my-linter" {
                    config::set_option("my-linter.strict", "true");
                }
            }
            // DEFERRED: what needs the plugin fully loaded. `enable-mode` needs
            // the mode to be REGISTERED, which has not happened above. (Core
            // plugins like auto-pair are on by default — configure them in
            // `register_options`, not here.)
            (2, Event::PluginLoaded(p)) => {
                if p.name == "my-linter" {
                    modes::enable_mode("my-linter-mode");
                }
            }
            // EVENT FLOW: set options as buffers open (e.g. wrap for markdown).
            (3, Event::DocumentOpened(d)) => {
                if d.path.as_deref().is_some_and(|p| p.ends_with(".md")) {
                    config::set_option("wrap", "on");
                }
            }
            _ => {}
        }
    }
}

fn kind(k: EventKind) -> EventFilter {
    EventFilter { kinds: Some(vec![k]), path_globs: None, major_modes: None, minor_modes: None }
}

export!(Component);
```

The pattern to internalize, in three tiers: **immediate config for what exists
at load** (option values via `set-option`, builtin/LSP keymaps via
`register-binding`); **`PrePluginLoaded` for a plugin's own options**; and
**`PluginLoaded` for anything that needs the plugin fully loaded** —
`enable-mode` above all. Handlers call APIs (`enable-mode`, `set-option`), never
`:` command strings.

Why the options tier is separate: a plugin may READ its own options while it is
still loading. org builds one theme element and one highlight-query rule per
TODO keyword out of `org.todo-keywords`, both at load time — so a
`PluginLoaded` handler setting that option changes a value that has already been
used, and the keywords render unstyled. `PrePluginLoaded` fires in the window
between "the plugin declared its options" and "the plugin read them", and the
load *waits* for your handler, so the value is there when the plugin looks. Set
options there; do things there is nothing yet to do them to on `PluginLoaded`.

Both carry the plugin's name, and you must check it — the events fire for every
plugin, not only yours. Add a custom command by also `provide`-ing `grammar` (see
[Custom grammar](#custom-grammar-commands-motions-text-objects-operators-ex-commands)).

---

## Building and installing

### Scaffold it: `lattice --scaffold-init`

The fastest start — let lattice write a **buildable** starter config for you:

```bash
lattice --scaffold-init
```

This creates `~/.config/lattice/init/` with a complete WASM-component config crate
— `Cargo.toml`, `src/lib.rs` (its manifest, and a minimal config: an option, a
keybinding, an event handler, and a plugin install to uncomment), and a `wit/` copy of *this editor's* API (so it
builds with no separate checkout, matched to your version). It refuses to
overwrite an existing config.

It then checks [what you need](#what-you-need) and reports one of:

- **`Toolchain: cargo and the wasm32-wasip2 target are installed.`** You are
  done — start lattice.
- **`Toolchain: adding the wasm32-wasip2 target…`** You had Rust via rustup but
  not the target, so it ran `rustup target add wasm32-wasip2` for you.
- **`Toolchain: Rust is not installed…`** followed by the commands to run. The
  scaffold is written either way; install Rust, open a new shell, and start
  lattice.

Then just start the editor. It compiles the config on first start and loads
it; from then on edit `src/lib.rs` and `:reload-config`.

You never need to run `cargo` by hand, but you can — it is an ordinary crate,
and building it yourself is the quickest way to read a long compiler error:

```bash
cd ~/.config/lattice/init
cargo build --release --target wasm32-wasip2
```

The rest of this section is the manual setup, if you'd rather assemble the
crate yourself.

### Manual setup

`init.rs` is a standalone crate compiled to a component. A minimal setup:

```toml
# Cargo.toml — a standalone [workspace] so it doesn't inherit an outer toolchain
[package]
name = "lattice-init"
version = "0.0.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]      # a component, not an rlib

[dependencies]
wit-bindgen = "0.58"

[profile.release]
opt-level = "s"
strip = true

[workspace]
```

Build and install:

```bash
rustup target add wasm32-wasip2                    # once
cargo build --target wasm32-wasip2 --release
cp target/wasm32-wasip2/release/lattice_init.wasm \
   ~/.config/lattice/init/init.wasm                # place beside Cargo.toml
```

Then in a running editor, `:reload-config` — no restart. (Or start the editor;
it loads `init/` at boot.)

`lattice --scaffold-init` seeds a `wit/` directory beside `Cargo.toml` and
`wit_bindgen::generate!` points at it (`path: "wit"`). The editor rewrites
that directory from its own API package before each build, so the component
always compiles against the editor that loads it; the copy is there so
rust-analyzer can resolve symbols before the first build.

**Your `wit/init.wit` names no API version, and should not.** It has no
`package` line, so it belongs to whatever version of the API the editor writes
beside it, and upgrading lattice changes nothing you wrote. A world written by
an older lattice still carries `package lattice:plugin-host@X;`; the editor
removes that line the first time it builds, because once the API moves on a
package declared at two versions does not parse. `init.rs` is rebuilt when you
edit it, or when a new lattice serves a new API generation (`0.8` → `0.9`); an
upgrade within a generation leaves `init.wasm` as it is.

**If you keep your config in git**, commit `init.wit` and leave the rest of
`wit/` out: the editor writes a `wit/.gitignore` listing exactly the files it
generates. A config committed before that file existed still tracks them; untrack
them once with `git rm --cached` on everything in `init/wit/` except `init.wit`,
or machines on different lattice versions keep rewriting each other's copy.
Browse the exact signatures for any seam with `:describe-plugin-api <seam>`, or
dump scaffolding with `:export-plugin-api markdown`.

## The safety model

`init.rs` runs in the same sandbox as any plugin, at the pre-granted `Bundled`
tier (it's your own config):

- **Capabilities are deny-by-default.** No filesystem beyond your private `/data`
  dir unless its manifest requests an `fs:` prefix; no network, no process spawn.
- **Fuel + deadline bounded.** Every call has a budget; a runaway loop is trapped,
  not hung. The synchronous `grammar` seam has the tightest budget — keep `apply`
  cheap.
- **Crash-isolated.** A trap quarantines the config and fires one `PluginCrashed`
  event; the editor never stalls or crashes. **Return errors as values** (`Err(..)`),
  don't panic.

See [`plugins`](help:plugins#the-security-model) for the full model.

## Reference

- [`plugins`](help:plugins) — the plugin substrate, security model, introspection
  commands.
- [authoring guide](../dev/guides/plugin-authoring.md) — the per-seam surface in
  depth, building/testing guests.
- `:describe-plugin-api <seam>` / `:list-plugin-apis` / `:export-plugin-api` —
  the live, self-documenting API in the editor.
- `:reload-config` — reload `init.rs` without restarting.
