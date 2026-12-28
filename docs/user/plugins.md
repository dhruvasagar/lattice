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

**Seven core plugins ship with the editor** — `auto-pair`, `treesitter-context`,
`project`, `comment`, `lighthouse`, `refactor` and `layout` — prebuilt, on by default,
and each with its own `:help` page ([`core-plugins`](help:core-plugins)).
Others you install yourself; the [plugin
catalogue](https://dhruvasagar.github.io/lattice/plugins/) lists both kinds.
Three buffers show you what plugins are doing:
[`:plugins`](help:plugins-mode) manages them,
[`*plugin-trace*`](help:plugin-trace-mode) shows what crosses the boundary,
and [a plugin's output buffer](help:plugin-output-mode) holds its own
long-running work.

To write one, start with the [first-plugin
guide](https://dhruvasagar.github.io/lattice/dev/plugins/first-plugin/).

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
  `release owner/name (lattice.toml)`.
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

`:plugins` shows each plugin's version and where it came from:
`release owner/name`, with `@v0.1.2` added when the install is pinned to that
release, `git@abc1234`, `local`.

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

## What plugins can do

Plugins plug into the same seams the built-in features use, so a plugin's
contribution behaves like a native one. A plugin can:

- add vim **motions, operators, text objects and ex-commands**, and bind keys
  to actions. A plugin's ex-commands show up in `:`-line `<Tab>` completion,
  `:describe-command`, `:apropos` and `:list-commands` the moment it loads, and
  go away when it unloads;
- own a **mode** (major or minor) with its keymap and options. The editor
  generates a `:<mode-name>` toggle for it, and it shows in `:list-modes` and
  `:describe-mode`;
- contribute **pickers**, **completion sources**, gutter and line
  **decorations**, sticky **context** headers and **error parsers** for build
  tools lattice has never heard of;
- react to editor **events** off the hot path, register typed **options** (in
  the same registry `:set` reads) and **theme elements** that your
  colourscheme restyles;
- ship a whole **language**: a tree-sitter grammar plus its highlight, fold,
  indent and text-object queries. Files select it by extension and it
  highlights, folds and reparses like a built-in language, and unloading the
  plugin takes it away. The org plugin is the worked example;
- ship its own **`:help` pages**, which open, `<Tab>`-complete and cross-link
  like a built-in doc and live exactly as long as the plugin is installed;
- add (or replace) a section on the **`:dashboard`** launch page.

Which of these a plugin uses is in its `:describe-plugin` page, and
`:list-plugin-apis` / `:describe-plugin-api <seam>` browse the full catalog
(`:export-plugin-api` dumps it as Markdown or JSON). The catalog is parsed from
the WIT package at build time, so it cannot disagree with the actual API.

How to build any of these is not covered here: see the
[plugin authoring guide](../dev/guides/plugin-authoring.md) and its
[patterns](../dev/guides/plugin-patterns.md).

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
| `fs:read:{project}/<dir>` / `fs:write:{project}/<dir>` | One directory inside **whichever project** a file is in, and nothing else there — see below. |
| `fs:read:{config}/<dir>` / `fs:write:{config}/<dir>` | One directory inside your lattice config directory (`~/.config/lattice/<dir>`, or under `$XDG_CONFIG_HOME`), never your `init.rs` or `lattice.toml`. |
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

**A grant can follow the project, too.** `fs:read:{project}/.lattice/layouts`
lets a plugin read that one directory in each project, and nothing else in it:
not your sources, not `.lattice/llm.toml`. Which project a file is in is
decided when the plugin asks, by the same project detection `:project-root`
reports, and a file in no project is refused. A link out of that directory
is never followed, so a cloned repository cannot point it at your home
directory; the same rule refuses a `.lattice` you symlinked elsewhere, so
copy it into the project instead. `:plugins` shows where the grant reaches in the
project you are in now.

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

A plugin is a Rust (or any Component Model language) project that the editor
builds for you. To make one, start with the
**[first-plugin tutorial](../dev/guides/first-plugin.md)**: `lattice
--scaffold-plugin <name>` writes a buildable project into
`~/.config/lattice/plugins/<name>/`, and the editor builds and loads it on
start. The [plugin authoring guide](../dev/guides/plugin-authoring.md) covers
the toolchain, the API and its versions, the manifest and the runtime
contract.

Two things matter to anyone running plugins, not only writing them:

- **Plugin options are namespaced.** A plugin registers an option as `style`
  and it appears as `<id>.style` (`auto-pair.style`), so you set it by the full
  name and no two plugins can collide.
- **When a plugin silently isn't there,** check `:plugins`. Anything that tried
  to load and failed is under *Failed to load* with the reason and the
  directory, and a plugin still running an older build because the latest did
  not compile is under *Build failed*. Both show the whole error, and the view
  updates as builds finish
  ([`plugins-mode`](help:plugins-mode#when-something-is-wrong)). After an editor
  upgrade the usual cause is a component built against an older API, and the
  usual fix is to let it rebuild, which happens on the next start. If your
  `init.rs` itself will not load, `lattice --wit-sync` repairs the API
  definition so the rebuild can run; see
  [upgrading across an API bump](../dev/guides/plugin-authoring.md#upgrading-across-an-api-bump).

## See also

- [Options / configuration](help:options) — the typed-option system plugins register into (and where `plugin.trace-level` lives).
- [Modes](help:modes) — major/minor modes, shipping as components.
- [Completion](help:completion) and [LSP](help:lsp) — seams a completion-source plugin mirrors.
