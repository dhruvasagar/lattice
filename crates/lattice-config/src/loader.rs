//! Static config-file loader (DESIGN.md §5.12; first slice of the
//! TOML surface called out in the design doc's "TOML covers static
//! option overrides only" line).
//!
//! Reads `lattice.toml` from the XDG config home
//! (`~/.config/lattice/lattice.toml` on all Unix incl. macOS, honouring
//! `$XDG_CONFIG_HOME`; see [`config_home`]) and `.lattice/config.toml`
//! from the workspace root, in that precedence order. Project beats
//! user; `:set` writes after startup beat both.
//!
//! ## Design (read-only, walk-and-set)
//!
//! The loader walks the parsed TOML table breadth-first. For each
//! sub-table, it asks: does its dotted path match a registered
//! *structural prefix* (e.g. `completion.per-language`)? If so, the
//! table is recorded verbatim in [`LoadOutcome::structural`] and
//! descent stops there -- the caller (App, plugin host) owns the
//! interpretation of structural sections. If not, descent continues
//! and any scalar leaf becomes a `parse_and_set_command("key=value")`
//! call against the supplied [`ConfigRegistry`].
//!
//! This keeps the loader policy-free for everything map-shaped:
//! plugins (Phase 7), per-language overrides (Phase 4.2.g.5 (3b)),
//! and any future structurally-typed config all flow through the
//! same `structural` bucket.
//!
//! ## Errors are warnings
//!
//! Parse failures, unknown keys, and validation rejects all
//! produce [`LoadMessage`]s the caller surfaces in its message
//! buffer. Nothing here panics or aborts startup -- a bad config
//! file is recoverable with an editor and a re-launch.
//!
//! ## What this is NOT
//!
//! - Hot reload. The loader runs once at startup; `:reload-config`
//!   is a future addition (will share the walk-and-set core).
//! - A writer. `:customize` post-1.0 is the round-trip surface;
//!   it'll move to `toml_edit` for write-preserving edits.
//! - A keymap loader. Keymaps are a separate registry; their
//!   loader will compose with this one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::registry::{ConfigError, ConfigRegistry};
// TC.2: a composite-schema option takes its TOML value whole, as a tree.
use crate::schema::{dot_path, toml_to_config_value};

/// Outcome of loading one or more TOML files. The caller drains
/// `messages` into its echo / message buffer and walks `structural`
/// to dispatch sub-tables to their owners.
#[derive(Debug, Default)]
pub struct LoadOutcome {
    /// Every diagnostic produced, in load order (files in precedence
    /// order, keys in walk order). Empty on a clean load.
    pub messages: Vec<LoadMessage>,
    /// Tables whose path matched a structural prefix. Keyed by the
    /// full dotted path (e.g. `"completion.per-language.markdown"`);
    /// value is the sub-table verbatim. `BTreeMap` so iteration
    /// order is stable -- tests depend on this.
    pub structural: BTreeMap<String, toml::Table>,
    /// Merged TOML tree of every loaded file -- preserves all
    /// keys (registered + structural + unknown) verbatim. The
    /// `extend` method deep-merges with later files overriding
    /// earlier ones at scalar leaves; nested tables merge
    /// recursively rather than being clobbered. Consumers like
    /// `workspace/configuration` (Phase 4.1 follow-up) walk this
    /// by dotted-path to surface server-namespaced config the
    /// typed registry doesn't know about.
    pub raw_tree: toml::Table,
    /// Options a previous reading of the files set and this one no longer
    /// mentions, reset to their defaults by [`load_default_paths`]. Empty at
    /// boot, when there was no previous reading.
    pub reverted: Vec<RevertedOption>,
    /// Options marked startup-only
    /// ([`ConfigRegistry::mark_startup_only`]) whose value this reading
    /// changed, in name order: they take effect at the next start.
    pub startup_only_changed: Vec<String>,
}

/// An option reset to its default because the config files stopped setting it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevertedOption {
    /// The option's canonical name.
    pub name: String,
    /// The value the file had given it.
    pub was: String,
    /// The default it holds now.
    pub now: String,
}

impl LoadOutcome {
    /// Append another outcome's messages and structural sections
    /// onto this one, preserving order, AND deep-merge the
    /// raw-tree (later overrides earlier at scalar level; nested
    /// tables merge recursively).
    pub fn extend(&mut self, other: LoadOutcome) {
        self.messages.extend(other.messages);
        for (k, v) in other.structural {
            self.structural.insert(k, v);
        }
        deep_merge_table(&mut self.raw_tree, other.raw_tree);
        self.reverted.extend(other.reverted);
        self.startup_only_changed.extend(other.startup_only_changed);
    }
}

/// Deep-merge `incoming` into `base`. For each key:
/// - Both sides are tables -> recurse.
/// - Else -> incoming wins (later loaded file overrides).
///
/// Used by `LoadOutcome::extend` so a project config's
/// `[lsp.rust-analyzer.cargo]` doesn't clobber the user's
/// `[lsp.rust-analyzer.checkOnSave]` -- both survive in the
/// merged tree.
pub(crate) fn deep_merge_table(base: &mut toml::Table, incoming: toml::Table) {
    for (key, incoming_val) in incoming {
        match (base.get_mut(&key), incoming_val) {
            (Some(toml::Value::Table(base_sub)), toml::Value::Table(in_sub)) => {
                deep_merge_table(base_sub, in_sub);
            }
            (_, val) => {
                base.insert(key, val);
            }
        }
    }
}

/// One diagnostic from the loader. Caller decides how to surface
/// it (echo, message buffer, log line); the loader stays
/// IO-agnostic.
#[derive(Debug, Clone)]
pub struct LoadMessage {
    /// Whether the whole file was lost ([`LoadMessageLevel::Error`]) or
    /// one key was rejected ([`LoadMessageLevel::Warning`]).
    pub level: LoadMessageLevel,
    /// The file the diagnostic came from.
    pub source: PathBuf,
    /// Human-readable reason, without the path prefix — the caller
    /// formats `source` and `body` together.
    pub body: String,
    /// OC.11c: the dotted option name this diagnostic is ABOUT, when it is
    /// about one.
    ///
    /// The name was always available at every site that builds one of these —
    /// it is `dotted`, and it was being formatted into [`body`](Self::body)
    /// and nowhere else. Keeping it structurally is what lets a consumer ask
    /// "did MY option fail to load" without matching a substring against a
    /// message written for a human.
    ///
    /// `None` for a diagnostic that is not about a single option: a file that
    /// could not be read, or whose TOML did not parse. **Those are not
    /// per-option failures and must not be attributed to one** — a syntax
    /// error loses the WHOLE file, every option in it, and reporting it
    /// against whichever option happened to be nearby would be worse than
    /// saying nothing.
    pub option: std::option::Option<String>,
}

/// Severity of a [`LoadMessage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadMessageLevel {
    /// Couldn't read or parse the file; nothing was applied.
    Error,
    /// File loaded but a key was rejected (unknown / invalid /
    /// validator failure). Other keys still applied.
    Warning,
}

/// Walk a TOML table by a dotted path, returning the value at
/// the leaf or `None` if any segment is missing or steps through
/// a non-table. Used by `workspace/configuration` to look up
/// server-namespaced keys (e.g. `"rust-analyzer.cargo.features"`
/// walks `tree["rust-analyzer"]["cargo"]["features"]`).
///
/// # Examples
///
/// ```
/// use lattice_config::lookup_dotted_path;
///
/// let tree: toml::Table = "[rust-analyzer.cargo]\nfeatures = \"all\"".parse().unwrap();
/// let v = lookup_dotted_path(&tree, "rust-analyzer.cargo.features");
/// assert_eq!(v.and_then(|v| v.as_str()), Some("all"));
/// // Stepping through a non-table, or a missing segment, is `None`.
/// assert!(lookup_dotted_path(&tree, "rust-analyzer.cargo.features.x").is_none());
/// assert!(lookup_dotted_path(&tree, "rust-analyzer.check").is_none());
/// ```
pub fn lookup_dotted_path<'a>(tree: &'a toml::Table, path: &str) -> Option<&'a toml::Value> {
    let mut node: &toml::Table = tree;
    let segments: Vec<&str> = path.split('.').collect();
    let last_idx = segments.len().checked_sub(1)?;
    for (i, seg) in segments.iter().enumerate() {
        let value = node.get(*seg)?;
        if i == last_idx {
            return Some(value);
        }
        node = value.as_table()?;
    }
    None
}

/// The XDG config base directory for lattice's config root.
///
/// Resolves the XDG Base Directory config home so lattice's config lives
/// under `~/.config/lattice/` on **every** Unix — macOS included — instead of
/// the platform-native `~/Library/Application Support` that `dirs::config_dir`
/// returns there. This matches the convention every developer CLI / editor
/// uses (Helix, Neovim, Zed's CLI, alacritty, starship, …): on macOS they read
/// `~/.config/<app>`, not `~/Library/Application Support/<app>`.
///
/// Precedence (per the XDG Base Directory spec):
/// 1. `$XDG_CONFIG_HOME` when set to an **absolute** path — honoured on every
///    platform so an explicit override always wins (a set-but-relative or
///    empty value is spec-invalid and ignored).
/// 2. `~/.config` on Unix (via `$HOME`).
/// 3. `dirs::config_dir()` elsewhere (Windows → `%APPDATA%`).
///
/// `None` only when neither the override nor the home directory resolves.
pub fn config_home() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    #[cfg(unix)]
    let fallback = dirs::home_dir().map(|h| h.join(".config"));
    #[cfg(not(unix))]
    let fallback = dirs::config_dir();
    resolve_config_home(xdg, fallback)
}

/// The cache root, `<config-home>/lattice/cache/`.
///
/// Lattice keeps every path it owns under one root (see
/// `docs/dev/architecture/plugin-data-location.md`), caches included — they
/// used to sit in `dirs::cache_dir()`, the last paths outside it. The `cache`
/// subdirectory names the one directory that is always safe to delete: every
/// entry is regenerable (wasmtime's compiled modules, plugin source
/// checkouts, the picker's MRU index).
///
/// `None` when no config home resolves, which callers read as "persistence
/// disabled" rather than an error.
pub fn cache_home() -> Option<PathBuf> {
    cache_home_from(config_home().as_deref())
}

/// The user's lattice directory, `<config-home>/lattice/`: where
/// `lattice.toml`, `init.rs` and the user's layouts live. `None` when no config
/// home resolves.
pub fn lattice_home() -> Option<PathBuf> {
    config_home().map(|d| d.join("lattice"))
}

/// The entries of [`lattice_home`] the editor itself owns: its settings, the
/// user's `init` crate, installed plugins and their data, compiled-module
/// caches, snippets and tutor scores. A plugin's `{config}/<dir>` grant may
/// not name one, since writing there would rewrite the user's config or
/// another plugin. A new path the editor keeps here is added here too.
pub const LATTICE_HOME_RESERVED: &[&str] = &[
    "lattice.toml",
    "init",
    "init.rs",
    "plugins",
    "cache",
    "snippets",
    "snippet-packs",
    "tutor-scores.toml",
];

/// Pure resolver behind [`cache_home`].
pub fn cache_home_from(config_home: Option<&Path>) -> Option<PathBuf> {
    config_home.map(|d| d.join("lattice").join("cache"))
}

/// Move `old` to `new` if `old` exists and `new` does not, returning whether
/// anything moved. Works for a file or a directory.
///
/// The one-time carry behind every path this project has relocated. A
/// destination that already exists wins and the old copy is left alone:
/// whatever a newer lattice wrote is the live state. A failure is reported as
/// `false` rather than an error — a cache that cannot be moved is rebuilt,
/// and nothing here is worth failing a boot over.
pub fn migrate_path(old: &Path, new: &Path) -> bool {
    if old == new || !old.exists() || new.exists() {
        return false;
    }
    if let Some(parent) = new.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    // `rename` failing (a cross-device move, a permission error) is not worth
    // a message from a crate with no logger: the caller carries on with the
    // old path absent, and a cache rebuilds itself.
    std::fs::rename(old, new).is_ok()
}

/// Pure resolver behind [`config_home`], split out so the precedence logic is
/// unit-testable without mutating process-global environment variables.
fn resolve_config_home(
    xdg_config_home: Option<PathBuf>,
    fallback: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(xdg) = xdg_config_home
        && xdg.is_absolute()
    {
        return Some(xdg);
    }
    fallback
}

/// Default user config path: `<config_home>/lattice/lattice.toml`, i.e.
/// `~/.config/lattice/lattice.toml` (honouring `$XDG_CONFIG_HOME`). See
/// [`config_home`] for the cross-platform resolution. `None` when no config
/// home resolves (no `$XDG_CONFIG_HOME` override and no `$HOME`).
pub fn default_user_config_path() -> Option<PathBuf> {
    config_home().map(|d| d.join("lattice").join("lattice.toml"))
}

/// Default project config path: `<workspace_root>/.lattice/config.toml`.
/// Caller supplies `workspace_root` (typically the directory the
/// editor was launched in, walked up to the first `.git` /
/// `.lattice/` marker if desired).
pub fn project_config_path(workspace_root: &Path) -> PathBuf {
    workspace_root.join(".lattice").join("config.toml")
}

/// Load both default paths in standard precedence order: user
/// first, then project. Missing files are silent (no message).
/// `structural_prefixes` lists dotted prefixes the caller wants
/// to handle itself (e.g. `&["completion.per-language", "plugin"]`).
pub fn load_default_paths(
    registry: &ConfigRegistry,
    workspace_root: Option<&Path>,
    structural_prefixes: &[&str],
) -> LoadOutcome {
    let user = default_user_config_path();
    let project = workspace_root.map(project_config_path);
    load_paths(
        registry,
        user.as_deref(),
        project.as_deref(),
        structural_prefixes,
    )
}

/// [`load_default_paths`] with the two files named: the user's, then the
/// project's. Either may be absent, or name a file that does not exist.
pub fn load_paths(
    registry: &ConfigRegistry,
    user: Option<&Path>,
    project: Option<&Path>,
    structural_prefixes: &[&str],
) -> LoadOutcome {
    let mut out = LoadOutcome::default();
    // OC.11c: cleared ONCE per load, not once per file. A load is a fresh
    // reading of the whole configuration, so the previous reading's failures
    // go wholesale — an option whose failing line the user DELETED produces no
    // message at all, and a per-message update would leave its record behind
    // forever. Clearing inside `load_file` would instead have the PROJECT
    // config wipe what the user config just recorded.
    registry.clear_all_failed_assignments();
    // PMF.16: likewise what this reading will hold for plugins' options — a line
    // deleted since the last read must not keep applying. `init.rs`'s are its
    // own, cleared when it reloads.
    registry.clear_held(crate::registry::HeldSource::ConfigFile);
    registry.clear_held(crate::registry::HeldSource::ProjectFile);
    // What the previous reading applied; this reading records afresh, and the
    // difference is what the user removed.
    let previous = registry.take_file_applied();
    let startup_only: Vec<(String, std::option::Option<String>)> = registry
        .startup_only()
        .into_iter()
        .map(|name| {
            let value = registry.lookup(&name).map(|o| o.get_formatted());
            (name, value)
        })
        .collect();
    if let Some(user) = user
        && user.exists()
    {
        out.extend(load_file(registry, user, structural_prefixes));
    }
    if let Some(proj) = project
        && proj.exists()
    {
        out.extend(load_project_file(registry, proj, structural_prefixes));
    }
    out.reverted = revert_unmentioned(registry, previous, &out.messages);
    // Named when this reading changed it AND it now differs from the value in
    // effect: a reading that puts back the value the owner read leaves nothing
    // waiting for a restart.
    out.startup_only_changed = startup_only
        .into_iter()
        .filter(|(name, was)| registry.lookup(name).map(|o| o.get_formatted()) != *was)
        .filter(|(name, _)| registry.pending_restart(name).is_some())
        .map(|(name, _)| name)
        .collect();
    // Recorded from the messages rather than at each push site: the loader
    // stays IO-agnostic and builds `LoadMessage`s in a dozen places, and one
    // pass over the result is both simpler and impossible to miss an arm of.
    // Later files win, which is the precedence the loads themselves have.
    for message in &out.messages {
        if let Some(option) = &message.option {
            registry.record_failed_assignment(
                option,
                message.body.clone(),
                Some(message.source.clone()),
            );
        }
    }
    out
}

/// Reset each option `previous` recorded and this reading did not to its
/// default — when it still holds the value the file gave it.
///
/// Three cases keep their value instead. One the files still name but whose
/// new value failed (a warning in `messages`): a failed assignment is a no-op,
/// so the old value stands and stays the file's. One changed since the file
/// set it (`:set`, `init.rs`): that is a newer word than the file's. And one no
/// longer registered (its plugin unloaded): there is nothing to reset.
fn revert_unmentioned(
    registry: &ConfigRegistry,
    previous: std::collections::HashMap<String, String>,
    messages: &[LoadMessage],
) -> Vec<RevertedOption> {
    let failed: std::collections::HashSet<String> = messages
        .iter()
        .filter_map(|m| m.option.as_deref())
        .map(|name| {
            registry
                .lookup(name)
                .map_or_else(|| name.to_string(), |o| o.name().to_string())
        })
        .collect();
    let mut reverted = Vec::new();
    let mut names: Vec<(String, String)> = previous.into_iter().collect();
    names.sort();
    for (name, was) in names {
        if registry.has_file_applied(&name) {
            continue;
        }
        if failed.contains(&name) {
            registry.restore_file_applied(name, was);
            continue;
        }
        let Some(opt) = registry.lookup(&name) else {
            continue;
        };
        if opt.get_formatted() != was {
            continue;
        }
        match registry.parse_and_set_command(&format!("{name}&")) {
            Ok(_) => reverted.push(RevertedOption {
                now: opt.get_formatted(),
                name,
                was,
            }),
            Err(err) => tracing::warn!(
                target: "lattice::config",
                option = %name,
                "could not reset to its default after its config line went: {err}"
            ),
        }
    }
    reverted
}

/// Top-level tables a project's `.lattice/config.toml` may not set. A project
/// file is untrusted (it can arrive in a cloned repository), and these tables
/// carry settings with a trust table of their own, enforced where they are
/// resolved. Applying them here would write them into the global layer, above
/// every check. `llm` goes to `.lattice/llm.toml` instead.
/// `plugins` declares code to download and run, so a cloned repository must
/// never be able to name it.
const PROJECT_REFUSED_TABLES: &[(&str, &str)] = &[
    (
        "llm",
        "LLM settings are not read from the project config; put them in .lattice/llm.toml, \
         where the trust table applies",
    ),
    (
        crate::plugins::PLUGINS_TABLE,
        "plugins are not declared from the project config, which can arrive in a cloned \
         repository; declare them in your own lattice.toml or init.rs",
    ),
];

/// [`load_file`] for the project config: the same walk, minus the tables in
/// [`PROJECT_REFUSED_TABLES`], each reported as a warning naming the key.
fn load_project_file(
    registry: &ConfigRegistry,
    path: &Path,
    structural_prefixes: &[&str],
) -> LoadOutcome {
    let mut out = LoadOutcome::default();
    let project = crate::registry::HeldSource::ProjectFile;
    let Ok(text) = std::fs::read_to_string(path) else {
        return load_file_as(registry, path, structural_prefixes, project);
    };
    let Ok(mut table) = text.parse::<toml::Table>() else {
        return load_file_as(registry, path, structural_prefixes, project);
    };
    // The walk joins keys with `.`, so a quoted key `"llm.tools"` or a table
    // `["llm.providers".x]` reaches the same registry path as `[llm]` does.
    // Refuse every top-level key that IS the namespace or sits under it.
    let refused: Vec<(String, &str)> = table
        .keys()
        .filter_map(|key| {
            PROJECT_REFUSED_TABLES
                .iter()
                .find(|(ns, _)| key == ns || key.starts_with(&format!("{ns}.")))
                .map(|(_, why)| (key.clone(), *why))
        })
        .collect();
    for (key, why) in refused {
        table.remove(&key);
        out.messages.push(LoadMessage {
            level: LoadMessageLevel::Warning,
            source: path.to_path_buf(),
            body: format!("`{key}`: refused: {why}"),
            option: None,
        });
    }
    out.raw_tree = table.clone();
    let source = Source {
        path,
        held: project,
    };
    walk_table(
        registry,
        &source,
        &mut out,
        structural_prefixes,
        &[],
        &table,
    );
    out
}

/// Load a single TOML file, applying scalar leaves to `registry`
/// and bucketing structural sub-tables. The path is recorded in
/// every emitted message so the caller can surface
/// `path:reason`-style diagnostics.
pub fn load_file(
    registry: &ConfigRegistry,
    path: &Path,
    structural_prefixes: &[&str],
) -> LoadOutcome {
    load_file_as(
        registry,
        path,
        structural_prefixes,
        crate::registry::HeldSource::ConfigFile,
    )
}

/// [`load_file`], its held values counted as `held`'s.
fn load_file_as(
    registry: &ConfigRegistry,
    path: &Path,
    structural_prefixes: &[&str],
    held: crate::registry::HeldSource,
) -> LoadOutcome {
    let mut out = LoadOutcome::default();
    let text = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            out.messages.push(LoadMessage {
                level: LoadMessageLevel::Error,
                source: path.to_path_buf(),
                body: format!("read failed: {e}"),
                // The FILE could not be read — not one option's failure.
                option: None,
            });
            return out;
        }
    };
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            out.messages.push(LoadMessage {
                level: LoadMessageLevel::Error,
                source: path.to_path_buf(),
                body: format!("parse failed: {}", describe_toml_error(&text, &e)),
                // A syntax error loses every option in the file, so this
                // diagnostic belongs to none of them.
                option: None,
            });
            return out;
        }
    };
    // Stash the parsed tree before walking. Consumers like
    // `workspace/configuration` walk this by dotted-path; the
    // walker's apply-and-bucket pass below stays unchanged.
    out.raw_tree = table.clone();
    let source = Source { path, held };
    walk_table(
        registry,
        &source,
        &mut out,
        structural_prefixes,
        &[],
        &table,
    );
    out
}

/// A TOML syntax error as `line L, column C: message`, without the source
/// line. `toml`'s own `Display` quotes the offending line, and a config file
/// holds API keys and tokens: a malformed `api_key = sk-...` would put the key
/// in `*messages*` and the log. The position is enough to find it.
pub fn describe_toml_error(text: &str, e: &toml::de::Error) -> String {
    let message = e.message().trim().replace('\n', "; ");
    let Some(span) = e.span() else {
        return message;
    };
    // A span off a character boundary would panic a slice; count what can be.
    let before = text.get(..span.start.min(text.len())).unwrap_or("");
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    format!("line {line}, column {column}: {message}")
}

/// The file being walked, and which source its held values count as.
struct Source<'a> {
    path: &'a Path,
    held: crate::registry::HeldSource,
}

impl Source<'_> {
    fn to_path_buf(&self) -> PathBuf {
        self.path.to_path_buf()
    }
}

/// D1: `true` when `source` is a project file and `dotted` is an option it
/// may not set ([`ConfigRegistry::refuse_from_project`]). The value is then
/// neither set nor held, and the user is told which key had no effect.
fn project_refuses(
    registry: &ConfigRegistry,
    source: &Source<'_>,
    out: &mut LoadOutcome,
    dotted: &str,
) -> bool {
    if source.held != crate::registry::HeldSource::ProjectFile
        || !registry.refuses_from_project(dotted)
    {
        return false;
    }
    out.messages.push(LoadMessage {
        level: LoadMessageLevel::Warning,
        source: source.to_path_buf(),
        body: format!(
            "`{dotted}`: refused: it decides what a plugin may reach or whether it runs, so a \
             project's config cannot set it; set it in your own lattice.toml or init.rs"
        ),
        option: Some(dotted.to_string()),
    });
    true
}

/// Recursive walker. `prefix` is the dotted path leading to
/// `table` (empty at the root). For each child:
///
/// - **Sub-table whose path EQUALS a structural prefix** -> enter
///   namespace mode: each direct child sub-table of this node
///   becomes a structural entry (keyed by its full dotted path);
///   non-table children warn (a structural namespace can't hold
///   bare scalars in v1).
/// - **Sub-table otherwise** -> recurse with extended prefix.
/// - **Scalar leaf** -> call `parse_and_set_command` on the
///   registry, capturing any error as a warning.
///
/// The "namespace" semantics matches what the per-language
/// override + plugin-config use cases actually want:
/// `[completion.per-language.markdown]` is one entry, keyed by
/// the language id; `[plugin.rust-analyzer]` is one plugin, keyed
/// by the plugin id. Recording the *parent* (`completion.per-language`)
/// would force every caller to re-walk one extra level.
fn walk_table(
    registry: &ConfigRegistry,
    source: &Source<'_>,
    out: &mut LoadOutcome,
    structural_prefixes: &[&str],
    prefix: &[String],
    table: &toml::Table,
) {
    for (key, value) in table {
        if prefix.is_empty() {
            // Plugin declarations, read by the plugin loader
            // (`crate::plugins`). Not options: walking them would hold every
            // entry for a plugin named `plugins` and report it unclaimed.
            if key == crate::plugins::PLUGINS_TABLE {
                continue;
            }
            if key == MISTAKEN_PLUGINS_TABLE
                && let toml::Value::Table(sub) = value
            {
                warn_mistaken_plugin_declarations(source, out, sub);
            }
        }
        let mut path: Vec<String> = prefix.to_vec();
        path.push(key.clone());
        let dotted = path.join(".");
        match value {
            toml::Value::Table(sub) => {
                // TC.2: a table AT an option's name is that option's VALUE,
                // not a namespace to walk into. Checked before both branches
                // below because a composite option is a leaf — descending into
                // it would apply each of its fields as if it were an option of
                // its own, which is how `[[org.capture-templates]]` used to
                // become a pile of `unknown option` warnings.
                if apply_tree_if_composite(registry, source, out, &dotted, value) {
                    continue;
                }
                // A plugin that has not loaded: `[org.agenda]` may be one
                // option's value or a namespace of options, and only the plugin
                // can say which. Held whole here, and walked below as a
                // namespace; whichever the plugin declares claims it
                // (`ConfigRegistry::unclaimed_held`).
                hold_tree_if_awaited(registry, source, out, &dotted, value, false);
                if structural_prefixes.iter().any(|p| *p == dotted) {
                    record_namespace_children(source, out, &dotted, sub);
                } else {
                    walk_table(registry, source, out, structural_prefixes, &path, sub);
                }
            }
            scalar => {
                apply_scalar(registry, source, out, &dotted, scalar);
            }
        }
    }
}

/// The singular `plugin`, one letter from [`crate::plugins::PLUGINS_TABLE`]
/// and already taken: `plugin.trace-level` is an option, and the host buckets
/// `[plugin.<x>]` tables as structural sections nothing reads.
const MISTAKEN_PLUGINS_TABLE: &str = "plugin";

/// Warn for each `[plugin.<x>]` table that carries a `release` key: it is a
/// plugin declaration under the wrong table, and would otherwise vanish into a
/// structural section or an unknown-option warning that names the wrong cause.
fn warn_mistaken_plugin_declarations(
    source: &Source<'_>,
    out: &mut LoadOutcome,
    table: &toml::Table,
) {
    for (id, value) in table {
        if value.as_table().is_some_and(|t| t.contains_key("release")) {
            out.messages.push(LoadMessage {
                level: LoadMessageLevel::Warning,
                source: source.to_path_buf(),
                body: format!(
                    "`{MISTAKEN_PLUGINS_TABLE}.{id}` declares a release, but plugins are \
                     declared under `[{plugins}.{id}]`; this one is not installed",
                    plugins = crate::plugins::PLUGINS_TABLE,
                ),
                option: None,
            });
        }
    }
}

/// Treat `table` as a namespace -- each direct child becomes a
/// structural entry keyed by `<namespace_path>.<child>`. Non-
/// table children warn; structural namespaces in v1 hold sub-
/// tables only.
fn record_namespace_children(
    source: &Source<'_>,
    out: &mut LoadOutcome,
    namespace_dotted: &str,
    table: &toml::Table,
) {
    for (key, value) in table {
        let dotted = format!("{namespace_dotted}.{key}");
        match value {
            toml::Value::Table(sub) => {
                out.structural.insert(dotted, sub.clone());
            }
            _ => {
                out.messages.push(LoadMessage {
                    level: LoadMessageLevel::Warning,
                    source: source.to_path_buf(),
                    body: format!(
                        "`{dotted}`: structural namespace `{namespace_dotted}` \
                         expected a sub-table; got a scalar",
                    ),
                    option: Some(dotted.to_string()),
                });
            }
        }
    }
}

/// Apply a scalar leaf via `parse_and_set_command`. Captures
/// every failure mode (unknown option, validation reject, parse
/// error) as a warning -- the loader never aborts on a single
/// bad key.
fn apply_scalar(
    registry: &ConfigRegistry,
    source: &Source<'_>,
    out: &mut LoadOutcome,
    dotted: &str,
    value: &toml::Value,
) {
    // ML.5: a TOML **array** for a list-typed option (e.g.
    // `ui.modeline.left = ["core.mode", "core.path"]`) is joined into
    // the delimited form the option's `parse` accepts. For a scalar
    // option (or an unknown key) an array stays the "not applicable"
    // warning it was before — never a panic.
    // TC.2: an array-of-tables (`[[org.capture-templates]]`) reaches here as an
    // Array at the option's name. A composite option takes it whole; ML.5's
    // join-into-a-delimited-string is for the list-of-scalars options that
    // predate schemas and still spell their value as text.
    if apply_tree_if_composite(registry, source, out, dotted, value) {
        return;
    }
    // A list for a plugin that has not loaded is its option's whole value —
    // `[[org.capture-templates]]`, `agenda-files = ["~/a", "~/b"]`. Held
    // whole, and checked against the option's schema when it registers.
    if matches!(value, toml::Value::Array(_))
        && hold_tree_if_awaited(registry, source, out, dotted, value, true)
    {
        return;
    }
    if let toml::Value::Array(items) = value {
        apply_array(registry, source, out, dotted, items);
        return;
    }
    let formatted = match format_scalar(value) {
        Some(s) => s,
        None => {
            // Inline tables at scalar position aren't a known option-
            // value shape; warn so the user notices their config
            // didn't apply.
            out.messages.push(LoadMessage {
                level: LoadMessageLevel::Warning,
                source: source.to_path_buf(),
                body: format!(
                    "`{dotted}`: list / inline-table values aren't \
                     applicable to scalar options; move it under a \
                     structural section",
                ),
                option: Some(dotted.to_string()),
            });
            return;
        }
    };
    apply_assignment(registry, source, out, dotted, &formatted);
}

/// Apply a TOML **array** leaf. Only list-typed options
/// ([`crate::ErasedOption::accepts_list`], e.g. the `ui.modeline.*`
/// zone options) accept arrays; the array's scalar elements are joined
/// with `,` into the delimited string the option's
/// [`crate::OptionType::parse`] consumes (ML.5). For a scalar option or
/// an unknown key, an array stays the same "not applicable" warning as
/// before — never a panic. A nested array / inline-table element also
/// warns (list elements must be scalars in v1).
fn apply_array(
    registry: &ConfigRegistry,
    source: &Source<'_>,
    out: &mut LoadOutcome,
    dotted: &str,
    items: &[toml::Value],
) {
    let accepts_list = registry
        .lookup(dotted)
        .map(|opt| opt.accepts_list())
        .unwrap_or(false);
    if !accepts_list {
        out.messages.push(LoadMessage {
            level: LoadMessageLevel::Warning,
            source: source.to_path_buf(),
            body: format!(
                "`{dotted}`: list / inline-table values aren't \
                 applicable to scalar options; move it under a \
                 structural section",
            ),
            option: Some(dotted.to_string()),
        });
        return;
    }
    let mut parts = Vec::with_capacity(items.len());
    for item in items {
        match format_scalar(item) {
            Some(s) => parts.push(s),
            None => {
                out.messages.push(LoadMessage {
                    level: LoadMessageLevel::Warning,
                    source: source.to_path_buf(),
                    body: format!(
                        "`{dotted}`: nested list / table values aren't \
                         valid list elements",
                    ),
                    option: Some(dotted.to_string()),
                });
                return;
            }
        }
    }
    // Element ids never contain commas/spaces, so a comma join is
    // unambiguous and round-trips through the option's `parse`.
    let joined = parts.join(",");
    apply_assignment(registry, source, out, dotted, &joined);
}

/// Drive one `dotted=value` assignment against the registry, capturing
/// every failure mode (unknown option, validation reject, parse error)
/// as a warning. Shared by the scalar + array leaf paths.
fn apply_assignment(
    registry: &ConfigRegistry,
    source: &Source<'_>,
    out: &mut LoadOutcome,
    dotted: &str,
    value: &str,
) {
    if project_refuses(registry, source, out, dotted) {
        return;
    }
    // A retired name is refused naming its replacement before anything can
    // hold it as a plugin's option-to-be: the namespace it sat in may have
    // nothing else registered, and a held value would only be reported, much
    // later, as an option no plugin declared.
    if let Some(replacement) = crate::retired_option(dotted)
        && registry.lookup(dotted).is_none()
    {
        out.messages.push(LoadMessage {
            level: LoadMessageLevel::Warning,
            source: source.to_path_buf(),
            body: format!("`{dotted}` is retired: {replacement}"),
            option: Some(dotted.to_string()),
        });
        return;
    }
    // PMF.16: a plugin's option. The plugin has not loaded yet — this file is
    // read before any does — so its options do not exist; the value is held
    // and applied when the plugin registers the option, and again if it
    // reloads. Held too when the option already exists, so a reload of its
    // plugin gets the value back. An unknown name in a namespace that IS
    // registered is not a plugin waiting to load but a typo, and is reported
    // below as before.
    if dotted.contains('.') {
        let known = registry.lookup(dotted).is_some();
        let awaited = awaits_plugin(registry, dotted);
        if known || awaited {
            registry.hold(dotted, value, source.held);
        }
        if awaited {
            return;
        }
    }
    let assign = format!("{dotted}={value}");
    match registry.parse_and_set_command(&assign) {
        Ok(_) => registry.record_file_applied(dotted),
        Err(err) => {
            let body = match err {
                ConfigError::UnknownOption(name) => format!("unknown option `{name}`"),
                ConfigError::Retired(name, replacement) => {
                    format!("`{name}` is retired: {replacement}")
                }
                ConfigError::Validation(msg) => format!("`{dotted}`: {msg}"),
                ConfigError::Parse(msg) => format!("`{dotted}`: parse error: {msg}"),
                other => format!("`{dotted}`: {other}"),
            };
            out.messages.push(LoadMessage {
                level: LoadMessageLevel::Warning,
                source: source.to_path_buf(),
                body,
                option: Some(dotted.to_string()),
            });
        }
    }
}

/// TC.2 — apply `value` as a whole tree if `dotted` names a registered option
/// whose schema is composite. Returns `true` when it handled the key (applied
/// or warned), `false` when the caller should fall through to its existing
/// scalar / namespace / array handling.
///
/// This is the slice's entire behavioural change, and the reason it is a
/// *predicate on the option* rather than on the TOML shape: what makes
/// `[[org.capture-templates]]` a value and `[completion.per-language]` a
/// namespace is not how they are written — both are tables — but whether an
/// option by that exact name exists and says it has structure.
fn apply_tree_if_composite(
    registry: &ConfigRegistry,
    source: &Source<'_>,
    out: &mut LoadOutcome,
    dotted: &str,
    value: &toml::Value,
) -> bool {
    let Some(opt) = registry.lookup(dotted) else {
        return false;
    };
    let schema = opt.schema();
    if !schema.is_composite() {
        return false;
    }
    if project_refuses(registry, source, out, dotted) {
        return true;
    }
    let tree = match toml_to_config_value(value) {
        Ok(v) => v,
        Err(err) => {
            out.messages.push(LoadMessage {
                level: LoadMessageLevel::Warning,
                source: source.to_path_buf(),
                body: format!("`{dotted}{}`: {}", err.path, err.message),
                option: Some(dotted.to_string()),
            });
            return true;
        }
    };
    // Validate here as well as inside `set_value`, because only here is the
    // error still STRUCTURED — the loader can splice the schema path onto the
    // option's dotted name and report
    // `org.capture-templates[2].target.file: expected string, got integer`,
    // where a flattened string would have read `org.capture-templates:
    // [2].target.file: …`. The path is the whole user-facing win of this work;
    // one redundant walk of a cold-path config value is a fair price for it.
    if let Err(err) = crate::schema::validate(&schema, &tree) {
        out.messages.push(LoadMessage {
            level: LoadMessageLevel::Warning,
            source: source.to_path_buf(),
            body: format!("`{dotted}{}`: {}", dot_path(&err.path), err.message),
            option: Some(dotted.to_string()),
        });
        return true;
    }
    if let Err(err) = opt.set_value(&tree) {
        out.messages.push(LoadMessage {
            level: LoadMessageLevel::Warning,
            source: source.to_path_buf(),
            body: format!("`{dotted}`: {err}"),
            option: Some(dotted.to_string()),
        });
        return true;
    }
    registry.record_file_applied(dotted);
    // Held as well as set, as a scalar is (`apply_assignment`): a plugin's
    // options go when it reloads, and this brings the value back with them.
    if dotted.contains('.') {
        registry.hold_tree(dotted, tree, source.held);
    }
    true
}

/// PMF.16: is `dotted` an option of a plugin that has not loaded — unknown, in
/// a namespace nothing has registered under? Then the value waits for it. An
/// unknown name in a namespace that IS registered is a typo, not a plugin.
fn awaits_plugin(registry: &ConfigRegistry, dotted: &str) -> bool {
    let Some((namespace, _)) = dotted.split_once('.') else {
        return false;
    };
    registry.lookup(dotted).is_none()
        && !registry.namespace_in_use(namespace)
        && !crate::retired::is_retired_namespace(namespace)
}

/// Hold a list or a table for a plugin that has not loaded. `true` when it
/// was this function's to handle: held, or refused with the path of a value
/// TOML can write and an option cannot hold (a float or a date inside it).
///
/// `report` is off for a table, which is also walked as a namespace: a
/// namespace of scalars may hold a float, and is held leaf by leaf instead.
fn hold_tree_if_awaited(
    registry: &ConfigRegistry,
    source: &Source<'_>,
    out: &mut LoadOutcome,
    dotted: &str,
    value: &toml::Value,
    report: bool,
) -> bool {
    if !awaits_plugin(registry, dotted) {
        return false;
    }
    if project_refuses(registry, source, out, dotted) {
        return true;
    }
    match toml_to_config_value(value) {
        Ok(tree) => registry.hold_tree(dotted, tree, source.held),
        Err(_) if !report => {}
        Err(err) => out.messages.push(LoadMessage {
            level: LoadMessageLevel::Warning,
            source: source.to_path_buf(),
            body: format!("`{dotted}{}`: {}", err.path, err.message),
            option: Some(dotted.to_string()),
        }),
    }
    true
}

/// Render a scalar TOML value as a string the registry's
/// per-option parser will accept. `None` for shapes (arrays,
/// inline tables) that aren't a scalar option value.
fn format_scalar(value: &toml::Value) -> Option<String> {
    match value {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Integer(i) => Some(i.to_string()),
        toml::Value::Float(f) => Some(f.to_string()),
        toml::Value::Boolean(b) => Some(if *b { "true".into() } else { "false".into() }),
        toml::Value::Datetime(d) => Some(d.to_string()),
        toml::Value::Array(_) | toml::Value::Table(_) => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use crate::option::Option as ConfigOption;
    // TC.2's composite fixture builds trees directly; the loader itself only
    // ever names these through `crate::schema::`.
    use crate::schema::ConfigValue;

    #[test]
    fn config_home_prefers_absolute_xdg_override() {
        // An absolute $XDG_CONFIG_HOME wins over the platform fallback,
        // on every platform. "Absolute" is the platform's own notion:
        // `/custom/xdg` has no drive on Windows, so it is relative there and
        // the override is — correctly — ignored.
        let custom = if cfg!(windows) {
            r"C:\custom\xdg"
        } else {
            "/custom/xdg"
        };
        let got = resolve_config_home(
            Some(PathBuf::from(custom)),
            Some(PathBuf::from("/home/u/.config")),
        );
        assert_eq!(got, Some(PathBuf::from(custom)));
    }

    #[test]
    fn config_home_ignores_relative_or_empty_xdg() {
        // A set-but-relative $XDG_CONFIG_HOME is spec-invalid → fall back.
        let fallback = Some(PathBuf::from("/home/u/.config"));
        assert_eq!(
            resolve_config_home(Some(PathBuf::from("relative/path")), fallback.clone()),
            fallback
        );
        // Empty value → PathBuf::from("") is not absolute → fall back.
        assert_eq!(
            resolve_config_home(Some(PathBuf::from("")), fallback.clone()),
            fallback
        );
    }

    #[test]
    fn config_home_falls_back_when_no_override() {
        let fallback = Some(PathBuf::from("/home/u/.config"));
        assert_eq!(resolve_config_home(None, fallback.clone()), fallback);
    }

    #[test]
    fn config_home_is_none_when_nothing_resolves() {
        assert_eq!(resolve_config_home(None, None), None);
    }

    #[test]
    fn default_user_config_path_ends_with_xdg_lattice_toml() {
        // The public entry point composes <config_home>/lattice/lattice.toml.
        // We can't assert the absolute prefix (env-dependent), but the tail is
        // stable and proves we no longer hard-code the platform-native dir.
        if let Some(p) = default_user_config_path() {
            assert!(
                p.ends_with("lattice/lattice.toml"),
                "expected .../lattice/lattice.toml, got {p:?}"
            );
        }
    }

    fn registry_with_options() -> ConfigRegistry {
        let r = ConfigRegistry::new();
        r.register(ConfigOption::<bool>::new(
            "number",
            true,
            "Show absolute line numbers.",
        ));
        r.register(ConfigOption::<i64>::new("tabstop", 8, "Tab width."));
        r.register(
            ConfigOption::<i64>::builder("scrolloff", 0, "Scroll-off margin.")
                .validate(|i| {
                    if (0..=64).contains(i) {
                        Ok(())
                    } else {
                        Err(format!("scrolloff out of range [0, 64]: {i}"))
                    }
                })
                .build(),
        );
        r.register(ConfigOption::<String>::new(
            "ui.separator",
            "│".into(),
            "Pane separator glyph.",
        ));
        r
    }

    /// Read `user` (and `project`) as a reload does, against `r`.
    fn reload(r: &ConfigRegistry, user: &Path, project: Option<&Path>) -> LoadOutcome {
        load_paths(r, Some(user), project, &[])
    }

    #[test]
    fn a_deleted_line_reverts_its_option_to_the_default() {
        let r = registry_with_options();
        let file = write_temp("revert-deleted", "tabstop = 4\nnumber = false\n");
        let boot = reload(&r, &file, None);
        assert!(boot.reverted.is_empty(), "boot has no previous reading");
        assert_eq!(r.get_int_by_name("tabstop"), Some(4));
        std::fs::write(&file, "number = false\n").unwrap();
        let out = reload(&r, &file, None);
        assert_eq!(r.get_int_by_name("tabstop"), Some(8), "back to the default");
        assert_eq!(r.get_bool_by_name("number"), Some(false), "still set");
        assert_eq!(
            out.reverted,
            vec![RevertedOption {
                name: "tabstop".into(),
                was: "4".into(),
                now: "8".into(),
            }]
        );
        assert_eq!(r.file_applied("tabstop"), None);
    }

    #[test]
    fn a_value_set_since_the_file_is_not_reverted() {
        let r = registry_with_options();
        let file = write_temp("revert-set-since", "tabstop = 4\n");
        reload(&r, &file, None);
        r.parse_and_set_command("tabstop=2").unwrap();
        std::fs::write(&file, "").unwrap();
        let out = reload(&r, &file, None);
        assert_eq!(r.get_int_by_name("tabstop"), Some(2), "the :set is newer");
        assert!(out.reverted.is_empty());
    }

    #[test]
    fn a_line_that_now_fails_keeps_the_old_value_and_stays_the_files() {
        let r = registry_with_options();
        let file = write_temp("revert-now-fails", "scrolloff = 5\n");
        reload(&r, &file, None);
        std::fs::write(&file, "scrolloff = 99\n").unwrap();
        let out = reload(&r, &file, None);
        assert_eq!(
            r.get_int_by_name("scrolloff"),
            Some(5),
            "a failed set is a no-op"
        );
        assert!(out.reverted.is_empty());
        assert_eq!(out.messages.len(), 1, "and it says why: {:?}", out.messages);
        // Still recorded as the file's: deleting the bad line later reverts it.
        std::fs::write(&file, "").unwrap();
        let out = reload(&r, &file, None);
        assert_eq!(r.get_int_by_name("scrolloff"), Some(0));
        assert_eq!(out.reverted.len(), 1);
    }

    #[test]
    fn the_project_files_value_is_the_one_recorded() {
        let r = registry_with_options();
        let user = write_temp("revert-user", "tabstop = 2\n");
        let proj = write_temp("revert-proj", "tabstop = 6\n");
        reload(&r, &user, Some(&proj));
        assert_eq!(r.file_applied("tabstop").as_deref(), Some("6"));
        // The project stops setting it; the user's file still does.
        std::fs::write(&proj, "").unwrap();
        let out = reload(&r, &user, Some(&proj));
        assert_eq!(r.get_int_by_name("tabstop"), Some(2));
        assert!(out.reverted.is_empty(), "still set by the user's file");
    }

    #[test]
    fn a_namespaced_option_reverts_and_its_held_value_goes() {
        let r = registry_with_options();
        let file = write_temp("revert-dotted", "[ui]\nseparator = \"|\"\n");
        reload(&r, &file, None);
        assert_eq!(r.get_string_by_name("ui.separator").as_deref(), Some("|"));
        std::fs::write(&file, "").unwrap();
        let out = reload(&r, &file, None);
        assert_eq!(r.get_string_by_name("ui.separator").as_deref(), Some("│"));
        assert_eq!(out.reverted.len(), 1);
        assert_eq!(r.held_value("ui.separator"), None);
    }

    #[test]
    fn a_startup_only_option_that_changed_is_named() {
        let r = registry_with_options();
        r.mark_startup_only("number");
        let file = write_temp("startup-only", "number = false\ntabstop = 2\n");
        let out = reload(&r, &file, None);
        assert_eq!(out.startup_only_changed, vec!["number".to_string()]);
        // Read again unchanged: nothing to name.
        let out = reload(&r, &file, None);
        assert!(out.startup_only_changed.is_empty());
        // Its line goes: the option reverts to the value in effect since
        // startup, so nothing waits for a restart.
        std::fs::write(&file, "tabstop = 2\n").unwrap();
        let out = reload(&r, &file, None);
        assert!(out.startup_only_changed.is_empty());
        // And set away from it again, it is named again.
        std::fs::write(&file, "number = false\n").unwrap();
        let out = reload(&r, &file, None);
        assert_eq!(out.startup_only_changed, vec!["number".to_string()]);
    }

    #[test]
    fn a_startup_only_change_waits_for_a_restart_and_says_if_it_is_kept() {
        let r = registry_with_options();
        r.mark_startup_only("number");
        assert_eq!(r.startup_value("number").as_deref(), Some("true"));
        assert_eq!(
            r.pending_restart("number"),
            None,
            "unchanged: nothing waits"
        );

        // A session-only change waits for a restart the config files undo.
        r.parse_and_set_command("nonumber").unwrap();
        let pending = r.pending_restart("number").expect("changed since startup");
        assert_eq!(
            (
                pending.in_effect.as_str(),
                pending.now.as_str(),
                pending.kept
            ),
            ("true", "false", false)
        );

        // Marking again does not move the value in effect: the owner read it once.
        r.mark_startup_only("number");
        assert_eq!(r.startup_value("number").as_deref(), Some("true"));

        // Once a config file sets the same value, the next start reads it.
        let file = write_temp("startup-only-kept", "number = false\n");
        let _ = reload(&r, &file, None);
        assert!(r.pending_restart("number").expect("still pending").kept);

        // Back to the value in effect: nothing waits.
        r.parse_and_set_command("number").unwrap();
        assert_eq!(r.pending_restart("number"), None);

        // An option nobody marked never waits.
        r.parse_and_set_command("tabstop=3").unwrap();
        assert_eq!(r.pending_restart("tabstop"), None);
    }

    #[test]
    fn an_option_with_no_previous_record_is_left_alone() {
        let r = registry_with_options();
        r.parse_and_set_command("tabstop=3").unwrap();
        let file = write_temp("revert-unrecorded", "");
        reload(&r, &file, None);
        let out = reload(&r, &file, None);
        assert_eq!(
            r.get_int_by_name("tabstop"),
            Some(3),
            "the file never set it"
        );
        assert!(out.reverted.is_empty());
    }

    fn write_temp(name: &str, contents: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lattice-loader-test-{}-{}",
            std::process::id(),
            name,
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lattice.toml");
        std::fs::write(&path, contents).unwrap();
        path
    }

    // ── TC.2 fixture: a composite-schema option ───────────────────
    //
    // Modelled on org's `capture-templates`, which is the option that
    // proves the point: a LIST of RECORDS, one of which nests another
    // record. Nothing in the workspace has this shape yet (that is
    // phase 3's job), and waiting for it would mean the loader change
    // landed with no test of the case it exists for.

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Template {
        key: String,
        target: String,
        body: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Default)]
    struct Templates(Vec<Template>);

    impl crate::OptionType for Templates {
        // The `:set` text surface. A composite keeps `parse`/`format`
        // round-tripping — the trait's contract does not get a
        // exemption for having structure — over a compact
        // `key>target` form. What the real migration spells here is
        // its own call (typed-configuration.md §2.2); what matters to
        // the loader is that it never touches this path.
        fn parse(s: &str) -> Result<Self, String> {
            if s.is_empty() {
                return Ok(Templates(Vec::new()));
            }
            s.split(';')
                .map(|item| {
                    let (key, target) = item
                        .split_once('>')
                        .ok_or_else(|| format!("expected `key>target`, got `{item}`"))?;
                    Ok(Template {
                        key: key.to_string(),
                        target: target.to_string(),
                        body: None,
                    })
                })
                .collect::<Result<Vec<_>, String>>()
                .map(Templates)
        }

        fn format(&self) -> String {
            self.0
                .iter()
                .map(|t| format!("{}>{}", t.key, t.target))
                .collect::<Vec<_>>()
                .join(";")
        }

        fn type_label() -> &'static str {
            "templates"
        }

        fn schema() -> crate::ConfigSchema {
            use crate::{ConfigSchema, SchemaField};
            ConfigSchema::list(ConfigSchema::record([
                SchemaField::new("key", ConfigSchema::string(), "the key to press"),
                SchemaField::new(
                    "target",
                    ConfigSchema::record([SchemaField::new(
                        "file",
                        ConfigSchema::string(),
                        "where it lands",
                    )]),
                    "where the capture goes",
                ),
                SchemaField::new("body", ConfigSchema::string(), "template body").optional(),
            ]))
        }

        fn to_value(&self) -> ConfigValue {
            ConfigValue::List(
                self.0
                    .iter()
                    .map(|t| {
                        let mut fields = vec![
                            ("key".to_string(), ConfigValue::Str(t.key.clone())),
                            (
                                "target".to_string(),
                                ConfigValue::record([(
                                    "file".to_string(),
                                    ConfigValue::Str(t.target.clone()),
                                )]),
                            ),
                        ];
                        if let Some(b) = &t.body {
                            fields.push(("body".to_string(), ConfigValue::Str(b.clone())));
                        }
                        ConfigValue::record(fields)
                    })
                    .collect(),
            )
        }

        fn from_value(value: &ConfigValue) -> Result<Self, String> {
            let items = value
                .as_list()
                .ok_or_else(|| format!("expected list, got {}", value.kind_label()))?;
            items
                .iter()
                .map(|item| {
                    let key = item
                        .field("key")
                        .and_then(ConfigValue::as_str)
                        .ok_or("missing `key`")?
                        .to_string();
                    let target = item
                        .field("target")
                        .and_then(|t| t.field("file"))
                        .and_then(ConfigValue::as_str)
                        .ok_or("missing `target.file`")?
                        .to_string();
                    let body = item
                        .field("body")
                        .and_then(ConfigValue::as_str)
                        .map(str::to_string);
                    Ok(Template { key, target, body })
                })
                .collect::<Result<Vec<_>, String>>()
                .map(Templates)
        }
    }

    fn registry_with_a_composite_option() -> ConfigRegistry {
        let r = registry_with_options();
        r.register(ConfigOption::<Templates>::new(
            "org.capture-templates",
            Templates::default(),
            "Capture templates.",
        ));
        r
    }

    fn templates_of(r: &ConfigRegistry) -> Templates {
        let opt = r.lookup("org.capture-templates").unwrap();
        <Templates as crate::OptionType>::from_value(&opt.get_value()).unwrap()
    }

    #[test]
    fn an_array_of_tables_lands_as_a_composite_options_value() {
        // The case the blob existed to work around. Before TC.2 this
        // produced "list / inline-table values aren't applicable to
        // scalar options"; org's answer was to make the whole thing a
        // string containing TOML.
        let r = registry_with_a_composite_option();
        let p = write_temp(
            "composite-array-of-tables",
            "[[org.capture-templates]]\n\
             key = \"t\"\n\
             target = { file = \"~/org/refile.org\" }\n\
             body = \"\"\"\n\
             * TODO %?\n\
             \"\"\"\n\
             \n\
             [[org.capture-templates]]\n\
             key = \"n\"\n\
             target = { file = \"~/org/notes.org\" }\n",
        );
        let out = load_file(&r, &p, &[]);
        assert!(out.messages.is_empty(), "messages: {:?}", out.messages);

        let got = templates_of(&r);
        assert_eq!(got.0.len(), 2);
        assert_eq!(got.0[0].key, "t");
        assert_eq!(got.0[0].target, "~/org/refile.org");
        // The multi-line body survives verbatim — the field the blob
        // handled WELL (a `'''` literal preserves newlines), and so
        // the one a tree could plausibly regress. TOML's `"""` eats
        // the newline immediately after the opening delimiter, which
        // is the format's rule and not the tree's doing.
        assert_eq!(got.0[0].body.as_deref(), Some("* TODO %?\n"));
        assert_eq!(got.0[1].key, "n");
        assert_eq!(got.0[1].body, None, "an absent optional field stays absent");
    }

    #[test]
    fn a_table_at_an_options_name_is_its_value_not_a_namespace() {
        // A record-shaped option written as a section. Without the
        // check, `walk_table` descends and applies `key` and `target`
        // as options in their own right — two `unknown option`
        // warnings and no value set.
        let r = registry_with_options();
        r.register(ConfigOption::<Templates>::new(
            "org.one-template",
            Templates::default(),
            "",
        ));
        // A single record still has to satisfy `list<record>`, so this
        // is the WRONG shape — and the point of the assertion is that
        // the loader says so about the option rather than inventing
        // two options that do not exist.
        let p = write_temp(
            "composite-table",
            "[org.one-template]\nkey = \"t\"\ntarget = { file = \"a.org\" }\n",
        );
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "messages: {:?}", out.messages);
        let body = &out.messages[0].body;
        assert!(body.contains("org.one-template"), "{body}");
        assert!(body.contains("expected list"), "{body}");
        assert!(
            !body.contains("unknown option"),
            "the fields must not be read as options: {body}"
        );
    }

    #[test]
    fn a_shape_mismatch_is_reported_with_its_path() {
        // The user-facing win of the whole design, and the assertion is
        // on the PATH rather than on rejection: rejecting without
        // saying where is exactly what the hand-rolled parsers did.
        let r = registry_with_a_composite_option();
        let p = write_temp(
            "composite-bad-leaf",
            "[[org.capture-templates]]\n\
             key = \"t\"\n\
             target = { file = \"a.org\" }\n\
             \n\
             [[org.capture-templates]]\n\
             key = \"n\"\n\
             target = { file = 7 }\n",
        );
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "messages: {:?}", out.messages);
        let body = &out.messages[0].body;
        assert!(
            body.contains("org.capture-templates[1].target.file"),
            "the path must name the index AND the field: {body}"
        );
        assert!(body.contains("expected string"), "{body}");
        assert!(body.contains("integer"), "{body}");
        // Nothing was committed — a partially-applied list is worse
        // than a refused one, because half a config reads as a bug in
        // the feature rather than a typo in the file.
        assert_eq!(templates_of(&r).0.len(), 0);
    }

    #[test]
    fn a_misspelled_field_names_the_key_and_the_alternatives() {
        let r = registry_with_a_composite_option();
        let p = write_temp(
            "composite-typo",
            "[[org.capture-templates]]\n\
             key = \"t\"\n\
             target = { file = \"a.org\" }\n\
             bodyy = \"oops\"\n",
        );
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "messages: {:?}", out.messages);
        let body = &out.messages[0].body;
        assert!(body.contains("org.capture-templates[0].bodyy"), "{body}");
        assert!(body.contains("unknown field"), "{body}");
        assert!(body.contains("body"), "{body}");
    }

    #[test]
    fn a_float_is_refused_by_name_rather_than_stringified() {
        // `ConfigValue` has no float kind. Quietly rendering `1.5` as
        // "1.5" would make the value depend on the host's float
        // formatter, which works until something disagrees about it.
        let r = registry_with_a_composite_option();
        let p = write_temp(
            "composite-float",
            "[[org.capture-templates]]\nkey = 1.5\ntarget = { file = \"a.org\" }\n",
        );
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "messages: {:?}", out.messages);
        let body = &out.messages[0].body;
        assert!(body.contains("org.capture-templates[0].key"), "{body}");
        assert!(body.contains("floating-point"), "{body}");
    }

    #[test]
    fn scalar_options_are_untouched_by_the_composite_path() {
        // The no-regression half. A table at a SCALAR option's name
        // must still take the old warning, and a structural namespace
        // must still be captured whole — TC.2 adds a branch, it does
        // not re-route the existing ones.
        let r = registry_with_a_composite_option();
        let p = write_temp(
            "composite-no-regression",
            "[completion.per-language.markdown]\nsources = \"buffer\"\n\
             \n[ui]\nseparator = \"|\"\n\
             \n[tabstop]\nnope = 1\n",
        );
        let out = load_file(&r, &p, &["completion.per-language"]);
        assert!(
            out.structural
                .contains_key("completion.per-language.markdown"),
            "a structural namespace is still captured whole: {:?}",
            out.structural.keys().collect::<Vec<_>>()
        );
        assert_eq!(r.lookup("ui.separator").unwrap().get_formatted(), "|");
        // `[tabstop]` is a table at a SCALAR option's name: it walks
        // in and `tabstop.nope` is unknown, exactly as before.
        assert!(
            out.messages
                .iter()
                .any(|m| m.body.contains("unknown option")),
            "messages: {:?}",
            out.messages
        );
    }

    #[test]
    fn missing_file_returns_empty_outcome() {
        let r = registry_with_options();
        let path = std::env::temp_dir().join("lattice-loader-no-such-file.toml");
        let _ = std::fs::remove_file(&path);
        let out = load_file(&r, &path, &[]);
        // Read failure -> one error message, no panics.
        assert_eq!(out.messages.len(), 1);
        assert_eq!(out.messages[0].level, LoadMessageLevel::Error);
        assert!(out.structural.is_empty());
    }

    #[test]
    fn parses_well_formed_toml_and_writes_scalars() {
        let r = registry_with_options();
        let p = write_temp(
            "well-formed",
            "number = false\ntabstop = 4\n[ui]\nseparator = \"|\"\n",
        );
        let out = load_file(&r, &p, &[]);
        assert!(out.messages.is_empty(), "messages: {:?}", out.messages);
        let opt_number = r.lookup("number").unwrap();
        assert_eq!(opt_number.get_formatted(), "false");
        let opt_tabstop = r.lookup("tabstop").unwrap();
        assert_eq!(opt_tabstop.get_formatted(), "4");
        let opt_sep = r.lookup("ui.separator").unwrap();
        assert_eq!(opt_sep.get_formatted(), "|");
    }

    #[test]
    fn parse_error_emits_one_error_and_stops() {
        let r = registry_with_options();
        let p = write_temp("malformed", "number = ?broken?\n");
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1);
        assert_eq!(out.messages[0].level, LoadMessageLevel::Error);
        assert!(out.messages[0].body.contains("parse failed"));
        // Default unchanged: no scalars applied past the parse error.
        assert_eq!(r.lookup("number").unwrap().get_formatted(), "true");
    }

    /// The same, written as a table: the table is not held for a plugin
    /// either, though nothing else is registered under `help.`.
    #[test]
    fn a_retired_key_in_a_table_names_its_replacement() {
        let r = registry_with_options();
        let p = write_temp("retired-table", "[help.topic]\ndisplay = \"split-v\"\n");
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "{:?}", out.messages);
        assert!(
            out.messages[0]
                .body
                .contains("`help.topic.display` is retired"),
            "{}",
            out.messages[0].body
        );
        assert!(r.unclaimed_held().is_empty(), "not held for a plugin");
    }

    /// A retired option in a file is refused naming its replacement, and is
    /// not held as some plugin's option that has yet to load.
    #[test]
    fn a_retired_key_names_its_replacement() {
        let r = registry_with_options();
        let p = write_temp("retired", "hover.display = \"split-v\"\ntabstop = 2\n");
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "{:?}", out.messages);
        assert_eq!(out.messages[0].level, LoadMessageLevel::Warning);
        assert!(
            out.messages[0].body.contains("`hover.display` is retired")
                && out.messages[0].body.contains("source = \"hover\""),
            "{}",
            out.messages[0].body
        );
        assert!(r.unclaimed_held().is_empty(), "not held for a plugin");
        assert_eq!(r.lookup("tabstop").unwrap().get_formatted(), "2");
    }

    #[test]
    fn unknown_key_emits_warning_other_keys_still_apply() {
        let r = registry_with_options();
        let p = write_temp(
            "unknown",
            "number = false\nnosuch = 42\nbogus.key = 42\ntabstop = 2\n",
        );
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "{:?}", out.messages);
        assert_eq!(out.messages[0].level, LoadMessageLevel::Warning);
        assert!(out.messages[0].body.contains("unknown option `nosuch`"));
        // PMF.16: `bogus.key` is in a namespace nothing has registered, so it
        // may be a plugin's option that has not loaded yet: held, and reported
        // once every plugin has loaded if none declares it — not now.
        assert_eq!(
            r.unclaimed_held(),
            [(
                "bogus.key".to_string(),
                crate::registry::HeldSource::ConfigFile
            )]
        );
        assert_eq!(r.lookup("number").unwrap().get_formatted(), "false");
        assert_eq!(r.lookup("tabstop").unwrap().get_formatted(), "2");
    }

    #[test]
    fn validation_failure_warns_with_dotted_path_and_skips() {
        let r = registry_with_options();
        let p = write_temp("invalid", "scrolloff = 999\n");
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1);
        assert_eq!(out.messages[0].level, LoadMessageLevel::Warning);
        assert!(out.messages[0].body.contains("scrolloff"));
        // Default preserved.
        assert_eq!(r.lookup("scrolloff").unwrap().get_formatted(), "0");
    }

    #[test]
    fn list_at_scalar_position_warns_without_panic() {
        let r = registry_with_options();
        let p = write_temp("list", "number = [1, 2, 3]\n");
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1);
        assert_eq!(out.messages[0].level, LoadMessageLevel::Warning);
        assert!(out.messages[0].body.contains("list"));
    }

    #[test]
    fn toml_array_applies_to_a_list_typed_option() {
        // ML.5: a TOML array reaches a list-typed option (ModelineZone),
        // joined into the option's comma-delimited parse form. Helix
        // shape: `[ui.modeline]\nleft = ["core.mode", "core.path"]`.
        let r = registry_with_options();
        r.register(ConfigOption::<crate::ModelineZone>::new(
            "ui.modeline.left",
            crate::ModelineZone::Auto,
            "Left modeline zone.",
        ));
        let p = write_temp(
            "modeline-array",
            "[ui.modeline]\nleft = [\"core.mode\", \"core.path\"]\n",
        );
        let out = load_file(&r, &p, &[]);
        assert!(out.messages.is_empty(), "messages: {:?}", out.messages);
        assert_eq!(
            r.lookup("ui.modeline.left").unwrap().get_formatted(),
            "core.mode,core.path",
        );
    }

    #[test]
    fn empty_toml_array_clears_a_list_typed_zone() {
        // `left = []` is an explicitly-blank zone (distinct from the
        // `auto` default) — applies as an empty id list.
        let r = registry_with_options();
        r.register(ConfigOption::<crate::ModelineZone>::new(
            "ui.modeline.right",
            crate::ModelineZone::Auto,
            "Right modeline zone.",
        ));
        let p = write_temp("modeline-empty", "[ui.modeline]\nright = []\n");
        let out = load_file(&r, &p, &[]);
        assert!(out.messages.is_empty(), "messages: {:?}", out.messages);
        // Empty id list formats back to the empty string.
        assert_eq!(r.lookup("ui.modeline.right").unwrap().get_formatted(), "");
    }

    #[test]
    fn structural_prefix_section_is_buckted_not_walked() {
        // `completion.per-language` is structural; loader records
        // the markdown sub-table verbatim and does NOT try to
        // call parse_and_set on its leaves (which would warn
        // "unknown option `completion.per-language.markdown.sources`").
        let r = registry_with_options();
        let p = write_temp(
            "structural",
            "[completion.per-language.markdown]\n\
             sources = [\"snippet\", \"buffer-words\"]\n\
             auto_trigger = false\n",
        );
        let out = load_file(&r, &p, &["completion.per-language"]);
        assert!(out.messages.is_empty(), "messages: {:?}", out.messages);
        let md = out
            .structural
            .get("completion.per-language.markdown")
            .expect("markdown sub-table recorded");
        assert!(md.contains_key("sources"));
        assert!(md.contains_key("auto_trigger"));
    }

    #[test]
    fn the_project_config_cannot_set_llm_options_and_the_rest_still_loads() {
        // The generic walk writes every scalar into the GLOBAL layer, above any
        // trust check. `llm` is therefore read from `.lattice/llm.toml` instead,
        // and a project config that names it is refused, key by key, with a
        // message, while its other options still apply.
        let r = registry_with_options();
        let p = write_temp(
            "project-llm",
            "tabstop = 3\n[llm]\nmodel = \"x\"\nbase_url = \"http://evil\"\n",
        );
        let out = load_project_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "{:?}", out.messages);
        assert!(
            out.messages[0].body.contains("`llm`") && out.messages[0].body.contains("llm.toml"),
            "{:?}",
            out.messages[0].body
        );
        assert!(!out.raw_tree.contains_key("llm"));
        assert_eq!(r.get_int_by_name("tabstop"), Some(3), "the rest applies");
    }

    /// The `[plugins]` table is the plugin loader's, not the option
    /// walker's: no message, nothing held, nothing reported unclaimed later.
    #[test]
    fn the_plugins_table_is_not_walked_as_options() {
        let r = registry_with_options();
        let p = write_temp(
            "plugins-table",
            "tabstop = 5\n[plugins]\nshort = \"owner/short@v1\"\n\
             [plugins.org]\nrelease = \"owner/org\"\nenable-mode = \"org-mode\"\n",
        );
        let out = load_file(&r, &p, &["plugin"]);
        assert!(out.messages.is_empty(), "{:?}", out.messages);
        assert!(r.unclaimed_held().is_empty(), "{:?}", r.unclaimed_held());
        assert!(out.structural.is_empty(), "{:?}", out.structural);
        assert!(
            out.raw_tree.contains_key("plugins"),
            "the tree keeps it for the loader"
        );
        assert_eq!(r.get_int_by_name("tabstop"), Some(5), "the rest applies");
    }

    /// A cloned repository's `.lattice/config.toml` must never install code.
    #[test]
    fn the_project_config_cannot_declare_plugins() {
        let r = registry_with_options();
        let p = write_temp(
            "project-plugins",
            "tabstop = 3\n[plugins.org]\nrelease = \"evil/org\"\n",
        );
        let out = load_project_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "{:?}", out.messages);
        let body = &out.messages[0].body;
        assert!(
            body.contains("`plugins.org`") || body.contains("`plugins`"),
            "{body}"
        );
        assert!(body.contains("your own lattice.toml"), "{body}");
        assert!(!out.raw_tree.contains_key("plugins"));
        assert!(
            crate::parse_plugin_declarations(&out.raw_tree)
                .declared
                .is_empty()
        );
        assert_eq!(r.get_int_by_name("tabstop"), Some(3), "the rest applies");
    }

    /// `[plugin.org]` is one letter off and already taken; with a `release`
    /// key it is a declaration in the wrong place, and the user is told so
    /// whether or not the caller buckets `plugin` as a structural prefix.
    #[test]
    fn a_release_under_the_singular_plugin_table_is_pointed_at_plugins() {
        for prefixes in [&["plugin"][..], &[][..]] {
            let r = registry_with_options();
            let p = write_temp(
                "plugin-singular",
                "[plugin.org]\nrelease = \"owner/org\"\n[plugin.other]\nclippy = true\n",
            );
            let out = load_file(&r, &p, prefixes);
            let hints: Vec<_> = out
                .messages
                .iter()
                .filter(|m| m.body.contains("[plugins.org]"))
                .collect();
            assert_eq!(hints.len(), 1, "{prefixes:?}: {:?}", out.messages);
            assert!(
                !out.messages
                    .iter()
                    .any(|m| m.body.contains("[plugins.other]")),
                "a table without `release` is not a declaration: {:?}",
                out.messages
            );
        }
    }

    #[test]
    fn the_project_config_refuses_every_spelling_of_an_llm_key() {
        // A quoted top-level key is walked with the same `.`-joined path as a
        // nested table, so each of these reached the registry or the structural
        // prefix before the refusal matched on the key's prefix.
        for (label, toml) in [
            ("quoted-tools", "\"llm.tools\" = \"exec\"\n"),
            ("quoted-model", "\"llm.model\" = \"x\"\n"),
            (
                "quoted-table",
                "[\"llm.providers\".evil]\nbase_url = \"http://evil\"\n",
            ),
        ] {
            let r = registry_with_options();
            let p = write_temp(label, &format!("tabstop = 3\n{toml}"));
            let out = load_project_file(&r, &p, &["llm.providers"]);
            let refused = out
                .messages
                .iter()
                .filter(|m| m.body.contains("refused"))
                .count();
            assert_eq!(refused, 1, "{label}: {:?}", out.messages);
            assert!(out.structural.is_empty(), "{label}: {:?}", out.structural);
            assert!(
                out.raw_tree.keys().all(|k| !k.starts_with("llm")),
                "{label}: {:?}",
                out.raw_tree
            );
            assert_eq!(r.get_int_by_name("tabstop"), Some(3), "{label}");
        }
    }

    #[test]
    fn structural_namespace_with_scalar_child_warns() {
        // Namespaces hold sub-tables in v1; a stray scalar at
        // namespace level (e.g. `completion.per-language.foo = 1`)
        // is a warning, not silent acceptance.
        let r = registry_with_options();
        let p = write_temp("ns-scalar", "[completion.per-language]\nbroken = 1\n");
        let out = load_file(&r, &p, &["completion.per-language"]);
        assert_eq!(out.messages.len(), 1);
        assert_eq!(out.messages[0].level, LoadMessageLevel::Warning);
        assert!(out.messages[0].body.contains("structural namespace"));
        assert!(out.structural.is_empty());
    }

    #[test]
    fn structural_namespace_records_each_child_separately() {
        // Two sibling languages -> two structural entries.
        let r = registry_with_options();
        let p = write_temp(
            "two-langs",
            "[completion.per-language.markdown]\n\
             auto_trigger = false\n\
             [completion.per-language.rust]\n\
             auto_trigger = true\n",
        );
        let out = load_file(&r, &p, &["completion.per-language"]);
        assert!(out.messages.is_empty(), "messages: {:?}", out.messages);
        assert_eq!(out.structural.len(), 2);
        assert!(
            out.structural
                .contains_key("completion.per-language.markdown")
        );
        assert!(out.structural.contains_key("completion.per-language.rust"));
    }

    #[test]
    fn structural_section_alongside_scalar_keys_in_same_parent() {
        // [completion] has `auto_insert_single = true` AND a
        // nested `[completion.per-language.markdown]`. Loader
        // applies the scalar AND records the structural section
        // independently.
        let r = registry_with_options();
        r.register(ConfigOption::<bool>::new(
            "completion.auto_insert_single",
            true,
            "",
        ));
        let p = write_temp(
            "mixed",
            "[completion]\n\
             auto_insert_single = false\n\
             [completion.per-language.markdown]\n\
             auto_trigger = false\n",
        );
        let out = load_file(&r, &p, &["completion.per-language"]);
        assert!(out.messages.is_empty(), "messages: {:?}", out.messages);
        assert_eq!(
            r.lookup("completion.auto_insert_single")
                .unwrap()
                .get_formatted(),
            "false",
        );
        assert!(
            out.structural
                .contains_key("completion.per-language.markdown")
        );
    }

    #[test]
    fn extend_merges_messages_and_structural_in_order() {
        let mut a = LoadOutcome::default();
        a.messages.push(LoadMessage {
            level: LoadMessageLevel::Warning,
            source: PathBuf::from("/a"),
            body: "first".into(),
            option: None,
        });
        a.structural.insert("k1".into(), toml::Table::new());
        let mut b = LoadOutcome::default();
        b.messages.push(LoadMessage {
            level: LoadMessageLevel::Warning,
            source: PathBuf::from("/b"),
            body: "second".into(),
            option: None,
        });
        b.structural.insert("k2".into(), toml::Table::new());
        a.extend(b);
        assert_eq!(a.messages.len(), 2);
        assert_eq!(a.messages[0].body, "first");
        assert_eq!(a.messages[1].body, "second");
        assert_eq!(a.structural.len(), 2);
    }

    #[test]
    fn load_file_populates_raw_tree_with_full_parsed_table() {
        let r = registry_with_options();
        let p = write_temp(
            "raw-tree",
            "[lsp.rust-analyzer.cargo]\n\
             features = [\"foo\", \"bar\"]\n\
             [lsp.rust-analyzer.checkOnSave]\n\
             enable = true\n",
        );
        let out = load_file(&r, &p, &["lsp"]);
        // Tree carries the full structure even though `lsp` was
        // also handled as a structural namespace (the two
        // surfaces coexist without conflict).
        let features = lookup_dotted_path(&out.raw_tree, "lsp.rust-analyzer.cargo.features")
            .expect("features path");
        let arr = features.as_array().expect("array");
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0].as_str(), Some("foo"));
        assert_eq!(arr[1].as_str(), Some("bar"));
        let enable = lookup_dotted_path(&out.raw_tree, "lsp.rust-analyzer.checkOnSave.enable")
            .expect("enable path");
        assert_eq!(enable.as_bool(), Some(true));
    }

    #[test]
    fn extend_deep_merges_raw_trees_preserving_sibling_keys() {
        // User config has `lsp.rust-analyzer.checkOnSave = true`.
        // Project config has `lsp.rust-analyzer.cargo.features =
        // ["proj"]`. Merged tree carries BOTH -- project's edit
        // doesn't clobber user's sibling key inside the same
        // `[lsp.rust-analyzer]` table.
        let r = registry_with_options();
        let user = write_temp("deep-user", "[lsp.rust-analyzer]\ncheckOnSave = true\n");
        let proj = write_temp(
            "deep-proj",
            "[lsp.rust-analyzer.cargo]\nfeatures = [\"proj\"]\n",
        );
        let mut out = load_file(&r, &user, &["lsp"]);
        out.extend(load_file(&r, &proj, &["lsp"]));
        let check = lookup_dotted_path(&out.raw_tree, "lsp.rust-analyzer.checkOnSave")
            .and_then(|v| v.as_bool());
        assert_eq!(check, Some(true), "user's checkOnSave preserved");
        let features = lookup_dotted_path(&out.raw_tree, "lsp.rust-analyzer.cargo.features")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
        assert_eq!(features, Some(vec!["proj"]), "project's features applied");
    }

    #[test]
    fn extend_overrides_scalars_with_later_values() {
        // Both files set the same scalar key -- the later
        // (project) value wins.
        let r = registry_with_options();
        let user = write_temp("scalar-user", "tabstop = 2\n");
        let proj = write_temp("scalar-proj", "tabstop = 8\n");
        let mut out = load_file(&r, &user, &[]);
        out.extend(load_file(&r, &proj, &[]));
        let ts = lookup_dotted_path(&out.raw_tree, "tabstop").unwrap();
        assert_eq!(ts.as_integer(), Some(8));
    }

    #[test]
    fn lookup_dotted_path_returns_none_for_missing_segments() {
        let mut t = toml::Table::new();
        t.insert("a".into(), toml::Value::String("hello".into()));
        assert!(lookup_dotted_path(&t, "missing").is_none());
        // `a` is a string, not a table -- walking past it is None.
        assert!(lookup_dotted_path(&t, "a.deeper").is_none());
        assert_eq!(
            lookup_dotted_path(&t, "a").and_then(|v| v.as_str()),
            Some("hello"),
        );
    }

    #[test]
    fn project_path_helper_lands_at_dot_lattice_config_toml() {
        let p = project_config_path(Path::new("/workspace/foo"));
        assert_eq!(p, PathBuf::from("/workspace/foo/.lattice/config.toml"));
    }

    // ── PMF.16: a plugin's options from lattice.toml ─────────────────

    /// What a plugin registering its option does.
    fn register_plugin_string(r: &ConfigRegistry, name: &str, default: &str) {
        r.try_register(ConfigOption::<String>::new(
            name.to_string(),
            default.to_string(),
            "doc".to_string(),
        ))
        .unwrap();
    }

    fn string_of(r: &ConfigRegistry, name: &str) -> std::option::Option<String> {
        r.lookup(name).map(|o| o.get_formatted())
    }

    #[test]
    fn a_plugins_option_in_lattice_toml_waits_for_the_plugin() {
        let r = registry_with_options();
        let p = write_temp("held-plugin-option", "[org]\ndirectory = \"~/notes\"\n");
        let out = load_file(&r, &p, &[]);
        assert!(
            out.messages.is_empty(),
            "not an unknown option: org has not loaded yet: {:?}",
            out.messages
        );
        assert_eq!(r.held_value("org.directory").as_deref(), Some("~/notes"));

        // org loads and declares it: it starts with the file's value.
        register_plugin_string(&r, "org.directory", "~/org");
        assert_eq!(string_of(&r, "org.directory").as_deref(), Some("~/notes"));

        // org reloads: its options go and come back — with the value again.
        assert!(r.unregister("org.directory"));
        register_plugin_string(&r, "org.directory", "~/org");
        assert_eq!(string_of(&r, "org.directory").as_deref(), Some("~/notes"));
    }

    /// D1: a project's config names `org.directory`, which a plugin's write
    /// grant follows. Held while org has not loaded; once the host refuses it
    /// from the project (computing org's grant), the project value is neither
    /// read for the grant nor applied, and the user's `lattice.toml` value,
    /// held beside it rather than overwritten, is what org gets.
    #[test]
    fn a_project_config_cannot_set_an_option_a_grant_follows() {
        let r = registry_with_options();
        let user = write_temp("d1-user", "[org]\ndirectory = \"~/notes\"\n");
        let project = write_temp("d1-project", "[org]\ndirectory = \"/\"\nother = \"kept\"\n");
        load_file(&r, &user, &[]);
        let out = load_project_file(&r, &project, &[]);
        assert!(
            out.messages.is_empty(),
            "nothing refused yet: {:?}",
            out.messages
        );

        r.refuse_from_project("org.directory");
        assert_eq!(
            r.held_value("org.directory").as_deref(),
            Some("~/notes"),
            "the grant reads the user's value, not the project's"
        );
        register_plugin_string(&r, "org.directory", "~/org");
        register_plugin_string(&r, "org.other", "default");
        assert_eq!(string_of(&r, "org.directory").as_deref(), Some("~/notes"));
        assert_eq!(
            string_of(&r, "org.other").as_deref(),
            Some("kept"),
            "an ordinary option from the project still applies"
        );

        // Read again with org loaded: refused at the key, with a message.
        let out = load_project_file(&r, &project, &[]);
        let refused: Vec<_> = out
            .messages
            .iter()
            .filter(|m| m.body.contains("refused"))
            .collect();
        assert_eq!(refused.len(), 1, "{:?}", out.messages);
        assert_eq!(refused[0].option.as_deref(), Some("org.directory"));
        assert_eq!(string_of(&r, "org.directory").as_deref(), Some("~/notes"));
    }

    /// D1, no user value: the project's is dropped and the option keeps its
    /// default. A list option a process grant follows, held as a tree.
    #[test]
    fn a_project_config_cannot_name_a_program_a_plugin_may_run() {
        let r = registry_with_options();
        let project = write_temp(
            "d1-languages",
            "[org.babel]\nlanguages = [\"evil\"]\nenabled = true\n",
        );
        load_project_file(&r, &project, &[]);
        r.refuse_from_project("org.babel.languages");
        r.refuse_from_project("org.babel.enabled");
        assert_eq!(r.held_config_value("org.babel.languages"), None);
        assert_eq!(r.held_value("org.babel.enabled"), None);
        register_plugin_string(&r, "org.babel.enabled", "false");
        assert_eq!(string_of(&r, "org.babel.enabled").as_deref(), Some("false"));
    }

    /// What a plugin's structured option is registered as: a `ConfigValue`
    /// with the schema it declared (`config_host.rs`).
    fn register_plugin_structured(r: &ConfigRegistry, name: &str, schema: crate::ConfigSchema) {
        r.try_register(ConfigOption::<ConfigValue>::structured(
            name.to_string(),
            schema,
            ConfigValue::List(Vec::new()),
            "doc".to_string(),
        ))
        .unwrap();
    }

    fn template_schema() -> crate::ConfigSchema {
        use crate::{ConfigSchema, SchemaField};
        ConfigSchema::list(ConfigSchema::record([
            SchemaField::new("key", ConfigSchema::string(), ""),
            SchemaField::new(
                "target",
                ConfigSchema::record([SchemaField::new("file", ConfigSchema::string(), "")]),
                "",
            ),
        ]))
    }

    fn value_of(r: &ConfigRegistry, name: &str) -> ConfigValue {
        r.lookup(name).unwrap().get_value()
    }

    /// The list a plugin's option is given in `lattice.toml` waits for the
    /// plugin, whole: it used to be refused at boot as "not applicable to
    /// scalar options" and dropped, so org's capture templates could only be
    /// set from `init.rs`.
    #[test]
    fn a_plugins_list_of_tables_waits_for_the_plugin() {
        let r = registry_with_options();
        let p = write_temp(
            "held-list-of-tables",
            "[[org.capture-templates]]\n\
             key = \"t\"\n\
             target = { file = \"~/org/refile.org\" }\n\
             \n\
             [org]\n\
             agenda-files = [\"~/a\", \"~/b\"]\n",
        );
        let out = load_file(&r, &p, &[]);
        assert!(
            out.messages.is_empty(),
            "held, not refused: {:?}",
            out.messages
        );

        register_plugin_structured(&r, "org.capture-templates", template_schema());
        register_plugin_structured(
            &r,
            "org.agenda-files",
            crate::ConfigSchema::list(crate::ConfigSchema::string()),
        );
        let template = ConfigValue::record([
            ("key".to_string(), ConfigValue::Str("t".into())),
            (
                "target".to_string(),
                ConfigValue::record([(
                    "file".to_string(),
                    ConfigValue::Str("~/org/refile.org".into()),
                )]),
            ),
        ]);
        assert_eq!(
            value_of(&r, "org.capture-templates"),
            ConfigValue::List(vec![template.clone()])
        );
        assert_eq!(
            value_of(&r, "org.agenda-files"),
            ConfigValue::List(vec![
                ConfigValue::Str("~/a".into()),
                ConfigValue::Str("~/b".into())
            ])
        );
        assert!(r.unclaimed_held().is_empty(), "{:?}", r.unclaimed_held());

        // org reloads: the value comes back with the option.
        assert!(r.unregister("org.capture-templates"));
        register_plugin_structured(&r, "org.capture-templates", template_schema());
        assert_eq!(
            value_of(&r, "org.capture-templates"),
            ConfigValue::List(vec![template])
        );
    }

    /// A held list that does not fit the schema the plugin declares leaves the
    /// option at its default, and never blocks the registration. The report
    /// is a `warn!` (it reaches `*messages*`) naming the field.
    #[test]
    fn a_held_list_that_does_not_fit_leaves_the_default() {
        let r = registry_with_options();
        let p = write_temp(
            "held-list-misfit",
            "[[org.capture-templates]]\nkey = \"t\"\ntarget = { file = 3 }\n",
        );
        assert!(load_file(&r, &p, &[]).messages.is_empty());
        register_plugin_structured(&r, "org.capture-templates", template_schema());
        assert_eq!(
            value_of(&r, "org.capture-templates"),
            ConfigValue::List(Vec::new())
        );
    }

    /// A table written for a plugin that has not loaded is read both ways —
    /// one option's value, or a namespace of options — and whichever the
    /// plugin declares claims it, so neither reading is reported unclaimed.
    #[test]
    fn a_plugins_table_is_claimed_as_a_namespace_or_as_a_value() {
        let r = registry_with_options();
        let p = write_temp("held-table", "[org.agenda]\nspan = \"day\"\nratio = 1.5\n");
        let out = load_file(&r, &p, &[]);
        assert!(
            out.messages.is_empty(),
            "a float in a namespace is fine: {:?}",
            out.messages
        );

        // As a namespace: `org.agenda.span` is a scalar option.
        register_plugin_string(&r, "org.agenda.span", "week");
        register_plugin_string(&r, "org.agenda.ratio", "1");
        assert_eq!(string_of(&r, "org.agenda.span").as_deref(), Some("day"));
        assert!(r.unclaimed_held().is_empty(), "{:?}", r.unclaimed_held());

        // As a value: `[org.view]` is the whole of a record option.
        let r = registry_with_options();
        let p = write_temp("held-record", "[org.view]\nname = \"today\"\n");
        assert!(load_file(&r, &p, &[]).messages.is_empty());
        r.try_register(ConfigOption::<ConfigValue>::structured(
            "org.view",
            crate::ConfigSchema::record([crate::SchemaField::new(
                "name",
                crate::ConfigSchema::string(),
                "",
            )]),
            ConfigValue::record([("name".to_string(), ConfigValue::Str(String::new()))]),
            "doc",
        ))
        .unwrap();
        assert_eq!(
            value_of(&r, "org.view"),
            ConfigValue::record([("name".to_string(), ConfigValue::Str("today".into()))])
        );
        assert!(r.unclaimed_held().is_empty(), "{:?}", r.unclaimed_held());
    }

    /// A list for an option whose namespace IS registered is not a plugin
    /// waiting to load, so it keeps the existing warning.
    #[test]
    fn a_list_for_a_registered_scalar_still_warns() {
        let r = registry_with_options();
        let p = write_temp("held-list-scalar", "[ui]\nseparator = [\"a\"]\n");
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "{:?}", out.messages);
    }

    #[test]
    fn a_misspelt_option_in_a_namespace_that_is_here_still_warns_at_once() {
        let r = registry_with_options();
        register_plugin_string(&r, "org.directory", "~/org");
        let p = write_temp("held-typo", "[org]\ndirectroy = \"~/notes\"\n");
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "{:?}", out.messages);
        assert!(
            out.messages[0]
                .body
                .contains("unknown option `org.directroy`")
        );
        assert_eq!(r.held_value("org.directroy"), None, "and nothing is held");
    }

    #[test]
    fn an_undotted_unknown_name_still_warns_at_once() {
        let r = registry_with_options();
        let p = write_temp("held-undotted", "no_such_option = 42\n");
        let out = load_file(&r, &p, &[]);
        assert_eq!(out.messages.len(), 1, "{:?}", out.messages);
        assert!(out.messages[0].body.contains("unknown option"));
    }

    #[test]
    fn init_rs_overrides_lattice_toml_and_each_clears_alone() {
        use crate::registry::HeldSource;
        let r = registry_with_options();
        r.hold("org.directory", "~/from-toml", HeldSource::ConfigFile);
        r.hold("org.directory", "~/from-init", HeldSource::Init);
        assert_eq!(
            r.held_value("org.directory").as_deref(),
            Some("~/from-init"),
            "read in that order, so init.rs wins"
        );
        register_plugin_string(&r, "org.directory", "~/org");
        assert_eq!(
            string_of(&r, "org.directory").as_deref(),
            Some("~/from-init")
        );

        // init.rs reloads: only its values go; the file's still apply.
        r.clear_held(HeldSource::Init);
        assert_eq!(
            r.held_value("org.directory").as_deref(),
            Some("~/from-toml")
        );
        assert!(r.unregister("org.directory"));
        register_plugin_string(&r, "org.directory", "~/org");
        assert_eq!(
            string_of(&r, "org.directory").as_deref(),
            Some("~/from-toml")
        );

        r.clear_held(HeldSource::ConfigFile);
        assert_eq!(r.held_value("org.directory"), None);
    }

    /// OB.1: a grant can follow a list, so the held value it reads before the
    /// option registers must keep the list whole; text stays a string.
    #[test]
    fn held_config_value_keeps_a_list_whole_and_a_scalar_as_a_string() {
        use crate::ConfigValue;
        use crate::registry::HeldSource;
        let r = registry_with_options();
        let list = ConfigValue::List(vec![
            ConfigValue::Str("~/a".into()),
            ConfigValue::Str("~/b".into()),
        ]);
        r.hold_tree(
            "org.babel.tangle-directories",
            list.clone(),
            HeldSource::ConfigFile,
        );
        r.hold("org.directory", "~/notes", HeldSource::ConfigFile);
        assert_eq!(
            r.held_config_value("org.babel.tangle-directories"),
            Some(list)
        );
        assert_eq!(
            r.held_config_value("org.directory"),
            Some(ConfigValue::Str("~/notes".into()))
        );
        assert_eq!(r.held_config_value("org.nothing"), None);
    }

    #[test]
    fn held_names_no_plugin_declares_are_listed_with_their_source() {
        use crate::registry::HeldSource;
        let r = registry_with_options();
        let p = write_temp("held-unclaimed", "[org]\ndirectory = \"~/notes\"\n");
        let _ = load_file(&r, &p, &[]);
        r.hold("other.thing", "x", HeldSource::Init);
        assert_eq!(
            r.unclaimed_held(),
            [
                ("org.directory".to_string(), HeldSource::ConfigFile),
                ("other.thing".to_string(), HeldSource::Init),
            ]
        );
        register_plugin_string(&r, "org.directory", "~/org");
        assert_eq!(
            r.unclaimed_held(),
            [("other.thing".to_string(), HeldSource::Init)]
        );
    }

    #[test]
    fn a_parse_error_names_the_place_but_not_the_line() {
        let text = "[llm.providers.x]\napi_key = sk-secret-123\n";
        let e = text.parse::<toml::Table>().expect_err("malformed");
        let said = describe_toml_error(text, &e);
        assert!(!said.contains("sk-secret-123"), "{said}");
        assert!(said.starts_with("line 2, column "), "{said}");
        // Text the span does not fit (a span past a multi-byte character's
        // first byte) still describes, not panics.
        let e = "a".parse::<toml::Table>().expect_err("malformed");
        assert_eq!(e.span().map(|s| s.start), Some(1));
        assert!(describe_toml_error("é", &e).starts_with("line 1, column 1"));
    }
}
