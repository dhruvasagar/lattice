# Your first plugin

From nothing to a plugin you can ship, in one sitting. Every step is
something you run. When you want depth, the other guides take over:
[plugin-authoring](plugin-authoring.md) for the toolchain, the ABI and the
manifest, [plugin-patterns](plugin-patterns.md) for one recipe per kind of
contribution, and the [generated reference](../reference/plugin-api.md) for
every signature.

## Prerequisites

You need Rust and the `wasm32-wasip2` target:

```sh
rustup target add wasm32-wasip2
```

You do not have to remember this. `lattice --scaffold-plugin` checks for
both when it runs. If `rustup` is installed and only the target is missing,
it adds the target for you. If Rust itself is missing, it prints the install
command and does not run it.

You do **not** need a lattice checkout, and you do not add a `lattice-wit`
dependency. The editor supplies the API ([Which setup to use](plugin-authoring.md#which-setup-to-use)
says why).

## Scaffold

```sh
lattice --scaffold-plugin hello
```

The name must be lowercase kebab-case (`hello`, `my-plugin`). The project
lands in `~/.config/lattice/plugins/hello/`, and the command refuses to
write into a directory that is not empty. The editor does not open.

```
~/.config/lattice/plugins/hello/
├── Cargo.toml          a cdylib; depends on wit-bindgen only
├── src/
│   └── lib.rs          the plugin
└── wit/
    ├── user-plugin.wit   your world: the seams you use (yours to edit)
    └── types.wit, plugin.wit, …   the editor's API package (rewritten before every build)
```

`wit/user-plugin.wit` is the only file under `wit/` that is yours. It names
the seams the plugin imports and the functions it exports:

```wit
world user-plugin {
    import grammar;
    import buffer;
    import tree-sitter;
    import modes;

    export register-grammar: func();
    export grammar-callbacks;
    export register-modes: func();
}
```

`src/lib.rs` starts with the manifest, embedded in the component so the
`.wasm` is the whole plugin:

```rust
const MANIFEST: &[u8] = br#"
id = "hello"
provides = ["grammar", "modes"]
default_mode = "hello-mode"
"#;
#[unsafe(link_section = "lattice-manifest")]
#[used]
static LATTICE_MANIFEST: [u8; MANIFEST.len()] = *MANIFEST.first_chunk().unwrap();

wit_bindgen::generate!({ world: "user-plugin", path: "wit" });
```

Then it implements the world. `register_grammar` contributes one action, and
`register_modes` declares a minor mode that binds `gh` in Normal mode to it
(abridged):

```rust
impl Guest for Plugin {
    fn register_grammar() {
        grammar::register_action(
            "hello-hello",
            "say hello (starter action)",
            &ActionSpec { args_schema: Vec::new() },
            CB_HELLO,
        );
    }

    fn register_modes() {
        modes::register_mode(&ModeDeclaration {
            id: "hello-mode".to_string(),
            kind: ModeKind::Minor,
            activation_policy: ActivationPolicy::Global,
            keymap: vec![ModeKeymapBinding {
                binding_mode: BindingMode::Normal,
                chord: "gh".to_string(),
                command: "hello-hello".to_string(),
            }],
            // …
        });
    }
}
```

When the action fires, `apply_action` returns an `Effect::Echo` with the
text `hello from hello`. The grammar callbacks you do not use (motions,
operators, text objects, ex-commands) return an error, which the host logs
and treats as a no-op.

What you get:

- `hello-mode`, a minor mode, on by default.
- `hello.enabled`, an option the manifest's `default_mode` registers for
  you. `:set hello.enabled=false` turns the mode off.
- a `:hello-mode` command that toggles the mode.
- the `hello-hello` action, bound to `gh`.

## First run

```sh
lattice
```

The editor sees a plugin source in `~/.config/lattice/plugins/hello/` with
no build yet. It compiles the plugin, which takes about a minute the first
time, and loads it. The result is cached beside the source (`hello.wasm`,
plus a `.build-stamp` recording what it was built from), so a later start
loads it straight away and runs no toolchain.

Open `:plugins`. `hello` is in the list with its health, trust tier and
granted capabilities. Back in a buffer, press `gh` in Normal mode:

```
hello from hello
```

## Change something and rebuild

Edit `src/lib.rs`: change the echo text in `apply_action`, for example. Then,
in the running editor:

- Open `:plugins`, put the cursor on the `hello` row and press `b`. It
  rebuilds from source and reloads, with no restart.
- `B` does the same for every plugin.
- `:plugin-reload hello` (or `r` on the row) reloads the `.wasm` already on
  disk without building. Use it to revive a quarantined plugin or to pick up
  an artifact you built by hand.

If the build fails, the previous build keeps running (if there was one), and
the compiler's full report appears in `:plugins`. The view updates by itself as builds finish.

`cargo build --release --target wasm32-wasip2` in the project directory works
too, and puts the component beside `Cargo.toml` as `hello.wasm`. Use it when
you want your own editor's rust-analyzer errors rather than the editor's
build report.

`:plugin-load ~/.config/lattice/plugins/hello` builds and loads a plugin that
is not loaded yet, and `:plugin-unload hello` takes it out again.

## Grow it

Every contribution has a recipe in the [patterns guide](plugin-patterns.md),
with code quoted from plugins that CI builds:

- [an operator](plugin-patterns.md#an-operator)
- [an action bound to keys](plugin-patterns.md#an-action-bound-to-keys)
- [a motion or a text object](plugin-patterns.md#a-motion-or-a-text-object)
- [an ex-command](plugin-patterns.md#an-ex-command)
- [a mode that owns your surface, and its options](plugin-patterns.md#a-mode-that-owns-your-surface-and-its-options)
- [a picker](plugin-patterns.md#a-picker)
- [reacting to events and time](plugin-patterns.md#reacting-to-events-and-time)
- [reading the buffer and the syntax tree](plugin-patterns.md#reading-the-buffer-and-the-syntax-tree)
- [remembering state across restarts](plugin-patterns.md#remembering-state-across-restarts)
- [shipping help, and logging](plugin-patterns.md#shipping-help-and-logging)

[Choosing a seam](plugin-authoring.md#choosing-a-seam) maps a goal to a seam.
Each time you add a seam, add its `import` and `export` lines to
`wit/user-plugin.wit` and its name to `provides` in the manifest.

For exact signatures, use the [generated reference](../reference/plugin-api.md)
or, in the editor, `:describe-plugin-api <seam>` (`:list-plugin-apis` lists
them all). If a manifest `capabilities` line is needed, it is described in
[Manifest, world and entry points](plugin-authoring.md#manifest-world-and-entry-points).

## Debugging

**Read the trace.** Everything that crosses the host/plugin boundary is
traced: the call, its timing, its fuel and its result or trap. `:plugin-trace`
opens `*plugin-trace*` for every plugin. On a `:plugins` row, `t` opens
`*plugin-trace:hello*` for just that plugin and `T` cycles its verbosity.
Globally, `:set plugin.trace-level=debug`. The default `info` shows only
lifecycle and crash lines. See [`plugin-trace-mode`](../../user/plugin-trace-mode.md).

**Log from the guest.** The `logging` seam is `log(level, context, message)`.
Its lines go into the same trace buffer, tagged with your plugin and level,
and obey the same per-plugin verbosity: a `debug` line is dropped while the
plugin's level is `info`.
(`plugin-output-mode` is something else: a read-only buffer a plugin may fill
for its own long-running work, see
[`plugin-output-mode`](../../user/plugin-output-mode.md).)

**A trap quarantines the plugin.** Running out of fuel, passing the
deadline, panicking and an out-of-bounds access all trap. The plugin is
quarantined: one `PluginCrashed` event fires, and every later call to it
short-circuits instead of re-entering the dead instance. Nothing else is
affected. `:plugin-reload hello` (or `r` in `:plugins`) gives it a fresh
instance. Return errors as values (`Result<_, String>`); do not trap.

**Budgets.** Every call has a fuel cap and a wall-clock deadline. The
default is 1 000 000 000 fuel and a 5 s deadline. The synchronous
grammar calls (motions, operators, text objects, actions, ex-commands) run on
a keystroke, so they get the tight reflex budget: about 10M fuel and a 250 ms
backstop. Work that grows with a file belongs on the events seam, in
bounded steps, not behind a key. Each call gets a fresh allowance.

**Start with plugins off.** `LATTICE_DISABLE_PLUGIN_AUTOLOAD=1 lattice`
skips boot-time discovery of the bundled plugins, your `init.rs` and the
plugins on disk. `:plugin-load <dir>` still works, so you can load only the
one you are debugging.

**Reading a file in an action: use `read-file`, not `std::fs`.** See the note
under [Choosing a seam](plugin-authoring.md#choosing-a-seam).

## Testing

Pure logic needs no editor. Put it in ordinary functions and test it with
`#[cfg(test)]` unit tests run by plain `cargo test`, which builds your crate
for the **host** target, not wasm. The org plugin does exactly this and has
hundreds of unit tests in `src/`, with no `cfg` around its `wit_bindgen::generate!`
and `export!`.

One rule decides what can be tested this way: **a test cannot call the
host.** The generated import functions only work inside the editor, and a
test that reaches one aborts with `entered unreachable code`. So keep host
calls (the clock, reading a file, the buffer) at the edge, and give the
logic underneath a parameter or a closure to take them from. The org plugin
passes its date in as a value for this reason, and its tests pin it.

Tests that boot a real editor, load your component and dispatch chords need
the host crates, which are not published. They go in a separate package so
they never gate your users' build. That setup is in
[Integration tests that boot a real editor](plugin-authoring.md#integration-tests-that-boot-a-real-editor).

## Shipping it

Two routes, and users pick the one that suits them:

- **As source.** A user declares a git or local source in their `init.rs`,
  and their editor clones it and builds it on their machine, with the same
  automatic API tracking you have been using. This needs Rust on their
  machine. See [Building from source](../../user/plugins.md#building-from-source).
- **As a release.** Your CI builds a component for a plugin API generation and
  attaches it to a GitHub release. Users install it with no toolchain, from
  `lattice.toml` (`[plugins.hello]` with `release = "you/hello"`) or
  `require_release` in `init.rs`, optionally pinning `version` and `sha256`.
  This route needs a `lattice-wit` pin and a release workflow:
  [Publishing a release](plugin-authoring.md#publishing-a-release). The user
  side is
  [Installing plugins from `lattice.toml`](../../user/plugins.md#installing-plugins-from-lattice-toml)
  and
  [a released build](../../user/plugins.md#a-released-build-no-rust-toolchain-needed).

When the editor moves to a new API generation, see
[Upgrading across an API bump](plugin-authoring.md#upgrading-across-an-api-bump).
