//! PM.5: the build service — a plugin source directory becomes a cached
//! `.wasm` component.
//!
//! Design: [`plugin-manager.md`](../../../docs/dev/architecture/plugin-manager.md)
//! §5. One primitive with two callers (§6): every user plugin, and the
//! user's own `init.rs`.
//!
//! ## The requirement that shapes everything here
//!
//! **A warm boot with an unchanged source must not rebuild.** A cold
//! component build is seconds to minutes; paying that on every start
//! would make the editor unusable, so the service is a *cache* with a
//! build fallback, not a build step with a cache in front. That is what
//! the `.build-stamp` is for: it records what the artifact was built
//! from and (WT.3) what it was built *against*, and a stamp matching on
//! both short-circuits to a pure load.
//!
//! The second half is not symmetry for its own sake. A source that did
//! not change, compiled against an ABI that did, looked current under a
//! source-only stamp — so it was loaded, failed to instantiate, and
//! said nothing at all. That is the whole of the failure
//! `wit-ownership.md` was written for, and no amount of source
//! fingerprinting can see it.
//!
//! ## Failure is a skip, never a stall
//!
//! Three failure modes, three different answers, and the middle one is
//! the one worth naming:
//!
//! - **No artifact, build fails** → [`BuildOutcome::Failed`]. The plugin
//!   does not load. Logged, surfaced in `:plugins`; boot continues.
//! - **An artifact exists, a *stale* rebuild fails** →
//!   [`BuildOutcome::StaleKept`]. The previous artifact keeps loading.
//!   A user who pushes a broken revision to a plugin they depend on
//!   should lose the *new* code, not the working editor they had five
//!   minutes ago.
//! - **Stamp matches** → [`BuildOutcome::Cached`]. No toolchain is
//!   invoked at all, so a machine with no Rust installed still boots
//!   every already-built plugin.
//!
//! Nothing in this module panics and nothing blocks: the caller runs
//! [`build_plugin`] on `spawn_blocking` (paramount goal #1 / #4 — never
//! the boot or actor thread).

use std::path::{Path, PathBuf};

/// The file recording what the cached artifact was built from.
const STAMP_FILE: &str = ".build-stamp";

/// Produces a `.wasm` component from a source directory.
///
/// A trait rather than a free function so the staleness, caching and
/// failure logic below can be tested without a `wasm32-wasip2`
/// toolchain — those are the parts with the interesting behaviour, and
/// they should not be untestable on a machine that cannot compile a
/// component.
pub trait ComponentBuilder: Send + Sync {
    /// Build `source_dir`; return the path of the produced component.
    fn build(&self, source_dir: &Path) -> Result<PathBuf, String>;
}

/// The real builder: `cargo build --release --target wasm32-wasip2`.
///
/// Runs in a **clean environment**. Inherited workspace `RUSTFLAGS` /
/// target / rustc-wrapper settings break a wasm build, which is the
/// same lesson `lattice-plugin-host`'s `build.rs` and `cargo xtask
/// build-core-plugins` both already encode — this is the third site, so
/// the env-scrubbing list is deliberately identical to theirs.
#[derive(Debug, Default, Clone, Copy)]
pub struct CargoComponentBuilder;

impl ComponentBuilder for CargoComponentBuilder {
    fn build(&self, source_dir: &Path) -> Result<PathBuf, String> {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        let target_dir = source_dir.join("target");
        let output = std::process::Command::new(&cargo)
            .current_dir(source_dir)
            .args(["build", "--release", "--target", WASM_TARGET])
            // Pin the target dir so a leaked `CARGO_TARGET_DIR` cannot
            // redirect the output away from where we stage from.
            .arg("--target-dir")
            .arg(&target_dir)
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_BUILD_RUSTFLAGS")
            .env_remove("CARGO_BUILD_TARGET")
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("RUSTC")
            .env_remove("RUSTC_WRAPPER")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .output()
            .map_err(|e| match e.kind() {
                // The commonest first-run failure there is: lattice came from
                // a release archive and the machine has never had Rust on it.
                // "No such file or directory" names neither the cause nor the
                // fix, so say both.
                std::io::ErrorKind::NotFound => ToolchainProblem::NoCargo.report(),
                _ => format!("failed to run cargo: {e}"),
            })?;
        if !output.status.success() {
            let tail = diagnostics(&String::from_utf8_lossy(&output.stderr));
            // Only now, on the failure path, is the toolchain probed: it
            // costs three process spawns, and a build that succeeded has
            // already answered the question.
            return Err(explain_failure(
                &output.status.to_string(),
                &tail,
                Toolchain::probe(source_dir).problem(),
            ));
        }
        let release = target_dir.join(WASM_TARGET).join("release");
        find_component(&release)
            .ok_or_else(|| format!("build produced no .wasm in {}", release.display()))
    }
}

/// The target every component is compiled for.
pub const WASM_TARGET: &str = "wasm32-wasip2";

/// How many lines of compiler output a failure keeps.
const MAX_DIAGNOSTIC_LINES: usize = 80;

/// The compiler's diagnostics out of cargo's stderr, for `:plugins`.
///
/// Two things the previous "last 20 lines" got wrong. It kept cargo's
/// progress chatter (`Compiling wasmparser v0.251.0`), which on a cold build
/// is most of the output and none of the answer. And it kept the **tail**:
/// rustc reports errors in source order and ends with a summary, so with more
/// than a screenful the tail is `error: could not compile` and the cause —
/// the first error, the one everything after it usually follows from — is
/// exactly what was cut.
///
/// So: progress lines dropped, the **head** kept, and a truncation says how
/// much is missing and how to see it.
fn diagnostics(stderr: &str) -> String {
    const PROGRESS: &[&str] = &[
        "Compiling ",
        "Checking ",
        "Downloading ",
        "Downloaded ",
        "Updating ",
        "Locking ",
        "Adding ",
        "Blocking ",
        "Fresh ",
        "Finished ",
    ];
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|line| {
            let line = line.trim_start();
            !PROGRESS.iter().any(|verb| line.starts_with(verb))
        })
        .collect();
    // Leading / trailing blank lines are left behind by the filter.
    let first = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(0);
    let last = lines
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .map_or(first, |i| i + 1);
    let lines = &lines[first..last.max(first)];
    if lines.len() <= MAX_DIAGNOSTIC_LINES {
        return lines.join("\n");
    }
    let mut kept = lines[..MAX_DIAGNOSTIC_LINES].join("\n");
    kept.push_str(&format!(
        "\n… {} more lines — `cargo build --release --target {WASM_TARGET}` \
         in the plugin's directory shows all of it",
        lines.len() - MAX_DIAGNOSTIC_LINES
    ));
    kept
}

/// A failed build's message. A toolchain problem leads when there is one,
/// because then the compiler output underneath is a symptom (`can't find
/// crate for core`) rather than the cause.
///
/// This used to append "Is the target installed?" to every failure, which
/// sent a user with a plain type error in their `init.rs` off to reinstall a
/// target they already had.
fn explain_failure(status: &str, tail: &str, problem: Option<ToolchainProblem>) -> String {
    match problem {
        Some(problem) => format!(
            "cargo build failed ({status}): {}\n{tail}",
            problem.report()
        ),
        None => format!("cargo build failed ({status})\n{tail}"),
    }
}

/// What this machine has of the toolchain a source build needs.
///
/// lattice itself needs none of it — a release archive runs on a machine
/// that has never seen Rust, and every already-built plugin still loads
/// ([`BuildOutcome::Cached`]). It is `init.rs`, and any plugin installed
/// from source, that need `cargo` and the [`WASM_TARGET`] standard library.
/// That requirement surfaces at the user's first `--scaffold-init`, so the
/// probe exists to state it there rather than leave it to be discovered from
/// a build failure in `*messages*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Toolchain {
    /// `cargo --version` ran. False covers both "not installed" and a
    /// rustup shim with no toolchain behind it — the remedy is the same.
    pub cargo: bool,
    /// `rustup` is on `PATH`, so a missing target can be added for the user.
    pub rustup: bool,
    /// The [`WASM_TARGET`] standard library is installed.
    pub wasm_target: bool,
}

/// What stands between this machine and a component build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolchainProblem {
    /// No working `cargo`.
    NoCargo,
    /// `cargo` works but the [`WASM_TARGET`] standard library is absent.
    /// `rustup` says whether `rustup target add` is available to fix it.
    NoWasmTarget { rustup: bool },
}

impl Toolchain {
    /// Probe from `dir`. The directory matters: rustup resolves the active
    /// toolchain per directory (`rust-toolchain.toml`, `rustup override`),
    /// so the answer has to come from where the build will run.
    ///
    /// Blocking — three short process spawns. Never the UI or actor thread.
    pub fn probe(dir: &Path) -> Self {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        let runs = |program: &str, args: &[&str]| {
            std::process::Command::new(program)
                .current_dir(dir)
                .args(args)
                .output()
                .ok()
                .filter(|out| out.status.success())
        };
        // `--print target-libdir` answers for rustup and distro Rust alike:
        // rustc prints where the target's libraries WOULD be whether or not
        // they are installed, so the directory's existence is the test.
        let wasm_target = runs(
            "rustc",
            &["--print", "target-libdir", "--target", WASM_TARGET],
        )
        .map(|out| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
        .is_some_and(|libdir| libdir.is_dir());
        Toolchain {
            cargo: runs(&cargo, &["--version"]).is_some(),
            rustup: runs("rustup", &["--version"]).is_some(),
            wasm_target,
        }
    }

    /// The first thing to fix, if anything. `None` means a build can run.
    pub fn problem(&self) -> Option<ToolchainProblem> {
        if !self.cargo {
            Some(ToolchainProblem::NoCargo)
        } else if !self.wasm_target {
            Some(ToolchainProblem::NoWasmTarget {
                rustup: self.rustup,
            })
        } else {
            None
        }
    }
}

impl ToolchainProblem {
    /// The commands that fix it, one per line, ready to paste. Empty when
    /// there is no command to give — a Rust that did not come from rustup
    /// gets its target from wherever that Rust came from.
    pub fn remedy(&self) -> Vec<String> {
        let add_target = format!("rustup target add {WASM_TARGET}");
        match self {
            ToolchainProblem::NoCargo => vec![
                "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh".to_string(),
                add_target,
            ],
            ToolchainProblem::NoWasmTarget { rustup: true } => vec![add_target],
            ToolchainProblem::NoWasmTarget { rustup: false } => Vec::new(),
        }
    }
}

impl ToolchainProblem {
    /// What to do about it, as a sentence — the half of the answer that is
    /// not a command.
    pub fn hint(&self) -> &'static str {
        match self {
            ToolchainProblem::NoCargo => {
                "init.rs and source plugins are compiled on this machine, so they need it.\n\
                 Install Rust from https://rustup.rs, then add the wasm target:"
            }
            ToolchainProblem::NoWasmTarget { rustup: true } => "Add it:",
            ToolchainProblem::NoWasmTarget { rustup: false } => {
                "Install the target's standard library from wherever Rust came from,\n\
                 or switch to rustup (https://rustup.rs)."
            }
        }
    }

    /// The whole answer over several short lines: what is wrong, what to do,
    /// and the commands. For `:plugins`, which does not wrap — as one
    /// sentence this ran off the right edge of an 80-column window exactly
    /// where the URL and the command were.
    pub fn report(&self) -> String {
        let mut report = format!("{self}.\n{}", self.hint());
        for command in self.remedy() {
            report.push_str("\n    ");
            report.push_str(&command);
        }
        report
    }
}

impl std::fmt::Display for ToolchainProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ToolchainProblem::NoCargo => {
                write!(f, "Rust is not installed (no working `cargo` on PATH)")
            }
            ToolchainProblem::NoWasmTarget { rustup: true } => {
                write!(f, "the `{WASM_TARGET}` target is not installed")
            }
            ToolchainProblem::NoWasmTarget { rustup: false } => write!(
                f,
                "the `{WASM_TARGET}` target is not installed, and this Rust did \
                 not come from rustup"
            ),
        }
    }
}

/// The single `.wasm` in `dir`, if there is exactly one.
///
/// "Exactly one" rather than "the first": a directory with two
/// components is ambiguous, and silently picking one would stage an
/// artifact the user did not mean to ship.
fn find_component(dir: &Path) -> Option<PathBuf> {
    let mut found: Option<PathBuf> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("wasm") {
            if found.is_some() {
                tracing::warn!(dir = %dir.display(), "more than one .wasm; refusing to guess");
                return None;
            }
            found = Some(path);
        }
    }
    found
}

/// What [`build_plugin`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildOutcome {
    /// The stamp matched; no toolchain was invoked.
    Cached { artifact: PathBuf },
    /// Built (or rebuilt) now.
    Fresh { artifact: PathBuf },
    /// A stale rebuild failed, but a previous artifact is still there
    /// and still loads. The plugin runs old code; the error surfaces.
    StaleKept { artifact: PathBuf, error: String },
    /// No usable artifact. The plugin does not load.
    Failed { error: String },
}

impl BuildOutcome {
    /// The artifact to load, if any.
    pub fn artifact(&self) -> Option<&Path> {
        match self {
            BuildOutcome::Cached { artifact }
            | BuildOutcome::Fresh { artifact }
            | BuildOutcome::StaleKept { artifact, .. } => Some(artifact),
            BuildOutcome::Failed { .. } => None,
        }
    }

    /// The error, if the build did not fully succeed. `StaleKept`
    /// carries one *and* an artifact — a partial success is not a
    /// silent one.
    pub fn error(&self) -> Option<&str> {
        match self {
            BuildOutcome::StaleKept { error, .. } | BuildOutcome::Failed { error } => Some(error),
            _ => None,
        }
    }
}

/// A fingerprint of `source_dir`'s contents, for staleness comparison.
///
/// Max mtime plus file count, walking the source tree and skipping
/// `target/`, `.git/` and hidden entries. The file count is what makes
/// a *deletion* register: mtimes only ever move forward, so a removed
/// file would otherwise leave the stamp unchanged and the artifact
/// wrongly considered current.
///
/// Not a content hash. Hashing every byte of a cargo project on every
/// boot is real I/O for a check that runs before we know whether we
/// even need to build, and mtime+count is what cargo itself trusts for
/// the same job.
pub fn source_stamp(source_dir: &Path) -> String {
    let mut newest: u128 = 0;
    let mut files: u64 = 0;
    let mut stack = vec![source_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            // An unreadable subdirectory is not worth failing over; it
            // just does not contribute to the fingerprint.
            Err(e) => {
                tracing::debug!(dir = %dir.display(), error = %e, "stamp: skipping unreadable dir");
                continue;
            }
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // Build output and VCS metadata churn constantly and say
            // nothing about the source; including them would make every
            // boot look stale.
            if name.starts_with('.') || name == "target" {
                continue;
            }
            // What a build or a running plugin leaves at the top of a
            // directory that is its own staging dir. A plugin built IN PLACE
            // (`init`, or a project under `plugins/`) has its component
            // staged beside its source, cargo's lockfile written there, and
            // the host's per-plugin state under `data/`. Counting any of them
            // made the fingerprint a function of the build's own output: the
            // stamp was taken before the build, the build then changed the
            // directory, and so every boot found a "changed source", invoked
            // cargo, restaged — and moved the mtime again. The one requirement
            // this module exists for, broken for exactly the plugins a user
            // is most likely to be editing.
            //
            // Top level only: a `data/` or a `.wasm` deeper in the tree is
            // the author's, and is source.
            if dir == source_dir && is_in_place_product(&name, &entry) {
                continue;
            }
            // The API package the refresh writes into `wit/` is generated
            // input, not source: it is rewritten whenever the editor's API
            // changes, and a change within one API generation does not make
            // an artifact stale. Its generation is the stamp's other half.
            if dir == source_dir.join("wit") && is_generated_api_file(&name) {
                continue;
            }
            let path = entry.path();
            match entry.file_type() {
                Ok(ft) if ft.is_dir() => stack.push(path),
                Ok(_) => {
                    files += 1;
                    if let Ok(meta) = entry.metadata()
                        && let Ok(modified) = meta.modified()
                        && let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH)
                    {
                        newest = newest.max(since.as_nanos());
                    }
                }
                Err(_) => {}
            }
        }
    }
    format!("mtime:{newest}:files:{files}")
}

/// Is this top-level entry something a build or a running plugin put there,
/// rather than source? See the call site in [`source_stamp`].
///
/// `Cargo.lock` is the judgement call. It can be hand-edited (`cargo
/// update`), and then the artifact really is out of date; but cargo also
/// rewrites it during the very build being stamped, and a fingerprint cannot
/// tell those apart. The self-inflicted rebuild is the one that fires on
/// every boot, so that is the one ruled out — after a manual `cargo update`,
/// `b` in `:plugins` rebuilds.
fn is_generated_api_file(name: &str) -> bool {
    lattice_wit::file_names().any(|generated| generated == name)
}

fn is_in_place_product(name: &str, entry: &std::fs::DirEntry) -> bool {
    let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
    match name {
        "data" => is_dir,
        "Cargo.lock" => !is_dir,
        _ => !is_dir && name.ends_with(".wasm"),
    }
}

/// What a cached artifact was built **from** and **against**.
///
/// *Against* is the plugin API generation (`0.8`), not a hash of the package:
/// a component links in any editor serving the same generation, because
/// wasmtime resolves an `@0.8.0` import against an `@0.8.1` definition, so a
/// change within a generation leaves a built artifact loadable. A new
/// generation is a breaking change, and only then is the artifact rebuilt
/// from an unchanged source. Keying on the whole package's fingerprint
/// rebuilt every plugin on any edit to any `.wit` file, comments included.
///
/// Rendered as two prefixed lines so it stays greppable by a human looking at
/// a broken install, and so a later field can be added without another format
/// break:
///
/// ```text
/// api:0.8
/// source:mtime:1756...:files:12
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    /// The plugin API generation the component was compiled against.
    pub api: String,
    /// The source-tree fingerprint from [`source_stamp`].
    pub source: String,
}

impl Stamp {
    /// The stamp for `source_dir` as built by *this* lattice, right now.
    pub fn current(source_dir: &Path) -> Self {
        Self {
            api: lattice_wit::api_generation().to_string(),
            source: source_stamp(source_dir),
        }
    }

    /// Parse a stamp file's contents.
    ///
    /// `None` for anything without both fields, which includes every stamp
    /// written by an older lattice (a bare source fingerprint, or an `abi:`
    /// package hash). That is the conservative direction: an unparseable
    /// stamp makes no claim, so the artifact is rebuilt once rather than
    /// trusted.
    pub fn parse(text: &str) -> Option<Self> {
        let field = |key: &str| {
            text.lines()
                .find_map(|l| l.trim().strip_prefix(key))
                .map(str::to_string)
        };
        Some(Self {
            api: field("api:")?,
            source: field("source:")?,
        })
    }

    /// Whether this artifact is current for `other` — both halves must agree.
    fn matches(&self, other: &Stamp) -> bool {
        self.api == other.api && self.source == other.source
    }

    fn render(&self) -> String {
        format!("api:{}\nsource:{}\n", self.api, self.source)
    }
}

/// Where a plugin's cached artifact lives.
pub fn artifact_path(user_root: &Path, name: &str) -> PathBuf {
    user_root.join(name).join(format!("{name}.wasm"))
}

fn stamp_path(user_root: &Path, name: &str) -> PathBuf {
    user_root.join(name).join(STAMP_FILE)
}

/// Build `name` from `source_dir` into `user_root`, unless the cached
/// artifact is already current.
///
/// `pinned` skips the staleness check entirely: build only if the
/// artifact is **absent**. That is the escape hatch for a user who
/// wants a known-good build to stay put regardless of what the source
/// tree does.
///
/// Blocking. Run it on `spawn_blocking` — never the boot or actor
/// thread (§5).
pub fn build_plugin(
    builder: &dyn ComponentBuilder,
    source_dir: &Path,
    name: &str,
    user_root: &Path,
    pinned: bool,
) -> BuildOutcome {
    let artifact = artifact_path(user_root, name);
    let has_artifact = artifact.is_file();

    let cached_stamp = || {
        std::fs::read_to_string(stamp_path(user_root, name))
            .ok()
            .as_deref()
            .and_then(Stamp::parse)
    };

    // Pinned + present: never look at the source at all.
    if pinned && has_artifact {
        warn_if_api_skewed(cached_stamp().as_ref(), name);
        return BuildOutcome::Cached { artifact };
    }

    refresh_wit_package(source_dir);

    let stamp = Stamp::current(source_dir);
    if has_artifact && !pinned && cached_stamp().is_some_and(|cached| cached.matches(&stamp)) {
        tracing::debug!(
            plugin = name,
            "build: stamp matches; loading cached artifact"
        );
        return BuildOutcome::Cached { artifact };
    }

    tracing::info!(plugin = name, "building plugin from source");
    match builder.build(source_dir) {
        Ok(produced) => match stage(&produced, source_dir, &artifact, user_root, name, &stamp) {
            Ok(()) => BuildOutcome::Fresh { artifact },
            Err(error) => fail(has_artifact, artifact, error, name),
        },
        Err(error) => fail(has_artifact, artifact, error, name),
    }
}

/// A pinned artifact built against another API generation: say so, and load
/// it anyway. A pin exists to say *keep this build*; if the component cannot
/// link, the load failure names it and this line is there to explain why.
///
/// `warn!` rather than `debug!` because it is one-shot and user-actionable:
/// the answer is to drop `pinned` from the plugin's `require` so it rebuilds.
fn warn_if_api_skewed(stamped: Option<&Stamp>, name: &str) {
    let Some(stamped) = stamped else { return };
    if stamped.api != lattice_wit::api_generation() {
        tracing::warn!(
            plugin = name,
            built_against = %stamped.api,
            this_editor = %lattice_wit::api_generation(),
            "pinned artifact was built against another plugin API generation; \
             loading it anyway — drop `pinned` from its require to rebuild"
        );
    }
}

/// Write the editor's plugin API package into the source's `wit/` before
/// cargo runs.
///
/// `wit_bindgen::generate!` resolves its `path` at macro expansion, so the
/// package must be on disk beside the crate: a build-time need, met by the
/// build. The process doing it is the one about to instantiate the component,
/// so a component is always compiled against the API of the host that loads
/// it. A source that declares a `lattice-wit` build-dependency writes the
/// package again from its own `build.rs`, which runs after this, so a pin the
/// source declares wins.
///
/// **What is written here is generated input, and the user's files hold no
/// API version.** The user's world (`init.wit`, `user-plugin.wit`) sits in the
/// API package without a `package` line of its own, so an API generation
/// change touches nothing the user wrote, and a world written by an older
/// lattice has its now-stale `package lattice:plugin-host@X;` line removed
/// (see [`unversion_user_worlds`]). The generated files are listed in a
/// self-ignoring `wit/.gitignore`, so a config kept in git does not churn
/// with every editor version.
///
/// **Content-preserving.** `write_to` leaves a file already holding the right
/// bytes untouched, so a warm boot moves no mtime. The generated files are
/// not part of the source fingerprint either; the stamp's API generation is
/// what decides whether an API change makes an artifact stale.
///
/// Failure is logged and skipped, never fatal: whatever `wit/` is already
/// there may well be fine, and refusing to build because a refresh failed
/// would turn a recoverable condition into a missing feature.
pub fn refresh_wit_package(source_dir: &Path) {
    let dir = source_dir.join("wit");
    match sync_wit_package(source_dir) {
        Ok(()) => tracing::debug!(dir = %dir.display(), "wit package refreshed"),
        Err(error) => tracing::warn!(
            dir = %dir.display(),
            %error,
            "could not refresh the wit package; building against whatever is there"
        ),
    }
}

/// [`refresh_wit_package`], reporting a failure to write the package instead
/// of logging it: for `lattice --wit-sync`, where the failure is the answer
/// the user asked for. The build and the repair run this one body, so they
/// cannot disagree about what a refreshed `wit/` holds.
pub fn sync_wit_package(source_dir: &Path) -> std::io::Result<()> {
    let dir = source_dir.join("wit");
    rescue_scaffolded_world(&dir);
    prune_dropped_api_files(&dir);
    lattice_wit::write_to(&dir)?;
    unversion_user_worlds(&dir);
    write_generated_gitignore(&dir);
    Ok(())
}

/// The `.gitignore` the refresh keeps in `wit/`: every generated file, and
/// itself, so nothing it lists (and not the file itself) shows up in a
/// repository the source lives in. A file the user wrote is not listed.
fn generated_gitignore() -> String {
    let mut text = String::from(
        "# Written by lattice: the plugin API package, generated on every build.\n\
         # Your own world file is not listed here; keep that one in git.\n\
         .gitignore\n",
    );
    for name in lattice_wit::file_names() {
        text.push_str(name);
        text.push('\n');
    }
    text
}

/// Delete the files an earlier refresh generated that the API no longer has.
///
/// Left in place, such a file would look like one the user wrote: it would
/// lose its package line and join the package, dangling references and all.
/// Ours is exactly what the previous `wit/.gitignore` listed, so nothing the
/// user wrote is touched; a `wit/` without one (written before the list
/// existed) prunes nothing.
fn prune_dropped_api_files(wit_dir: &Path) {
    let Ok(listed) = std::fs::read_to_string(wit_dir.join(".gitignore")) else {
        return;
    };
    for name in listed.lines().map(str::trim) {
        let generated_wit =
            name.ends_with(".wit") && !name.contains(['/', '\\']) && !name.starts_with('.');
        if !generated_wit || is_generated_api_file(name) {
            continue;
        }
        let path = wit_dir.join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => {
                tracing::debug!(path = %path.display(), "removed a file the plugin API no longer has")
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(
                path = %path.display(),
                %error,
                "could not remove a file the plugin API no longer has; the build may fail on it"
            ),
        }
    }
}

fn write_generated_gitignore(wit_dir: &Path) {
    let path = wit_dir.join(".gitignore");
    let wanted = generated_gitignore();
    if std::fs::read_to_string(&path).is_ok_and(|have| have == wanted) {
        return;
    }
    if let Err(error) = std::fs::write(&path, wanted) {
        tracing::debug!(path = %path.display(), %error, "could not write wit/.gitignore");
    }
}

/// Remove the `package lattice:plugin-host@X;` line from each world file the
/// user wrote in `wit_dir`.
///
/// A user's world used to declare the API package, version and all, beside
/// the generated copy. When the API moved to a new version the generated files
/// moved with it and the user's file did not, and a package declared at two
/// versions does not parse: `init.rs` stopped building. Without the line the
/// file belongs to whatever version the generated files declare, so it never
/// needs to change again. Only that one line goes, and only from a file that
/// declares a world, which every user world does; a world declaring a package
/// of its own is left alone.
fn unversion_user_worlds(wit_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(wit_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".wit") || is_generated_api_file(&name) {
            continue;
        }
        let path = entry.path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let declares_a_world = text.lines().any(|l| l.trim_start().starts_with("world "));
        if !declares_a_world {
            continue;
        }
        let Some(unversioned) = without_api_package_line(&text) else {
            continue;
        };
        match std::fs::write(&path, unversioned) {
            Ok(()) => tracing::info!(
                path = %path.display(),
                "removed the plugin API version from your world file; \
                 it now follows the API this editor serves"
            ),
            Err(error) => tracing::warn!(
                path = %path.display(),
                %error,
                "could not remove the API version from your world file; \
                 the build fails once the API version moves"
            ),
        }
    }
}

/// `text` without its `package lattice:plugin-host@...;` line, or `None` when
/// it has none.
fn without_api_package_line(text: &str) -> Option<String> {
    let mut removed = false;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if !removed && trimmed.starts_with("package lattice:plugin-host@") && trimmed.ends_with(';')
        {
            removed = true;
            continue;
        }
        out.push_str(line);
    }
    removed.then(|| out.trim_start_matches(['\n', '\r']).to_string())
}

/// Where a scaffolded plugin keeps its own world. Named for the world it
/// declares; the canonical package has no file of this name.
pub const USER_WORLD_FILE: &str = "user-plugin.wit";

/// Move a pre-0.9.4 scaffold's world out of the refresh's way.
///
/// `--scaffold-plugin` used to write the plugin's world to `wit/plugin.wit` —
/// a name the canonical package also uses. The refresh below would overwrite
/// it with the editor's base `plugin` world: the author's file gone, and a
/// build that then fails on `World user-plugin not found`. That was latent
/// while only hand-run cargo built these projects; it stops being latent the
/// moment the editor builds them, so the file is moved first.
///
/// Recognised by content, not by name alone: only a `plugin.wit` that
/// declares `world user-plugin` is the scaffold's, and nothing is moved over
/// an existing destination.
fn rescue_scaffolded_world(wit_dir: &Path) {
    let legacy = wit_dir.join("plugin.wit");
    let rescued = wit_dir.join(USER_WORLD_FILE);
    if rescued.exists() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&legacy) else {
        return;
    };
    if !text.contains("world user-plugin") {
        return;
    }
    match std::fs::rename(&legacy, &rescued) {
        Ok(()) => tracing::info!(
            from = %legacy.display(),
            to = %rescued.display(),
            "moved the plugin's world out of a file the API package also uses"
        ),
        Err(error) => tracing::warn!(
            path = %legacy.display(),
            %error,
            "could not move the plugin's world; the API refresh will overwrite it"
        ),
    }
}

/// Whether two paths name the same file on disk.
///
/// Compared after canonicalisation rather than as strings: the same directory
/// reached as itself and as `<parent>/<name>` is one directory spelled two
/// ways, which is precisely the init dir's case. A path that cannot be
/// canonicalised (the destination does not exist yet — the common staging
/// case) is not the source, so the copy proceeds.
fn is_same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Turn a build/stage error into the right outcome: keep a previous
/// artifact when one exists, otherwise report a hard failure.
fn fail(has_artifact: bool, artifact: PathBuf, error: String, name: &str) -> BuildOutcome {
    if has_artifact {
        tracing::warn!(
            plugin = name,
            %error,
            "rebuild failed; keeping the previously built artifact"
        );
        BuildOutcome::StaleKept { artifact, error }
    } else {
        tracing::warn!(plugin = name, %error, "build failed; plugin will not load");
        BuildOutcome::Failed { error }
    }
}

/// Copy the built component and the source's manifest into the user
/// root, then write the stamp.
///
/// The stamp is written **last, and only on full success**. A stamp
/// written before the copy would mark a half-staged plugin as current
/// and suppress the rebuild that would fix it — the artifact and the
/// claim about it have to land in that order.
fn stage(
    produced: &Path,
    source_dir: &Path,
    artifact: &Path,
    user_root: &Path,
    name: &str,
    stamp: &Stamp,
) -> Result<(), String> {
    let dir = user_root.join(name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    if !is_same_file(produced, artifact) {
        std::fs::copy(produced, artifact)
            .map_err(|e| format!("stage {} → {}: {e}", produced.display(), artifact.display()))?;
    }
    // The manifest travels with the artifact: discovery reads both out
    // of the user root, and a staged `.wasm` with no `plugin.toml`
    // beside it is invisible to it.
    let manifest_src = source_dir.join("plugin.toml");
    if manifest_src.is_file() {
        let manifest_dst = dir.join("plugin.toml");
        // **A source that IS its own staging dir must not be copied over.**
        // `init.rs` is exactly that: `build_init_if_needed` passes
        // `user_root = <config>/lattice` and `name = "init"`, so
        // `user_root.join(name)` is the init dir the source lives in, and
        // `manifest_src == manifest_dst`.
        //
        // `fs::copy(p, p)` does not no-op — it opens the destination with
        // `O_TRUNC` before reading the source, then reports `Ok(0)`. The
        // manifest is left EMPTY and the build reports success. Next boot the
        // empty manifest has no `id`, so init.rs fails to load, and because
        // that failure is a `debug!` the user sees an editor with no config
        // and no message. Whatever init.rs `require`d never installs either.
        if !is_same_file(&manifest_src, &manifest_dst) {
            std::fs::copy(&manifest_src, &manifest_dst)
                .map_err(|e| format!("stage manifest → {}: {e}", manifest_dst.display()))?;
        }
    } else {
        // PMF.10: a source that dropped its `plugin.toml` for an embedded
        // manifest must not leave the copy staged by an earlier build behind.
        // The embedded one would win anyway; a stale file is only confusing.
        // It cannot be the source's own: the source has none, which is how we
        // got here.
        let _ = std::fs::remove_file(dir.join("plugin.toml"));
        // PMF.1: no `plugin.toml` is fine when the component carries its
        // manifest — discovery reads it from the artifact.
        let embedded = std::fs::read(artifact).ok().and_then(|bytes| {
            lattice_plugin_host::PluginManifest::from_component_bytes(&bytes)
                .ok()
                .flatten()
        });
        if embedded.is_none() {
            return Err(format!(
                "source has no plugin.toml at {}, and its component embeds no manifest",
                manifest_src.display()
            ));
        }
    }
    std::fs::write(stamp_path(user_root, name), stamp.render())
        .map_err(|e| format!("write build stamp: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A builder that records how many times it ran and writes a stub
    /// component. Standing in for the toolchain is the whole point —
    /// the behaviour under test is the caching, not cargo.
    struct FakeBuilder {
        calls: AtomicUsize,
        fail: bool,
        /// Produce a component that embeds `id = "demo"` (PMF.1), instead
        /// of a stub with no manifest.
        embed: bool,
    }

    impl FakeBuilder {
        fn ok() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                fail: false,
                embed: false,
            }
        }
        fn failing() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                fail: true,
                embed: false,
            }
        }
        fn embedding() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                fail: false,
                embed: true,
            }
        }
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl ComponentBuilder for FakeBuilder {
        fn build(&self, source_dir: &Path) -> Result<PathBuf, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err("compile error".into());
            }
            // Write OUTSIDE the source tree. Real cargo emits into
            // `target/`, which the stamp excludes; a fake that dirtied
            // the source would make every build look stale and quietly
            // invert the test it appears in.
            let out = source_dir
                .parent()
                .unwrap_or(source_dir)
                .join("fake-build-out.wasm");
            if self.embed {
                // A component header, then a top-level `lattice-manifest`
                // custom section — all the manifest reader looks at.
                let mut bytes = b"\0asm\x0d\x00\x01\x00".to_vec();
                let name = b"lattice-manifest";
                let payload = b"id = \"demo\"\n";
                bytes.push(0);
                bytes.push((1 + name.len() + payload.len()) as u8);
                bytes.push(name.len() as u8);
                bytes.extend_from_slice(name);
                bytes.extend_from_slice(payload);
                std::fs::write(&out, bytes).unwrap();
            } else {
                std::fs::write(&out, b"\0asm-stub").unwrap();
            }
            Ok(out)
        }
    }

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// Unique temp dir. The counter is load-bearing under parallel
    /// `cargo test`: a timestamp alone collides.
    #[test]
    fn a_scaffolded_world_survives_the_api_refresh() {
        // A pre-0.9.4 scaffold: the plugin's world in `wit/plugin.wit`.
        let dir = tempdir("rescue-world");
        let wit = dir.join("wit");
        std::fs::create_dir_all(&wit).unwrap();
        let world = "package lattice:plugin-host@0.1.0;\nworld user-plugin {}\n";
        std::fs::write(wit.join("plugin.wit"), world).unwrap();

        refresh_wit_package(&dir);

        // The author's world is intact under its new name, less the API
        // version it no longer names…
        let unversioned = "world user-plugin {}\n";
        assert_eq!(
            std::fs::read_to_string(wit.join(USER_WORLD_FILE)).unwrap(),
            unversioned
        );
        // …and `plugin.wit` is now the editor's, as the refresh intends.
        let canonical = std::fs::read_to_string(wit.join("plugin.wit")).unwrap();
        assert!(canonical.contains("world plugin"));
        assert!(!canonical.contains("world user-plugin"));

        // A second refresh has nothing to rescue and must not touch it.
        refresh_wit_package(&dir);
        assert_eq!(
            std::fs::read_to_string(wit.join(USER_WORLD_FILE)).unwrap(),
            unversioned
        );
    }

    /// A world written by an older lattice declared the API package at the
    /// version it was scaffolded against. Once the API moved, the package was
    /// declared at two versions and `init.rs` stopped building. The refresh
    /// removes that one line, and leaves the rest of the file as it was.
    #[test]
    fn a_user_world_loses_its_stale_api_version_and_nothing_else() {
        let dir = tempdir("unversion");
        let wit = dir.join("wit");
        std::fs::create_dir_all(&wit).unwrap();
        let world = "package lattice:plugin-host@0.1.0;\n\n\
                     // Your init.rs world.\n\
                     world init {\n    import config;\n}\n";
        std::fs::write(wit.join("init.wit"), world).unwrap();
        let own = "package local:mine;\nworld mine {}\n";
        std::fs::write(wit.join("mine.wit"), own).unwrap();

        refresh_wit_package(&dir);

        assert_eq!(
            std::fs::read_to_string(wit.join("init.wit")).unwrap(),
            "// Your init.rs world.\nworld init {\n    import config;\n}\n"
        );
        assert_eq!(
            std::fs::read_to_string(wit.join("mine.wit")).unwrap(),
            own,
            "a world in a package of its own is not the API's to edit"
        );
    }

    /// The generated files are listed in a `.gitignore` that also ignores
    /// itself, so a config kept in git does not change with each editor
    /// version. The user's own world is not listed.
    #[test]
    fn the_generated_api_files_are_ignored_and_the_user_world_is_not() {
        let dir = tempdir("gitignore");
        let wit = dir.join("wit");
        std::fs::create_dir_all(&wit).unwrap();
        std::fs::write(wit.join("init.wit"), "world init {}\n").unwrap();

        refresh_wit_package(&dir);

        let ignore = std::fs::read_to_string(wit.join(".gitignore")).unwrap();
        let listed: Vec<&str> = ignore.lines().filter(|l| !l.starts_with('#')).collect();
        assert!(listed.contains(&".gitignore"));
        for name in lattice_wit::file_names() {
            assert!(listed.contains(&name), "{name} is generated, so ignored");
        }
        assert!(!listed.contains(&"init.wit"), "the user's world is kept");
    }

    /// A file an earlier refresh generated and the API has since dropped is
    /// removed, rather than mistaken for the user's and folded into the
    /// package. Only what the previous `.gitignore` listed is ours.
    #[test]
    fn a_file_the_api_dropped_is_removed_and_the_users_are_kept() {
        let dir = tempdir("prune");
        let wit = dir.join("wit");
        std::fs::create_dir_all(&wit).unwrap();
        refresh_wit_package(&dir);
        let ignore = wit.join(".gitignore");
        let mut listed = std::fs::read_to_string(&ignore).unwrap();
        listed.push_str("dropped.wit\n");
        std::fs::write(&ignore, listed).unwrap();
        let dropped = "package lattice:plugin-host@0.1.0;\ninterface dropped {}\n";
        std::fs::write(wit.join("dropped.wit"), dropped).unwrap();
        let unlisted = "package lattice:plugin-host@0.1.0;\ninterface mine {}\n";
        std::fs::write(wit.join("mine.wit"), unlisted).unwrap();
        std::fs::write(wit.join("init.wit"), "world init {}\n").unwrap();

        refresh_wit_package(&dir);

        assert!(
            !wit.join("dropped.wit").exists(),
            "ours, and gone from the API"
        );
        assert!(wit.join("init.wit").exists());
        assert_eq!(
            std::fs::read_to_string(wit.join("mine.wit")).unwrap(),
            unlisted,
            "not listed, so not ours; it declares no world, so it is not edited"
        );
        assert!(
            !std::fs::read_to_string(&ignore)
                .unwrap()
                .lines()
                .any(|l| l == "dropped.wit"),
            "and the list no longer names it"
        );
    }

    /// The generated API files are not source: rewriting one (as a new
    /// lattice serving the same API generation does) leaves the artifact
    /// current. Editing the user's own world does not.
    #[test]
    fn only_the_users_files_count_as_source() {
        let root = tempdir("generated");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();
        std::fs::create_dir_all(src.join("wit")).unwrap();
        std::fs::write(src.join("wit").join("init.wit"), "world init {}\n").unwrap();
        build_plugin(&b, &src, "demo", &user, false);
        let before = source_stamp(&src);

        let generated = lattice_wit::file_names().next().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(
            src.join("wit").join(generated),
            "// another patch release\n",
        )
        .unwrap();
        assert_eq!(source_stamp(&src), before, "a generated file is not source");
        assert!(matches!(
            build_plugin(&b, &src, "demo", &user, false),
            BuildOutcome::Cached { .. }
        ));
        assert_eq!(b.calls(), 1, "no rebuild within an API generation");

        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(src.join("wit").join("init.wit"), "world init { }\n").unwrap();
        assert_ne!(source_stamp(&src), before, "the user's world is source");
    }

    #[test]
    fn diagnostics_drop_cargo_progress_and_keep_the_compiler() {
        let stderr = "   Compiling wasmparser v0.251.0\n   Compiling lattice-init v0.0.0 (/x)\n\
                      error[E0063]: missing field `minor_modes`\n  --> src/lib.rs:43:14\n\n\
                      error: could not compile `lattice-init` (lib) due to 1 previous error\n";
        let kept = diagnostics(stderr);
        assert!(!kept.contains("Compiling"), "{kept}");
        assert!(kept.starts_with("error[E0063]"), "{kept}");
        assert!(kept.contains("--> src/lib.rs:43:14"));
        assert!(kept.ends_with("due to 1 previous error"));
    }

    #[test]
    fn a_long_build_log_keeps_the_first_error_not_the_summary() {
        // rustc reports in source order and ends with a summary. The first
        // error is the cause; keeping the tail kept the summary instead.
        let mut stderr = String::from("error[E0001]: the first error, which is the cause\n");
        for i in 0..200 {
            stderr.push_str(&format!("  filler line {i}\n"));
        }
        stderr.push_str("error: could not compile `x` due to 9 previous errors\n");
        let kept = diagnostics(&stderr);
        assert!(kept.starts_with("error[E0001]"), "{kept}");
        assert!(!kept.contains("could not compile"));
        // 202 lines in, 80 kept: the reader is told what is missing.
        assert!(kept.contains("… 122 more lines"), "{kept}");
        assert_eq!(kept.lines().count(), MAX_DIAGNOSTIC_LINES + 1);
    }

    #[test]
    fn a_missing_cargo_outranks_a_missing_target() {
        // Without cargo there is no target to speak of; reporting the target
        // first would send the user to run a `rustup` they do not have.
        let none = Toolchain {
            cargo: false,
            rustup: false,
            wasm_target: false,
        };
        assert_eq!(none.problem(), Some(ToolchainProblem::NoCargo));
    }

    #[test]
    fn a_missing_target_says_whether_rustup_can_add_it() {
        let with = |rustup| Toolchain {
            cargo: true,
            rustup,
            wasm_target: false,
        };
        assert_eq!(
            with(true).problem(),
            Some(ToolchainProblem::NoWasmTarget { rustup: true })
        );
        assert_eq!(
            with(true).problem().unwrap().remedy(),
            vec!["rustup target add wasm32-wasip2".to_string()]
        );
        // No rustup: there is no command we can honestly hand over, and
        // printing `rustup target add` anyway is the dead end this avoids.
        let distro = with(false).problem().unwrap();
        assert!(distro.remedy().is_empty());
        assert!(!distro.report().contains("rustup target add"));
    }

    #[test]
    fn a_report_fits_a_window_that_does_not_wrap() {
        // `:plugins` shows this indented by six columns and does not wrap.
        for problem in [
            ToolchainProblem::NoCargo,
            ToolchainProblem::NoWasmTarget { rustup: true },
            ToolchainProblem::NoWasmTarget { rustup: false },
        ] {
            for line in problem.report().lines() {
                assert!(
                    line.chars().count() <= 110,
                    "too long for the view: {line:?}"
                );
            }
        }
        let report = ToolchainProblem::NoCargo.report();
        assert!(report.starts_with("Rust is not installed"));
        assert!(report.ends_with("rustup target add wasm32-wasip2"));
    }

    #[test]
    fn a_complete_toolchain_has_no_problem() {
        let ready = Toolchain {
            cargo: true,
            rustup: false,
            wasm_target: true,
        };
        assert_eq!(ready.problem(), None);
    }

    #[test]
    fn installing_rust_from_nothing_ends_with_the_target() {
        // The target is the step that gets forgotten: a fresh rustup install
        // builds native code fine and fails only on the first component.
        let remedy = ToolchainProblem::NoCargo.remedy();
        assert!(remedy[0].contains("rustup.rs"));
        assert_eq!(remedy.last().unwrap(), "rustup target add wasm32-wasip2");
    }

    #[test]
    fn a_build_failure_blames_the_toolchain_only_when_it_is_at_fault() {
        let tail = "error[E0308]: mismatched types";
        let own_bug = explain_failure("exit status: 101", tail, None);
        assert!(own_bug.contains(tail));
        assert!(
            !own_bug.contains("rustup"),
            "a type error is not a toolchain problem: {own_bug}"
        );

        let no_target = explain_failure(
            "exit status: 101",
            "error[E0463]: can't find crate for `core`",
            Some(ToolchainProblem::NoWasmTarget { rustup: true }),
        );
        assert!(no_target.contains("rustup target add wasm32-wasip2"));
        // The cause leads; the compiler's symptom follows it.
        assert!(no_target.find("rustup target add") < no_target.find("E0463"));
    }

    fn tempdir(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("lattice-pm5-{tag}-{pid}-{n}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// **The init directory's shape: the source IS the staging destination.**
    ///
    /// `build_init_if_needed` passes `user_root = <config>/lattice` and
    /// `name = "init"`, so `user_root.join(name)` is the very directory the
    /// source lives in. `fs::copy(p, p)` truncates — it opens the destination
    /// with `O_TRUNC` before reading the source and then reports `Ok(0)` — so
    /// staging emptied the user's own `plugin.toml` and called it a success.
    ///
    /// The cost was invisible and total: next boot the empty manifest has no
    /// `id`, init.rs fails to load behind a `debug!`, and everything it
    /// `require`d never installs. Found on a real machine whose
    /// `~/.config/lattice/init/plugin.toml` was 0 bytes.
    #[test]
    fn staging_into_the_source_directory_does_not_empty_the_manifest() {
        let root = tempdir("selfstage");
        // The layout `build_init_if_needed` produces.
        let user_root = root.join("lattice");
        let init_dir = user_root.join("init");
        std::fs::create_dir_all(init_dir.join("src")).unwrap();
        let manifest = "id = \"init\"\nprovides = [\"modes\"]\n";
        std::fs::write(init_dir.join("plugin.toml"), manifest).unwrap();
        std::fs::write(init_dir.join("src").join("lib.rs"), "// init").unwrap();

        let builder = FakeBuilder::ok();
        let outcome = build_plugin(&builder, &init_dir, "init", &user_root, false);

        assert!(
            matches!(outcome, BuildOutcome::Fresh { .. }),
            "the build still succeeds: {outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(init_dir.join("plugin.toml")).unwrap(),
            manifest,
            "the manifest survives staging into its own directory"
        );
        assert!(
            artifact_path(&user_root, "init").is_file(),
            "and the artifact still lands"
        );
    }

    /// A minimal plugin source: a manifest and one source file.
    fn source(dir: &Path) -> PathBuf {
        let src = dir.join("src-tree");
        std::fs::create_dir_all(src.join("src")).unwrap();
        std::fs::write(src.join("plugin.toml"), "id = \"demo\"\n").unwrap();
        std::fs::write(src.join("src").join("lib.rs"), "// v1").unwrap();
        src
    }

    #[test]
    fn a_first_build_produces_and_stages_the_artifact() {
        let root = tempdir("first");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();

        let out = build_plugin(&b, &src, "demo", &user, false);
        let artifact = user.join("demo").join("demo.wasm");
        assert_eq!(
            out,
            BuildOutcome::Fresh {
                artifact: artifact.clone()
            }
        );
        assert!(artifact.is_file(), "the component is staged");
        assert!(
            user.join("demo").join("plugin.toml").is_file(),
            "the manifest travels with it, or discovery cannot see the plugin"
        );
        assert_eq!(b.calls(), 1);
    }

    #[test]
    fn an_unchanged_source_does_not_rebuild() {
        // The requirement the whole module exists for: a warm boot is a
        // pure load.
        let root = tempdir("warm");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();

        build_plugin(&b, &src, "demo", &user, false);
        let second = build_plugin(&b, &src, "demo", &user, false);

        assert!(matches!(second, BuildOutcome::Cached { .. }));
        assert_eq!(b.calls(), 1, "the toolchain must not be invoked again");
    }

    /// A builder that behaves like cargo in the one way that matters here: it
    /// writes into the source directory (the lockfile) as well as producing
    /// a component.
    struct InPlaceBuilder(AtomicUsize);

    impl ComponentBuilder for InPlaceBuilder {
        fn build(&self, source_dir: &Path) -> Result<PathBuf, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            std::fs::write(source_dir.join("Cargo.lock"), b"# lock").unwrap();
            let out = source_dir.join("target");
            std::fs::create_dir_all(&out).unwrap();
            let wasm = out.join("built.wasm");
            std::fs::write(&wasm, b"\0asm-stub").unwrap();
            Ok(wasm)
        }
    }

    /// The in-place case: the source directory IS the staging directory, as
    /// it is for `init` and for a plugin project under `plugins/`. The build
    /// stages its component beside the source and cargo writes a lockfile
    /// there — and neither may make the next boot think the source changed.
    #[test]
    fn a_plugin_built_in_place_does_not_rebuild_on_the_next_boot() {
        let root = tempdir("in-place-warm");
        let src = root.join("mine");
        std::fs::create_dir_all(src.join("src")).unwrap();
        std::fs::write(src.join("plugin.toml"), "id = \"mine\"\n").unwrap();
        std::fs::write(src.join("Cargo.toml"), "[package]\n").unwrap();
        std::fs::write(src.join("src/lib.rs"), "// v1").unwrap();
        let b = InPlaceBuilder(AtomicUsize::new(0));

        let first = build_plugin(&b, &src, "mine", &root, false);
        assert!(matches!(first, BuildOutcome::Fresh { .. }), "{first:?}");
        assert!(src.join("mine.wasm").is_file(), "staged beside its source");

        // The plugin runs and the host writes its state under `data/`.
        std::fs::create_dir_all(src.join("data")).unwrap();
        std::fs::write(src.join("data/state.json"), b"{}").unwrap();

        let second = build_plugin(&b, &src, "mine", &root, false);
        assert!(matches!(second, BuildOutcome::Cached { .. }), "{second:?}");
        assert_eq!(b.0.load(Ordering::SeqCst), 1, "cargo must not run again");

        // …and a real edit is still seen.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(src.join("src/lib.rs"), "// v2 — longer").unwrap();
        let third = build_plugin(&b, &src, "mine", &root, false);
        assert!(matches!(third, BuildOutcome::Fresh { .. }), "{third:?}");
    }

    #[test]
    fn an_edited_source_rebuilds() {
        let root = tempdir("edit");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();

        build_plugin(&b, &src, "demo", &user, false);
        // Move the mtime forward decisively — a same-nanosecond write
        // would make this test about clock resolution instead of about
        // staleness.
        let f = src.join("src").join("lib.rs");
        std::fs::write(&f, "// v2").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(120);
        let _ = filetime_set(&f, later);

        let second = build_plugin(&b, &src, "demo", &user, false);
        assert!(matches!(second, BuildOutcome::Fresh { .. }));
        assert_eq!(b.calls(), 2);
    }

    #[test]
    fn a_deleted_source_file_registers_as_stale() {
        // mtimes only move forward, so a deletion is invisible to a
        // max-mtime stamp on its own. The file count is what catches it.
        let root = tempdir("delete");
        let src = source(&root);
        std::fs::write(src.join("src").join("extra.rs"), "// x").unwrap();
        let user = root.join("user");
        let b = FakeBuilder::ok();

        build_plugin(&b, &src, "demo", &user, false);
        std::fs::remove_file(src.join("src").join("extra.rs")).unwrap();
        let second = build_plugin(&b, &src, "demo", &user, false);

        assert!(matches!(second, BuildOutcome::Fresh { .. }));
        assert_eq!(b.calls(), 2);
    }

    #[test]
    fn target_and_dotdirs_do_not_make_a_source_look_stale() {
        // Build output churns on every build; if it counted, nothing
        // would ever be cached.
        let root = tempdir("ignore");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();
        build_plugin(&b, &src, "demo", &user, false);

        std::fs::create_dir_all(src.join("target").join("deep")).unwrap();
        std::fs::write(src.join("target").join("deep").join("x.rlib"), "junk").unwrap();
        std::fs::create_dir_all(src.join(".git")).unwrap();
        std::fs::write(src.join(".git").join("HEAD"), "ref").unwrap();

        let second = build_plugin(&b, &src, "demo", &user, false);
        assert!(matches!(second, BuildOutcome::Cached { .. }));
        assert_eq!(b.calls(), 1);
    }

    /// WT.2b: the source is compiled against the API of the process compiling
    /// it. A source with no `wit/` at all — a fresh clone of a repo that
    /// gitignores it, which is the shape WT.2 gave org — becomes buildable.
    #[test]
    fn the_build_writes_the_wit_package_into_the_source() {
        let root = tempdir("witwrite");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();

        assert!(!src.join("wit").exists(), "no wit/ before the build");
        build_plugin(&b, &src, "demo", &user, false);

        for name in lattice_wit::file_names() {
            assert!(
                src.join("wit").join(name).is_file(),
                "the package landed: wit/{name}"
            );
        }
    }

    /// A copy that drifted is repaired rather than believed. This is the
    /// original defect in miniature: the plugin's `wit/` was a fork nothing
    /// updated, so it compiled against an ABI the host no longer served.
    #[test]
    fn a_drifted_wit_file_is_repaired_before_the_build() {
        let root = tempdir("witdrift");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();
        build_plugin(&b, &src, "demo", &user, false);

        let probe = src.join("wit").join("types.wit");
        std::fs::write(&probe, "// a fork from three ABI changes ago\n").unwrap();

        build_plugin(&b, &src, "demo", &user, false);
        let repaired = std::fs::read_to_string(&probe).unwrap();
        assert!(
            !repaired.contains("three ABI changes ago"),
            "the stale copy is overwritten from the canonical package"
        );
    }

    /// **The refresh must not become a rebuild trigger.** It runs before the
    /// staleness check and `wit/` counts toward the source stamp, so an
    /// unconditional write would move a mtime forward every boot, make every
    /// source read as edited, and rebuild every plugin from cold on every
    /// start — the exact opposite of what the cache exists for. The property
    /// that prevents it lives in `lattice_wit::write_to`; this is the test that
    /// would catch its loss from the side that pays for it.
    #[test]
    fn refreshing_the_wit_package_does_not_invalidate_the_cache() {
        let root = tempdir("witwarm");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();

        build_plugin(&b, &src, "demo", &user, false);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let second = build_plugin(&b, &src, "demo", &user, false);

        assert!(matches!(second, BuildOutcome::Cached { .. }));
        assert_eq!(
            b.calls(),
            1,
            "a warm boot with an untouched source stays a pure load"
        );
    }

    /// Rewrite the API half of a staged stamp, standing in for an artifact
    /// built by a lattice serving another API generation. The real change is a
    /// new lattice binary, which a unit test cannot have.
    fn forge_api(user_root: &Path, name: &str, api: &str) {
        let path = user_root.join(name).join(".build-stamp");
        let text = std::fs::read_to_string(&path).unwrap();
        let stamp = Stamp::parse(&text).unwrap();
        std::fs::write(
            &path,
            Stamp {
                api: api.to_string(),
                source: stamp.source,
            }
            .render(),
        )
        .unwrap();
    }

    /// A source nobody touched, built against another API generation, cannot
    /// link in this editor: it is rebuilt rather than loaded and left to fail.
    #[test]
    fn an_artifact_built_against_another_api_generation_is_stale() {
        let root = tempdir("apistale");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();

        build_plugin(&b, &src, "demo", &user, false);
        forge_api(&user, "demo", "0.0");

        let second = build_plugin(&b, &src, "demo", &user, false);
        assert!(
            matches!(second, BuildOutcome::Fresh { .. }),
            "the untouched source is rebuilt against the current API: {second:?}"
        );
        assert_eq!(b.calls(), 2);

        // And the rebuild records the generation it built against, or the
        // next boot would rebuild all over again.
        let text = std::fs::read_to_string(user.join("demo").join(".build-stamp")).unwrap();
        assert_eq!(
            Stamp::parse(&text).unwrap().api,
            lattice_wit::api_generation()
        );
        assert!(matches!(
            build_plugin(&b, &src, "demo", &user, false),
            BuildOutcome::Cached { .. }
        ));
        assert_eq!(b.calls(), 2, "and settles back to a pure load");
    }

    /// A stamp written by an older lattice cannot say which API generation its
    /// artifact was built against, so it is not read as agreement: the
    /// artifact is rebuilt once.
    #[test]
    fn a_legacy_stamp_does_not_support_a_cached_claim() {
        let root = tempdir("legacy");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();

        build_plugin(&b, &src, "demo", &user, false);
        // The pre-WT.3 format: the bare source fingerprint, no `abi:` line.
        let stamp_file = user.join("demo").join(".build-stamp");
        std::fs::write(&stamp_file, source_stamp(&src)).unwrap();

        let second = build_plugin(&b, &src, "demo", &user, false);
        assert!(matches!(second, BuildOutcome::Fresh { .. }));
        assert_eq!(b.calls(), 2, "rebuilt rather than trusted");
    }

    /// **A pin means keep this build.** An artifact pinned across an API
    /// generation is warned about and still loaded; if it cannot link, the
    /// load failure names it.
    #[test]
    fn a_pinned_artifact_from_another_api_generation_still_loads() {
        let root = tempdir("pinskew");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();

        build_plugin(&b, &src, "demo", &user, false);
        forge_api(&user, "demo", "0.0");

        let second = build_plugin(&b, &src, "demo", &user, true);
        assert!(
            matches!(second, BuildOutcome::Cached { .. }),
            "the pin is honoured: {second:?}"
        );
        assert_eq!(b.calls(), 1, "and no rebuild is forced behind the pin");
    }

    #[test]
    fn a_stamp_round_trips_and_a_legacy_one_does_not_parse() {
        let stamp = Stamp {
            api: "0.8".into(),
            source: "mtime:42:files:3".into(),
        };
        assert_eq!(Stamp::parse(&stamp.render()).unwrap(), stamp);
        // The older formats (a bare source fingerprint; a package hash with
        // the source), and a truncated write.
        assert!(Stamp::parse("mtime:42:files:3").is_none());
        assert!(Stamp::parse("abi:1c4e9f2a70b3d581\nsource:mtime:42:files:3").is_none());
        assert!(Stamp::parse("api:0.8").is_none());
        assert!(Stamp::parse("").is_none());
    }

    #[test]
    fn a_failed_first_build_yields_no_artifact() {
        let root = tempdir("fail");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::failing();

        let out = build_plugin(&b, &src, "demo", &user, false);
        assert!(matches!(out, BuildOutcome::Failed { .. }));
        assert_eq!(out.artifact(), None);
        assert!(out.error().unwrap().contains("compile error"));
    }

    #[test]
    fn a_failed_rebuild_keeps_the_previous_artifact_loading() {
        // The behaviour worth protecting: pushing a broken revision to a
        // plugin costs you the new code, not the editor you had.
        let root = tempdir("stale-keep");
        let src = source(&root);
        let user = root.join("user");
        build_plugin(&FakeBuilder::ok(), &src, "demo", &user, false);

        let f = src.join("src").join("lib.rs");
        std::fs::write(&f, "// broken").unwrap();
        let _ = filetime_set(
            &f,
            std::time::SystemTime::now() + std::time::Duration::from_secs(120),
        );

        let out = build_plugin(&FakeBuilder::failing(), &src, "demo", &user, false);
        match out {
            BuildOutcome::StaleKept { artifact, error } => {
                assert!(artifact.is_file(), "the old artifact is still there");
                assert!(
                    error.contains("compile error"),
                    "and the failure is not silent"
                );
            }
            other => panic!("expected StaleKept, got {other:?}"),
        }
    }

    #[test]
    fn a_pinned_plugin_ignores_source_changes() {
        let root = tempdir("pinned");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();
        build_plugin(&b, &src, "demo", &user, false);

        let f = src.join("src").join("lib.rs");
        std::fs::write(&f, "// v2").unwrap();
        let _ = filetime_set(
            &f,
            std::time::SystemTime::now() + std::time::Duration::from_secs(120),
        );

        let out = build_plugin(&b, &src, "demo", &user, true);
        assert!(matches!(out, BuildOutcome::Cached { .. }));
        assert_eq!(b.calls(), 1, "pinned means do not look at the source");
    }

    #[test]
    fn a_pinned_plugin_with_no_artifact_still_builds() {
        // Pinned means "don't rebuild", not "never build" — otherwise a
        // pinned plugin could never be installed in the first place.
        let root = tempdir("pinned-cold");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();

        let out = build_plugin(&b, &src, "demo", &user, true);
        assert!(matches!(out, BuildOutcome::Fresh { .. }));
        assert_eq!(b.calls(), 1);
    }

    /// PMF.10: a source that moves its manifest into the component (and
    /// drops `plugin.toml`) builds, and the copy staged by the last build is
    /// removed rather than left to contradict it.
    #[test]
    fn a_source_that_embeds_its_manifest_stages_no_plugin_toml() {
        let root = tempdir("embedded");
        let src = source(&root);
        let user = root.join("user");
        assert!(matches!(
            build_plugin(&FakeBuilder::ok(), &src, "demo", &user, false),
            BuildOutcome::Fresh { .. }
        ));
        assert!(user.join("demo").join("plugin.toml").is_file());

        std::fs::remove_file(src.join("plugin.toml")).unwrap();
        std::fs::write(src.join("src").join("lib.rs"), "// v2: manifest!").unwrap();
        let out = build_plugin(&FakeBuilder::embedding(), &src, "demo", &user, false);
        assert!(matches!(out, BuildOutcome::Fresh { .. }), "{out:?}");
        assert!(
            !user.join("demo").join("plugin.toml").exists(),
            "the stale staged manifest is gone"
        );
        assert_eq!(
            crate::discovery::manifest_id(&user.join("demo")).as_deref(),
            Some("demo"),
            "the plugin is still named, from the component"
        );
    }

    #[test]
    fn a_source_without_a_manifest_fails_rather_than_staging_half_a_plugin() {
        let root = tempdir("nomanifest");
        let src = root.join("bare");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("lib.rs"), "// x").unwrap();
        let user = root.join("user");

        let out = build_plugin(&FakeBuilder::ok(), &src, "demo", &user, false);
        assert!(matches!(out, BuildOutcome::Failed { .. }));
        assert!(out.error().unwrap().contains("plugin.toml"));
        assert!(
            !stamp_path(&user, "demo").exists(),
            "no stamp may be written for a build that did not fully stage"
        );
    }

    #[test]
    fn a_half_staged_plugin_rebuilds_rather_than_reporting_cached() {
        // Guards the stamp-written-last ordering: if a stamp could
        // outlive its artifact, the rebuild that would fix the install
        // would be suppressed forever.
        let root = tempdir("halfstage");
        let src = source(&root);
        let user = root.join("user");
        let b = FakeBuilder::ok();
        build_plugin(&b, &src, "demo", &user, false);

        std::fs::remove_file(artifact_path(&user, "demo")).unwrap();
        let out = build_plugin(&b, &src, "demo", &user, false);

        assert!(matches!(out, BuildOutcome::Fresh { .. }));
        assert_eq!(b.calls(), 2);
    }

    #[test]
    fn stamps_differ_between_different_sources() {
        let root = tempdir("stamps");
        let a = source(&root);
        let b = root.join("other");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("plugin.toml"), "id = \"other\"\n").unwrap();
        assert_ne!(source_stamp(&a), source_stamp(&b));
    }

    #[test]
    fn stamping_a_missing_dir_is_not_a_panic() {
        let stamp = source_stamp(Path::new("/definitely/not/here/lattice-pm5"));
        assert_eq!(stamp, "mtime:0:files:0");
    }

    /// Set a file's mtime.
    ///
    /// `std::fs::File::set_times` rather than shelling out to `touch`:
    /// the `-d @epoch` form is GNU-only and macOS rejects it, which made
    /// the first cut of these tests depend on a silent fallback that
    /// merely happened to move the clock far enough.
    fn filetime_set(path: &Path, when: std::time::SystemTime) -> std::io::Result<()> {
        let f = std::fs::OpenOptions::new().write(true).open(path)?;
        f.set_times(std::fs::FileTimes::new().set_modified(when))
    }
}
