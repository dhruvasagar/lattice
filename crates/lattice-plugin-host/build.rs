//! Builds the guests (the fixtures under `tests/fixtures/` and the bundled
//! plugins) to `wasm32-wasip2` components, so the tests and benches can make
//! real guest↔host canonical-ABI calls. Each component's path is passed on in
//! an env var, such as `PICKER_GUEST_WASM`.
//!
//! Each guest is a standalone workspace. Its finished component goes to its
//! own `target/`, where tests and tools read it. All guests share one
//! directory for intermediate files, so a dependency they lock at the same
//! version compiles once. Neither is the directory the host is building in,
//! so a guest build never waits on the host's build lock.
//!
//! Without the `wasm32-wasip2` target, no guest build starts: each env var is
//! set *empty*, there is one warning, and the dependent tests and benches
//! skip. With it installed, a guest that does not compile fails the build.
//!
//! See `docs/dev/architecture/ci-pipeline.md` §4.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() -> Result<(), String> {
    let manifest_dir = PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo"),
    );
    let wit_dir = manifest_dir.join("..").join("lattice-wit").join("wit");
    // A change to the shared WIT (the worlds the guests target) rebuilds both.
    println!("cargo:rerun-if-changed={}", wit_dir.display());

    if wasm_target() == WasmTarget::Missing {
        println!(
            "cargo:warning=guests not built: the `wasm32-wasip2` target is not installed, so \
             the tests and benches that load them will skip. \
             `rustup target add wasm32-wasip2` to run them."
        );
    }

    // Test fixtures live under `tests/fixtures/`; bundled plugins live at the
    // repo-root `plugins/`. All build the same way. Crate name uses a dash,
    // artifact uses an underscore (`trampoline-guest` → `trampoline_guest.wasm`).
    let fixtures = manifest_dir.join("tests").join("fixtures");
    build_guest(
        &fixtures.join("trampoline-guest"),
        "trampoline-guest",
        "TRAMPOLINE_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("picker-guest"),
        "picker-guest",
        "PICKER_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("view-guest"),
        "view-guest",
        "VIEW_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("completion-guest"),
        "completion-guest",
        "COMPLETION_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("grammar-guest"),
        "grammar-guest",
        "GRAMMAR_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("events-guest"),
        "events-guest",
        "EVENTS_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("decorations-guest"),
        "decorations-guest",
        "DECORATIONS_GUEST_WASM",
    )?;
    // TC.2: the sticky-context producer fixture. Walks the handed
    // `tree-snapshot`, so it is what proves a `borrow<>` survives an async
    // guest suspension (the repo's first).
    build_guest(
        &fixtures.join("context-guest"),
        "context-guest",
        "CONTEXT_GUEST_WASM",
    )?;
    // TC.4: the theme element-registration fixture.
    build_guest(
        &fixtures.join("theme-guest"),
        "theme-guest",
        "THEME_GUEST_WASM",
    )?;
    // SG.3a: the sign-declaration fixture. Redefines one of its signs, which is
    // what pins "a reload keeps the id" through the real boundary rather than
    // only in the host-side unit test.
    build_guest(
        &fixtures.join("sign-guest"),
        "sign-guest",
        "SIGN_GUEST_WASM",
    )?;
    // TR.2b: the keyed-menu fixture. Builds its rows from the passed `ctx`, so
    // it exercises the live-guest half of the seam rather than a static menu.
    build_guest(
        &fixtures.join("transient-guest"),
        "transient-guest",
        "TRANSIENT_GUEST_WASM",
    )?;
    // AT.5: the llm-tools fixture. Echoes a call's arguments, proposes an
    // edit, and reads / deletes through `host-services` so the tests can prove
    // a tool call cannot write.
    build_guest(
        &fixtures.join("llm-tools-guest"),
        "llm-tools-guest",
        "LLM_TOOLS_GUEST_WASM",
    )?;
    // CR.3: the help topic-registration fixture. Its markdown is
    // `include_str!`'d into the component, which is the seam's premise.
    build_guest(
        &fixtures.join("help-guest"),
        "help-guest",
        "HELP_GUEST_WASM",
    )?;
    // LG.3c: the language fixture. Its build.rs compiles a grammar to wasm
    // and `include_bytes!`s it in, which is both the seam's premise and the
    // workflow LG.4 expects of a real plugin.
    build_guest(
        &fixtures.join("language-guest"),
        "language-guest",
        "LANGUAGE_GUEST_WASM",
    )?;
    // CR.4: the dashboard section fixture. Renders from the passed `ctx`, so
    // it exercises the live-guest half of the seam rather than static rows.
    build_guest(
        &fixtures.join("dashboard-guest"),
        "dashboard-guest",
        "DASHBOARD_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("config-guest"),
        "config-guest",
        "CONFIG_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("modes-guest"),
        "modes-guest",
        "MODES_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("keymap-guest"),
        "keymap-guest",
        "KEYMAP_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("emacs-keys-guest"),
        "emacs-keys-guest",
        "EMACS_KEYS_GUEST_WASM",
    )?;
    // PM.7: the `require` seam's fixture — declares one plugin of each source
    // kind plus an unsafe name the host must reject.
    build_guest(
        &fixtures.join("plugin-manager-guest"),
        "plugin-manager-guest",
        "PLUGIN_MANAGER_GUEST_WASM",
    )?;
    // CM.6: the error-parser fixture — a two-line bespoke diagnostic format,
    // so the multi-line pending state the seam exists for is exercised.
    build_guest(
        &fixtures.join("error-parser-guest"),
        "error-parser-guest",
        "ERROR_PARSER_GUEST_WASM",
    )?;
    // AP.1 spike: a single component providing grammar + modes + config, loaded
    // once per seam by `tests/multiseam.rs` to prove multi-seam plugins work.
    // IM.6b: the inline-media producer fixture.
    build_guest(
        &fixtures.join("media-guest"),
        "media-guest",
        "MEDIA_GUEST_WASM",
    )?;
    // OM.A1: the agenda-row producer fixture.
    build_guest(
        &fixtures.join("agenda-guest"),
        "agenda-guest",
        "AGENDA_GUEST_WASM",
    )?;
    build_guest(
        &fixtures.join("multiseam-guest"),
        "multiseam-guest",
        "MULTISEAM_GUEST_WASM",
    )?;
    // CI.5: the init.rs-shape fixture — subscribes to plugin-loaded and calls
    // enable-mode from its handler (the with-eval-after-load pattern).
    build_guest(
        &fixtures.join("init-guest"),
        "init-guest",
        "INIT_GUEST_WASM",
    )?;
    // OA.14d: the load-time-option fixture — declares an option from `config`
    // and reads it back from `theme`, which is org's shape and the one
    // `plugin-loaded` is too late for.
    build_guest(
        &fixtures.join("preload-guest"),
        "preload-guest",
        "PRELOAD_GUEST_WASM",
    )?;
    // PO.5: the `logging` (Layer 2) fixture — a base `plugin`-world guest whose
    // `activate` calls the imported `logging.log`; `tests/logging_source.rs`
    // asserts the lines reach the tracer.
    build_guest(
        &fixtures.join("logging-guest"),
        "logging-guest",
        "LOGGING_GUEST_WASM",
    )?;
    // PR.6: the project-seam fixture — calls `root-for-buffer` /
    // `root-for-path` from `activate` and reports each answer through
    // `logging.log`, which the host test reads back out of the tracer.
    build_guest(
        &fixtures.join("project-guest"),
        "project-guest",
        "PROJECT_GUEST_WASM",
    )?;
    // The `layout` seam: the guest reads `layout.snapshot` from `activate`
    // and reports it through `logging.log`.
    build_guest(
        &fixtures.join("layout-guest"),
        "layout-guest",
        "LAYOUT_GUEST_WASM",
    )?;
    // AP.1: the first bundled plugin — a multi-seam component (grammar + modes +
    // config). Built here so the loader integration test (loaded by known path,
    // like the mode/config drains) and the eventual bundling (AP.4) have the
    // `.wasm`.
    build_guest(
        &manifest_dir
            .join("..")
            .join("..")
            .join("plugins")
            .join("auto-pair"),
        "auto-pair",
        "AUTO_PAIR_WASM",
    )?;
    // TC.5: the second bundled plugin — sticky scope headers. Multi-seam
    // (context + config + theme) from one component, the `auto-pair` shape.
    build_guest(
        &manifest_dir
            .join("..")
            .join("..")
            .join("plugins")
            .join("treesitter-context"),
        "treesitter-context",
        "TREESITTER_CONTEXT_WASM",
    )?;
    // PC.4: the third bundled plugin — a `project.el`-style command layer.
    // Grammar + events from one component, the `auto-pair` shape. Built here so
    // the loader integration test has the artifact without a prior
    // `cargo xtask build-core-plugins`.
    build_guest(
        &manifest_dir
            .join("..")
            .join("..")
            .join("plugins")
            .join("project"),
        "project",
        "PROJECT_PLUGIN_WASM",
    )?;
    // LH.1: the language-server manager. Grammar + events from one
    // component. Built here so `tests/lighthouse_install.rs` can drive a real
    // install through it without a prior `cargo xtask build-core-plugins`.
    build_guest(
        &manifest_dir
            .join("..")
            .join("..")
            .join("plugins")
            .join("lighthouse"),
        "lighthouse",
        "LIGHTHOUSE_PLUGIN_WASM",
    )?;
    // AD.3: the fourth bundled plugin, `gc` comment toggling. No test loads it
    // yet; it is built here so CI COMPILES it. Before this it was compiled
    // only by the release workflow (`cargo xtask build-core-plugins`), so a
    // WIT change that broke it surfaced at release time — and it is the
    // canonical operator example the plugin-API reference quotes, which
    // must not be able to rot unseen. `lattice-plugin-api`'s
    // `every_core_plugin_is_compiled_in_ci` keeps every `plugins/*` crate here.
    build_guest(
        &manifest_dir
            .join("..")
            .join("..")
            .join("plugins")
            .join("comment"),
        "comment",
        "COMMENT_PLUGIN_WASM",
    )?;
    // RF.2: `refactor`, the plugin that owns `refactor-mode`. Built here so CI compiles it
    // and so `lattice-ui-tui`'s `refactor_plugin` tests can load it without
    // a prior `cargo xtask build-core-plugins`.
    build_guest(
        &manifest_dir
            .join("..")
            .join("..")
            .join("plugins")
            .join("refactor"),
        "refactor",
        "REFACTOR_PLUGIN_WASM",
    )?;
    // `layout`, the plugin that owns `layout-mode`. Built here so CI compiles
    // it and so the loader and TUI tests can load the shipped component.
    build_guest(
        &manifest_dir
            .join("..")
            .join("..")
            .join("plugins")
            .join("layout"),
        "layout",
        "LAYOUT_PLUGIN_WASM",
    )?;
    Ok(())
}

/// Build one standalone `wasm32-wasip2` guest crate at `guest_dir` to a
/// component and export its path via `env_var`. `name` is the crate name; the
/// artifact is `<name-with-underscores>.wasm`.
///
/// `env_var` is empty, so the dependent test or bench skips, when the guest
/// could not be built for a reason other than its own code. A guest that does
/// not compile is an error.
fn build_guest(guest_dir: &Path, name: &str, env_var: &str) -> Result<(), String> {
    // A guest crate that isn't in the tree must be skipped BEFORE any
    // `rerun-if-changed` is emitted. Kept as a guard even though no caller
    // currently points at a missing directory: `fuzzy-finder` was removed
    // after `auto-pair` became the first bundled plugin, and its stale entry
    // here cost every build a full relink until it was found.
    //
    // This is not a tidiness point, it is the build's single biggest cost.
    // Cargo re-runs a build script on every invocation when any declared
    // `rerun-if-changed` path does not exist — it cannot prove the input is
    // unchanged, so it assumes it changed. Emitting those lines for an absent
    // directory therefore dirtied `lattice-plugin-host` on EVERY build, which
    // relinked `lattice-host` and each of its 25 integration-test binaries.
    // A fully-cached `cargo test -p lattice-host` cost ~445s almost entirely
    // in that relink; the tests themselves run in seconds.
    //
    // Skipping also emits the empty env var, so the dependent test still
    // compiles and skips gracefully — same contract as a failed build below.
    if !guest_dir.join("Cargo.toml").exists() {
        println!("cargo:rustc-env={env_var}=");
        return Ok(());
    }

    // Rebuild the guest whenever its source or manifest changes (the shared
    // WIT rerun is registered once in `main`).
    println!("cargo:rerun-if-changed={}", guest_dir.join("src").display());
    println!(
        "cargo:rerun-if-changed={}",
        guest_dir.join("Cargo.toml").display()
    );
    // A guest that bakes data files in with `include_str!` (the help
    // fixture's markdown) must rebuild when those files change. Cargo tracks
    // `include_str!` *inside* the guest's own build, but this script is what
    // starts that build, and it never re-runs unless the path is declared
    // here — so an edited doc would otherwise be tested in its stale form,
    // silently and for as long as nothing else in the guest changed.
    let doc_dir = guest_dir.join("doc");
    if doc_dir.is_dir() {
        println!("cargo:rerun-if-changed={}", doc_dir.display());
    }
    // The same hole, for data baked in from the guest's top level —
    // lighthouse `include_str!`s `registry.toml`, and a registry edit is
    // exactly the change that should re-run its tests. Only when present: a
    // declared path that does not exist re-runs this script on every build
    // (see the guard at the top of this function).
    for baked in ["registry.toml", "plugin.toml"] {
        let path = guest_dir.join(baked);
        if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }

    // Without the target every guest build fails, but only after compiling
    // its whole host-side dependency tree. `main` has already warned.
    if wasm_target() == WasmTarget::Missing {
        println!("cargo:rustc-env={env_var}=");
        return Ok(());
    }

    // The component goes to the guest's own `target/`, pinned explicitly so a
    // leaked `CARGO_TARGET_DIR` can't redirect the output out from under the
    // path we check below.
    let target_dir = guest_dir.join("target");
    let artifact = format!("{}.wasm", name.replace('-', "_"));
    let wasm = target_dir
        .join("wasm32-wasip2")
        .join("release")
        .join(&artifact);

    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let output = Command::new(&cargo)
        .current_dir(guest_dir)
        .args(["build", "--release", "--target", "wasm32-wasip2"])
        .arg("--target-dir")
        .arg(&target_dir)
        .env("CARGO_BUILD_BUILD_DIR", shared_build_dir())
        // The build script's env carries the HOST compilation's flags/target
        // (workspace lints via `CARGO_ENCODED_RUSTFLAGS`, `CARGO_BUILD_TARGET`,
        // a `RUSTC` wrapper, …). Inherited into this nested cargo they are
        // applied to the wasm build and break it — the guest must build in a
        // clean environment.
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_BUILD_RUSTFLAGS")
        .env_remove("CARGO_BUILD_TARGET")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("RUSTC")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .output();

    match output {
        Ok(o) if o.status.success() && wasm.exists() => {
            println!("cargo:rustc-env={env_var}={}", wasm.display());
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let tail: String = err.lines().rev().take(8).collect::<Vec<_>>().join(" | ");
            // A fixture that cannot COMPILE is a broken test suite. A warning
            // plus an empty env var would hide it, because the dependent test
            // reads that as "not built" and SKIPS.
            //
            // A missing toolchain is different. A contributor without
            // `wasm32-wasip2` installed cannot build any guest, and skipping is
            // the right answer for them. A guest that fails to compile is a
            // regression in this repo — and adding a WIT export does exactly
            // that to every fixture implementing the changed world.
            //
            // So only forgive the failure when the target is not known to be
            // installed. (`Missing` returned above, so that means `Unknown`.)
            if wasm_target() == WasmTarget::Installed {
                return Err(format!(
                    "the `{name}` test fixture failed to build.\n\n\
                     This is a compile error in `{}`, not a missing toolchain — \
                     `wasm32-wasip2` IS installed. Tests that load this guest \
                     would otherwise skip and the suite would report green.\n\n\
                     Last stderr: {tail}",
                    guest_dir.display()
                ));
            }
            println!(
                "cargo:warning={name} guest not built, and rustc could not say whether the \
                 `wasm32-wasip2` target is installed, so the dependent test/bench will skip. \
                 Last stderr: {tail}"
            );
            println!("cargo:rustc-env={env_var}=");
        }
        Err(e) => {
            // Cargo itself would not run. Nothing here can distinguish a
            // broken fixture from a broken environment, so this stays a
            // warning — but it is a different failure from the one above and
            // says so.
            println!("cargo:warning=could not run cargo for the {name} guest: {e}");
            println!("cargo:rustc-env={env_var}=");
        }
    }
    Ok(())
}

/// Where every guest's intermediate files go. Cargo reuses a dependency found
/// here only when its version and features match, which is why
/// `lattice-plugin-api`'s `guest_lockfiles_agree` keeps the guests' lockfiles
/// in step.
///
/// Always under the workspace's own `target/`, which is gitignored and cleared
/// by a default `cargo clean`. `xtask` and two `lattice-plugin-loader` tests
/// (for `language-guest`'s build-script output) name this path too.
fn shared_build_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/guests")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WasmTarget {
    Installed,
    Missing,
    /// rustc could not be asked. Guest builds are still tried, because
    /// skipping them on a failed question would silently skip their tests.
    Unknown,
}

/// Is `wasm32-wasip2`'s standard library present?
///
/// `--print target-libdir` names a directory that exists only when the
/// target's std is actually installed, which is what a guest build needs;
/// `rustup target list` would also match a target that is merely *known*.
///
/// Asked once and cached, because every guest needs the answer.
fn wasm_target() -> WasmTarget {
    use std::sync::OnceLock;
    static TARGET: OnceLock<WasmTarget> = OnceLock::new();
    *TARGET.get_or_init(|| {
        let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
        let answer = Command::new(rustc)
            .args(["--print", "target-libdir", "--target", "wasm32-wasip2"])
            .output();
        match answer {
            Ok(o) if o.status.success() => {
                let libdir = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
                if libdir.is_dir() {
                    WasmTarget::Installed
                } else {
                    WasmTarget::Missing
                }
            }
            _ => WasmTarget::Unknown,
        }
    })
}
