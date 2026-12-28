//! The plugin manifest — a plugin's *declared* capability request.
//!
//! Design fragment: `docs/dev/architecture/plugin-host.md` §6. Slice: PH7.2.
//!
//! A manifest declares **what a plugin asks for**, not what it gets. The
//! *grant* — what a plugin is actually granted — is computed from the manifest
//! plus its [`crate::TrustTier`] (and, for user-installed plugins, consent);
//! see [`crate::capability`]. The manifest is untrusted input: a plugin cannot
//! declare its own trust tier (that would defeat the point), so the tier is a
//! host-supplied argument to grant computation, never a manifest field.
//!
//! The manifest is a committed **TOML** format so the Phase-8 plugin manager
//! can discover + parse it off disk; the host itself consumes an
//! already-parsed [`PluginManifest`] (there is no on-disk plugin discovery at
//! PH7.2 — that is the plugin manager, deferred to Phase 8).
//!
//! ```toml
//! id = "fuzzy-finder"
//! capabilities = ["fs:read:/home/alice/project", "net:http:crates.io"]
//! editor_capabilities = ["tree-sitter"]
//! ```
//!
//! Two capability namespaces meet here and stay distinct:
//! - **OS capabilities** ([`Capability`]) gate the plugin's WASI view
//!   (`fs:*` / `net:*` / `proc:*`). These are enforced by the runtime.
//! - **Editor capabilities** ([`CapabilitySet`]) are the *same* set
//!   [`lattice_mode::Mode::required_capabilities`] returns; a plugin that
//!   declares a mode carries its capability requirements here. Enforcement
//!   stays the mode-activation path (PH7.11) — this slice only sizes the
//!   manifest honestly per fragment §6.

use lattice_core::home::expand_tilde;
use std::path::PathBuf;
use std::str::FromStr;

use lattice_mode::CapabilitySet;
use serde::{Deserialize, Serialize};

/// An OS-level capability a plugin requests in its manifest. Distinct from
/// [`CapabilitySet`] (editor/buffer capabilities); these gate the plugin's
/// WASI view (filesystem / network / process).
///
/// Wire form (manifest + [`Display`]): `fs:read:<prefix>`, `fs:write:<prefix>`,
/// `net:http:<host>`, `proc:spawn`, `state:write`. The `<prefix>` may itself
/// contain `:` (paths, `host:port`); only the first two segments are the
/// discriminator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capability {
    /// Read access to a host path prefix (`fs:read:<prefix>`).
    FsRead(PathBuf),
    /// Read + write access to a host path prefix (`fs:write:<prefix>`).
    FsWrite(PathBuf),
    /// Outbound HTTP to one host-allowlist entry (`net:http:<host>`).
    NetHttp(String),
    /// Permission to spawn subprocesses (`proc:spawn`). Bundled-only in v1
    /// (dropped from a user-installed plugin's grant — fragment §6).
    ProcSpawn,
    /// OR.1: permission to persist bytes in the plugin's own key/value store
    /// (`state:write`, the `host-services` `store-*` calls).
    ///
    /// Its own capability rather than a corollary of `fs:write`, because the
    /// two answer different questions. `fs:write:<prefix>` is *reach* — which
    /// of the user's files a plugin may alter — and a plugin that persists an
    /// index needs none of that. Folding the store into `fs:write` would make
    /// "remember something between restarts" require a grant over the user's
    /// documents, which is the wrong trade in the direction that matters.
    StateWrite,
    /// CM.2: permission to bind an operator's chord into the universal
    /// operator-pending grammar (`gc{motion}`, `gcc`, Visual `gc`).
    ///
    /// A capability rather than a free contribution because it is the most
    /// user-visible power a plugin can take: it claims keys in the grammar
    /// every buffer shares, and a chord the user did not expect is worse than
    /// a feature they did not get. Declaring it puts the claim in
    /// `plugin.toml`, in the grant `:plugins` displays, and in the denial list
    /// when a tier withholds it.
    ///
    /// Granted at BOTH tiers, unlike `proc:spawn`. The chord lands in the
    /// plugin's own `MinorMode` layer rather than `Builtin`, it is visible in
    /// `:plugins`, and unload reverses it by provenance — so the blast radius
    /// is the plugin's own modes. Withholding it from user-installed plugins
    /// would make contributing an operator a bundled-only feature, which is
    /// precisely the "adding new operators is first-class" claim (paramount
    /// #3) that the plugin API exists to honour.
    ///
    /// Withheld is NOT a load failure: the operator still registers and stays
    /// reachable by name. A plugin never silently mis-binds
    /// (`register-binding`'s contract), and a refused chord is a decision
    /// rather than a broken wire.
    GrammarChord,
    /// PMF.3: read access to the path one of the plugin's own options names
    /// (`fs:read:{<option>|<default>}`), resolved when the grant is made.
    FsReadOption(OptionPath),
    /// PMF.3: read + write access to the path one of the plugin's own options
    /// names (`fs:write:{org.directory|~/org}`). See [`OptionPath`].
    FsWriteOption(OptionPath),
    /// Read access to one directory inside whichever project a path is in
    /// (`fs:read:{project}/.lattice/layouts`), resolved per call against the
    /// project root of the path asked for. Carries the part after
    /// `{project}/`. A path in no project is refused, and so is anything in
    /// the project outside that directory.
    FsReadProject(PathBuf),
    /// Read and write access the same way (`fs:write:{project}/...`).
    FsWriteProject(PathBuf),
    /// Read access to one directory inside the user's lattice directory
    /// (`fs:read:{config}/layouts`), where `lattice.toml` lives, wherever
    /// `$XDG_CONFIG_HOME` puts it. Carries the part after `{config}/`, and
    /// must name one: the directory itself holds the user's `init.rs` and
    /// settings. Resolved when the grant is made; with no config directory it
    /// grants nothing.
    FsReadConfig(PathBuf),
    /// Read and write access the same way (`fs:write:{config}/...`).
    FsWriteConfig(PathBuf),
    /// OB.2: spawn exactly the programs an option of the plugin's own names
    /// (`proc:spawn:{org.babel.languages:command}`). Unlike the unbound
    /// [`Capability::ProcSpawn`] it is granted at either tier: what it permits
    /// is what the user wrote, and the plugin cannot write it (PMF.5).
    ProcSpawnOption(SpawnOption),
}

/// PMF.3: a filesystem grant that follows a configuration option rather than
/// naming a path (`plugin-manifest.md` §2).
///
/// A path in a manifest is the user's data in a plugin-owned file — org's
/// shipped grant was its author's notes directory. A user who sets
/// `org.directory` has already said where their notes are; naming the option
/// makes that the grant too, so no path ships in the plugin.
///
/// Resolved when the grant is made: the option's value if it has one, else
/// [`Self::default`]; `~` expands; an explicitly empty value grants nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionPath {
    /// The option, fully named (`org.directory`). Must be in the plugin's own
    /// namespace (`<id>.`), checked when the manifest is parsed.
    pub option: String,
    /// The path to use while the option has no value — the plugin's default,
    /// stated here because the grant is made before the plugin registers its
    /// options. `None` (`{org.directory}`) grants nothing until it is set.
    pub default: Option<PathBuf>,
}

impl OptionPath {
    /// `{name}` or `{name|default}` — the part after `fs:read:` / `fs:write:`.
    fn parse(p: &str) -> Option<Self> {
        let inner = p.strip_prefix('{')?.strip_suffix('}')?;
        let (name, default) = match inner.split_once('|') {
            Some((n, d)) => (n, Some(d)),
            None => (inner, None),
        };
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return None;
        }
        let default = default
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(|d| PathBuf::from(expand_tilde(d)));
        Some(Self {
            option: name.to_string(),
            default,
        })
    }
}

/// OB.2: the option a `proc:spawn:{…}` grant follows, and the record field
/// that names a program in each of its entries.
///
/// `{opt:field}` reads `field` from each record of a list-of-records option;
/// `{opt}` reads a list of strings (or one string). A colon, not a dot,
/// separates the field because option names already contain dots. There is no
/// `|default`: a process grant the user never configured permits nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnOption {
    /// The fully-qualified option name (`org.babel.languages`).
    pub option: String,
    /// The record field naming a program (`command`), if the option is a list
    /// of records.
    pub field: Option<String>,
}

impl SpawnOption {
    fn parse(p: &str) -> Option<Self> {
        let inner = p.strip_prefix('{')?.strip_suffix('}')?;
        let word = |w: &str| !w.is_empty() && !w.contains(char::is_whitespace) && !w.contains('|');
        let (option, field) = match inner.split_once(':') {
            Some((o, f)) => (o.trim(), Some(f.trim())),
            None => (inner.trim(), None),
        };
        if !word(option) || field.is_some_and(|f| !word(f) || f.contains(':')) {
            return None;
        }
        Some(Self {
            option: option.to_string(),
            field: field.map(str::to_string),
        })
    }
}

impl std::fmt::Display for SpawnOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.field {
            Some(field) => write!(f, "{{{}:{field}}}", self.option),
            None => write!(f, "{{{}}}", self.option),
        }
    }
}

impl std::fmt::Display for OptionPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.default {
            Some(d) => write!(f, "{{{}|{}}}", self.option, d.display()),
            None => write!(f, "{{{}}}", self.option),
        }
    }
}

/// The reserved template a filesystem grant names a project's root with.
pub const PROJECT_TEMPLATE: &str = "{project}";

/// The reserved template a filesystem grant names the user's lattice
/// directory with ([`lattice_config::lattice_home`]).
pub const CONFIG_TEMPLATE: &str = "{config}";

/// The directory a `{project}/<dir>` grant reaches, relative to the root.
/// It must name one: `{project}` alone would hand a plugin the whole of a
/// repository someone else may have written, and a `..` or an absolute
/// component would reach out of it.
fn project_suffix(p: &str) -> Option<PathBuf> {
    template_suffix(p, PROJECT_TEMPLATE)
}

/// The directory a `{config}/<dir>` grant reaches in the lattice directory:
/// as for `{project}`, and never one of the editor's own entries
/// ([`lattice_config::LATTICE_HOME_RESERVED`]), compared without case since
/// some filesystems ignore it.
fn config_suffix(p: &str) -> Option<PathBuf> {
    let within = template_suffix(p, CONFIG_TEMPLATE)?;
    let first = within.components().next()?.as_os_str().to_str()?;
    let reserved = lattice_config::LATTICE_HOME_RESERVED
        .iter()
        .any(|name| name.eq_ignore_ascii_case(first));
    (!reserved).then_some(within)
}

/// The directory a `<template>/<dir>` grant names under its root: one plain
/// relative path, never the root itself. A component ending in `.` or a
/// space is refused too: Windows drops those, so `{config}/...` would be
/// the root on one platform and a directory on another.
fn template_suffix(p: &str, template: &str) -> Option<PathBuf> {
    let rest = p.strip_prefix(template)?.strip_prefix('/')?;
    let within = PathBuf::from(rest.trim_end_matches('/'));
    let plain = within.components().all(|c| match c {
        std::path::Component::Normal(name) => name
            .to_str()
            .is_some_and(|name| !name.ends_with('.') && !name.ends_with(' ')),
        _ => false,
    });
    (plain && within.components().next().is_some()).then_some(within)
}

/// The string `s` was not a recognised capability form.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "unrecognised capability `{0}` (expected `fs:read:<p>` / `fs:write:<p>` (a path, `{{<option>|<default>}}`, `{{project}}/<dir>` or `{{config}}/<dir>`) / `net:http:<host>` / `proc:spawn` (or `proc:spawn:{{<option>[:<field>]}}`) / `state:write` / `grammar:chord`)"
)]
pub struct CapabilityParseError(pub String);

impl FromStr for Capability {
    type Err = CapabilityParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        // `splitn(3, ':')` keeps everything after the second colon intact, so
        // a path or `host:port` prefix survives whole.
        let mut parts = s.splitn(3, ':');
        match (parts.next(), parts.next(), parts.next()) {
            // `~` expands HERE, at the parse, so every later comparison is
            // against a real path. A grant is matched by prefix against a
            // canonicalized target, and `~/org` canonicalizes to nothing — so
            // an unexpanded tilde does not narrow the grant, it VOIDS it, and
            // every write is refused with a message that says the path is
            // outside the granted paths. Which is true, and useless.
            // PMF.3: `{option|default}` names an option instead of a path. A
            // `{` that does not parse as one is an error, not a path that
            // happens to start with a brace.
            // `{project}` is reserved: not an option, but the root of the
            // project each path is in.
            (Some("fs"), Some(kind @ ("read" | "write")), Some(p))
                if p.starts_with(PROJECT_TEMPLATE) =>
            {
                let within =
                    project_suffix(p).ok_or_else(|| CapabilityParseError(s.to_string()))?;
                Ok(if kind == "read" {
                    Capability::FsReadProject(within)
                } else {
                    Capability::FsWriteProject(within)
                })
            }
            // `{config}` is reserved too: the user's lattice directory.
            (Some("fs"), Some(kind @ ("read" | "write")), Some(p))
                if p.starts_with(CONFIG_TEMPLATE) =>
            {
                let within = config_suffix(p).ok_or_else(|| CapabilityParseError(s.to_string()))?;
                Ok(if kind == "read" {
                    Capability::FsReadConfig(within)
                } else {
                    Capability::FsWriteConfig(within)
                })
            }
            (Some("fs"), Some(kind @ ("read" | "write")), Some(p)) if p.starts_with('{') => {
                let op = OptionPath::parse(p).ok_or_else(|| CapabilityParseError(s.to_string()))?;
                Ok(if kind == "read" {
                    Capability::FsReadOption(op)
                } else {
                    Capability::FsWriteOption(op)
                })
            }
            (Some("fs"), Some("read"), Some(p)) if !p.is_empty() => {
                Ok(Capability::FsRead(PathBuf::from(expand_tilde(p))))
            }
            (Some("fs"), Some("write"), Some(p)) if !p.is_empty() => {
                Ok(Capability::FsWrite(PathBuf::from(expand_tilde(p))))
            }
            (Some("net"), Some("http"), Some(h)) if !h.is_empty() => {
                Ok(Capability::NetHttp(h.to_string()))
            }
            (Some("proc"), Some("spawn"), None) => Ok(Capability::ProcSpawn),
            (Some("proc"), Some("spawn"), Some(p)) => SpawnOption::parse(p)
                .map(Capability::ProcSpawnOption)
                .ok_or_else(|| CapabilityParseError(s.to_string())),
            (Some("state"), Some("write"), None) => Ok(Capability::StateWrite),
            (Some("grammar"), Some("chord"), None) => Ok(Capability::GrammarChord),
            _ => Err(CapabilityParseError(s.to_string())),
        }
    }
}

impl std::fmt::Display for Capability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Capability::FsRead(p) => write!(f, "fs:read:{}", p.display()),
            Capability::FsWrite(p) => write!(f, "fs:write:{}", p.display()),
            Capability::NetHttp(h) => write!(f, "net:http:{h}"),
            Capability::ProcSpawn => f.write_str("proc:spawn"),
            Capability::StateWrite => f.write_str("state:write"),
            Capability::GrammarChord => f.write_str("grammar:chord"),
            Capability::FsReadOption(op) => write!(f, "fs:read:{op}"),
            Capability::FsWriteOption(op) => write!(f, "fs:write:{op}"),
            Capability::ProcSpawnOption(op) => write!(f, "proc:spawn:{op}"),
            Capability::FsReadProject(p) => write!(f, "fs:read:{PROJECT_TEMPLATE}/{}", p.display()),
            Capability::FsWriteProject(p) => {
                write!(f, "fs:write:{PROJECT_TEMPLATE}/{}", p.display())
            }
            Capability::FsReadConfig(p) => write!(f, "fs:read:{CONFIG_TEMPLATE}/{}", p.display()),
            Capability::FsWriteConfig(p) => write!(f, "fs:write:{CONFIG_TEMPLATE}/{}", p.display()),
        }
    }
}

/// Map an editor-capability name (dashed, lowercase) to its [`CapabilitySet`]
/// bit. Names mirror the `capability.rs` documentation in `lattice-mode`.
fn parse_editor_capability(name: &str) -> Option<CapabilitySet> {
    Some(match name {
        "buffer-uri" => CapabilitySet::BUFFER_URI,
        "lsp" => CapabilitySet::LSP,
        "tree-sitter" => CapabilitySet::TREE_SITTER,
        "folds" => CapabilitySet::FOLDS,
        "writable" => CapabilitySet::WRITABLE,
        "diagnostics" => CapabilitySet::DIAGNOSTICS,
        _ => return None,
    })
}

/// Which extension seam a plugin's component implements — the WIT world it
/// exports. Each seam is its own world (`picker-source`, `events-plugin`, …); a
/// component implements one, and the manifest declares which so the plugin
/// loader (`lattice-plugin-loader`) knows which `spawn_*` path to drive. An
/// empty `provides` list is a **lifecycle-only** plugin (the base `plugin`
/// world — `init.rs`, the no-op fixture), driven through `instantiate_plugin` +
/// `activate` rather than a seam actor.
///
/// Wire form (manifest `provides = [...]` + [`Display`]) is the dashed WIT
/// interface name: `picker-source`, `completion-source`, `grammar`, `events`,
/// `modes`, `config`, `decorations`, `context`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginSeam {
    PickerSource,
    /// MV.1 — a plugin-contributed multibuffer VIEW: the guest owns the view's
    /// identity, contents, order and status, and the host owns the buffer and
    /// the excerpt machinery. Distinct from `ScannedExcerptSource`, which
    /// supplies *rows* to a view someone else owns.
    MultibufferViewSource,
    CompletionSource,
    Grammar,
    Events,
    Modes,
    Config,
    Decorations,
    /// IM.6: inline media blocks (`inline-media.md` §7). A producer, like
    /// `Decorations` — the guest names files and lines, the host resolves
    /// sizes and builds the virtual rows.
    Media,
    /// TC.2 — the sticky-context producer (`context-plugin` world). Async,
    /// host-cached per parse version; see `treesitter-context.md`.
    Context,
    /// TC.4 — theme-element declaration (`theme-plugin` world). The plugin's
    /// elements land in the SAME registry builtins use.
    Theme,
    /// SG.3a — sign declaration (`sign-plugin` world). The plugin's signs land
    /// in the SAME registry native producers use, styled through the ordinary
    /// theme registry.
    Signs,
    Keymap,
    /// The `wasi:logging`-shaped guest→host logging import (PO.5, Layer 2). Not a
    /// native trait seam — the guest's own narrative, host-captured into the same
    /// tracer as the boundary trace.
    Logging,
    /// PM.7 — the `require` seam (`plugin-manager-plugin` world). A config
    /// guest (the user's `init.rs`) declares the plugins it wants; the host
    /// records the specs and the loader resolves/builds/loads them off-thread.
    /// Deliberately its own seam rather than folded into `config`: declaring
    /// software to install is a strictly larger authority than setting an
    /// option, and `provides` is where that difference is visible to a user
    /// reading the manifest.
    PluginManager,
    /// CM.6 — a compilation-output parser (`error-parser-plugin` world). Sync,
    /// fed one captured line at a time by the compilation reader.
    ErrorParser,
    /// CR.3 — plugin-contributed `:help` pages (`help-plugin` world). The
    /// markdown ships inside the component and crosses once, at load; the
    /// topic then lives in the same registry the builtin docs do.
    Help,
    /// CR.4 — plugin-contributed launch-page sections (`dashboard-plugin`
    /// world). Sync, and unlike `help` the guest stays instantiated: a
    /// section is a function of a live `DashboardCtx`, not data.
    Dashboard,
    /// OM.A1 — a plugin-contributed producer of **scanned excerpts**: rows
    /// found by reading many files, globally ordered and grouped
    /// (`scanned-excerpt-source-plugin` world). Async, driven once per file of
    /// a project walk. The guest declares the file extensions it wants
    /// offered, which is what keeps a filetype out of the host's walk.
    ///
    /// OR.9 renamed this from `AgendaSource`. Its record — line, end-line,
    /// group, label, sort-key — is an excerpt plus an ordering plus a group
    /// header, and contains nothing about org, dates or TODOs. The agenda is
    /// its first consumer, not its definition; a project-TODO view or a tags
    /// view is the same shape and should not have to register as an "agenda
    /// source". Renamed while org was still the only consumer, because a seam
    /// name is API and third-party plugins would have bound to it.
    ScannedExcerptSource,
    /// TR.2b — a plugin-contributed transient menu (`transient-source-plugin`
    /// world). Async and live: `id()` is called once at load to key the
    /// registry entry, `build(ctx)` per menu open, because a builder's rows
    /// depend on where the user opened it from.
    TransientSource,
    /// AT.5 — tools a plugin offers the LLM assistant (`llm-tools-plugin`
    /// world). Async and live: `tools()` and `profiles()` are called once at
    /// load, `call` once per model tool call, on the plugin's own actor.
    LlmTools,
    /// LG.3c — a plugin-contributed language (`language-plugin` world). Data,
    /// like `help`: the grammar bytes and query sources cross once at load and
    /// the guest is dropped. The host compiles the grammar (~100 ms) and owns
    /// the parse loop forever after, so there is no guest call on any hot
    /// path.
    Language,
}

impl PluginSeam {
    /// Where this seam sits in the loader's drain order (OM.0). Lower drains
    /// first; the loader stable-sorts a plugin's `provides` by this before
    /// draining, so **the order a manifest happens to list its seams in cannot
    /// change what registers**.
    ///
    /// The ordering exists because seams have real registration dependencies,
    /// and the one that bites is `modes` on `grammar`: a
    /// `mode-keymap-binding` resolves its `command` against the
    /// `CommandRegistry` *at registration*, so a mode binding a chord to the
    /// plugin's OWN grammar action needs that action already registered. Drain
    /// the other way round and the binding is skipped with a log — the plugin
    /// loads "successfully" and the user's chord silently does nothing.
    ///
    /// This used to be the plugin author's problem. Both bundled multi-seam
    /// manifests carried a hand-written comment telling the next author to put
    /// `grammar` before `modes`, which made a load-bearing invariant depend on
    /// prose inside a **guest-authored** file. Sorting here makes it a property
    /// of the seam set instead.
    ///
    /// The ranks, and why each is where it is:
    ///
    /// | rank | seams | reason |
    /// |---|---|---|
    /// | 0 | `config`, `logging` | the option surface: every value any later seam reads exists after this |
    /// | 1 | `theme` | theme elements later seams may name — and org derives its per-keyword elements from an OPTION, so it must follow rank 0 |
    /// | 2 | `language` | a major mode may declare `target-language`; the language should exist first |
    /// | 3 | `grammar` | registers commands into the `CommandRegistry` |
    /// | 4 | `modes` | keymap bindings resolve command *names* — needs rank 3 |
    /// | 5 | `keymap` | user-layer bindings, same name resolution |
    /// | 6 | everything else | producers and data seams with no registration dependency |
    ///
    /// Ties keep manifest order (the sort is stable), so an author's intent is
    /// respected everywhere it cannot break anything.
    ///
    /// **OA.14d split `config` from `theme`.** They shared rank 0, so org's
    /// `register-theme-elements` reading `org.todo-keywords` worked only
    /// because org's `provides` happened to list `config` first — a
    /// load-bearing invariant living in a guest-authored file again, which is
    /// the exact thing this function exists to end. It is also the seam
    /// boundary the awaited `pre-plugin-loaded` fires on: the loader publishes
    /// it once every rank-0 seam has drained, so a handler can set an option
    /// that rank 1 and up will read.
    pub fn drain_rank(self) -> u8 {
        match self {
            PluginSeam::Config | PluginSeam::Logging => 0,
            PluginSeam::Theme => 1,
            // After `theme`, because a sign names the element it is painted
            // in and a plugin normally registers that element itself. Not a
            // correctness requirement — an unregistered element falls back to
            // `gutter.sign` rather than to invisibility — but a plugin whose
            // signs paint in its OWN colours on the first frame is the point.
            PluginSeam::Signs | PluginSeam::Language => 2,
            PluginSeam::Grammar => 3,
            PluginSeam::Modes => 4,
            PluginSeam::Keymap => 5,
            PluginSeam::PickerSource
            | PluginSeam::MultibufferViewSource
            | PluginSeam::CompletionSource
            | PluginSeam::Events
            | PluginSeam::Decorations
            | PluginSeam::Media
            | PluginSeam::Context
            | PluginSeam::PluginManager
            | PluginSeam::ErrorParser
            | PluginSeam::ScannedExcerptSource
            | PluginSeam::Help
            | PluginSeam::Dashboard
            // TR.2b: a menu's rows name commands, and the resolution happens
            // per OPEN rather than at registration — so this seam has no
            // ordering dependency on `grammar` the way `modes` does. Rank 5
            // with the other producers.
            | PluginSeam::TransientSource
            // AT.5: a tool is listed by name and its calls run on the
            // plugin's actor. Nothing it registers is read by another seam.
            | PluginSeam::LlmTools => 6,
        }
    }

    /// The dashed wire / display name (matches the WIT interface).
    pub fn as_str(self) -> &'static str {
        match self {
            PluginSeam::PickerSource => "picker-source",
            PluginSeam::MultibufferViewSource => "multibuffer-view-source",
            PluginSeam::CompletionSource => "completion-source",
            PluginSeam::Grammar => "grammar",
            PluginSeam::Events => "events",
            PluginSeam::Modes => "modes",
            PluginSeam::Config => "config",
            PluginSeam::Decorations => "decorations",
            PluginSeam::Media => "media",
            PluginSeam::Context => "context",
            PluginSeam::Theme => "theme",
            PluginSeam::Signs => "signs",
            PluginSeam::Keymap => "keymap",
            PluginSeam::Logging => "logging",
            PluginSeam::PluginManager => "plugin-manager",
            PluginSeam::ErrorParser => "error-parser",
            PluginSeam::ScannedExcerptSource => "scanned-excerpt-source",
            PluginSeam::TransientSource => "transient-source",
            PluginSeam::LlmTools => "llm-tools",
            PluginSeam::Help => "help",
            PluginSeam::Dashboard => "dashboard",
            PluginSeam::Language => "language",
        }
    }
}

impl std::fmt::Display for PluginSeam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PluginSeam {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "picker-source" => PluginSeam::PickerSource,
            "multibuffer-view-source" => PluginSeam::MultibufferViewSource,
            "completion-source" => PluginSeam::CompletionSource,
            "grammar" => PluginSeam::Grammar,
            "events" => PluginSeam::Events,
            "modes" => PluginSeam::Modes,
            "config" => PluginSeam::Config,
            "decorations" => PluginSeam::Decorations,
            "media" => PluginSeam::Media,
            "context" => PluginSeam::Context,
            "theme" => PluginSeam::Theme,
            "signs" => PluginSeam::Signs,
            "keymap" => PluginSeam::Keymap,
            "logging" => PluginSeam::Logging,
            "plugin-manager" => PluginSeam::PluginManager,
            "error-parser" => PluginSeam::ErrorParser,
            "scanned-excerpt-source" => PluginSeam::ScannedExcerptSource,
            "transient-source" => PluginSeam::TransientSource,
            "llm-tools" => PluginSeam::LlmTools,
            "help" => PluginSeam::Help,
            "dashboard" => PluginSeam::Dashboard,
            "language" => PluginSeam::Language,
            _ => return Err(()),
        })
    }
}

/// Everything a plugin declares about itself and what it needs. Untrusted
/// input; the trust tier is supplied separately at grant time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginManifest {
    /// Stable, human-legible plugin id (`fuzzy-finder`). Keys the per-plugin
    /// data dir (`<config-home>/lattice/plugins/<name>/data/`). Distinct from the
    /// host-issued numeric [`crate::PluginId`] used for compact provenance.
    pub id: String,
    /// The OS capabilities the plugin requests (its WASI view).
    pub requested: Vec<Capability>,
    /// The editor capabilities a plugin-declared mode requires (fragment §6).
    pub editor_capabilities: CapabilitySet,
    /// The extension seam(s) this plugin's component implements — which
    /// `spawn_*` path(s) the loader drives. Empty ⇒ lifecycle-only (base
    /// `plugin` world). Programmatic [`new`](Self::new) defaults this empty;
    /// disk discovery reads it from the manifest `provides` list.
    pub provides: Vec<PluginSeam>,
    /// PI.4: the plugin's own documentation, shown by `:describe-plugin`. A
    /// static, author-written string (immutable at editor runtime). The
    /// preferred doc source is the plugin's embedded WIT world doc-comment;
    /// this manifest field is the fallback when a component ships no WIT docs.
    pub doc: Option<String>,
    /// PM.3: the minor modes this plugin enables by DEFAULT. When non-empty the
    /// loader auto-registers a `<id>.enabled` bool option (default true) that
    /// gates them — on load (and on any change to the option) the manager
    /// enables / disables each via the `ModeEnablementRequested` path. Empty ⇒
    /// every mode the plugin contributes must be enabled explicitly (the CI.3
    /// available-but-off default). The host learns the mode-ids ONLY from here
    /// — the plugin owns them (mode-ownership).
    ///
    /// **OC.1a made this plural.** A plugin with more than one on-by-default
    /// mode could not express itself: org contributes `org-todo-mode` (org
    /// files) *and* `org-global-mode` (the universal `<C-x>o` prefix), and
    /// naming one left the other registered, correct, and permanently inert —
    /// a chord that silently does nothing, with the enablement filter the only
    /// place that would have explained it. The singular `default_mode` key is
    /// still accepted and folds in here; a manifest may use either or both.
    pub default_modes: Vec<String>,
    /// OB.3b: a default mode that the user can turn off on its own, as
    /// `(mode, option)`: `mode_gates = { "org-babel-mode" = "org.babel.enabled" }`.
    /// The mode is enabled only while `<id>.enabled` AND its option are both
    /// true, and follows both. The loader registers the option (boolean,
    /// default true) if the plugin has not.
    ///
    /// This is for a plugin carrying more than one feature set. `<id>.enabled`
    /// turns the plugin on or off; this turns off one of its features (org's
    /// babel, which runs programs) without the others. The plugin could not do
    /// it itself: `modes.disable-mode` from the plugin races the loader's own
    /// `<id>.enabled` gate, which re-enables every default mode it lists.
    ///
    /// Validated at parse: the mode must be one of `default_modes`, and the
    /// option one of the plugin's own (`<id>.…`) and not `<id>.enabled`.
    pub mode_gates: Vec<(String, String)>,
    /// D2: the commands of this plugin that OTHER plugins may name for the
    /// host to run (`exported_commands = ["org-capture"]`).
    ///
    /// A plugin's commands are its own by default. Another plugin naming one,
    /// from an action, a picker row, a prompt or a transient, runs it with
    /// the user's whole authority, so a command that writes, spawns or edits
    /// for its owner would do so on a stranger's say-so. Listing a command
    /// here is the owner saying it is safe to be called from outside: an
    /// interface, the way a library's `pub` is. A name the plugin does not
    /// register exports nothing.
    pub exported_commands: Vec<String>,
    /// The plugins that must be loaded before this one (`requires = ["org"]`),
    /// by manifest id, sorted and deduplicated.
    ///
    /// The loader parks a plugin whose requirements are not loaded and loads
    /// it once they are, so the order plugins are declared or found in does
    /// not matter; and it unloads a plugin's dependents before the plugin
    /// itself. Ids only, not versions: the plugin-API version already guards
    /// the ABI between them. Design: `docs/dev/architecture/plugin-extension.md` §2.
    pub requires: Vec<String>,
    /// PMF.1: the oldest editor this plugin runs on (`min_lattice = "0.9.10"`),
    /// as `(major, minor, patch)`. A manifest-format change (an embedded
    /// manifest, an option-bound grant) is not a plugin-API change, so the WIT
    /// version cannot say an older editor will misread the plugin; this does.
    /// `None` — every plugin written before it existed — means any editor that
    /// can read the manifest.
    pub min_lattice: Option<(u64, u64, u64)>,
    /// The plugin's own release (`version = "0.7.0"`), as its author labels
    /// it: what `:plugins` shows in its VERSION column. Free text rather
    /// than `major.minor.patch`, since the editor compares nothing with it;
    /// it only has to fit on one row. `None` when the manifest gives none.
    pub version: Option<String>,
}

/// The longest `version` a manifest may give. A label, not a document: the
/// `:plugins` table gives it a column.
pub const MAX_VERSION_LEN: usize = 32;

/// The on-disk manifest shape. Deserialised first, then validated into
/// [`PluginManifest`] so parse errors carry the offending string.
#[derive(Debug, Deserialize, Serialize)]
struct RawManifest {
    id: String,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    editor_capabilities: Vec<String>,
    /// PL8.B: the extension seam(s) the component implements (`picker-source`,
    /// `events`, …). Empty / absent ⇒ lifecycle-only.
    #[serde(default)]
    provides: Vec<String>,
    /// PI.4: the plugin's documentation (`:describe-plugin`).
    #[serde(default)]
    doc: Option<String>,
    /// PM.3: the minor mode this plugin enables by default (gated by
    /// `<id>.enabled`). Absent ⇒ no default mode. The singular spelling, kept
    /// because most plugins have exactly one and `default_mode = "x"` reads
    /// better than a one-element list.
    #[serde(default)]
    default_mode: Option<String>,
    /// OC.1a: the plural spelling, for a plugin with more than one
    /// on-by-default mode. Merged with `default_mode`; either key alone works.
    #[serde(default)]
    default_modes: Vec<String>,
    /// OB.3b: mode → the option that gates it, beside `<id>.enabled`.
    #[serde(default)]
    mode_gates: std::collections::BTreeMap<String, String>,
    /// PMF.1: the oldest editor version the plugin runs on (`"0.9.10"`).
    #[serde(default)]
    min_lattice: Option<String>,
    /// The plugin's own release label (`"0.7.0"`).
    #[serde(default)]
    version: Option<String>,
    /// D2: the commands other plugins may name.
    #[serde(default)]
    exported_commands: Vec<String>,
    /// The plugins that must load first.
    #[serde(default)]
    requires: Vec<String>,
}

/// Why a manifest failed to parse. Every failure is a value — the host logs +
/// skips a bad manifest (graceful degradation), never panics.
#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    /// The TOML itself was malformed or missing a required field.
    #[error("failed to parse plugin manifest TOML")]
    Toml(#[from] toml::de::Error),

    /// A `capabilities` entry was not a recognised capability form.
    #[error(transparent)]
    Capability(#[from] CapabilityParseError),

    /// An `editor_capabilities` entry was not a recognised editor-capability
    /// name.
    #[error(
        "unrecognised editor capability `{0}` (expected buffer-uri / lsp / tree-sitter / folds / writable / diagnostics)"
    )]
    EditorCapability(String),

    /// The `id` field was empty — a plugin must have a non-empty id (it keys
    /// the data dir path).
    #[error("plugin manifest `id` must not be empty")]
    EmptyId,

    /// The `id` field was not a single, safe path component. The id keys the
    /// per-plugin on-disk data dir (joined into a path + mounted WRITABLE into
    /// the guest), so a `/`, `\`, `.`, `..`, or absolute id would let a crafted
    /// manifest escape its sandbox and write outside the data dir. Rejected.
    #[error(
        "plugin manifest `id` `{0}` must be a single path component (no `/`, `\\`, `.`, `..`, or absolute path)"
    )]
    InvalidId(String),

    /// A `provides` entry was not a recognised seam name.
    #[error(
        "unrecognised plugin seam `{0}` (expected picker-source / completion-source / grammar / events / modes / config / decorations / keymap)"
    )]
    Seam(String),

    /// PMF.1: `min_lattice` was not a `major.minor.patch` version.
    #[error("`min_lattice` `{0}` is not a version (expected `major.minor.patch`, e.g. `0.9.10`)")]
    MinLattice(String),

    /// `version` was not one short line: it held a control character, or
    /// ran past [`MAX_VERSION_LEN`] characters.
    #[error("`version` `{0}` is not a version label (one line, at most {max} characters)", max = MAX_VERSION_LEN)]
    Version(String),

    /// OB.3b: a `mode_gates` entry named a mode the manifest does not enable by
    /// default, or an option that is not the plugin's own. A gate on a mode
    /// that is not a default mode would never be consulted, and one on another
    /// plugin's option would tie this plugin's feature to a setting the user
    /// does not know is linked; both are refused rather than ignored, so the
    /// author finds out at load and not from a switch that does nothing.
    #[error("`mode_gates` entry `{mode}` = `{option}`: {why}")]
    ModeGate {
        /// The mode, as written.
        mode: String,
        /// The option, as written.
        option: String,
        /// What is wrong with it.
        why: String,
    },

    /// PMF.1: an embedded `lattice-manifest` section was not UTF-8 text.
    #[error("the component's embedded `lattice-manifest` section is not UTF-8 text")]
    EmbeddedNotUtf8,

    /// PMF.3: an option-bound grant named an option outside the plugin's own
    /// namespace. A plugin's grant may follow ITS configuration only — naming
    /// another plugin's option (or a core one) would let that setting widen
    /// this plugin's reach without the user knowing the two were linked.
    #[error(
        "capability `{capability}` names option `{option}`, which is not one of plugin `{id}`'s own (`{id}.…`)"
    )]
    ForeignOption {
        /// The plugin's id.
        id: String,
        /// The option it named.
        option: String,
        /// The capability as written.
        capability: String,
    },

    /// A `requires` entry was not a plugin id, or named the plugin itself.
    /// Refused rather than skipped: a requirement that can never be met parks
    /// the plugin forever, and one on itself is the smallest cycle.
    #[error("`requires` entry `{entry}`: {why}")]
    Requires {
        /// The entry, as written.
        entry: String,
        /// What is wrong with it.
        why: &'static str,
    },
}

/// Is `id` a single, safe path component — usable as a directory name that
/// cannot escape its parent? The plugin id keys the per-plugin data dir, which
/// is joined into a host path and mounted writable into the guest; a crafted id
/// (`/etc/cron.d`, `../../.ssh`, `.`) would otherwise relocate that writable
/// mount outside the sandbox with no fs grant (the CRITICAL isolation contract,
/// lib.rs `build_plugin_wasi`). Accepts exactly one `Component::Normal`; rejects
/// empty, absolute, separators, and `.` / `..`.
pub fn is_safe_plugin_id(id: &str) -> bool {
    use std::path::Component;
    if id.trim().is_empty() {
        return false;
    }
    let path = std::path::Path::new(id);
    if path.is_absolute() {
        return false;
    }
    let mut comps = path.components();
    matches!(
        (comps.next(), comps.next()),
        (Some(Component::Normal(_)), None)
    )
}

impl PluginManifest {
    /// Construct a manifest programmatically (the host's typed entry point).
    pub fn new(
        id: impl Into<String>,
        requested: Vec<Capability>,
        editor_capabilities: CapabilitySet,
    ) -> Self {
        Self {
            id: id.into(),
            requested,
            editor_capabilities,
            provides: Vec::new(),
            doc: None,
            default_modes: Vec::new(),
            mode_gates: Vec::new(),
            exported_commands: Vec::new(),
            requires: Vec::new(),
            min_lattice: None,
            version: None,
        }
    }

    /// Parse a manifest from its TOML text, validating every capability form.
    /// A malformed capability / editor-capability / empty id is a typed
    /// [`ManifestError`], never a panic.
    pub fn from_toml_str(text: &str) -> Result<Self, ManifestError> {
        let raw: RawManifest = toml::from_str(text)?;
        if raw.id.trim().is_empty() {
            return Err(ManifestError::EmptyId);
        }
        // SECURITY (isolation): the id keys the writable per-plugin data mount, so
        // an untrusted on-disk manifest MUST NOT carry a path-escaping id.
        if !is_safe_plugin_id(&raw.id) {
            return Err(ManifestError::InvalidId(raw.id));
        }
        let requested = raw
            .capabilities
            .iter()
            .map(|c| Capability::from_str(c))
            .collect::<Result<Vec<_>, _>>()?;
        // PMF.3: an option-bound grant follows the plugin's own configuration.
        let own = format!("{}.", raw.id);
        for cap in &requested {
            let option = match cap {
                Capability::FsReadOption(op) | Capability::FsWriteOption(op) => Some(&op.option),
                Capability::ProcSpawnOption(op) => Some(&op.option),
                _ => None,
            };
            if let Some(option) = option
                && !option.starts_with(&own)
            {
                return Err(ManifestError::ForeignOption {
                    id: raw.id.clone(),
                    option: option.clone(),
                    capability: cap.to_string(),
                });
            }
        }
        let mut editor = CapabilitySet::empty();
        for name in &raw.editor_capabilities {
            editor |= parse_editor_capability(name)
                .ok_or_else(|| ManifestError::EditorCapability(name.clone()))?;
        }
        let provides = raw
            .provides
            .iter()
            .map(|s| PluginSeam::from_str(s).map_err(|()| ManifestError::Seam(s.clone())))
            .collect::<Result<Vec<_>, _>>()?;
        let min_lattice = match raw.min_lattice.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(v) => {
                Some(parse_version(v).ok_or_else(|| ManifestError::MinLattice(v.to_string()))?)
            }
        };
        let version = match raw.version.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(v) if v.chars().count() > MAX_VERSION_LEN || v.chars().any(char::is_control) => {
                return Err(ManifestError::Version(v.to_string()));
            }
            Some(v) => Some(v.to_string()),
        };
        let default_modes: Vec<String> = raw
            .default_mode
            .into_iter()
            .chain(raw.default_modes)
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .fold(Vec::new(), |mut acc, m| {
                if !acc.contains(&m) {
                    acc.push(m);
                }
                acc
            });
        let mut mode_gates = Vec::new();
        for (mode, option) in raw.mode_gates {
            let (mode, option) = (mode.trim().to_string(), option.trim().to_string());
            let refuse = |why: &str| ManifestError::ModeGate {
                mode: mode.clone(),
                option: option.clone(),
                why: why.to_string(),
            };
            if !default_modes.contains(&mode) {
                return Err(refuse("the mode is not one of `default_modes`"));
            }
            let own = format!("{}.", raw.id);
            if !option.starts_with(&own) || option.len() == own.len() {
                return Err(refuse(&format!(
                    "the option is not one of this plugin's own (`{own}…`)"
                )));
            }
            if option == format!("{}.enabled", raw.id) {
                return Err(refuse(&format!(
                    "`{}.enabled` already gates every default mode",
                    raw.id
                )));
            }
            mode_gates.push((mode, option));
        }
        let mut exported_commands: Vec<String> = raw
            .exported_commands
            .into_iter()
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .collect();
        exported_commands.sort();
        exported_commands.dedup();
        let mut requires: Vec<String> = Vec::new();
        for entry in raw.requires {
            let id = entry.trim();
            if !is_safe_plugin_id(id) {
                return Err(ManifestError::Requires {
                    entry,
                    why: "not a plugin id",
                });
            }
            if id == raw.id {
                return Err(ManifestError::Requires {
                    entry,
                    why: "a plugin cannot require itself",
                });
            }
            requires.push(id.to_string());
        }
        requires.sort();
        requires.dedup();
        Ok(Self {
            min_lattice,
            version,
            mode_gates,
            exported_commands,
            requires,
            id: raw.id,
            requested,
            editor_capabilities: editor,
            provides,
            doc: raw.doc.filter(|d| !d.trim().is_empty()),
            // Singular first so `default_mode` keeps naming the primary mode,
            // then the list. Blanks dropped and duplicates collapsed: a
            // manifest that says the same mode both ways must not publish two
            // enablement requests for it.
            default_modes,
        })
    }

    /// PMF.1: the manifest a component carries in its `lattice-manifest`
    /// custom section, if it carries one.
    ///
    /// `Ok(None)` — the component has no such section, and its manifest is a
    /// `plugin.toml` beside it, as every plugin before PMF. `Err` — it has one
    /// that does not parse, which is a named load error like a bad
    /// `plugin.toml`, never a panic.
    pub fn from_component_bytes(bytes: &[u8]) -> Result<Option<Self>, ManifestError> {
        let Some(payload) = embedded_manifest(bytes) else {
            return Ok(None);
        };
        let text = std::str::from_utf8(payload).map_err(|_| ManifestError::EmbeddedNotUtf8)?;
        Self::from_toml_str(text).map(Some)
    }

    /// PMF.1: the refusal when this plugin needs a newer editor than
    /// `running` (`"0.9.9"`), or `None` when it runs here.
    pub fn requires_newer_lattice(&self, running: &str) -> Option<String> {
        let need = self.min_lattice?;
        let have = parse_version(running)?;
        (need > have).then(|| {
            format!(
                "{} needs lattice ≥ {}.{}.{}; this is {running}",
                self.id, need.0, need.1, need.2
            )
        })
    }
}

/// `major.minor.patch`, ignoring any `-pre` / `+build` suffix on the patch.
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut parts = v.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch_raw = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let patch_digits: String = patch_raw.chars().take_while(char::is_ascii_digit).collect();
    if patch_digits.is_empty() {
        return None;
    }
    Some((major, minor, patch_digits.parse().ok()?))
}

/// PMF.1: the custom section a component's manifest is embedded in.
pub const MANIFEST_SECTION: &str = "lattice-manifest";

/// The payload of the first `lattice-manifest` custom section in `bytes` — a
/// core module, or a component, where it sits inside the wrapped core module
/// (`#[link_section]` puts it there) or at the component's top level (a
/// post-build tool may put it there). `None` when absent or the bytes are not
/// wasm.
///
/// A walk over section headers only: an id byte and a LEB128 length, skipping
/// each body, descending only into a component's core-module sections. Every
/// read is bounds-checked, so malformed input ends the walk rather than
/// panicking.
fn embedded_manifest(bytes: &[u8]) -> Option<&[u8]> {
    const MAGIC: &[u8] = b"\0asm";
    if bytes.len() < 8 || &bytes[..4] != MAGIC {
        return None;
    }
    // Bytes 4..8: version + layer. Layer 1 (bytes 6..8 = 01 00) is a component.
    let is_component = bytes[6] == 1 && bytes[7] == 0;
    let mut at = 8usize;
    while at < bytes.len() {
        let id = bytes[at];
        let (len, body) = read_leb_u32(bytes, at + 1)?;
        let end = body.checked_add(len as usize)?;
        if end > bytes.len() {
            return None;
        }
        let section = &bytes[body..end];
        if id == 0 {
            // A custom section: a name (LEB length + UTF-8), then its payload.
            if let Some((name_len, name_at)) = read_leb_u32(section, 0) {
                let name_end = name_at.checked_add(name_len as usize)?;
                if name_end <= section.len()
                    && &section[name_at..name_end] == MANIFEST_SECTION.as_bytes()
                {
                    return Some(&section[name_end..]);
                }
            }
        } else if is_component && id == 1 {
            // A component's core-module section holds a whole core module.
            if let Some(found) = embedded_manifest(section) {
                return Some(found);
            }
        }
        at = end;
    }
    None
}

/// An unsigned LEB128 `u32` at `at`, and the offset just past it.
/// `bytes` with every `lattice-manifest` custom section removed — at the top
/// level and inside a component's core modules — so a `plugin.toml` beside
/// it is the manifest that applies, as for a component built before 0.9.10.
///
/// For tests and tools that load a real component under a manifest of their
/// own (a narrower `provides`, a grant on a temporary directory). The
/// embedded manifest always wins over a file, so overriding it means taking
/// it out. Bytes that are not a wasm module or component come back unchanged.
pub fn without_embedded_manifest(bytes: &[u8]) -> Vec<u8> {
    strip_manifest_sections(bytes).unwrap_or_else(|| bytes.to_vec())
}

fn strip_manifest_sections(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 8 || &bytes[..4] != b"\0asm" {
        return None;
    }
    let is_component = bytes[6] == 1 && bytes[7] == 0;
    let mut out = bytes[..8].to_vec();
    let mut at = 8usize;
    while at < bytes.len() {
        let id = bytes[at];
        let (len, body) = read_leb_u32(bytes, at + 1)?;
        let end = body.checked_add(len as usize)?;
        let section = bytes.get(body..end)?;
        let is_manifest = id == 0
            && read_leb_u32(section, 0).is_some_and(|(name_len, name_at)| {
                section.get(name_at..name_at + name_len as usize)
                    == Some(MANIFEST_SECTION.as_bytes())
            });
        if is_manifest {
            // Dropped.
        } else if is_component && id == 1 {
            let inner = strip_manifest_sections(section)?;
            out.push(id);
            write_leb_u32(&mut out, u32::try_from(inner.len()).ok()?);
            out.extend_from_slice(&inner);
        } else {
            out.extend_from_slice(&bytes[at..end]);
        }
        at = end;
    }
    Some(out)
}

fn write_leb_u32(out: &mut Vec<u8>, mut n: u32) {
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn read_leb_u32(bytes: &[u8], mut at: usize) -> Option<(u32, usize)> {
    let mut result: u32 = 0;
    for shift in (0..35).step_by(7) {
        let byte = *bytes.get(at)?;
        at += 1;
        result |= u32::from(byte & 0x7f).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some((result, at));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    // ── PMF.1: the embedded manifest and `min_lattice` ─────────────────

    fn leb(mut n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    fn section(id: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![id];
        out.extend(leb(body.len()));
        out.extend_from_slice(body);
        out
    }

    fn custom(name: &str, payload: &[u8]) -> Vec<u8> {
        let mut body = leb(name.len());
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(payload);
        section(0, &body)
    }

    #[test]
    fn stripping_removes_the_embedded_manifest_everywhere_it_can_sit() {
        let toml = "id = \"x\"\n";
        // A component whose core module carries the section, plus one at the
        // top level: both go, and the rest is byte-for-byte what it was.
        let mut module = b"\0asm\x01\x00\x00\x00".to_vec();
        module.extend(custom(MANIFEST_SECTION, toml.as_bytes()));
        module.extend(custom("producers", b"keep"));
        let mut component = b"\0asm\x0d\x00\x01\x00".to_vec();
        component.push(1);
        component.extend(leb(module.len()));
        component.extend(&module);
        component.extend(custom(MANIFEST_SECTION, toml.as_bytes()));
        assert!(
            PluginManifest::from_component_bytes(&component)
                .unwrap()
                .is_some()
        );

        let stripped = without_embedded_manifest(&component);
        assert!(
            PluginManifest::from_component_bytes(&stripped)
                .unwrap()
                .is_none()
        );
        assert!(
            stripped.windows(4).any(|w| w == b"keep"),
            "other custom sections survive"
        );
        assert_eq!(without_embedded_manifest(b"not wasm"), b"not wasm".to_vec());
    }

    const CORE: &[u8] = b"\0asm\x01\0\0\0";
    const COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";
    const TOML: &str = "id = \"org\"\nmin_lattice = \"0.9.10\"\n";

    #[test]
    fn a_core_module_carries_its_manifest_in_a_custom_section() {
        let mut module = CORE.to_vec();
        module.extend(custom("name", b"ignored"));
        module.extend(custom(MANIFEST_SECTION, TOML.as_bytes()));
        let m = PluginManifest::from_component_bytes(&module)
            .unwrap()
            .unwrap();
        assert_eq!(m.id, "org");
        assert_eq!(m.min_lattice, Some((0, 9, 10)));
    }

    #[test]
    fn a_component_carries_it_inside_its_core_module_or_at_top_level() {
        let mut module = CORE.to_vec();
        module.extend(custom(MANIFEST_SECTION, TOML.as_bytes()));
        let mut nested = COMPONENT.to_vec();
        nested.extend(section(1, &module));
        assert_eq!(
            PluginManifest::from_component_bytes(&nested)
                .unwrap()
                .unwrap()
                .id,
            "org",
            "#[link_section] puts it in the wrapped core module"
        );

        let mut top = COMPONENT.to_vec();
        top.extend(custom(MANIFEST_SECTION, TOML.as_bytes()));
        assert_eq!(
            PluginManifest::from_component_bytes(&top)
                .unwrap()
                .unwrap()
                .id,
            "org",
            "a post-build tool may put it at the top level"
        );
    }

    #[test]
    fn no_section_or_garbage_is_none_never_a_panic() {
        let mut plain = COMPONENT.to_vec();
        plain.extend(custom("producers", b"x"));
        assert!(
            PluginManifest::from_component_bytes(&plain)
                .unwrap()
                .is_none()
        );
        assert!(
            PluginManifest::from_component_bytes(b"not wasm")
                .unwrap()
                .is_none()
        );
        // A section header claiming more bytes than exist.
        let mut truncated = CORE.to_vec();
        truncated.extend([0u8, 0xff, 0xff, 0x03, 1, 2]);
        assert!(
            PluginManifest::from_component_bytes(&truncated)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_malformed_embedded_manifest_is_a_named_error() {
        let mut module = CORE.to_vec();
        module.extend(custom(MANIFEST_SECTION, b"id = \"\"\n"));
        assert!(matches!(
            PluginManifest::from_component_bytes(&module),
            Err(ManifestError::EmptyId)
        ));
    }

    #[test]
    fn version_is_the_plugins_own_label() {
        let m = PluginManifest::from_toml_str("id = \"org\"\nversion = \" 0.7.0 \"\n").unwrap();
        assert_eq!(
            m.version.as_deref(),
            Some("0.7.0"),
            "trimmed, kept as written"
        );
        let none = PluginManifest::from_toml_str("id = \"org\"\n").unwrap();
        assert_eq!(
            none.version, None,
            "a manifest written before the key existed"
        );
        let blank = PluginManifest::from_toml_str("id = \"org\"\nversion = \"\"\n").unwrap();
        assert_eq!(blank.version, None);
    }

    /// The label is a cell in the `:plugins` table, so one that would break
    /// the row is refused at load, naming the key.
    #[test]
    fn a_version_that_is_not_one_short_line_is_refused() {
        let long = "9".repeat(MAX_VERSION_LEN + 1);
        for bad in ["0.7.0\\nrm", long.as_str()] {
            let text = format!("id = \"org\"\nversion = \"{bad}\"\n");
            assert!(
                matches!(
                    PluginManifest::from_toml_str(&text),
                    Err(ManifestError::Version(_))
                ),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn min_lattice_refuses_an_older_editor_by_name() {
        let m = PluginManifest::from_toml_str(TOML).unwrap();
        assert_eq!(
            m.requires_newer_lattice("0.9.9").as_deref(),
            Some("org needs lattice ≥ 0.9.10; this is 0.9.9")
        );
        assert_eq!(m.requires_newer_lattice("0.9.10"), None, "equal runs");
        assert_eq!(m.requires_newer_lattice("0.10.0"), None, "newer runs");
        assert_eq!(m.requires_newer_lattice("1.0.0-rc.1"), None);

        let any = PluginManifest::from_toml_str("id = \"x\"\n").unwrap();
        assert_eq!(any.min_lattice, None);
        assert_eq!(
            any.requires_newer_lattice("0.1.0"),
            None,
            "absent = any editor"
        );

        assert!(matches!(
            PluginManifest::from_toml_str("id = \"x\"\nmin_lattice = \"soon\"\n"),
            Err(ManifestError::MinLattice(v)) if v == "soon"
        ));
    }

    /// PI.4: the optional `doc` field parses (the `:describe-plugin` fallback
    /// doc source); absent or blank → `None`.
    #[test]
    fn parses_optional_doc_field() {
        let m = PluginManifest::from_toml_str(
            "id = \"git-gutter\"\ndoc = \"Shows git diff signs in the gutter.\"\n",
        )
        .unwrap();
        assert_eq!(
            m.doc.as_deref(),
            Some("Shows git diff signs in the gutter.")
        );

        let none = PluginManifest::from_toml_str("id = \"x\"\n").unwrap();
        assert!(none.doc.is_none());

        let blank = PluginManifest::from_toml_str("id = \"x\"\ndoc = \"   \"\n").unwrap();
        assert!(blank.doc.is_none(), "blank doc is normalised to None");
    }

    /// PM.3: `default_mode` parses (the `<id>.enabled` gate trigger); absent or
    /// blank → empty.
    #[test]
    fn parses_optional_default_mode() {
        let m = PluginManifest::from_toml_str(
            "id = \"auto-pair\"\ndefault_mode = \"auto-pair-mode\"\n",
        )
        .unwrap();
        assert_eq!(m.default_modes, vec!["auto-pair-mode".to_string()]);
        assert!(
            PluginManifest::from_toml_str("id = \"x\"\n")
                .unwrap()
                .default_modes
                .is_empty()
        );
        assert!(
            PluginManifest::from_toml_str("id = \"x\"\ndefault_mode = \" \"\n")
                .unwrap()
                .default_modes
                .is_empty(),
            "blank default_mode normalises away"
        );
    }

    /// OC.1a: the plural spelling, and the merge of the two.
    ///
    /// The blocker this fixes: a plugin with two on-by-default modes could
    /// name only one, and the other stayed registered, correct, and inert —
    /// the chord simply did nothing, with no message anywhere.
    #[test]
    fn mode_gates_parse_and_are_validated() {
        let m = PluginManifest::from_toml_str(
            "id = \"org\"\ndefault_modes = [\"org-mode-a\", \"org-babel-mode\"]\n\
             mode_gates = { \"org-babel-mode\" = \"org.babel.enabled\" }\n",
        )
        .unwrap();
        assert_eq!(
            m.mode_gates,
            vec![(
                "org-babel-mode".to_string(),
                "org.babel.enabled".to_string()
            )]
        );
        let refused = |toml: &str| match PluginManifest::from_toml_str(toml) {
            Err(ManifestError::ModeGate { why, .. }) => why,
            other => panic!("expected a mode-gate refusal, got {other:?}"),
        };
        // Not a default mode: the gate would never be consulted.
        assert!(refused(
            "id = \"org\"\ndefault_modes = [\"a-mode\"]\nmode_gates = { \"b-mode\" = \"org.b\" }\n"
        )
        .contains("default_modes"));
        // Another plugin's option, or the bare namespace.
        for option in ["lsp.enabled", "org.", "orgx.enabled"] {
            assert!(refused(&format!(
                "id = \"org\"\ndefault_modes = [\"a-mode\"]\nmode_gates = {{ \"a-mode\" = \"{option}\" }}\n"
            ))
            .contains("own"));
        }
        // The plugin's own switch is not a second one.
        assert!(refused(
            "id = \"org\"\ndefault_modes = [\"a-mode\"]\nmode_gates = { \"a-mode\" = \"org.enabled\" }\n"
        )
        .contains("already gates"));
    }

    /// D2: `exported_commands` is read, trimmed, deduplicated, and empty when
    /// absent.
    #[test]
    fn exported_commands_parse() {
        let m = PluginManifest::from_toml_str(
            "id = \"org\"\nexported_commands = [\" org-capture \", \"org-capture\", \"\", \"org-agenda\"]\n",
        )
        .unwrap();
        assert_eq!(m.exported_commands, vec!["org-agenda", "org-capture"]);
        let none = PluginManifest::from_toml_str("id = \"x\"\n").unwrap();
        assert!(none.exported_commands.is_empty());
    }

    /// `requires` is read, trimmed, sorted and deduplicated, and empty when
    /// absent.
    #[test]
    fn requires_parse() {
        let m = PluginManifest::from_toml_str(
            "id = \"org-clients\"\nrequires = [\" org \", \"org\", \"lighthouse\"]\n",
        )
        .unwrap();
        assert_eq!(m.requires, vec!["lighthouse", "org"]);
        let none = PluginManifest::from_toml_str("id = \"x\"\n").unwrap();
        assert!(none.requires.is_empty());
    }

    /// A requirement that can never be met is refused at parse, by name: an
    /// empty entry, a path, and the plugin itself (the smallest cycle).
    #[test]
    fn requires_refuses_what_can_never_be_met() {
        for (entry, why) in [
            ("", "not a plugin id"),
            ("../org", "not a plugin id"),
            ("org-clients", "a plugin cannot require itself"),
        ] {
            let err = PluginManifest::from_toml_str(&format!(
                "id = \"org-clients\"\nrequires = [\"{entry}\"]\n"
            ))
            .unwrap_err();
            assert!(
                matches!(&err, ManifestError::Requires { why: w, .. } if *w == why),
                "`{entry}` should be refused as {why:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn parses_plural_default_modes_and_merges_them_with_the_singular() {
        let m = PluginManifest::from_toml_str(
            "id = \"org\"\ndefault_modes = [\"org-todo-mode\", \"org-global-mode\"]\n",
        )
        .unwrap();
        assert_eq!(
            m.default_modes,
            vec!["org-todo-mode".to_string(), "org-global-mode".to_string()]
        );

        // Both keys: the singular stays first (it names the primary mode).
        let m = PluginManifest::from_toml_str(
            "id = \"org\"\ndefault_mode = \"org-todo-mode\"\n\
             default_modes = [\"org-global-mode\"]\n",
        )
        .unwrap();
        assert_eq!(
            m.default_modes,
            vec!["org-todo-mode".to_string(), "org-global-mode".to_string()]
        );

        // Saying the same mode both ways must not request its enablement
        // twice, and blanks in the list are dropped like the singular's.
        let m = PluginManifest::from_toml_str(
            "id = \"org\"\ndefault_mode = \"a\"\ndefault_modes = [\"a\", \" \", \"b\"]\n",
        )
        .unwrap();
        assert_eq!(m.default_modes, vec!["a".to_string(), "b".to_string()]);
    }

    /// PM.4: the SHIPPED `auto-pair` manifest declares its `default_mode` (+ the
    /// `tree-sitter` capability), so it enables out of the box via the gate. Reads
    /// the real manifest from the repo — a regression guard on the shipped
    /// source. PMF.11: it lives in `manifest!` in the plugin's `lib.rs`; read
    /// from the source rather than a built component, so the guard does not
    /// depend on a `wasm32-wasip2` build having run.
    #[test]
    fn shipped_auto_pair_manifest_declares_the_gate() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/auto-pair/src/lib.rs"
        );
        let source = std::fs::read_to_string(path).expect("the auto-pair source exists");
        let text = source
            .split_once("lattice_plugin_sdk::manifest!(")
            .and_then(|(_, rest)| rest.split_once("r#\""))
            .and_then(|(_, rest)| rest.split_once("\"#"))
            .map(|(toml, _)| toml)
            .expect("auto-pair embeds its manifest with `manifest!`");
        let m = PluginManifest::from_toml_str(text).expect("it parses");
        assert_eq!(m.id, "auto-pair");
        assert_eq!(
            m.default_modes,
            vec!["auto-pair-mode".to_string()],
            "the shipped manifest enables auto-pair-mode by default"
        );
        assert!(
            m.editor_capabilities
                .contains(lattice_mode::CapabilitySet::TREE_SITTER),
            "the shipped manifest declares the tree-sitter capability (manual style)"
        );
    }

    #[test]
    fn parses_each_capability_form() {
        assert_eq!(
            "fs:read:/home/alice/project".parse::<Capability>().unwrap(),
            Capability::FsRead(PathBuf::from("/home/alice/project"))
        );
        assert_eq!(
            "fs:write:/tmp/out".parse::<Capability>().unwrap(),
            Capability::FsWrite(PathBuf::from("/tmp/out"))
        );
        assert_eq!(
            "net:http:crates.io".parse::<Capability>().unwrap(),
            Capability::NetHttp("crates.io".to_string())
        );
        assert_eq!(
            "proc:spawn".parse::<Capability>().unwrap(),
            Capability::ProcSpawn
        );
    }

    #[test]
    fn capability_prefix_may_contain_colons() {
        // A `host:port` net entry and a path with a `:` both survive whole.
        assert_eq!(
            "net:http:localhost:8080".parse::<Capability>().unwrap(),
            Capability::NetHttp("localhost:8080".to_string())
        );
        assert_eq!(
            "fs:read:/weird:path".parse::<Capability>().unwrap(),
            Capability::FsRead(PathBuf::from("/weird:path"))
        );
    }

    #[test]
    fn display_round_trips_parse() {
        for s in [
            "fs:read:/a/b",
            "fs:write:/c",
            "net:http:example.com",
            "proc:spawn",
        ] {
            let cap: Capability = s.parse().unwrap();
            assert_eq!(cap.to_string(), s);
        }
    }

    #[test]
    fn a_safe_id_is_a_single_normal_component() {
        for ok in [
            "git-gutter",
            "fuzzy_finder",
            "a.b.c",
            "plugin123",
            "with space",
        ] {
            assert!(is_safe_plugin_id(ok), "`{ok}` should be accepted");
        }
    }

    #[test]
    fn a_path_escaping_id_is_rejected() {
        // SECURITY: each of these, joined into the writable data-mount path, would
        // escape the sandbox — they MUST be rejected (the CRITICAL isolation fix).
        for bad in [
            "",
            "   ",
            "/etc/cron.d",      // absolute → base discarded
            "../../../.ssh",    // traversal
            "..",               // parent
            ".",                // current
            "a/b",              // separator (nested)
            "sub/../../escape", // mixed
            "/",                // root
        ] {
            assert!(!is_safe_plugin_id(bad), "`{bad}` must be rejected");
        }
    }

    #[test]
    fn from_toml_rejects_a_path_escaping_id() {
        // The untrusted on-disk parse path refuses a crafted id with a typed error.
        for bad in ["/etc/cron.d", "../../victim", ".."] {
            let toml = format!("id = \"{bad}\"\n");
            assert!(
                matches!(
                    PluginManifest::from_toml_str(&toml),
                    Err(ManifestError::InvalidId(_))
                ),
                "`{bad}` must parse to InvalidId, not load"
            );
        }
        // A normal id still parses.
        assert!(PluginManifest::from_toml_str("id = \"git-gutter\"\n").is_ok());
    }

    #[test]
    fn plugin_seam_as_str_round_trips_from_str_for_every_variant() {
        // Every variant's wire word parses back to itself — pins the `as_str` /
        // `from_str` symmetry the trace-record + manifest paths both rely on.
        for seam in [
            PluginSeam::PickerSource,
            PluginSeam::CompletionSource,
            PluginSeam::Grammar,
            PluginSeam::Events,
            PluginSeam::Modes,
            PluginSeam::Config,
            PluginSeam::Decorations,
            PluginSeam::Media,
            PluginSeam::Keymap,
            PluginSeam::Logging,
            // The list had drifted behind the enum — it named eleven of the
            // eighteen while claiming every variant, so seven seams' wire
            // words were unpinned. Completed while adding `transient-source`
            // rather than adding a twelfth to a list that lies.
            PluginSeam::Context,
            PluginSeam::Theme,
            PluginSeam::Signs,
            PluginSeam::PluginManager,
            PluginSeam::ErrorParser,
            PluginSeam::Help,
            PluginSeam::Dashboard,
            PluginSeam::ScannedExcerptSource,
            PluginSeam::Language,
            PluginSeam::TransientSource,
            // `multibuffer-view-source` had fallen off again; restored with
            // `llm-tools`.
            PluginSeam::MultibufferViewSource,
            PluginSeam::LlmTools,
        ] {
            assert_eq!(PluginSeam::from_str(seam.as_str()), Ok(seam));
        }
        assert_eq!(PluginSeam::from_str("logging"), Ok(PluginSeam::Logging));
        assert!(PluginSeam::from_str("nonsense").is_err());
    }

    #[test]
    fn malformed_capabilities_are_rejected() {
        for s in [
            "",
            "fs",
            "fs:read",      // no prefix
            "fs:read:",     // empty prefix
            "fs:exec:/a",   // unknown verb
            "net:http:",    // empty host
            "proc:kill",    // unknown proc verb
            "proc:spawn:x", // trailing junk
            "garbage",
        ] {
            assert!(
                s.parse::<Capability>().is_err(),
                "expected `{s}` to be rejected"
            );
        }
    }

    #[test]
    fn manifest_toml_round_trips() {
        let text = r#"
            id = "fuzzy-finder"
            capabilities = ["fs:read:/home/alice/project", "net:http:crates.io"]
            editor_capabilities = ["tree-sitter", "lsp"]
        "#;
        let m = PluginManifest::from_toml_str(text).unwrap();
        assert_eq!(m.id, "fuzzy-finder");
        assert_eq!(
            m.requested,
            vec![
                Capability::FsRead(PathBuf::from("/home/alice/project")),
                Capability::NetHttp("crates.io".to_string()),
            ]
        );
        assert_eq!(
            m.editor_capabilities,
            CapabilitySet::TREE_SITTER | CapabilitySet::LSP
        );
    }

    #[test]
    fn manifest_defaults_to_no_capabilities() {
        let m = PluginManifest::from_toml_str(r#"id = "bare""#).unwrap();
        assert!(m.requested.is_empty());
        assert_eq!(m.editor_capabilities, CapabilitySet::empty());
    }

    #[test]
    fn manifest_rejects_empty_id() {
        assert!(matches!(
            PluginManifest::from_toml_str(r#"id = "  ""#),
            Err(ManifestError::EmptyId)
        ));
    }

    #[test]
    fn manifest_rejects_bad_capability() {
        let text = r#"
            id = "x"
            capabilities = ["fs:teleport:/a"]
        "#;
        assert!(matches!(
            PluginManifest::from_toml_str(text),
            Err(ManifestError::Capability(_))
        ));
    }

    #[test]
    fn manifest_rejects_bad_editor_capability() {
        let text = r#"
            id = "x"
            editor_capabilities = ["telepathy"]
        "#;
        assert!(matches!(
            PluginManifest::from_toml_str(text),
            Err(ManifestError::EditorCapability(_))
        ));
    }

    /// OM.0 — the dependency the whole sort exists for. A mode's keymap
    /// binding resolves its command name at registration, so `grammar` must
    /// drain before `modes`.
    #[test]
    fn grammar_drains_before_modes() {
        assert!(PluginSeam::Grammar.drain_rank() < PluginSeam::Modes.drain_rank());
    }

    /// IM.6a: the `media` seam parses from a manifest and round-trips its
    /// wire name. Pinned because the name is what a plugin author types into
    /// `plugin.toml`, and a typo there is otherwise a silent "my seam never
    /// ran".
    #[test]
    fn the_media_seam_parses_and_round_trips() {
        let m = PluginManifest::from_toml_str("id = \"org\"\nprovides = [\"media\"]\n")
            .expect("parses");
        assert_eq!(m.provides, vec![PluginSeam::Media]);
        assert_eq!(PluginSeam::Media.as_str(), "media");
        // It is a CONSUMER-rank seam like `decorations`: it produces content
        // from state other seams declared, so it drains after them.
        assert_eq!(
            PluginSeam::Media.drain_rank(),
            PluginSeam::Decorations.drain_rank()
        );
    }

    /// Declarations others reference come first; name-resolving seams come
    /// after the seam that registers the names.
    #[test]
    fn drain_ranks_order_declarations_before_consumers() {
        for declaring in [PluginSeam::Config, PluginSeam::Theme, PluginSeam::Language] {
            assert!(
                declaring.drain_rank() < PluginSeam::Grammar.drain_rank(),
                "{declaring} declares things later seams read"
            );
        }
        // OA.14d: `theme` READS options (org's per-keyword elements come from
        // `org.todo-keywords`), so it cannot tie with the seam that declares
        // them — a tie makes the guest's `provides` order decide, which is
        // where this bug lived.
        assert!(PluginSeam::Config.drain_rank() < PluginSeam::Theme.drain_rank());
        // ...and `language` reads them too (TK.4's generated highlight rules).
        assert!(PluginSeam::Config.drain_rank() < PluginSeam::Language.drain_rank());
        // `keymap` binds command names too, so it cannot precede `grammar`.
        assert!(PluginSeam::Grammar.drain_rank() < PluginSeam::Keymap.drain_rank());
    }

    /// Sorting must be total and stable — every seam has a rank, and equal
    /// ranks keep the author's ordering. Guards against a new `PluginSeam`
    /// variant being added without a thought about where it drains.
    #[test]
    fn sorting_is_stable_and_order_independent() {
        let ranked = |mut v: Vec<PluginSeam>| {
            v.sort_by_key(|s| s.drain_rank());
            v
        };
        let a = ranked(vec![
            PluginSeam::Modes,
            PluginSeam::Config,
            PluginSeam::Grammar,
        ]);
        let b = ranked(vec![
            PluginSeam::Grammar,
            PluginSeam::Modes,
            PluginSeam::Config,
        ]);
        assert_eq!(a, b, "two permutations sort to the same drain order");
        assert_eq!(
            a,
            vec![PluginSeam::Config, PluginSeam::Grammar, PluginSeam::Modes]
        );

        // Equal ranks preserve input order (stability), so an author's
        // intent survives wherever it cannot break anything.
        let same_rank = ranked(vec![PluginSeam::Help, PluginSeam::Events]);
        assert_eq!(same_rank, vec![PluginSeam::Help, PluginSeam::Events]);
    }
}

#[cfg(test)]
mod tilde_grant_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// A `~` in an `fs:` grant expands at the parse.
    ///
    /// It does not merely *narrow* the grant when left alone — it VOIDS it. The
    /// authorizer compares a canonicalized target against the prefix, and
    /// `~/org` canonicalizes to nothing, so every write is refused with "outside
    /// the plugin's granted paths". That message is true and useless: it reads
    /// exactly like a capability the user never wrote, when in fact they wrote
    /// it and it could not be understood.
    #[test]
    fn a_tilde_in_an_fs_grant_expands_to_the_home_directory() {
        let Some(home) = dirs::home_dir() else {
            eprintln!("SKIP: no home directory on this machine");
            return;
        };
        assert_eq!(
            "fs:write:~/org".parse::<Capability>().unwrap(),
            Capability::FsWrite(home.join("org"))
        );
        assert_eq!(
            "fs:read:~/notes".parse::<Capability>().unwrap(),
            Capability::FsRead(home.join("notes"))
        );
    }

    /// `{config}/<dir>` names one directory in the user's lattice directory,
    /// and only one: the directory itself, a `..` or an absolute part is not
    /// a grant. It prints as it was written.
    #[test]
    fn a_config_grant_names_one_directory_under_it() {
        for (text, cap) in [
            (
                "fs:read:{config}/layouts",
                Capability::FsReadConfig(PathBuf::from("layouts")),
            ),
            (
                "fs:write:{config}/layouts/",
                Capability::FsWriteConfig(PathBuf::from("layouts")),
            ),
        ] {
            assert_eq!(text.parse::<Capability>().unwrap(), cap, "{text}");
        }
        assert_eq!(
            Capability::FsReadConfig(PathBuf::from("layouts")).to_string(),
            "fs:read:{config}/layouts"
        );
        for text in [
            "fs:read:{config}",
            "fs:read:{config}/",
            "fs:read:{config}/../.ssh",
            "fs:write:{config}//etc",
            "fs:read:{config}x/layouts",
            "fs:write:{config}/...",
            "fs:write:{config}/layouts. ",
            "fs:write:{config}/plugins",
            "fs:write:{config}/Cache/plugin-modules",
            "fs:write:{config}/init",
            "fs:write:{config}/lattice.toml",
        ] {
            assert!(text.parse::<Capability>().is_err(), "{text}");
        }
    }

    /// An absolute grant is untouched — the common case must not move.
    #[test]
    fn an_absolute_grant_is_unchanged() {
        assert_eq!(
            "fs:write:/srv/org".parse::<Capability>().unwrap(),
            Capability::FsWrite(PathBuf::from("/srv/org"))
        );
    }

    /// `~user` stays verbatim rather than being expanded against OUR home,
    /// which would silently grant a path the manifest did not ask for.
    #[test]
    fn another_users_home_is_not_expanded_into_our_own() {
        assert_eq!(
            "fs:read:~alice/org".parse::<Capability>().unwrap(),
            Capability::FsRead(PathBuf::from("~alice/org"))
        );
    }

    #[test]
    fn a_project_grant_parses_and_round_trips() {
        let layouts = PathBuf::from(".lattice/layouts");
        for (text, expected) in [
            (
                "fs:read:{project}/.lattice/layouts",
                Capability::FsReadProject(layouts.clone()),
            ),
            (
                "fs:write:{project}/.lattice/layouts/",
                Capability::FsWriteProject(layouts.clone()),
            ),
        ] {
            let cap: Capability = text.parse().unwrap();
            assert_eq!(cap, expected, "{text}");
            assert_eq!(cap.to_string().parse::<Capability>().unwrap(), cap);
        }
    }

    #[test]
    fn a_project_grant_must_name_a_directory_inside_the_project() {
        for text in [
            "fs:read:{project}",
            "fs:read:{project}/",
            "fs:read:{project}/../secrets",
            "fs:read:{project}/.lattice/../../x",
            "fs:read:{project}//etc",
            "fs:read:{project}/./layouts",
            "fs:write:{project}x/layouts",
        ] {
            assert!(
                text.parse::<Capability>().is_err(),
                "{text} must be refused"
            );
        }
    }
}
