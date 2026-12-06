# Who owns `wit/`, and what happens when a plugin is behind it

> **Status:** built. Sequencing and history: the [first slice plan](../operations/slice-plans/archive/wit-ownership.md)
> (the refresh, the stamp, the repair) and the [second](../operations/slice-plans/archive/plugin-api-versions.md)
> (the user's files hold no API version; generation, not hash, decides staleness).

Extends [`plugin-host.md`](plugin-host.md) §12 (the ABI-freeze deferral) and
[`plugin-manager.md`](plugin-manager.md) (build + staging).

## 1. What went wrong

A plugin built against an older `wit/` failed to instantiate, and nothing said
so. The user's `init.wasm` held the `require` that rebuilds every other plugin,
so the thing that repairs stale plugins was itself stale; the editor opened
with a language, its highlighting and its chords simply absent. Silence is the
design failure: a plugin that is absent without explanation is indistinguishable
from one never installed.

Three separate defects, and they compound:

1. **`wit/` is copied once and never refreshed.** `write_wit_package` runs at
   scaffold time (`lattice --scaffold-init`, `lattice --scaffold-plugin`). After
   that the plugin's `wit/` is a fork that nothing updates.
   → answered by §3: the build service rewrites it before every build.
2. **A stale artifact is not rebuilt.** `build_plugin` rebuilds when the
   *source* changed. A source that did not change but was built against a
   different ABI looks current.
   → answered by §4: the stamp records the ABI too, and a mismatch is stale.
3. **An instantiate failure is invisible where it matters.** It is logged; it
   does not reach the user who is looking at an uncoloured file.
   → answered by §4: `warn!` to `*messages*`, and a *Failed to load* section in
   `:plugins`. The init-boot arm must not conflate "no init.rs" with "init.rs is
   broken".

The refresh then caused the next failure. The user's own world file
(`init/wit/init.wit`, a scaffolded plugin's `user-plugin.wit`) declared
`package lattice:plugin-host@X;`, the version it was scaffolded against. The
refresh moved the generated files to each new version and left that line behind,
and a package declared at two versions does not parse, so `init.rs` stopped
building after every API bump. With the config in git it was worse: each
machine's lattice rewrote about forty tracked files to its own version, and the
other machine pulled a world that disagreed with its editor. And the stamp's
fingerprint hashed every byte of the package, so a doc-comment edit rebuilt
every plugin built from source.
→ answered by §3.1 (the user's files hold no version; the generated ones are
git-ignored) and §4 (staleness is the API generation, not the bytes).

## 2. Who owns it

**Lattice owns `wit/`. It is the canonical API** (design.md: "WIT is the
canonical API"). Every copy in a plugin tree is a **cache of that**, not a
fork, and the build refreshes it (§3).

The copies exist for a real reason: `wit_bindgen::generate!` resolves its
`path` at macro-expansion time, so the files must be on disk beside the crate
being compiled. That is a build-time need, which is the hint the design should
take — **a build-time need is met by the build, not by the user.**

The line between the two owners runs through `wit/`: the generated files are
the editor's, generated input that the user neither edits nor commits; the
world file is the user's, and it holds nothing the editor's version could
contradict.

## 3. Keeping the copy current

**The build service refreshes `wit/` immediately before cargo.** The editor
already stands between a plugin's source and the compiler: `build_plugin` is the
single path by which every local source is built (`~/.config/lattice/init`,
every scaffolded plugin, every `require`d git or local tree), and it shells out
to cargo itself. So it writes the canonical package into the source as its first
act, and the component is compiled against the API of the process that will
instantiate it.

`lattice-plugin-loader` takes `lattice-wit` (zero dependencies) as a normal
dependency; the refresh happens *before* the staleness check, and `write_to`
leaves a file already holding the right bytes untouched so a warm boot moves no
mtime and the build cache survives. The scaffolds' copy of `wit/` stays as a
seed so rust-analyzer resolves a fresh `src/lib.rs`; nothing depends on it
staying current.

- **UX:** the failure becomes unreachable for every source the editor builds,
  with no `Cargo.toml` line, no `PATH` lookup and nothing waiting on a publish.
- **Paramount goals:** protects #2 (the ABI a component is compiled against is
  the ABI of the host that will load it, structurally). Costs nothing at #1: one
  directory write in front of a cargo invocation already on `spawn_blocking`.
- **Crate boundary:** no new crate beyond `lattice-wit`, whose surface is the
  point: it depends on *nothing*, so a plugin can target the API without
  pulling the editor in.

**What it costs.** Two lattice builds serving different API generations and
sharing one config home alternately rebuild each other's plugins, because each
reads the other's stamp as stale (§4). That is correct thrash: each editor loads
a component that works. Within one generation they share the artifacts.
A hand-run `cargo build` in a source directory still uses whatever `wit/` is
there; `lattice --wit-sync` is the manual peer, and §4 makes the resulting
artifact stale rather than quietly broken.

**It composes with a declared pin.** A repo built out-of-tree (CI, another
person, no editor in the loop) declares the ABI it targets by taking
`lattice-wit` as a build-dependency whose `build.rs` writes `wit/`. When both are
present the build-dependency *wins*, because `build.rs` runs after the refresh:
a pin the repo declares overrides an ambient one, and §4 makes any mismatch
legible.

### 3.1 The user's files hold no version

A user world sits in the API package's directory with **no `package` line**.
WIT lets one file of a package declare it and the rest omit it, so the world
belongs to whatever version the generated files declare, and an API version
change touches nothing the user wrote. The refresh brings older worlds to this
shape: from each non-generated file that declares a `world`, it removes a
`package lattice:plugin-host@X;` line, once, with an `info!` saying so. A world
declaring a package of its own is not the editor's to edit.

Its seams are named bare (`import config;`, `use types.{event};`). A world in a
package of its own would have to qualify them, and wit-parser resolves a
qualified foreign package only from `wit/deps/`, which would split the user's
world from the API it names.

**The generated files are git-ignored by the refresh.** It writes
`wit/.gitignore` listing every file it generates, and itself; the user's world
is not listed. That same list is what makes pruning safe: a file the previous
list named and the current API lacks is one the editor generated and the API
dropped, so it is deleted rather than mistaken for the user's (and stripped
and folded into the package). A `wit/` written before the list existed prunes
nothing.

`--scaffold-init` and `--scaffold-plugin` seed `wit/` through the same refresh,
and `--wit-sync` runs it too (`sync_wit_package`), so a scaffold, a build and a
repair all leave the same directory.

**Rejected, in the review that chose this:**

- *Fix only the version mismatch* (rewrite the user's `package` line to match):
  keeps forty generated files churning in the user's git and a rebuild on every
  byte; it treats the symptom.
- *The user pins the API in their tree and updates by hand*: a config would
  stay dead after any breaking release until edited, even when it uses nothing
  that changed — wasmtime links by name within a generation, so most of a
  breaking release breaks nothing a given config imports, and the rebuild
  finds the rest.
- *The host serves several generations at once* (§5): the real compatibility
  story for prebuilt components, and post-1.0. It complements this rather than
  replacing it.

**Roles of the other mechanisms, and the one rejected:**

- *`lattice-wit` as the primary mechanism* (plugin build-dependency only):
  right for out-of-tree repos, kept in that role; rejected as the primary
  because it would need a publish gate to be true and expresses nothing the
  loader can act on for in-tree sources.
- *`lattice --wit-sync [DIR]`*: rejected as the primary mechanism because it
  ties a plugin's ABI to whichever `lattice` is on `PATH`, so two editors on one
  machine silently disagree. Kept as the repair path: a dead `init.wasm` cannot
  rebuild itself.
- *Status quo plus a documented `cp`*: rejected; it is what produced the
  failure, and keeping an inferior mechanism because the change is bigger is
  what heuristic #1 forbids.

## 4. Detecting the skew, and repairing it

Syncing at build time fixes *future* builds. It does nothing for an artifact
already on disk, so the loader needs to notice.

The implementation is `crates/lattice-plugin-loader/src/build.rs`; `Stamp` is
the type.

**The API generation is recorded at build time and compared at load.**
`.build-stamp` records what the artifact was built *from* (the source tree, less
the generated `wit/` files) **and what it was built *against***: the plugin API
generation, `lattice_wit::api_generation()` (`0.8`). The generation and not the
exact package, because that is the unit wasmtime links by: an `@0.8.0` import
resolves against an `@0.8.1` definition, and a component imports only what it
uses, so a change within a generation leaves every built artifact loadable
(the version policy in [`releasing.md`](../operations/releasing.md) keeps it
so: an addition bumps the patch, a change the minor).

The stamp used to record `lattice_wit::ABI_FINGERPRINT`, an FNV-1a over every
byte of the package. It rebuilt every plugin on a doc-comment edit, and it
could not tell "may not link" from "cannot". It is still computed, and
`:version` (and `lattice --version --verbose`) still shows it, as an identity for the exact API a binary
carries; it decides nothing.

| State | Behaviour |
|---|---|
| stamp matches on both axes | load the cached artifact; no toolchain invoked |
| source changed | rebuild |
| **API generation differs** | **rebuild from source** (`build_plugin`, via `Stamp::matches`) |
| stamp from an older lattice (no `api:` field) | rebuild once; an unparseable stamp makes no claim |
| generation differs, no rebuild allowed (`pinned: true` on its `require`) | load anyway, `warn!` naming both generations and saying to drop `pinned` |
| generation differs, no source to rebuild from | fails to instantiate — surfaced, see below |

`build_plugin` also calls `refresh_wit_package(source_dir)` before building, so
a plugin that rebuilds picks up the new package without anyone copying files.

The consequence worth stating for planning purposes: **a plugin with source on
the machine heals itself.** `init.rs`, git sources and local directories all
rebuild on the next boot and the user sees nothing but one build's delay. Only
a pinned artifact or a prebuilt `.wasm` with no source is exposed, and both are
loud.

The pinned row loads rather than refuses. A pin exists precisely to say *keep
this build*; if the component cannot link, the load failure names it, and the
warning is already in the log saying why. Trading a silent failure for a
confident refusal is not an improvement.

The stamp answers plugin-vs-host API drift, which wasmtime's built-in AOT cache
key does not.

**The failure surfaces.** A plugin that fails to instantiate is a
user-visible event — the same class as "LSP server attached", not a `debug!`.
It reaches `*messages*` with the plugin named and the reason, and `:plugins`
carries a trailing *Failed to load* section giving the name, the directory, and
the error. A silently-absent plugin is indistinguishable from one that was never
installed, which is precisely why this took a debugging session to find rather
than a glance. The init-boot arm in `install.rs` tells "no init.rs" from "init.rs would not load".

**And there is a repair command.** `lattice --wit-sync [DIR]` runs the build's
refresh on a plugin source's `wit/` and exits without opening the editor — the
manual answer for a source tree whose copy has drifted, and the thing to point
a plugin author at when their component stops loading after an upgrade.

Both surfaces, not one, because they answer different questions: the log says a
thing went wrong just now; `:plugins` answers *"why is org not here?"* asked ten
minutes later, by which time the log has scrolled.

The failure set is held apart from `PluginStatus` rather than as another
`PluginHealth` variant. A failed load has no host-issued id, no granted
capabilities, and no tier that was ever applied; fabricating all three to fit the
shape would put rows in `:plugins` with no plugin behind them, and the view's
row→plugin index mapping would then point at nothing.

## 5. "How does a plugin built against an older `wit/` work?"

**Within a generation it keeps working; across one, pre-1.0, it does not — and
that is a standing decision, not an oversight.** `plugin-host.md` §12: *"the
WIT is unstable until ≥3 real plugins have exercised it. SemVer only
post-1.0."* (design.md §15 Q7.) An addition bumps the package patch and every
built component still links; a change bumps the minor, and a built component
stops linking until it is rebuilt.

So across a generation the question is not *how do we keep it working* but *how
does its breaking stop being silent and manual* — which is §4. A plugin with its
source on the machine rebuilds itself, and only code that used what changed
has to change.

What changes at 1.0 is worth writing down while the reasoning is fresh:

- **The package version is already meaningful.** The WIT package
  (`lattice:plugin-host@X.Y.Z`) and the crates (`lattice-wit`, `lattice-plugin-sdk`,
  `lattice-plugin-sdk-derive`) are versioned together. The minor bumps when a
  change breaks built components: a new arm on a variant plugins send or
  return, or a new field on a record that crosses a signature. A purely
  additive interface or function bumps the patch, so existing components keep
  linking and the version a component was built against says which additions
  it may use. Every bump is recorded in `CHANGELOG.md` under its "Plugin API"
  entry with what changed and the pin to move to; that list is the version
  history, not this document. Post-1.0 a breaking change bumps the major, and
  `lattice-wit = "1.2"` is how a plugin says what it targets.
- **The host can offer more than one.** The Component Model allows a host to
  provide several versions of an interface simultaneously; a plugin built
  against `@1.0` keeps working while the host also serves `@1.1`, until
  support is dropped on a stated policy. That is the real compatibility story
  and it costs a bindgen world and a boundary conversion per supported
  version — which is why it waits for a stable shape rather than paying that
  cost against an ABI still changing weekly.
- **Additivity does not help.** Worth stating so nobody plans around it:
  records are structural in the Component Model, so *adding a field* to a
  record that appears in a crossed signature is a breaking change. There is no
  "just be additive" escape; `transient-context` gaining `args` broke every
  built component exactly that way.

## 6. Decision

**The build-service refresh as the mechanism, a version-free user world beside
it, a declared build-dependency for out-of-tree repos, `--wit-sync` as the
repair, §4 as the safety net.** They answer different questions and the
failures needed all five:

- the **refresh** stops drift for every source the editor builds. Chosen by
  heuristic #1: it expresses the coupling that matters (a component is compiled
  against the host that will load it) at the layer that already owns the
  compiler invocation, and needs no publish gate;
- the **version-free user world** (§3.1) keeps that refresh from ever
  contradicting what the user wrote, and keeps the generated copy out of
  their git. Chosen by heuristic #1 over a hand-maintained pin: the pin would
  make every breaking release a manual edit, including for configs the break
  does not touch;
- the **declared pin** is right where no editor is in the loop, and becomes a
  version pin the day `lattice-wit` publishes;
- **`--wit-sync`** repairs an install that is already broken, including a dead
  `init.wasm` that cannot rebuild anything;
- **§4** makes remaining breakage loud and self-healing where a source exists.

## 7. Paramount-goal alignment

**#2 Extensibility.** The goal at stake throughout. A plugin API that a plugin
cannot reliably obtain, and whose skew is silent, is an extensibility surface
in name only.

**#1 Performance.** Nothing here is on any hot path: a build-time copy, a stamp
comparison at load, a message on failure. Keying staleness on the generation
removes rebuilds that bought nothing, which is boot time a user waited for.

**UX.** A user's config is theirs: upgrading the editor no longer edits it, no
longer breaks its build, and no longer churns their repository.
