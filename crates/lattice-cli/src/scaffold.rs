//! `lattice --scaffold-init` / `--scaffold-plugin NAME` — write a
//! **self-contained, buildable** WASM-component starter (config or plugin) into
//! the lattice config tree.
//!
//! Each scaffold is a complete cargo crate: a `Cargo.toml`, a minimal
//! `src/lib.rs` that embeds the manifest the editor discovers (no
//! `plugin.toml`), the user's world file, and a `wit/` copy of the editor's
//! own API package so it builds with no separate checkout, matched to this
//! editor's version.
//!
//! The world file has no `package` line. It belongs to the API package the
//! editor writes beside it, at whatever version that editor serves, so the
//! user's files never name an API version and a new one changes nothing the
//! user wrote.
//!
//! The manifest is written as the custom section directly rather than with
//! `lattice_plugin_sdk::manifest!`: the scaffold depends on `wit-bindgen`
//! alone, and two lines are cheaper than a second dependency for a starter. The user edits
//! `src/lib.rs`, builds to `wasm32-wasip2`, drops the artifact in, and reloads.
//! Refuses to clobber an existing non-empty directory.
//!
//! ## The `wit/` written here is a seed, not the mechanism
//!
//! This copy used to be the *only* one a scaffolded project ever got, and that
//! was the defect: it was made once and never refreshed, so it silently became a
//! fork of an API that kept moving. The refresh now lives in the plugin build
//! service ([`lattice_plugin_loader::build`]), which rewrites `wit/` from the
//! canonical package immediately before it invokes cargo — so the component is
//! always compiled against the API of the process about to instantiate it.
//!
//! The seed still earns its place: `wit_bindgen::generate!` needs the files on
//! disk to expand, so without it rust-analyzer cannot resolve a single symbol in
//! the freshly scaffolded `src/lib.rs` until the editor has built it once. It is
//! a convenience for the first minute of editing, and nothing downstream now
//! depends on it staying current.

use std::path::Path;

use anyhow::{Context, Result, bail};

const CARGO_TOML: &str = r#"# Your lattice config, compiled to a wasm32-wasip2 component.
# A standalone [workspace] so it doesn't inherit an outer cargo toolchain.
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
"#;

const INIT_WIT: &str = r#"// Your init.rs world — the seams you use. EXPORT the register-* your guest
// implements; IMPORT the host APIs you call. Add/remove seams as needed. Browse
// exact signatures in a running editor with `:describe-plugin-api <seam>`.
// No `package` line: this file belongs to the plugin API package the editor
// writes beside it, at whatever version that editor serves.
world init {
    import config;
    import keymap;
    import events;
    import modes;
    import plugin-manager;

    export register-options: func();
    export register-keymap: func();
    export register-events: func();
    // The plugins you install: `require` / `require-release` calls.
    export register-plugins: func();
    export on-event: func(handler: u32, ev: event);
    // A periodic wake you asked for with `events::wake_every(ms)`. Required
    // even if you arm none — the host instantiates this world against the
    // events bindings, which name every export.
    export on-wake: func(id: wake-id);

    use types.{event};
    use events.{wake-id};
}
"#;

const LIB_RS: &str = r####"//! Your lattice config, compiled to a WASM component and loaded at boot.
//! Edit freely, then rebuild + `:reload-config` (see this dir's build steps, or
//! `docs/user/init.md`). Everything below is illustrative — delete what you
//! don't want.

// The manifest the editor reads before it loads this component — embedded in
// the `.wasm` as the `lattice-manifest` custom section, so this directory
// needs no `plugin.toml`. `id` MUST be "init" (the :reload-config target).
// `provides` lists the seams this file registers into — add "grammar" /
// "decorations" / … as you use them, matching the exports in wit/init.wit.
const MANIFEST: &[u8] = br#"
id = "init"
provides = ["config", "keymap", "events", "plugin-manager"]
"#;
#[unsafe(link_section = "lattice-manifest")]
#[used]
static LATTICE_MANIFEST: [u8; MANIFEST.len()] = *MANIFEST.first_chunk().unwrap();

wit_bindgen::generate!({ world: "init", path: "wit" });

// `Guest` is wit-bindgen's trait for THIS world's exports — the `register_*`
// functions the host calls once at load, plus `on_event`. (The name `Guest` is
// fixed by wit-bindgen.) `Config` is your config — the type that implements them.
// `Event` is re-exported at the crate root by the world's `use types.{event}`
// (refer to it unqualified); other types come from their interface module.
use lattice::plugin_host::keymap::BindingMode;
use lattice::plugin_host::types::{EventFilter, EventKind};
use lattice::plugin_host::{config, events, keymap, modes};

struct Config;

impl Guest for Config {
    // IMMEDIATE — option overrides (also settable live with `:set`).
    fn register_options() {
        config::set_option("tabstop", "4");

        // auto-pair is a CORE plugin, ON by default. Configure it here:
        // config::set_option("auto-pair.style", "manual"); // manual close-key pairing
        // config::set_option("auto-pair.enabled", "false"); // …or turn it off

        // A USER plugin's options go here too, though it has not loaded yet:
        // the value is held and applied when the plugin declares the option.
        // Full names — a bare `style` would be looked up as `init.style`.
        // config::set_option("my-plugin.style", "manual");
    }

    // IMMEDIATE — keybindings layered above the builtin vim grammar.
    fn register_keymap() {
        // <C-s> in Normal → an existing command (binds only if the command exists).
        keymap::register_binding(BindingMode::Normal, "<C-s>", "ex:write");
    }

    // The plugins you want installed. Lattice installs them after this
    // config loads, off the startup path; `:reload-config` applies a change.
    fn register_plugins() {
        // A plugin published as a GitHub release — downloaded ready-built, no
        // Rust toolchain needed. It can equally be declared in lattice.toml
        // (`[plugins.org]` / `release = "owner/name"`); if both name it, this
        // file wins. Uncomment to install the org plugin:
        //
        // use lattice::plugin_host::plugin_manager::{self, ReleaseSpec};
        // plugin_manager::require_release(&ReleaseSpec {
        //     name: "org".to_string(),
        //     repo: "dhruvasagar/lattice-org-plugin".to_string(),
        //     version: None, // the newest built for this editor; or Some("v0.2.0")
        //     sha256: None,  // optionally pin the exact bytes
        //     enable_mode: None,
        // });
        //
        // Building from source instead (needs Rust + wasm32-wasip2):
        // `plugin_manager::require` with a `PluginSource::Git` or `Local`.
    }

    // Subscribe deferred / event-flow hooks (handler ids are yours to choose).
    fn register_events() {
        // COMPUTE a plugin's option here, when the value depends on the plugin
        // being there (plain values go in `register_options` above):
        // `pre-plugin-loaded` fires after that plugin has declared its options
        // and before it reads any, and the load WAITS for this handler.
        events::subscribe(
            &EventFilter {
                kinds: Some(vec![EventKind::PrePluginLoaded]),
                path_globs: None,
                major_modes: None,
                minor_modes: None,
            },
            1,
        );
        // DO things that need the plugin fully loaded here — enabling a mode
        // needs the mode to be registered, which has not happened yet above.
        events::subscribe(
            &EventFilter {
                kinds: Some(vec![EventKind::PluginLoaded]),
                path_globs: None,
                major_modes: None,
                minor_modes: None,
            },
            2,
        );
    }

    // React to events. Core plugins like auto-pair are on by default —
    // configure those in `register_options` above, not here.
    fn on_event(handler: u32, ev: Event) {
        // An option worked out once the plugin is there, before it reads it.
        // Full names: `set_option` prefixes a bare name with the CALLING
        // plugin's id, so `style` would be looked up as `init.style`.
        if let (1, Event::PrePluginLoaded(name)) = (handler, &ev) {
            if name == "my-plugin" {
                config::set_option("my-plugin.style", "manual");
            }
        }
        if let (2, Event::PluginLoaded(p)) = (handler, ev) {
            if p.name == "my-plugin" {
                modes::enable_mode("my-plugin-mode");
            }
        }
    }

    // Periodic work, off the keystroke path. Arm one with
    // `events::wake_every(60_000)` (it returns the id you get back here) and
    // stop it with `events::cancel_wake(id)`. Leave this empty if you arm none.
    fn on_wake(_id: u32) {}
}

export!(Config);
"####;

// ── plugin scaffold templates (`__NAME__` / `__MODE__` / `__ACTION__` tokens
//    are substituted; the code's own `{}` stay literal) ──────────────────────

const PLUGIN_CARGO_TOML: &str = r#"# A lattice plugin, compiled to a wasm32-wasip2 component.
[package]
name = "__NAME__"
version = "0.1.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[dependencies]
wit-bindgen = "0.58"

[profile.release]
opt-level = "s"
strip = true

[workspace]
"#;

const PLUGIN_WORLD_WIT: &str = r#"// Your plugin world — a grammar action + a minor mode that binds a key to it.
// Add seams (config, events, decorations, …) + their exports as you grow it.
world user-plugin {
    import grammar;
    import buffer;
    import tree-sitter;
    import modes;

    export register-grammar: func();
    export grammar-callbacks;
    export register-modes: func();
}
"#;

const PLUGIN_LIB_RS: &str = r####"//! The `__NAME__` lattice plugin. A grammar action (`__ACTION__`) that echoes,
//! plus a minor mode (`__MODE__`) binding `gh` (Normal) to it. Edit freely;
//! rebuild + reinstall (see this dir's build steps). Browse seam signatures with
//! `:describe-plugin-api <seam>`.

// The manifest the editor reads before it loads this component — embedded in
// the `.wasm` as the `lattice-manifest` custom section, so this directory
// needs no `plugin.toml`. `default_mode` makes `__MODE__` on by default via
// the auto-registered `__NAME__.enabled` option (`:set __NAME__.enabled=false`
// turns it off). A plugin with more than one on-by-default mode uses
// `default_modes = [...]` instead — one gate, every mode named. A mode that is
// neither is registered but never activates. `version` is this crate's own,
// so `:plugins` shows the release you built and Cargo.toml is the one place
// it changes.
const MANIFEST: &[u8] = concat!(
    "version = \"",
    env!("CARGO_PKG_VERSION"),
    "\"\n",
    r#"
id = "__NAME__"
provides = ["grammar", "modes"]
default_mode = "__MODE__"
"#
)
.as_bytes();
#[unsafe(link_section = "lattice-manifest")]
#[used]
static LATTICE_MANIFEST: [u8; MANIFEST.len()] = *MANIFEST.first_chunk().unwrap();

wit_bindgen::generate!({ world: "user-plugin", path: "wit" });

use exports::lattice::plugin_host::grammar_callbacks::Guest as GrammarCallbacks;
use lattice::plugin_host::buffer::Document;
use lattice::plugin_host::modes::{
    ActivationPolicy, BindingMode, ModeCapabilities, ModeDeclaration, ModeKeymapBinding, ModeKind,
};
use lattice::plugin_host::tree_sitter::TreeSnapshot;
use lattice::plugin_host::types::{
    ActionContext, ActionSpec, Args, EchoLevel, EchoPayload, Effect, ExCommandContext,
    MotionContext, MotionResult, OperatorContext, Range, TextObjectContext,
};
use lattice::plugin_host::{grammar, modes};

struct Plugin;

const CB_HELLO: u32 = 1;

impl Guest for Plugin {
    // grammar seam — contribute one action (fired on the mode's chord).
    fn register_grammar() {
        grammar::register_action(
            "__ACTION__",
            "say hello (starter action)",
            &ActionSpec { args_schema: Vec::new() },
            CB_HELLO,
        );
    }

    // modes seam — a minor mode owning an insert/normal keymap. Bindings live at
    // MinorMode(__MODE__), never the builtin layer.
    fn register_modes() {
        modes::register_mode(&ModeDeclaration {
            id: "__MODE__".to_string(),
            kind: ModeKind::Minor,
            activation_policy: ActivationPolicy::Global,
            capabilities: ModeCapabilities::empty(),
            keymap: vec![ModeKeymapBinding {
                binding_mode: BindingMode::Normal,
                chord: "gh".to_string(),
                command: "__ACTION__".to_string(),
            }],
            // A minor mode claims no language, and this one overrides no
            // options for its buffers. Both are the normal empty case.
            target_language: None,
            options: Vec::new(),
            form: None,
            refresh_action: None,
            fold_toggle_action: None,
            implies: vec![],
        });
    }
}

impl GrammarCallbacks for Plugin {
    fn apply_action(
        callback: u32,
        _ctx: ActionContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        match callback {
            CB_HELLO => Ok(vec![Effect::Echo(EchoPayload {
                level: EchoLevel::Info,
                text: "hello from __NAME__".to_string(),
            })]),
            other => Err(format!("__NAME__: unknown action callback {other}")),
        }
    }

    // Unused grammar callbacks — return an err (logged, no-op). Fill in as needed.
    fn apply_motion(
        _c: u32,
        _ctx: MotionContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<MotionResult, String> {
        Err("__NAME__: no motions".into())
    }
    fn apply_operator(
        _c: u32,
        _ctx: OperatorContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        Err("__NAME__: no operators".into())
    }
    fn apply_text_object(
        _c: u32,
        _ctx: TextObjectContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Range, String> {
        Err("__NAME__: no text objects".into())
    }
    fn parse_ex_args(_c: u32, _rest: String, _bang: bool) -> Result<Args, String> {
        Err("__NAME__: no ex-commands".into())
    }
    fn apply_ex_command(
        _c: u32,
        _ctx: ExCommandContext,
        _doc: &Document,
        _tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        Err("__NAME__: no ex-commands".into())
    }
}

export!(Plugin);
"####;

/// Scaffold `~/.config/lattice/init/` (the user config). Returns an error (never
/// a panic) on a missing config home or a non-empty existing config.
pub fn scaffold_init() -> Result<()> {
    let dir = lattice_config::config_home()
        .context("no config home directory on this platform (set $XDG_CONFIG_HOME)")?
        .join("lattice")
        .join("init");
    write_scaffold_init(&dir)?;

    let d = dir.display();
    println!("Created a starter lattice config at {d}\n");
    let ready = ensure_toolchain(&dir);
    println!();
    if ready {
        println!("Next — start lattice. It compiles the config on first start (about a");
        println!("minute, once; the result is cached) and loads it.");
    } else {
        println!("Once that is done, start lattice: it compiles the config on first");
        println!("start (about a minute, once; the result is cached) and loads it.");
    }
    println!("Edit src/lib.rs to customise, then `:reload-config` in the running");
    println!("editor — it rebuilds and reloads, no restart. See `:help init`.");
    Ok(())
}

/// Scaffold a starter plugin project `~/.config/lattice/plugins/<name>/`. The
/// name must be lowercase kebab-case (a valid cargo crate + plugin id).
pub fn scaffold_plugin(name: &str) -> Result<()> {
    validate_plugin_name(name)?;
    let dir = lattice_config::config_home()
        .context("no config home directory on this platform (set $XDG_CONFIG_HOME)")?
        .join("lattice")
        .join("plugins")
        .join(name);
    write_scaffold_plugin(&dir, name)?;

    let d = dir.display();
    println!("Created a starter plugin `{name}` at {d}\n");
    let ready = ensure_toolchain(&dir);
    println!();
    if ready {
        println!("Next — start lattice. It compiles the plugin on first start (about a");
        println!("minute, once; the result is cached) and loads it.");
    } else {
        println!("Once that is done, start lattice: it compiles the plugin on first");
        println!("start (about a minute, once; the result is cached) and loads it.");
    }
    println!("`{name}.enabled` (default true) turns its `{name}-mode` on; it binds `gh`");
    println!("(Normal) to a starter action. Edit src/lib.rs to grow it, then press `b`");
    println!("on its row in `:plugins` to rebuild and reload — a build that fails shows");
    println!("the compiler's report there. See `:help plugins` and");
    println!("`:describe-plugin-api <seam>`.");
    Ok(())
}

/// Check the machine can build what was just scaffolded, fix what can be fixed
/// without asking, and say exactly what is left. Returns whether a build can
/// run now.
///
/// A scaffold is a cargo crate, and lattice is routinely installed on machines
/// with no Rust at all — the release archive needs none. Printing "run `rustup
/// target add …`" at a user who has no `rustup` was the whole of the previous
/// guidance, and the failure it led to (a config that silently never loads)
/// was only visible in `*messages*`.
///
/// What it will and will not do on its own: adding the wasm target to an
/// existing rustup install is small, idempotent and the obvious intent of
/// `--scaffold-*`, so it runs. Installing Rust itself is not — that is a
/// `curl | sh` of someone else's installer, so it is printed, never run.
fn ensure_toolchain(dir: &Path) -> bool {
    use lattice_plugin_loader::{Toolchain, ToolchainProblem, WASM_TARGET};

    let Some(problem) = Toolchain::probe(dir).problem() else {
        println!("Toolchain: cargo and the {WASM_TARGET} target are installed.");
        return true;
    };

    if problem == (ToolchainProblem::NoWasmTarget { rustup: true }) {
        println!("Toolchain: adding the {WASM_TARGET} target (rustup target add {WASM_TARGET})…");
        // In `dir`, so the target lands on the toolchain rustup resolves
        // there — the one the build will use. Output is inherited: this
        // downloads, and a silent pause reads as a hang.
        let added = std::process::Command::new("rustup")
            .current_dir(dir)
            .args(["target", "add", WASM_TARGET])
            .status()
            .is_ok_and(|status| status.success());
        if added && Toolchain::probe(dir).problem().is_none() {
            println!("Toolchain: ready.");
            return true;
        }
        println!("Toolchain: could not add the target automatically.");
    }

    println!("Toolchain: {problem}.");
    println!("{}", problem.hint());
    let remedy = problem.remedy();
    if !remedy.is_empty() {
        println!();
        for command in remedy {
            println!("  {command}");
        }
        if problem == ToolchainProblem::NoCargo {
            println!("\n(Windows: download rustup-init.exe from https://rustup.rs instead of");
            println!("the first line. Open a new shell afterwards so `cargo` is on PATH.)");
        }
    }
    false
}

/// A plugin name must be a valid cargo crate name + WIT-friendly id: lowercase,
/// starting with a letter, only `a-z0-9-`.
fn validate_plugin_name(name: &str) -> Result<()> {
    let ok = name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.ends_with('-');
    if !ok {
        bail!("plugin name `{name}` must be lowercase kebab-case (e.g. `my-plugin`)");
    }
    Ok(())
}

/// Write the init config scaffold into `dir` — the pure filesystem half of
/// [`scaffold_init`], testable against any dir.
fn write_scaffold_init(dir: &Path) -> Result<()> {
    prepare_dir(dir)?;
    write(&dir.join("wit").join("init.wit"), INIT_WIT)?;
    write_wit_package(dir);
    write(&dir.join("Cargo.toml"), CARGO_TOML)?;
    write(&dir.join("src").join("lib.rs"), LIB_RS)?;
    Ok(())
}

/// Write the plugin scaffold for `name` into `dir` — the pure filesystem half of
/// [`scaffold_plugin`], testable against any dir.
fn write_scaffold_plugin(dir: &Path, name: &str) -> Result<()> {
    prepare_dir(dir)?;
    let sub = |t: &str| {
        t.replace("__NAME__", name)
            .replace("__MODE__", &format!("{name}-mode"))
            .replace("__ACTION__", &format!("{name}-hello"))
    };
    // NOT `plugin.wit`. The editor's own API package has a file of that name,
    // and the build service rewrites the package into `wit/` before every
    // build it runs — so a world stored there was replaced by the editor's
    // base `plugin` world, and the scaffold stopped compiling the first time
    // anything but a hand-run `cargo build` built it. Named for the world it
    // declares, which the package will not use.
    write(
        &dir.join("wit").join(lattice_plugin_loader::USER_WORLD_FILE),
        PLUGIN_WORLD_WIT,
    )?;
    write_wit_package(dir);
    write(&dir.join("Cargo.toml"), &sub(PLUGIN_CARGO_TOML))?;
    write(&dir.join("src").join("lib.rs"), &sub(PLUGIN_LIB_RS))?;
    Ok(())
}

/// Create `dir/src` + `dir/wit`, refusing a non-empty existing `dir`.
fn prepare_dir(dir: &Path) -> Result<()> {
    if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
        bail!(
            "{} already exists and is not empty — edit it in place, or remove it first",
            dir.display()
        );
    }
    std::fs::create_dir_all(dir.join("src"))
        .with_context(|| format!("creating {}", dir.display()))?;
    std::fs::create_dir_all(dir.join("wit"))?;
    Ok(())
}

/// Seed `dir/wit/` with the editor's API package, the way the build writes it:
/// the generated files and the `.gitignore` that keeps them out of git.
///
/// A seed, not a sync — the build service refreshes this on every build; what
/// it buys here is a project whose `wit_bindgen::generate!` expands in an IDE
/// before the editor has ever built it. Written after the user's world, so
/// the one refresh both the build and this use sees the whole directory.
fn write_wit_package(dir: &Path) {
    lattice_plugin_loader::refresh_wit_package(dir);
}

fn write(path: &Path, content: &str) -> Result<()> {
    std::fs::write(path, content).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaffolds_a_complete_buildable_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("init");
        write_scaffold_init(&dir).unwrap();

        // The hand-written files + a non-empty embedded wit package.
        assert!(dir.join("Cargo.toml").exists());
        assert!(dir.join("src/lib.rs").exists());
        assert!(
            !dir.join("plugin.toml").exists(),
            "the manifest is embedded in the component (PMF.12)"
        );
        assert!(dir.join("wit/init.wit").exists());
        assert!(
            dir.join("wit/types.wit").exists(),
            "the API package is copied"
        );
        assert!(
            lattice_wit::file_names().next().is_some(),
            "wit package embedded at build"
        );

        // The manifest the editor discovers declares the init id, and is
        // placed in the section the loader reads.
        let lib = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        assert!(lib.contains("id = \"init\""));
        assert!(lib.contains("link_section = \"lattice-manifest\""));

        // The user's world names no API version: it belongs to the package
        // the editor writes beside it, so an API version change leaves it be.
        let init_wit = std::fs::read_to_string(dir.join("wit/init.wit")).unwrap();
        assert!(
            !declares_a_package(&init_wit),
            "init.wit declares no package: {init_wit}"
        );
        assert_resolves(&dir.join("wit"), "init");
        assert_ignores_only_generated(&dir.join("wit"), "init.wit");
    }

    fn declares_a_package(wit: &str) -> bool {
        wit.lines().any(|l| l.trim_start().starts_with("package "))
    }

    /// The scaffolded `wit/` resolves as one package holding `world`, through
    /// the same parser `wit_bindgen::generate!` uses.
    fn assert_resolves(wit: &Path, world: &str) {
        let mut resolve = wit_parser::Resolve::default();
        let (package, _) = resolve
            .push_dir(wit)
            .unwrap_or_else(|e| panic!("the scaffolded wit/ resolves: {e:#}"));
        assert!(
            resolve.packages[package].worlds.contains_key(world),
            "world `{world}` is in the API package"
        );
    }

    /// `wit/.gitignore` lists the generated files and not the user's world.
    fn assert_ignores_only_generated(wit: &Path, user_world: &str) {
        let ignore = std::fs::read_to_string(wit.join(".gitignore")).unwrap();
        assert!(ignore.lines().any(|l| l == "types.wit"), "{ignore}");
        assert!(!ignore.lines().any(|l| l == user_world), "{ignore}");
    }

    #[test]
    fn refuses_to_clobber_a_non_empty_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("init");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keep.me"), "existing config").unwrap();
        assert!(
            write_scaffold_init(&dir).is_err(),
            "won't overwrite existing config"
        );
    }

    #[test]
    fn scaffolds_a_plugin_with_name_substituted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("my-plugin");
        write_scaffold_plugin(&dir, "my-plugin").unwrap();

        assert!(dir.join("wit/user-plugin.wit").exists());
        assert!(
            dir.join("wit/types.wit").exists(),
            "the API package is copied"
        );
        let world = std::fs::read_to_string(dir.join("wit/user-plugin.wit")).unwrap();
        assert!(!declares_a_package(&world), "no API version: {world}");
        assert_resolves(&dir.join("wit"), "user-plugin");
        assert_ignores_only_generated(&dir.join("wit"), "user-plugin.wit");

        assert!(!dir.join("plugin.toml").exists());
        let manifest = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        assert!(manifest.contains("id = \"my-plugin\""));
        assert!(manifest.contains("default_mode = \"my-plugin-mode\""));

        let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(cargo.contains("name = \"my-plugin\""));

        let lib = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        assert!(lib.contains("\"my-plugin-mode\"") && lib.contains("\"my-plugin-hello\""));
        assert!(!lib.contains("__NAME__"), "all tokens substituted");
    }

    #[test]
    fn rejects_bad_plugin_names() {
        assert!(validate_plugin_name("my-plugin").is_ok());
        assert!(validate_plugin_name("foo2").is_ok());
        for bad in ["My-Plugin", "1foo", "foo_bar", "foo bar", "foo-", ""] {
            assert!(
                validate_plugin_name(bad).is_err(),
                "{bad} should be rejected"
            );
        }
    }
}
