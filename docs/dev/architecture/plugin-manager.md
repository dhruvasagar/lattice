# Plugin manager — declarative sources, build-on-boot, use-package for WASM

> **Design fragment.** Contracts, data model, rationale, rejected alternatives,
> paramount-goal alignment. Slice sequencing lives in the slice plan
> ([`../operations/slice-plans/archive/plugin-loader.md`](../operations/slice-plans/archive/plugin-loader.md)).
> Sibling fragments: [`plugin-host.md`](plugin-host.md) (the seam host + capability
> model), [`config-and-init.md`](config-and-init.md) (init.rs lifecycle + the
> `on-plugin-loaded` deferred-config pattern the enablement reuses),
> [`plugin-auto-pair.md`](plugin-auto-pair.md) (the first consumer).
>
> **Status: ✅ built** (PM.1–PM.9; slice plan archived). Release installs —
> `require-release`, a downloaded component instead of a build — are
> [`plugin-distribution.md`](plugin-distribution.md). Originally a redesign of the existing loader
> (`lattice-plugin-loader`) + `:plugins` view (`lattice-plugin-manager`) to add
> what they lack: **where a plugin comes from** (a git/local *source*) and **how a
> missing artifact is produced** (*build-on-boot*). The load / unload / reload /
> discovery machinery and the interactive `:plugins` view are unchanged — this
> adds a resolve→build→cache layer *in front of* them, plus a `require`
> declaration API (use-package for WASM).

## 1. Why

Today a plugin must already exist as a built `.wasm` under
`~/.config/lattice/plugins/<name>/`, placed there by hand. There is no notion of
*where it came from* or *how to (re)produce it*. The user wants the emacs
`use-package` / `lazy.nvim` model: **declare a plugin and its source (a git repo
or a local directory); the editor builds it on first boot if the compiled
artifact is missing, and just loads it when it's present.** Plugins ship and
version independently of the editor binary.

**Explicitly rejected: `include_bytes!` embedding.** Compiling plugin bytes into
the lattice binary couples plugin releases to editor releases and bloats the
binary — plugins ship separately (§11). The artifact cache is the filesystem
(`~/.config/lattice/plugins/<name>/<name>.wasm`), not the binary.

## 2. What exists vs. what's new

**Reused, unchanged** (`lattice-plugin-loader`): `discover` (scan the plugins
tree), `discover_one` (read one dir's sole `.wasm` and its manifest — the section
embedded in the component, else a `plugin.toml` beside it),
`load_discovered` / `load_path` (compile + instantiate the seams), `unload`,
`reload`, the health/quarantine plumbing, and the whole `:plugins` interactive
view (`lattice-plugin-manager`: reload/unload/describe chords). These operate on a
*resolved directory containing a built `.wasm`* — that contract is preserved.

**New — the manager layer that produces that directory:**

1. A **plugin source** — `Local(path)` or `Git{url, rev}` (or `Prebuilt{url}`,
   §7) — resolved to a source directory on disk.
2. A **build service** — a source dir (a `wasm32-wasip2` component cargo project)
   → the cached `<plugins>/<name>/<name>.wasm`. Builds only when the cache is
   missing or stale (§5); **off the boot thread**; graceful when the toolchain is
   absent (§7).
3. A **`require` declaration API** — init.rs (or a TOML list, §3) declares
   `(name, source, …)`; the host resolves → builds → loads → optionally enables.

The pipeline is a prefix on the existing load path:

```
declare(name, source)  →  resolve source dir  →  build if <name>.wasm missing/stale
                          →  [existing]  discover_one(cache dir)  →  load_discovered  →  enable?
```

## 3. Where the declaration lives — init.rs `require` (recommended)

**Recommendation: programmatic, in init.rs**, via an imported host function —
use-package is programmatic (conditional loading, per-plugin config), and it fits
the standing principle *logic stays code; static settings stay declarative* (the
user's `init.rs`-is-config model). The bootstrapping subtlety (§6) is real but
resolvable.

The seam is the `plugin-manager` interface in
[`crates/lattice-wit/wit/plugin-manager.wit`](../../../crates/lattice-wit/wit/plugin-manager.wit),
imported by the `plugin-manager-plugin` world. `require: func(spec: plugin-spec) -> bool`
takes a name, a `plugin-source` (`local` / `git` / `prebuilt`), an optional
`enable-mode` (use-package sugar: enable that mode once the plugin loads, via
the `on-plugin-loaded` → `enable-mode` path, so the host never learns the
mode-id statically) and `pinned` (skip the rebuild-on-change check). It returns
`false` for a rejected spec (an unsafe name) — a logged skip, never a trap.
`require-release` declares a plugin installed from a GitHub release instead of
built; see [`plugin-distribution.md`](plugin-distribution.md) §3.


An init.rs declaration:

```rust
plugin_manager::require(&PluginSpec {
	name: "my-plugin".to_string(),
	source: PluginSource::Git(GitSource {
		url: "https://github.com/me/my-plugin".to_string(),
		rev: Some("v1.0.0".to_string()),
	}),
	enable_mode: Some("my-plugin-mode".to_string()),
	pinned: false,
});
```

The host **records** each `require` during the init.rs `register` export (the
`register-grammar` / `register-events` precedent — no work on the export), then
drains the recorded specs after init.rs returns and runs the pipeline (§2)
off-thread. A plugin's contributions appear a frame or two after boot — the
eventual-consistency the UX contract already permits for plugin cold-start.

> **`require` is the *user*-plugin surface.** Core plugins (the ones that ship
> with lattice) are NOT `require`d — they are **discovered** from a runtime root
> and enabled by a config gate (§7). `require` exists for plugins the *user*
> declares with a source; a fresh editor with no user init.rs still gets its core
> plugins.

> **Rejected: a TOML plugin list.** `[[plugin]] name=… source=…` is simpler (no
> bootstrapping) but not programmable — no `when(cfg)`, no per-plugin setup. It
> loses the use-package expressiveness the user asked for. A TOML list *may* land
> later as declarative sugar over the same `require` for the trivial case, but the
> `require` API is canonical.
>
> **Landed as that sugar, for release sources only:** `[plugins.<id>]` in
> `lattice.toml` lowers to the same `RequiredSpec`, with `init.rs` winning on a
> shared id ([`plugin-toml.md`](plugin-toml.md)).

## 4. The source model + cache layout

- **`Local(path)`** — the source dir is `path` (a cargo project). Built **in
  place** (the artifact still caches under `<plugins>/<name>/`; the source tree is
  not copied). The dev + monorepo case.
- **`Git{url, rev}`** — cloned/fetched into a **source cache**
  `~/.config/lattice/cache/sources/<name>/` (checked out at `rev`, default the remote
  head), then built like `Local`. A re-`require` fetches + rebuilds only when the
  resolved rev differs from the cached one (or `pinned` skips the fetch).

### Who may touch the network — `RefreshPolicy`

Resolving a git source is asked for by two callers that want opposite things,
so the resolver takes which one is asking:

| policy | callers | an already-cloned, **unpinned** checkout |
|---|---|---|
| `UseCache` | boot, `rebuild` | used as it stands — **no git at all** |
| `Update` | `update` / `update-all`, and nothing else | `fetch`, then `reset --hard FETCH_HEAD` |

A **pinned** rev ignores the policy: the pin is the answer to "which commit",
so `update` on a pinned plugin does nothing and costs nothing, while a CHANGED
pin (the user edited `init.rs`) still fetches and moves under either.

`reset --hard` rather than merge or pull, because the checkout is a cache the
editor owns and never a tree the user edits: the tracked head is simply what it
should contain, and a merge could conflict with nobody there to resolve it.

> **Corrected 2026-09-14.** Every re-resolve used to `fetch` an unpinned
> checkout and then stop — the checkout step ran only under a pin — so the
> objects arrived and local `HEAD` never moved. An unpinned plugin was frozen
> at the commit it was first cloned at for the life of the checkout, while
> paying a network round trip on every boot to stay that way. Both halves are
> wrong and they are each other's fix: `UseCache` drops the pointless fetch,
> `Update` follows its fetch with the move that makes it mean something.
- **`Prebuilt{url}`** — download the `.wasm` straight into the cache; **no build,
  no toolchain** (§7).

There are **two plugin roots** (§7): the user root below (the `require`+build
cache) and the **runtime root** that ships with lattice (core plugins, prebuilt).

```
<runtime>/plugins/<name>/          # CORE root — ships with lattice, prebuilt, read-only (§7)
	<name>.wasm           # the component; its manifest is embedded

~/.config/lattice/plugins/<name>/  # USER root — the require/build cache
	<name>.wasm           # the built/downloaded component  ← discover_one reads this
	.build-stamp          # source rev / mtime the artifact was built from (§5)
	.source               # where it came from: local / git / prebuilt / release
	data/                 # the plugin's private data dir (plugin-data-location.md)
~/.config/lattice/cache/sources/<name>/   # git checkouts (Git sources only)
```

The manifest is embedded in the component (`lattice_plugin_sdk::manifest!`);
a `plugin.toml` beside it is the legacy form, and is also what a `Prebuilt`
install carries, synthesized with an id and no capabilities
([`plugin-manifest.md`](plugin-manifest.md)). Once the artifact + manifest are in either root, the **existing** discovery /
load path takes over unchanged. A plugin placed there by hand (no `require`) still
loads exactly as today — the manager layer is additive.

## 5. The build service — build only when stale, off-thread, never a boot stall

- **Input:** a source dir. **Output:** the cached `<name>.wasm`.
- **Build:** invoke the component toolchain (`cargo build --target
  wasm32-wasip2 --release` + the component step the plugin build scripts already
  use) via `spawn_blocking` — **never on the boot or actor thread** (a cold build
  is seconds-to-minutes; boot must not wait). The plugin loads when the build
  completes (eventual consistency); a build in flight shows in the `:plugins` view
  (§8).
- **Staleness:** the `.build-stamp` records the source rev (Git) or a content hash
  / max-mtime (Local) the artifact was built from. Build iff the artifact is
  missing OR the stamp differs (and not `pinned`). So a warm boot with an
  unchanged source is a pure load — no rebuild, the user's core requirement.
- **Graceful failure (four-artefact clause):** a build failure (no toolchain,
  compile error, clone failure) is a **logged skip** that surfaces in `:plugins`
  and `*messages*` — never a failed boot, never a panic. If a *stale* rebuild
  fails but a previous artifact exists, the old artifact keeps loading (a broken
  new revision doesn't take the plugin down).
- **The toolchain is a requirement of the *build*, not of the editor — and it
  is stated before it is tripped over.** A release archive runs on a machine
  with no Rust; `init.rs` and source plugins do not build there. "No toolchain"
  was originally just one more logged skip, which is correct for boot and
  useless to the person it happens to: the message was `failed to run cargo: No
  such file or directory`, in a buffer a new user has not learned to open. So
  `build::Toolchain::probe` names the two things a component build needs
  (`cargo`, the `wasm32-wasip2` standard library) and `ToolchainProblem` carries
  the remedy. Two callers: the builder's **failure path** (a failed build says
  whether the toolchain is at fault, instead of guessing "is the target
  installed?" at every compile error), and `lattice --scaffold-init` /
  `--scaffold-plugin`, which probe *before* the user has started the editor and
  add the target themselves when `rustup` is there to do it. Installing Rust
  itself is printed, never run — that is someone else's `curl | sh`. The probe
  is three process spawns and is never on the success path.

## 5b. The gap: the on-disk scan never asks whether its artifact is current

**Status:** designed, unbuilt. Slice plan:
[`../operations/slice-plans/scan-staleness.md`](../operations/slice-plans/scan-staleness.md).

§5's staleness check is real, but only two callers reach it: `init.rs`
(`build_init_if_needed`) and the plugins init.rs `require`s (`install_all`).
The **third** load path — the boot scan of `~/.config/lattice/plugins/`
(`discover_and_load(dir, UserInstalled)`) — loads whatever `<name>.wasm` is
staged beside the manifest and never consults the stamp. Core plugins skip the
check too, but correctly: they ship prebuilt and `SourceRecord::Bundled` reports
`is_buildable() == false`, so there is nothing to build from.

Who lands in the gap: a plugin installed by an earlier boot's `require` and since
dropped from the require list; one placed by hand; and — the case that matters —
**every plugin on disk when `init.rs` itself fails to load.** `require` never
runs then, so nothing is checked, and the scan loads each stale artifact in turn.

That is exactly the reported failure's shape. Had the scan checked stamps, org
would have rebuilt itself against the current ABI on the next boot *even with a
dead `init.wasm`*, and the whole knot would have untied without
`lattice --wit-sync`. WT.3 already put the ABI fingerprint in the stamp; this
section is about a third caller learning to read it.

### The constraint that shapes the answer

`resolve_git` reaches the network unless a rev is **pinned and already
checked out** (`resolve.rs:183`) — an unpinned Git plugin fetches on every
`install_all`. That cost is defensible for plugins the user *declared*; paying it
for every directory that happens to be on disk would turn a pure-load boot into a
network-dependent one, and an offline boot into a slow one. **Any option that
re-resolves sources at scan time is disqualified by that alone.**

### (a) Run the full resolve+build pipeline from the scan

> **UX (higher court):** offline or slow-network boots get slower, and a plugin
> the user never declared can now trigger a fetch. That is a visible regression
> on the common path to fix an uncommon one.
> **Paramount goals:** protects #2; sacrifices #1 in the sense that matters here
> — not per-keystroke, but boot-to-usable under a bad network.
> **Heuristic #1:** rejected on merit, not size: it makes boot depend on the
> network for plugins that today need nothing.

### (b) Extend `install_all`'s spec list with the on-disk plugins

> Same network cost as (a), by the same code path, plus it conflates *declared*
> with *found* — `RequiredSpec` means "init.rs asked for this", and manufacturing
> specs for directories nobody declared makes that type lie.
> **Heuristic #1:** reuse for its own sake, buying the disqualifying cost.

### (c) Check the stamp against the source already on disk; build without resolving ✅

Read the `.source` marker and `.build-stamp` beside the staged artifact; if the
recorded source is buildable **and its directory is present locally**, compare
`Stamp::current(source_dir)` and call `build_plugin` directly on a mismatch. No
resolver, no network, no clone. When the source is *not* local (a cleaned git
cache), fall through to (d): report it, load what is there, build nothing.

> **UX (higher court):** the silent-stale case disappears for every plugin whose
> source is on the machine, including when `init.rs` is dead — the case that cost
> a debugging session. No new boot-time network, so nothing regresses for users
> who have no stale plugins, which is nearly everyone nearly always.
> **Paramount goals:** protects #2 (a plugin that should be here is here, and
> current). #1 untouched — the check is two small file reads per plugin on a
> task that is already off the boot thread, and the build it may trigger is the
> `spawn_blocking` one §5 already describes.
> **Heuristic #1 (long-term fit):** the genuinely-better design because it
> separates two things (a) and (b) conflate — *resolving* a source (network,
> declared intent) and *building* one (local, mechanical). Only the second is
> needed to answer "is this artifact current", and doing only that is what keeps
> boot offline-clean.
> **Heuristic #2:** anchored on #2 and on the reported failure, not on how
> another editor refreshes extensions.
> **Heuristic #3:** (d) is the honest floor and is retained as this option's
> fallback rather than as a rival.
> **Heuristic #6:** no new crate — `lattice-plugin-loader` already owns the
> scan, the stamp and the build service.

### (d) Report only — mark it stale, never build

> **UX:** the user sees `stale` in `:plugins` and presses `b`. Better than
> silence, worse than working. Keeps loading code the stamp says is wrong.
> **Heuristic #1:** correct as (c)'s fallback for the no-local-source case,
> insufficient as the whole answer — "we told you" is not the bar the reported
> failure sets.

### Costs and open questions, stated rather than discovered later

- **A boot may now build where it previously just loaded.** Off-thread, and
  `:plugins` already shows `building…` (PM.8b) — but the plugin's contributions
  land seconds-to-minutes later than they used to on the boot after a source
  edit or an editor upgrade. That is the intended trade and should be said out
  loud in the release notes.
- **Pinning has no expression here.** `pinned` is a `RequiredSpec` field, and a
  scanned plugin has no spec. Either a marker file beside the artifact carries it
  or pinning stays a `require`-only feature. **Undecided; the slice must pick
  one before it ships**, because "the editor rebuilt the artifact I deliberately
  froze" is a worse failure than the one being fixed.
- **Interaction with `--wit-sync` is additive, not redundant.** (c) repairs a
  plugin whose *source* is present. `--wit-sync` repairs the `wit/` inside that
  source. A dead `init.wasm` with no source directory still needs the command.

## 6. Bootstrapping — init.rs is built by the same service

init.rs is itself a `wasm32-wasip2` component. Today it must be pre-built. Under
this design the **same build service** builds init.rs first (its source dir is
`~/.config/lattice/init/`, a cargo project), then loads it, then drains its
`require` specs. One build primitive, two callers (init + every plugin). This
removes the "user must run cargo by hand" step for init.rs too — the editor
rebuilds init.rs on change (the PL8.D.4 init-watcher already re-loads a rebuilt
`init.wasm`; here the rebuild becomes the editor's job).

**Boot order** (extends config-and-init.md §3; the canonical statement, in
`crates/lattice-plugin-loader/src/install.rs`), all off the boot thread:

1. `lattice.toml`'s `[plugins]` entries are lowered to the same queue of
   specs `require` fills ([`plugin-toml.md`](plugin-toml.md)).
2. Core plugins load from the runtime root (§7, `Bundled` tier).
3. `init.rs` is built if needed and loaded, **awaited**, so its subscriptions are
   live before any user plugin loads.
4. `run_required(Boot)` drains the queue: each spec is resolved, built or
   downloaded and **staged** into the user root — but not loaded.
5. The user-root scan loads everything staged there, `require`d and
   hand-installed alike. It is the only loader for that directory, so no plugin
   loads twice; `plugin-loaded` fires per plugin and init.rs's
   `on-plugin-loaded` handlers run.
6. `enable_required_modes` applies the `enable-mode` requests, and
   `report_unclaimed_options` flags an option init.rs set that no plugin declared.

A core plugin's mode enables from its own `<plugin>.enabled` gate (§7),
independent of any init.rs.

## 7. Core plugins — how they ship (the runtime root, prebuilt, discovered)

Core plugins (auto-pair, and future bundled ones) ship **with** lattice yet must
work on a fresh machine with **no toolchain and no network** on first boot. The
model — the batteries-included pattern every editor uses (VSCode's built-in
extensions, Helix's `runtime/`, nvim's `$VIMRUNTIME`) — is **two plugin roots**:

- **Runtime root — core plugins, prebuilt, read-only.** Ships with the
  distribution as `.wasm` files (NOT embedded — §11), discovered at boot at the
  `Bundled` tier (pre-granted). No build, no network, no toolchain: the artifacts
  are already there.
- **User root — `~/.config/lattice/plugins/`.** The `require`+build cache (§2–§5):
  Git/Local source builds and Prebuilt downloads land here, `UserInstalled` tier.

**Finding the runtime root — a search path, not one fragile exe-relative path**
(the reason a naive `core-plugins/`-next-to-the-exe was rejected, §11; a search
path is the standard fix):

```
$LATTICE_RUNTIME/plugins                     (explicit override)
  → <compile-time install prefix>/share/lattice/plugins   (distro packagers set the prefix at build)
  → <exe-dir>/../share/lattice/plugins        (relocatable tarball / .app bundle)
  → <exe-dir>/../../runtime/plugins           (dev, running from target/<profile>/)
```

`<exe-dir>` is tried for two paths: first the path the binary was invoked
through (`argv[0]`, symlinks not followed), then `current_exe` (symlinks
resolved), so a binary reached through a symlink finds plugins installed beside
the link. First existing hit wins, except an explicit `$LATTICE_RUNTIME`, which
always wins. Boot discovers `<runtime>/plugins/` **in addition to** the user
root — the existing discovery path, pointed at a second dir.

**How the prebuilt core wasm is *made* — at lattice-*build* time, not boot, not
embedded.** A packaging step (`cargo xtask build-core-plugins`, or release CI)
runs the same `wasm32-wasip2` component build the plugin `build.rs` already does
for each `plugins/<name>/`, staging the components into the runtime root. Dev
points the search path at the workspace's built artifacts. So a core plugin is a
file that ships beside the binary — never `include_bytes!`, never built on the
user's first boot.

**Enablement — a per-plugin config gate (decision (i), 2026-07-20).** A discovered
core plugin's minor mode does not self-activate (the CI.3 available-but-off rule
stands — a mode never forces itself on). Instead the plugin **declares its
default mode in its manifest** (`default_mode = "auto-pair-mode"`; the plural
`default_modes = [...]` is accepted too), and the
manager auto-registers a bool option **`<plugin-id>.enabled`** (default `true`)
that gates it: on load (and on any change to the option) the manager enables /
disables the declared mode via the CI.4 `ModeEnablementRequested` path. So a fresh
editor auto-pairs out of the box, `:set auto-pair.enabled=false` turns it off, and
the **host never learns a mode-id statically** — the plugin's manifest names it
(the mode-ownership rule holds). This is the general mechanism for *any* plugin
(core or user) that declares a default mode; the init.rs `on-plugin-loaded →
enable-mode` handler (CI.5) remains for programmatic / conditional enablement of
modes a plugin did not declare as default.

**A feature inside a plugin gets a second switch (OB.3b, 2026-11-22).** One gate
per plugin is right while a plugin is one feature. Org is several, and one of
them — babel — runs programs: a user must be able to keep org and turn babel
off. The manifest says which default mode is separable and which option turns
it off, `mode_gates = { "org-babel-mode" = "org.babel.enabled" }`; the mode is
enabled only while `<plugin-id>.enabled` **and** its option are true, and every
request the manager publishes is computed from both. The option must be the
plugin's own and the mode one of its default modes (refused at parse
otherwise). The host owns this rather than the plugin because it cannot be
done from inside: a guest calling `modes.disable-mode` races the manager's own
gate, which re-enables every default mode on load and on each change to
`<plugin-id>.enabled`, so the user's "off" would be undone by an unrelated
toggle. Rejected: per-mode `<mode-id>.enabled` for every default mode — it
would give org five switches nobody asked for to get the one that matters.

**The toolchain reality — only user `Git`/`Local` sources need it.** Build-on-boot
needs `rustup` + `wasm32-wasip2`, but that's only for a *user* who declares a
source build. Core plugins are prebuilt (above), so a no-Rust user still gets
them. A user `Git`/`Local` spec with no toolchain degrades to "unavailable —
install the toolchain" with the remedy named (logged, surfaced in `:plugins`),
never a hard failure. The no-toolchain path for user plugins is `require-release`
(a published component, downloaded, checksummed and cached, no build —
[`plugin-distribution.md`](plugin-distribution.md)). `Prebuilt{url}` is the
escape hatch for a bare URL: it is not vetted against a release, so it runs with
**no capabilities**.

## 8. The `:plugins` view — source + build status

The existing view (`lattice-plugin-manager`) gains columns/state for the new
lifecycle: **source** (`bundled` / `local` / `git@rev` / `prebuilt` /
`release <repo>@<version>` / `—` for a plugin with no marker), **build state**
(`cached` / `building…` / `build-failed` / `stale`), and a **build/rebuild chord**
(force a rebuild of the plugin under the cursor). Async-build progress surfaces via
the buffer's headerline (the async-buffer-status-in-headerline rule), not a status
line. Reload already re-instantiates; a new "rebuild" is reload + a forced build.

### 8.1 Scope — lowercase is the row, uppercase is every row

Three verbs do strictly increasing amounts of work, and each has both scopes:

| | row | all | what it does |
|---|---|---|---|
| reload | `r` | `R` | re-instantiate the artifact already on disk |
| rebuild | `b` | `B` | compile that artifact from the source you have |
| update | `u` | `U` | fetch a newer source first, then rebuild |
| unload / clean | `x` | `X` | drop the instance / remove unclaimed staged dirs |

Two more chords act on the row only: `K` or `<CR>` describes the plugin under
the cursor, and `t` opens its boundary trace while `T` cycles the trace
verbosity.

The lowercase-row / uppercase-all split is the idiom the view already taught
with `t` / `T`; reusing it beats inventing a second convention inside one
buffer. The all-scope keys shadow vim's `u`, `R` and `U` here, which costs
nothing — the buffer is read-only, so there is no edit for undo to reverse and
no text for Replace to overwrite — and a mode-layer binding is scoped to
`plugins-mode`-active buffers, so vim's meanings are untouched elsewhere.

The ex-command peers are `:plugin-update <name>`, `:plugin-rebuild-all`,
`:plugin-reload-all`, `:plugin-update-all` and `:plugin-clean[!]`. The bulk
forms are spelled out rather than reached by omitting `:plugin-update`'s
argument: a command that rebuilds the whole editor should not be one typo away.

### 8.2 Bulk runs are sequential, and report per leg

**Sequential is the design, not a simplification.** Concurrency reads as the
obvious win and is wrong three times over: `cargo` already saturates the
machine, so N of them contend rather than parallelise (and can exhaust the disk
— a full build tree is tens of gigabytes); every leg finishes by reloading,
which mutates the shared registries by copy-on-write RCU, so overlapping legs
race to publish; and a user watching the view wants to read which plugin is
building now, not six rows all claiming to be. One leg's failure never stops
the next — the rule `install_all` already follows at boot.

Progress repaints **between** legs, because a bulk rebuild is minutes of
`cargo` and a view that only updated at the end would sit still for exactly the
time it mattered. The note rides the **title line** (`# Plugins (7 loaded) —
updating 3/7 (org)…`) rather than taking a line of its own: the interactivity
layer maps `cursor.line - HEADER_LINES` into the plugin list, so an extra
header row would put every chord on the wrong plugin — and only while a run was
in flight, which is the worst kind of bug to be handed a report about.

A leg is `Done`, `Skipped` or `Failed`, and **skipped is not failed**. "Pinned,
so there was nothing to update" and "the build broke" both leave the plugin as
it was, but only one is worth investigating: `4 updated, 2 pinned` reads as
success where `4 updated, 2 failed` sends someone hunting for a problem that
does not exist.

### 8.3 `clean` — the only verb that deletes

A staged directory under the user root is removable only when **all** hold, and
each clause is there because dropping it destroys something wanted:

1. **nothing loads it** — the obvious one;
2. **it did not FAIL to load this session** — a broken plugin is still one the
   user asked for, and cleaning it turns "my plugin is failing" into "my plugin
   is gone", taking the error the view was showing with it;
3. **it is not `init`** — that is the user's configuration, and it never
   appears in the loaded set under that name;
4. **it carries a `.source` marker** — provenance is what makes removal
   recoverable. With it the directory can be re-resolved and rebuilt; without
   it the bytes are the only copy, which is exactly the hand-staged case.

`:plugin-clean` lists and `:plugin-clean!` removes — vim's own "yes, I mean
it", costing no new mechanism. The `X` chord uses `Effect::Confirm` instead,
and the confirmation carries the **names** (packed into one `Args::String`,
since a confirm truncates its payload to the action's declared arity) so that
what the user agreed to is what gets deleted: between the prompt appearing and
`y` being pressed a plugin can finish loading, and re-deriving the list
afterwards would delete the one that just arrived. The removal re-checks each
name regardless.

### 8.4 A failure is shown where the verdict is, in full

The view said `build-failed` and the reason lived in `*messages*`. That is
two buffers for one question, and at boot — where nobody is watching the log
— it was worse than two: `build_init_if_needed` logged the error and
discarded it, so a config that had never built was not in `:plugins` at all
(a directory with no component in it "is not a plugin", so it was not a
failed one either), and one that had fallen back to its previous artifact
read `cached`. The failure a new user is most likely to hit was the one the
view could not show.

Three rules now hold:

- **Every build failure reaches the loader's state.** `BuildActivity::Failed`
  carries the diagnostics, and `PluginStatus::build_error` exposes them. The
  boot build of `init.rs`, `:reload-config`, and a `require`d plugin that is
  skipped or falls back all record — previously only the view's own `b` did.
  A build that leaves *nothing* loaded also records a `FailedLoad`, with the
  build's diagnostics as the reason rather than the "no component here" the
  load attempt would report.
- **The report is kept from the top.** `build::diagnostics` drops cargo's
  progress lines and keeps the first eighty lines, not the last twenty: rustc
  reports in source order and ends with a summary, so the tail of a long log
  is `could not compile` and the cause is what was cut.
- **The view re-renders on its own.** A build that fails outright loads
  nothing and unloads nothing, so no lifecycle event fires. The loader
  publishes `PluginStatusChanged` (typed, payload-free — subscribers re-read
  the snapshot) whenever build activity or the failure set changes, and the
  view listens to it alongside `PluginLoaded` / `PluginUnloaded` /
  `PluginCrashed`, coalescing a burst behind a 40 ms settle so a reload's
  unload→load never paints the row vanishing. Paramount goal #4: the result
  reaches the screen without a keypress.

Rendering is one function, `mode::rerender`, producing text and spans from a
single snapshot. The chord handlers used to rewrite the text alone, leaving
the previous render's spans over new lines; with a compiler report in the
view, whose length changes on every build, that painted one line's colours
on another. The bulk-run progress note moved into view state for the same
reason — any re-render has to produce the same title.

The report is highlighted by `lattice_compilation::DiagnosticHighlighter`,
which lives there because that crate owns how compiler output is read (it
already finds the locations and severities in it). It classifies plain text
line by line rather than asking cargo for `--color always`: the block also
carries trap backtraces, cause chains and lattice's own verdict line, none
of which arrive coloured, and the same string is logged. `*compilation*`
reads plain output through the same classifier (compilation-mode.md §8c),
so a report looks the same in both views.

**None of this is specific to `init`.** It was at first — `init.rs` was the
only source the editor built in place, so it was the only one whose boot
build could fail — and that was the wrong boundary. A plugin project under
`plugins/` whose cargo project sits beside its manifest is the same shape
(`discovery::is_in_place_project`; it is what `--scaffold-plugin` writes) and
was the one kind of plugin the editor would not build at all: the scan loaded
whatever component was there, and a directory with none was a `warn!` about a
"malformed plugin dir". So the in-place build is now one primitive
(`install::build_in_place`) with `init` as one caller, and
`discover_and_load` runs it over every in-place project before loading,
then records every manifest-bearing directory it still cannot load — with the
build error as the reason when there is one. `rebuild` (`b`) and
`:plugin-load` route in-place projects the same way. This is §5b's option (c)
for the case where the source *is* the plugin directory: no resolver, no
network, stamp-checked. Sources recorded elsewhere via `.source` remain
SS.2–SS.4.

Making the editor build those projects surfaced two defects that had been
latent while only hand-run cargo built them:

- **The source stamp counted the build's own output.** Built in place, the
  component is staged beside the source, cargo writes `Cargo.lock` there, and
  the host keeps per-plugin state under `data/`. All three were fingerprinted,
  so the stamp taken before a build never matched the directory after it and
  every boot rebuilt — for `init` too, since it shipped. `source_stamp` now
  skips those three at the top level of the source directory.
- **The scaffold kept its world in `wit/plugin.wit`**, a name the canonical
  package also uses, so the pre-build API refresh replaced it. The scaffold
  writes `wit/user-plugin.wit`, and the refresh moves a pre-0.9.4 world out
  of the way first rather than overwriting an author's file.

The buffer turns indent guides off (`display.indent-guides`, as help-mode
does): its leading whitespace is layout, and a guide through each column of
a rustc gutter made the report unreadable.

## 9. auto-pair as the first consumer (AP.4, reframed)

AP.4 stops being "compile auto-pair into the binary" and becomes "**auto-pair is
the first *core plugin*** (§7)." It ships as a **prebuilt** `.wasm` in the runtime
root (staged there by the `xtask`/release plugin build), is **discovered** at boot
at the `Bundled` tier, and its embedded manifest declares `default_mode =
"auto-pair-mode"`. The manager auto-registers `auto-pair.enabled` (default
`true`), so a fresh editor auto-pairs out of the box with **no user init.rs, no
toolchain, no network**. No `require` is involved — auto-pair is core.

Exit (updated from the AP.4 sketch): a fresh editor auto-pairs out of the box;
`:plugins` lists auto-pair with `source = bundled`, `build = cached`; `:set
auto-pair.enabled=false` turns it off (its mode deactivates, the plugin stays
loaded); `:set auto-pair.style=manual` flips the style live. The `require`+build
path (§2–§5) is proven separately by a *user* plugin from a `Local`/`Git` source.

Because auto-pair is a discovered core plugin, the **default-init-delivery question
disappears for AP.4** — no default init.rs is needed to enable it (that was the (i)
vs (ii) choice; (i) won). A shipped default init.rs remains a separate, optional
config-and-init.md concern for *other* defaults, not a dependency of core-plugin
enablement.

## 10. Paramount-goal alignment

- **#2 Extensibility.** *The* distribution story — a plugin is a git URL, built or
  downloaded on demand, versioned independently of the editor. use-package for
  WASM. The seam host (plugin-host.md) is unchanged; this is the layer above it.
- **#1 Performance.** Builds + clones run off the boot/actor thread
  (`spawn_blocking`); a warm boot with unchanged sources is a pure load (no
  rebuild). Nothing on the keystroke path.
- **#4 Asynchronicity.** Resolve/build/load is an async pipeline; a plugin appears
  when ready (eventual consistency), boot never blocks on a cold build.
- **UX (higher court).** No embedded-binary bloat; core plugins work offline with
  no toolchain (prebuilt in the runtime root); a no-toolchain user still gets
  *user* plugins via `Prebuilt`; a broken rebuild never takes a working plugin
  down; all failures are logged skips surfaced in `:plugins`, never a failed boot.

## 11. Rejected alternatives

- **`include_bytes!` (compiled-in).** Rejected by the user: couples plugin
  releases to editor releases, bloats the binary, and plugins should ship
  separately. The FS cache (user root) + the runtime root (core) are the artifact
  stores.
- **A single hardcoded `core-plugins/`-next-to-the-exe path.** Rejected — resolving
  one fixed path relative to `current_exe()` is fragile across dev / installed /
  `.app` / packaged layouts. The runtime root (§7) is the *right* idea done right:
  a **search path** (`$LATTICE_RUNTIME` → build-time prefix → exe-relative → dev
  workspace), the standard editor mechanism, not one brittle path.
- **A TOML-only plugin list.** Rejected as the *canonical* surface (not
  programmable); returned as sugar over `require` for release sources
  ([`plugin-toml.md`](plugin-toml.md)).
- **Build on the boot/actor thread.** Rejected: a cold build is seconds-to-minutes;
  it must be `spawn_blocking`, boot loads what's already cached and picks up the
  fresh build when it lands.
- **`require`-driven core plugins with a `Bundled` source (option (ii)).** Rejected
  in favour of discovery + a `<plugin>.enabled` gate (option (i), §7): it dragged
  in the default-init-delivery question and put shipped config in the loop for
  something the editor already knows shipped. Core = discovered; `require` = user.

## 12. Settled decisions

1. **Declaration surface** — init.rs `require` for *user* plugins (§3); core
   plugins are **discovered**, not required (§7). TOML list rejected as canonical;
   release-only `[plugins.<id>]` sugar over `require` in [`plugin-toml.md`](plugin-toml.md).
2. **Toolchain model** — core plugins prebuilt (no toolchain); user `Git`/`Local`
   build-from-source **plus** `Prebuilt` download for the no-toolchain path (§7).
3. **Core-plugin shipping** — prebuilt `.wasm` in a runtime root found via a search
   path, staged by an `xtask`/release build; discovered at `Bundled` tier; mode
   enabled by a manifest `default_mode` + auto-registered `<plugin>.enabled`
   option (default true). (§7, §9)
4. **auto-pair** — the first core plugin: `Local` in-repo build for dev → the
   runtime root for shipping; `auto-pair.enabled` gates `auto-pair-mode`. (§9)

## 13. Slices

See the slice plan
([`../operations/slice-plans/archive/plugin-loader.md`](../operations/slice-plans/archive/plugin-loader.md))
once sequenced. Two tracks — the **core-plugin track ships auto-pair out of the
box first** (no build service needed), then the **user require+build track**:

*Core track (delivers AP.4):*
- **PM.1** runtime-root search path (`$LATTICE_RUNTIME` → prefix → exe-relative →
  workspace) + boot discovery of `<runtime>/plugins/` at `Bundled` tier.
- **PM.2** the `xtask build-core-plugins` staging step (dev + release) that
  produces the prebuilt core `.wasm` into the runtime root.
- **PM.3** manifest `default_mode` + auto-registered `<plugin>.enabled` gate →
  enable/disable the declared mode via `ModeEnablementRequested`.
- **PM.4** auto-pair as the first core plugin (AP.4): manifest `default_mode`,
  `auto-pair.enabled` default true, discovered + enabled out of the box.

*User track (use-package):*
- **PM.5** build service (source dir → cached wasm, `.build-stamp`, `spawn_blocking`,
  graceful) → **PM.6** source resolver (`Local` → `Git` → `Prebuilt`) → **PM.7** the
  `require` seam + init.rs `require`-drain + init.rs-built-by-the-service
  bootstrapping → **PM.8** the `:plugins` source/build columns + rebuild chord.

*Bulk track (PM.9, 2026-09-14) — scope for verbs that only ever had one row:*
see [`../operations/slice-plans/archive/plugin-bulk-verbs.md`](../operations/slice-plans/archive/plugin-bulk-verbs.md).
- **PM.9a** `RefreshPolicy` — an unpinned git checkout is fetched AND moved, or
  not touched at all (§4).
- **PM.9b** `update` + `:plugin-update <name>` — the arm table by source kind.
- **PM.9c** the bulk engine + `clean` (§8.2, §8.3).
- **PM.9d** the view's scope chords `R` / `B` / `u` / `U` / `X` + per-leg
  progress (§8.1).
- **PM.9e** docs. **PM.9f** the slice plan + workspace verification.
