---
summary: "The WASM plugin host: loading + managing plugins, the capability + fuel + crash-isolation security model, the :plugins manager view, boundary-trace observability, and the plugin API introspection commands."
related: [plugin, wasm, extension, capability, modes, trace, observability]
---

# Plugins

Extensibility is one of lattice's four paramount goals (CLAUDE.md #2). The
extension substrate is a **WebAssembly Component Model** host: plugins ship as
`.wasm` components, run sandboxed with explicit capabilities and a fuel budget,
and are crash-isolated so a misbehaving plugin can never stall or take down the
editor. There is one substrate — no Lua, no vimscript, no elisp. Any language
with Component Model toolchain support (Rust today; Zig, Go, AssemblyScript,
… tomorrow) can target it.

The design principle is **"the boundary is a seam we already built, not a wall
we bolt on"**: every plugin interface mirrors a native Rust trait the editor
already uses internally. A plugin that contributes a picker source, a completion
source, a motion, or an event hook plugs into the *same* seam the built-in
feature uses — it is not a second-class bolt-on.

> **Status:** the plugin **host runtime** (Phase 7) and the **editor-side
> loader + manager** (Phase 8) both ship today: on-disk discovery, the
> `:plugin-load` / `:plugin-unload` / `:plugin-reload` commands, the `:plugins`
> manager view, the `init.rs` config path, and the full boundary-trace
> observability stack (`:plugin-trace`, `plugin.trace-level`, guest logging).
> **Six *core plugins* ship today** — `auto-pair`, `treesitter-context`,
> `project`, `comment`, `lighthouse` and `refactor`:
> prebuilt, discovered at boot, on by default, and each carrying its own
> `:help` page inside its component (see
> [`core-plugins`](help:core-plugins)). The frontier is more core plugins
> (`git-gutter`, rainbow-delimiters).

---

## Quick reference

| Command / keystroke | Meaning |
|---|---|
| `:plugin-load <path>` | Load a `.wasm` component from `<path>` (under its manifest's capability grant). |
| `:plugin-unload <name>` | Unload a plugin by name (or numeric id): abort its tasks, reverse every registry contribution. |
| `:plugin-reload <name>` | Unload then re-load from disk — a fresh instance with an untripped quarantine. |
| `:plugin-update <name>` | Bring it up to date — a newer release, or the newest source rebuilt — and reload. Pinned plugins decline and say so. |
| `:plugin-rebuild-all` | Rebuild every loaded plugin from the source it already has, then reload each. |
| `:plugin-reload-all` | Reload every loaded plugin from the artifact on disk — no build, no network. |
| `:plugin-update-all` | Update every loaded plugin. Pinned ones are skipped, not failed. |
| `:plugin-clean` | List staged plugin directories nothing loads any more; `:plugin-clean!` removes them. |
| `:plugins` | Open the **manager view** — a buffer listing every loaded plugin with health, tier, source, build state and capabilities, plus the full error for anything that failed to build or load. |
| `:plugin-trace` | Open `*plugin-trace*` — the live boundary-trace firehose across all plugins. |
| `:reload-config` | Re-read `lattice.toml` (and the project's `.lattice/config.toml`), install what its `[plugins]` table now declares, then rebuild your `init.rs` and reload it. A build that fails keeps the previous `init.rs` running and shows the compiler error in `:plugins`. |
| `:set plugin.trace-level=debug` | Raise the global trace verbosity (see [observability](#observability-what-a-plugin-is-doing)). |
| `:list-plugin-apis` / `:describe-plugin-api [<seam>]` | Browse the plugin **API catalog** (the WIT seams). |
| `:list-plugins` / `:describe-plugin <name>` | List / describe the currently-loaded plugins. |

In the `:plugins` view, lowercase acts on the row under the cursor and
uppercase on every row: `r`/`R` reload · `b`/`B` rebuild · `u`/`U` update ·
`x` unload, `X` clean · `K` / `<CR>` describe · `gr` refresh · `t` open that
plugin's trace · `T` cycle its trace verbosity.

---

## Core plugins vs. user plugins

Lattice has **two plugin roots**:

- **Core plugins** ship *with* lattice — prebuilt components in a runtime root
  beside the binary, discovered at boot at the bundled tier, and enabled by
  default via a `<id>.enabled` gate. `auto-pair` is the first. You configure or
  disable them, you don't install them. See **[`core-plugins`](help:core-plugins)**.
- **User plugins** live in `~/.config/lattice/plugins/` — you install them:
  declare a released build in `lattice.toml`
  ([below](#installing-plugins-from-lattice-toml)), declare a release or a
  git/local source in `init.rs` ([below](#installing-plugins-from-init-rs)),
  or drop a built component in that directory yourself. These load at the user-installed
  tier under a capability grant.

Everything below applies to both; the difference is only *where they come from* and
*whether they're on by default*.

## Loading a plugin

A plugin is a `wasm32-wasip2` component carrying a manifest that declares its
id, the seams it provides, and the capabilities it requests — embedded in the
`.wasm` itself, or (for plugins built before 0.9.11) in a `plugin.toml` beside
it. A single `.wasm` file in its own directory is a complete plugin. Load one explicitly
with `:plugin-load <path>`, or drop it into the plugins directory for automatic
discovery at startup. On load the host computes the plugin's capability grant
(what it requested ∩ what its trust tier permits), creates its private data dir,
and drives the `compile → instantiate → activate` spine — off the boot thread, so
a plugin's cold-start never delays startup.

`:plugin-unload <name>` reverses everything: it aborts the plugin's running
actor tasks and undoes every registry contribution (its motions, options, modes,
keymaps, decorations) by provenance. `:plugin-reload <name>` does an unload +
fresh load from the same on-disk source — the way to pick up a rebuilt `.wasm`,
and the way to revive a plugin that crashed (a reloaded instance gets a fresh,
untripped quarantine).

> **Headless / CI boots.** Set `LATTICE_DISABLE_PLUGIN_AUTOLOAD=1` to skip the
> boot-time filesystem discovery (core plugins, `init.rs`, and the on-disk
> plugins directory). The loader and its `:plugin-load` / `:plugin-unload` /
> `:plugin-reload` commands stay available — only automatic startup discovery is
> suppressed — so a scripted or test run boots deterministically without picking
> up whatever is installed under `~/.config/lattice`.

### `init.rs` — configuration as a plugin

Your user configuration is itself a plugin: `init.rs` compiled to WASM, loaded
at boot with a trusted (bundled) capability set. Anything *programmable* —
keymaps, autocmds/hooks, custom commands — lives there as code; static option
overrides stay in TOML. `:reload-config` re-loads it, and a rebuilt `init.wasm`
is auto-detected and reloaded without a manual command.

### Installing plugins from `lattice.toml`

A plugin that publishes releases can be declared in `lattice.toml`, with no
`init.rs` and no Rust toolchain:

```toml
[plugins.org]
release = "dhruvasagar/lattice-org-plugin"   # required: owner/name
version = "v0.5.0"                           # optional; omitted = the newest built for this editor
# sha256 = "…"                               # optional; the 64-hex digest from the release's .sha256 file
# enable-mode = "…"                          # optional; a minor mode to switch on once it loads (org needs none)

[plugins]
auto-pair-extras = "someone/lattice-auto-pair-extras@v1.2.0"   # shorthand: owner/name[@tag]

[org]                                        # the plugin's own options, as before
directory = "~/notes"
```

The key is the plugin's id. Each field means what it means in
[`require_release`](#a-released-build-no-rust-toolchain-needed): the same
download, checks, pinning and `:plugin-update` behaviour, the same messages
when it is refused. Lattice installs the plugins after startup, off the
startup path, and a warm start uses what is installed without touching the
network. `:reload-config` installs a plugin you have added since.

- **Releases only.** A git, local or URL source needs a build, so it is
  declared in `init.rs`. A `git = …` / `path = …` key is refused with that
  reason.
- **Mistakes cost only that entry.** An unknown key, a malformed `sha256` or
  an unsafe id is listed under failed loads in `:plugins` with the reason and
  the file, and every other entry still installs. Fix it and
  `:reload-config`.
- **`init.rs` wins.** When both files declare the same id, the `init.rs`
  declaration is the one installed, whole, and a warning names both files.
  `:plugins` shows which file declared each plugin:
  `release owner/name@v0.2.0 (lattice.toml)`.
- **Not from a project.** A project's `.lattice/config.toml` cannot declare
  plugins: it can arrive in a cloned repository.
- **`[plugins]`, not `[plugin]`.** `[plugin.org] release = …` is warned about,
  since `plugin.*` holds plugin-host options.
- **Deleting an entry does not uninstall the plugin**, as with `init.rs`; see
  [Switching and removing](#switching-and-removing).
- **An unpinned entry is not reproducible.** Without `version` (and `sha256`),
  two machines can install different releases. Pin both to get the same bytes
  everywhere.

`:reload-config` re-reads the whole of `lattice.toml`, `[plugins]` included
([options](help:options) has how a reload applies the rest).

### Installing plugins from `init.rs`

`init.rs` names the plugins you want in its `register_plugins` function, and
lattice installs them after your config loads, off the startup path. A plugin
installs into `~/.config/lattice/plugins/<name>/` and loads from there at every
start; the network is used to install and to update, never to start.

**Your config needs the `plugin-manager` seam.** A config made by
`lattice --scaffold-init` (0.9.11 or later) has it: `register_plugins` is
there, with the release example below commented out. A config made earlier
needs three additions:

1. `wit/init.wit` — inside `world init { … }`:

   ```wit
   import plugin-manager;
   export register-plugins: func();
   ```

2. the manifest at the top of `src/lib.rs` (or your `plugin.toml`) — add
   `"plugin-manager"` to `provides`;
3. `src/lib.rs` — a `fn register_plugins() { … }` in your `impl Guest`.

A change takes effect on `:reload-config`: a plugin you added installs and
loads, one whose build or download changed reloads, and the rest are left
alone.

#### A released build — no Rust toolchain needed

A plugin that publishes releases (the org plugin does) installs ready-built:

```rust
fn register_plugins() {
    use lattice::plugin_host::plugin_manager::{self, ReleaseSpec};
    plugin_manager::require_release(&ReleaseSpec {
        name: "org".to_string(),
        repo: "dhruvasagar/lattice-org-plugin".to_string(),
        version: Some("v0.1.2".to_string()), // or None: the newest
        sha256: None,
        enable_mode: None,
    });
}
```

| Field | What it is |
|---|---|
| `name` | The plugin's id. The release must carry a plugin of that id, and it installs into `plugins/<name>/`. |
| `repo` | The GitHub repository, `owner/name`. |
| `version` | A release tag (`"v0.1.2"`), or `None` for the newest release built for your editor. |
| `sha256` | Optional. The exact bytes you expect, as a hex SHA-256 — see below. |
| `enable_mode` | A minor mode to switch on once it loads, or `None`. A plugin whose mode activates by file type (org's is a major mode) needs none. |

**Which file is downloaded.** A release carries one build per plugin API
generation, named `<name>-<version>-api<M>.<m>.wasm` (`org-0.2.0-api0.3.wasm`),
and lattice takes the one for its own API — so an editor and a plugin built
for different APIs never meet. Before it replaces anything, the download must
match the checksum the release publishes beside it (and your `sha256`, if you
gave one) and carry its own manifest naming `name`. A download or check that
fails leaves the version you had installed and loading.

**Pinned or newest:**

| `version` | First install | At startup | `:plugin-update <name>` |
|---|---|---|---|
| `None` | The newest release that is not a draft or prerelease and has a build for your editor | Keeps what is installed; no network | Looks for a newer release and installs it; offline, keeps what you have |
| `Some("v0.1.2")` | That release | Keeps what is installed; no network | Declines — *"pinned to release v0.1.2; change its `version` in init.rs"* |

`u` on the plugin's row in `:plugins` is `:plugin-update`; `U` and
`:plugin-update-all` update every plugin, skipping pinned ones. To move a
pinned plugin, change its tag and `:reload-config`.

**Pinning the bytes.** A tag names a release, but its owner could re-publish
it. To accept only the bytes you checked, set `sha256` to the digest from the
release's `.sha256` file (its first word) — together with a pinned
`version`, since every new release has a new digest:

```rust
version: Some("v0.1.2".to_string()),
sha256: Some("3f0c…".to_string()), // from org-0.2.0-api0.3.wasm.sha256
```

**When it is refused**, the plugin appears under failed loads in `:plugins`,
with the reason:

| Message | What to do |
|---|---|
| *no release of `owner/name` has a build for plugin API 0.3 (newest: v0.3.0)* | The plugin has not released a build for your editor. Update lattice, or wait for a release. |
| *org v0.2.0 has no build for plugin API 0.3 (it ships: api0.2)* | That tag was built for another editor; pick a tag that ships yours, or `None`. |
| *org needs lattice ≥ 0.9.11; this is 0.9.9* | The plugin needs a newer lattice. |
| *the release publishes …, not the pinned …* | The tag was re-published with different bytes than your `sha256`. Check before you change the pin. |
| *cannot list the releases of `owner/name`* | GitHub could not be reached, or its API rate limit (60 requests an hour without signing in) is spent. `None` asks the API to find the newest release, when it installs or updates; a pinned `version` downloads directly. |

#### Building from source

`require` with a `PluginSource` builds the plugin with your Rust toolchain
(and the `wasm32-wasip2` target):

```rust
use lattice::plugin_host::plugin_manager::{self, GitSource, PluginSource, PluginSpec};
plugin_manager::require(&PluginSpec {
    name: "org".to_string(),
    source: PluginSource::Git(GitSource {
        url: "https://github.com/dhruvasagar/lattice-org-plugin".to_string(),
        rev: Some("v0.1.2".to_string()), // a tag or commit; None: the default branch
    }),
    enable_mode: None,
    pinned: false,
});
```

`PluginSource::Local(path)` builds a checkout on your disk in place, so an edit and `:reload-config` picks it up — the way to work on a
plugin. `PluginSource::Prebuilt(url)` downloads a `.wasm` from any HTTPS URL,
without the checks a release gets. `pinned: true` keeps the build you have
even when its source changes, building only if there is none. Lattice rebuilds a source plugin when its
source changes; `:plugin-update` moves an unpinned git source to its newest
commit, and `:plugin-rebuild-all` (or `b` on a plugin in `:plugins`) rebuilds what you have.

#### Switching and removing

To switch an installed plugin between a release and a source build, replace
its call with the other one, keeping the same `name`, and `:reload-config`:
the new build replaces the old and the plugin reloads.

Deleting a plugin's call does **not** uninstall it — it is still in your
plugins directory, which lattice loads at every start. To remove it, delete
the call, then `:plugin-unload <name>` and `:plugin-clean!` (`:plugin-clean`
first lists what it would delete).

`:plugins` shows where each plugin came from: `release owner/name@v0.1.2`,
`git@abc1234`, `local`.

### A plugin that needs another

Some plugins build on another one:
[org-clients](https://github.com/dhruvasagar/lattice-org-clients-plugin) adds
clients to org, and declares `requires = ["org"]` in its manifest. Install
both, in any order. Until org is loaded, org-clients waits: `:plugins` lists
it under the failed loads as *waiting for `org`, which is not loaded*, and it
loads the moment org does. If org fails to load, org-clients stays out with
it. Unloading or reloading org takes org-clients down first and brings it
back afterwards.

---

## The `:plugins` manager view

`:plugins` opens a read-only buffer listing every loaded plugin — its name,
health (`ok`, or `quarantined` after a crash), trust tier, and the capabilities
granted (with any denied ones noted). It updates live: a plugin that crashes
while the view is open flips to `quarantined` immediately.

It is a real buffer (everything-is-a-buffer), so ordinary motions work, and it
carries in-view chords on the row under the cursor:

**Lowercase acts on the row under the cursor; uppercase acts on every row.**

| Key | Action |
|---|---|
| `r` / `R` | Reload the plugin under the cursor / every loaded plugin |
| `b` / `B` | Rebuild it from source / rebuild every one |
| `u` / `U` | Update it / update every one |
| `x` / `X` | Unload it / remove staged directories nothing loads any more |
| `K` / `<CR>` | Open its documentation (`:describe-plugin`) |
| `gr` | Refresh the list (pick up out-of-band loads) |
| `t` | Open that plugin's boundary trace (`*plugin-trace:<name>*`) |
| `T` | Cycle that plugin's trace verbosity (off → error → … → trace) |

**Reload, rebuild, update are three different amounts of work.** Reload
re-instantiates the `.wasm` already on disk. Rebuild compiles that artifact
from the source you already have — what you want after editing a local plugin.
Update fetches a newer source first, then rebuilds. Each does strictly more
than the one before it, so reach for the cheapest one that does what you need.

A bulk run works through the list one plugin at a time and says where it is on
the title line (`# Plugins (7 loaded) — updating 3/7 (org)…`), with the row it
is working on reading `building…`. One plugin failing never stops the rest; the
counts land in `*messages*` when it finishes, with a line per failure naming
the plugin.

`X` is the only key here that deletes anything, so it asks first and names
exactly what would go. It is deliberately cautious about what it offers: a
plugin that FAILED to load is never listed (it is still one you asked for, and
cleaning it would turn "my plugin is broken" into "my plugin is gone"), your
`init` config is never listed, and neither is any directory without a `.source`
marker — provenance is what makes the removal recoverable.

---

## Observability: what a plugin is doing

Because every plugin interaction is host-mediated, the host can show you **every
call in and out of a plugin** — its name, timing, fuel cost, result or trap,
capability denials — *independent of the plugin's source language*. This
"boundary trace" is lattice's plugin debugger: it is a property of the
message-passing architecture, not a language-specific add-on.

**The trace buffers.** `:plugin-trace` opens `*plugin-trace*`, the interleaved
firehose across all plugins. Pressing `t` on a `:plugins` row opens
`*plugin-trace:<name>*`, filtered to that one plugin. Both are read-only buffers
that seed from the in-memory ring and live-tail new records. A line reads:

```
debug [plugin:3] grammar »apply-motion → ok 34µs
error [plugin:3] grammar »apply-motion → trap(fuel)
info  [plugin:3] logging index: reindexed 40 files
```

**Verbosity.** Tracing is **off the keystroke hot path** and **off by default** —
at the default `info` level you see only lifecycle/crash signal, not per-call
noise. Raise it globally with `:set plugin.trace-level=debug` (or `trace`), or
per-plugin with `T` in the `:plugins` view. The change is live on the next
keystroke, and raising one plugin's verbosity never costs another anything.

**Guest logging.** A plugin can also emit its *own* narrative through a
`wasi:logging`-shaped host import (`log(level, context, message)`) — "parsing
X", "reindexed 40 files". Those lines are captured into the same trace buffer,
tagged by plugin and level, interleaved with the boundary trace, so a plugin
author sees both the host's observed behavior and the guest's stated intent in
one place. Guest logs obey the same per-plugin verbosity gate.

---

## The extension seams

Each seam is a typed interface a plugin implements or calls. They mirror the
native traits the editor already exercises, so the plugin path and the built-in
path are the same code shape.

| Seam | A plugin can… |
|---|---|
| **picker-source** | Contribute a fuzzy-picker source (like the file picker) — produce candidates, handle accept, route to an editor action. |
| **completion-source** | Contribute an Insert-mode completion source that generates candidates off-keystroke (the same async pattern LSP completion uses). |
| **grammar** | Register new vim motions, operators, text objects, actions, and ex-commands — extending the modal grammar itself. This is the one seam that runs *synchronously* on a keystroke (so an operator can compose with a plugin motion), under a strict sub-frame budget. A plugin's ex-commands become first-class the moment it loads: they appear in `:`-line `<Tab>` completion, `:describe-command`, `:apropos`, and `:list-commands` (and disappear when it unloads). |
| **events / hooks** | Subscribe to typed editor events (the unified autocmd/hook bus) and react off the hot path. |
| **decorations** | Produce gutter/line decorations as an off-render producer (the `git-gutter`-style seam). |
| **config** | Register typed options into the same registry `:set` reads, auto-namespaced by the plugin's id. |
| **theme** | Declare theme elements with default styles. A plugin's element lands in the same registry built-in ones do, so your colourscheme restyles it and `:customize` edits it. |
| **context** | Produce the sticky scope headers pinned above the text (what `treesitter-context` uses). |
| **error-parser** | Teach lattice to recognise diagnostics from a build tool it has never heard of — fed one line of compilation output at a time. |
| **plugin-manager** | Declare the plugins you want (`require`), which the editor then fetches, builds and loads. This is the `init.rs` seam; declaring software to install is a larger authority than setting an option, which is why it is its own entry in a manifest's `provides`. |
| **modes** | Declare a major/minor mode (kind, keymap, capabilities) that registers into the mode registry. The editor auto-generates a `:<mode-name>` toggle command for it (exactly like a built-in mode), and it shows in `:list-modes` / `:describe-mode`. |
| **keymap** | Bind user keys above the built-in grammar (the `init.rs` keybinding path). |
| **host-services** | Call back into the editor for capability-gated services (e.g. filesystem enumeration). |
| **project** | Ask which project a buffer or path belongs to, and where its root is. |
| **tree-sitter** | Query the parse tree of a buffer through a borrowed snapshot. |
| **help** | Ship its own `:help` pages. The markdown is compiled into the plugin's own `.wasm` (see below); the topic then opens, `<Tab>`-completes and cross-links exactly like a built-in doc. |
| **dashboard** | Add — or replace — a section on the `:dashboard` launch page, rendered from the live pane width, icon palette and editor version. |
| **language** | Ship a whole **language**: a tree-sitter grammar compiled to WebAssembly plus its highlight, fold, indent, injection and text-object queries. The language is then selected by file extension, highlighted, folded and reparsed exactly like a built-in one (see below). |
| **logging** | Emit the plugin's own log narrative into the boundary trace (Layer 2). |

Run `:describe-plugin-api <seam>` for the exact function signatures of any of
these; `:list-plugin-apis` lists them all, and `:export-plugin-api` dumps the
whole catalog as Markdown or JSON (useful for scaffolding).

That catalog is parsed from the WIT package at build time, so it can never
disagree with the actual API — if this table and `:list-plugin-apis` ever
differ, believe the command.

### A plugin can ship a whole language

Which languages the editor knows is **not** fixed when it is built. A plugin
that provides the `language` seam hands over a grammar and its queries once,
at load, and from then on the language behaves like any built-in one — `.org`
files select it, headings highlight, sections fold, incremental reparse works,
and unloading the plugin takes the language with it.

```rust
register_language(&LanguageSpec {
    name: "org".into(),
    extensions: vec!["org".into(), "org_archive".into()],
    grammar: GRAMMAR.to_vec(),                 // wasm, baked in
    highlights: Some(include_str!("../queries/highlights.scm").into()),
    folds: Some(include_str!("../queries/folds.scm").into()),
    ..Default::default()
});
```

**The non-obvious half is the grammar.** It has to be a tree-sitter grammar
compiled to WebAssembly, and it is *your* build artefact, not the editor's:

```sh
tree-sitter build --wasm            # the upstream tool (needs emscripten or docker)
scripts/build-wasm-grammar.sh org path/to/grammar/src   # lattice's, needs only clang + rustup
```

Then `include_bytes!` the result, exactly as `help` bakes in its markdown. The
grammar travels with the plugin and disappears with it.

Three rules worth knowing before you hit them:

- **Queries compile when the plugin loads, not on first use.** A typo in
  `folds.scm` fails the language at load with the offending file named —
  rather than quietly meaning "folding does nothing in org files", which is
  indistinguishable from the feature not existing.
- **A failed language costs only itself.** A bad grammar or query leaves the
  rest of your plugin — and your other languages — registered and working.
- **You cannot replace a built-in language.** Registering the name `rust` is
  refused. Claiming a built-in *extension* is allowed but never wins: the
  built-in table is consulted first.

If your grammar's entry point does not match the language name — lattice's own
`sql` rides the `tree-sitter-sequel` grammar, which exports
`tree_sitter_sequel` — set `grammar-name` to the grammar's name and leave
`name` as what users type.

[`lattice-org-plugin`](https://github.com/dhruvasagar/lattice-org-plugin) is a complete worked example — a
**separate repository**, which is the point: it contributes a language, four
modes, a whole editing grammar, the agenda and org-roam without a single line
in lattice's own tree.

### A plugin's docs live inside the plugin

The `help` seam has one non-obvious rule: **there is no docs directory.** A
plugin's markdown is compiled into its own component with `include_str!` and
handed to the editor once, at load.

```rust
fn register_help_topics() {
    // `:help fugitive` — an empty name means the bare plugin id, so a
    // one-page plugin does not answer to `fugitive.fugitive`.
    let _ = register_topic("", "Git from inside lattice.",
                           include_str!("../doc/index.md"), &[]);
    // `:help fugitive.status`
    let _ = register_topic("status", "The status buffer.",
                           include_str!("../doc/status.md"), &[]);
}
```

Two consequences worth knowing before you write the first page:

- **Topic names are namespaced for you.** The editor prefixes every name with
  your plugin's id, using the id it read from your manifest rather than
  anything you pass. You cannot shadow a built-in page or collide with another
  plugin, and you do not have to think about it.
- **Docs have the plugin's lifetime.** Uninstalling removes the pages; a
  plugin that failed to load leaves none behind. This is the reason the docs
  travel *in* the artefact instead of being copied into a shared directory at
  install time.

The `related-commands` argument takes substring patterns matched against
command names — `:describe-command` uses them to emit a *See also* link back to
your page, the same way a built-in doc's frontmatter does.

### Dashboard sections are rendered, not stored

The `dashboard` seam works the other way round from `help`, and the difference
matters when you write one. You declare your section ids once at load, and the
editor calls you back **every time the page composes** — passing the current
pane width, whether Nerd Font glyphs are available, and the editor version. So
a section can show something live (recent projects, repository state) rather
than a frozen block of text.

Because it runs while the page is being built, a section should return
promptly; the editor budgets the call and a section that overruns or crashes
simply renders nothing while the rest of the page composes normally.

Section ids are **not** namespaced, deliberately: registering `getting-started`
replaces the built-in section of that name. That is a supported thing to do —
and unloading your plugin puts the original back.

If your section draws icons, honour the `nerd-fonts` flag and keep both
glyphs the same display width, or the page's columns will shift when the user
toggles `ui.nerd_fonts`.

---

## The security model

A plugin is untrusted by default. Three mechanisms — all load-bearing for
paramount goal #1 (the editor stays responsive no matter what a plugin does) —
keep it contained:

**Capabilities (deny by default).** A plugin declares the capabilities it wants
in its manifest; it receives only the *intersection* of what it requested and
what its trust tier permits. With no grant a plugin reaches **no filesystem at
all** — no ambient authority, no network sockets, no subprocess. Capabilities
are explicit and prefix-scoped:

| Capability | Grants |
|---|---|
| `fs:read:<path>` / `fs:write:<path>` | Read/write access under a specific path prefix only. `fs:write` also authorises a plugin to **file text into another buffer** — see below. |
| `fs:read:{<option>\|<default>}` / `fs:write:{…}` | The same, under the path one of the plugin's options is set to — see [Capabilities and your configuration](#capabilities-and-your-configuration). |
| `net:http:<host>` | HTTP to a named host (serviced through a gated host-service, not raw sockets). |
| `proc:spawn` | Spawn any subprocess — **bundled plugins only**. |
| `proc:spawn:{<option>:<field>}` / `proc:spawn:{<option>}` | Spawn **only the programs one of the plugin's options lists** — any plugin, see below. |
| editor caps (`lsp`, `tree-sitter`, `folds`, `diagnostics`, `writable`, `buffer-uri`) | Access to specific editor subsystems, for plugin-declared modes. |

### Capabilities and your configuration

A plugin's file access is often **a setting of yours, not of the plugin's**.
The org plugin needs to write where your notes are; it does not know where
that is, and no plugin should ship with a path baked in. So a grant can follow
one of the plugin's own options:

| The plugin asks for | It may write under |
|---|---|
| `fs:write:{org.directory\|~/org}` | whatever `org.directory` is set to — or `~/org` until you set it |
| `fs:write:{org.babel.tangle-directories}` | each directory in that list — nothing until you set it |

What that means for you:

- **Setting the option sets the access.** Set `org.directory` in your
  `init.rs` — `config::set_option("org.directory", "~/work/notes")` in
  `register_options`, before org has even loaded; see [configuring user
  plugins](help:init#configuring-user-plugins-that-load-after-you) — or live
  with `:set org.directory=~/work/notes`, and org may now write there, and
  only there. There is no separate grant to edit. Or in `lattice.toml`
  (`[org]` / `directory = "~/work/notes"`), which holds it the same way.
- **The plugin restarts to pick it up.** Access is fixed when a plugin starts,
  so changing the option reloads that one plugin — off the keystroke path, with
  its saved state intact. Setting it to the value it already has does nothing.
- **The plugin cannot move it.** A plugin that tries to set an option one of
  its grants follows is refused, by name; only you (through your config,
  `init.rs` or `:set`) can. Otherwise a plugin could point its own access at
  your whole disk.
- **Empty means none.** Setting the option to `""` grants nothing.
- **`:plugins` shows what was resolved.** The capability column reads
  `fs:write ~/work/notes (org.directory)` when the path is yours, and
  `fs:write ~/org (org.directory, default)` while the default is in force.
- **A refused write names the option.** *"org: write denied — ~/elsewhere/x.org
  is outside org.directory (~/work/notes) — set org.directory to change where
  org may write."*

**What a plugin may run works the same way.** `proc:spawn:{org.babel.languages:command}`
lets a plugin run exactly the `command` of each entry you put in
`org.babel.languages` — `sh` permits `sh`, not `/bin/sh` and not `bash`. It has
no default — not even one the plugin ships for the option: until you add an
entry yourself, the plugin can run nothing. Changing the
list reloads the plugin, the plugin cannot change it, and a refused run names
the option: *"spawn denied: 'python3' is not in org.babel.languages; add it
there to allow it."* Listing a program trusts it with whatever it can do —
listing `sh` lets the plugin run any shell script — so list only what you mean
the plugin to use.

A plugin's own help page names the options that carry its grants.

### Filing text into other files

**A plugin can file text into a file you have not opened**, if it holds
`fs:write` over that path. This is what an org plugin's archive, refile and
capture commands do: take a subtree from where you are and put it somewhere
else.

Two things are worth knowing about how that works, because they are what stop
it being alarming:

- **It edits a buffer, not the disk.** Lattice opens the target (reusing the
  buffer if you already have it open, so your unsaved changes are what the
  write lands on), inserts, and leaves it **modified and unsaved**. It appears
  in `:ls`, `u` undoes it, and nothing reaches your disk until you `:w`. A
  plugin writing files behind your back is a larger authority than this, and
  lattice does not grant it.
- **The path is checked against the grant, not trusted.** A plugin granted
  `~/org` cannot write outside it, including by spelling the path with `..`;
  the attempt is refused and reported. A plugin with only `fs:read` over a
  directory cannot write into it — reading a tree and changing it are separate
  permissions.

The write also never steals focus: your cursor stays where it was.

Every plugin also gets a private, always-writable data directory (mounted at
`/data`); denied capabilities are surfaced, not silently dropped. A plugin's
manifest id must be a single safe path component — it keys that writable data
dir, so a path-escaping id is rejected at load.

**Trust tiers.** *Bundled* plugins (shipped with lattice) are pre-granted.
*User-installed* plugins receive only the capabilities their tier permits;
anything the tier withholds is denied and surfaced.

**Fuel + time budget.** Every plugin call runs under both a *fuel* cap (a bound
on how much work it may do) and an *epoch* deadline (wall-clock, ~1 ms tick). A
plugin that loops forever or runs long is cut off — it cannot hang the editor.
Budgets are per-seam: the synchronous grammar seam gets a tight sub-frame
"Reflex" budget; async seams (events, decorations) get larger ones. Each call
gets a fresh allowance.

**Crash isolation / quarantine.** If a plugin traps (runs out of fuel, blows its
deadline, panics, or hits an out-of-bounds access) it is **quarantined**: a
single `PluginCrashed` event is published, and every later call to that instance
short-circuits instead of re-entering the dead instance. Only the offending
plugin is affected — the event bus, other plugins, and the editor keep running.
Revive it with `:plugin-reload` (or `r` in the `:plugins` view).

---

## Writing a plugin

**Scaffold one:** `lattice --scaffold-plugin <name>` writes a complete, buildable
plugin project into `~/.config/lattice/plugins/<name>/` — a grammar action, a
minor mode (`<name>-mode`) that binds a key to it, the `<name>.enabled` gate, and
a `wit/` copy of the editor's API. Then just start lattice: **the editor builds
it**, the same way it builds your `init.rs`, and loads it with its mode on by
default — toggle it any time with `:<name>-mode`. The name must be lowercase
kebab-case.

That applies to any plugin whose source sits in its own directory under
`~/.config/lattice/plugins/` — a cargo project. At start the
editor checks each one against the stamp from its last build and compiles the
ones whose source changed; an unchanged plugin is a plain load and no toolchain
runs. While you work on it, `b` on its row in `:plugins` rebuilds and reloads
without a restart, and `:plugin-load <dir>` builds and loads one that is not
loaded yet. A build that fails keeps the previous build running if there is one,
and either way puts the compiler's report in `:plugins`. You can still run
`cargo build` yourself — the component goes beside `Cargo.toml` as `<name>.wasm`.

Your plugin's own world lives in `wit/user-plugin.wit`. Everything else in
`wit/` is the editor's API and is rewritten before each build; a plugin
scaffolded before 0.9.4 kept its world in `wit/plugin.wit`, which collides with
one of those files — the editor moves it to `user-plugin.wit` for you the first
time it builds the plugin.

Building a plugin needs Rust and the `wasm32-wasip2` target — the same
[requirements as `init.rs`](help:init#what-you-need). `--scaffold-plugin`
checks for both when it runs, and adds the target itself if you have `rustup`.
*Using* a plugin that ships a prebuilt `.wasm` needs neither.

**The API definition keeps itself current.** That `wit/` copy is a *cache* of
lattice's canonical API, not a fork of it. The editor rewrites it from its own
embedded package immediately before every build it runs, so a plugin is always
compiled against the API of the lattice that is about to load it — you never
have to re-copy anything after an editor upgrade. `wit/` is generated output;
there is no reason to commit it.

**When a plugin silently isn't there,** check `:plugins`: anything that tried to
load and failed is listed under *Failed to load* with the reason and the
directory, and a plugin still running an older build because the latest one did
not compile is listed under *Build failed*. Both show the whole error — the
compiler's report or the trap backtrace, highlighted — and the view updates by
itself as builds finish ([`plugins-mode`](help:plugins-mode#when-something-is-wrong)). The usual cause after an editor upgrade is a component built against
an older API, and the usual fix is to let it rebuild — which happens on the next
start.

The exception, and the reason `--wit-sync` exists: if your **`init.rs` itself**
will not load, nothing it `require`s installs or rebuilds either, including
`init.rs`. Nothing can repair itself from inside that. So:

```
lattice --wit-sync      # rewrite wit/ for init and every plugin source
```

then restart, and the normal rebuild takes over. Pass a directory
(`lattice --wit-sync path/to/plugin`) to sync just one. It repairs the API
definition and stops there — it deliberately does not build, so a build failure
afterwards is legible on its own terms rather than buried inside the repair.

**Options are auto-namespaced.** A plugin registers config options with SHORT
names (`register_option("style", …)`); the host prefixes them with the plugin id,
so they land as `<id>.style` (`auto-pair.style`) and no two plugins can collide in
the global option namespace. `get`/`set-option` resolve the same way — a plugin
reads its own options by short name, and users set them by the full `auto-pair.style`.

For the toolchain (`wasm32-wasip2`, `wit-bindgen`), a seam-by-seam walkthrough,
the manifest format, fuel budgets, and the bundled plugins to start from, see the
**[plugin authoring guide](../dev/guides/plugin-authoring.md)**.

## See also

- [Options / configuration](help:options) — the typed-option system plugins register into (and where `plugin.trace-level` lives).
- [Modes](help:modes) — major/minor modes, shipping as components.
- [Completion](help:completion) and [LSP](help:lsp) — seams a completion-source plugin mirrors.
