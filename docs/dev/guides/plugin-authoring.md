# Plugin authoring guide

How to write a lattice plugin: the toolchain, the WIT package, the lifecycle,
the capability manifest, the per-seam surface, and how to build and test a guest
against the host runtime.

**New here? Start with [Your first plugin](first-plugin.md)**: scaffold, build,
debug, test and ship one, step by step. This guide is the reference you come
back to for the toolchain, the ABI and the manifest.

This is the **how-to** companion to two other docs:

- [`../architecture/plugin-host.md`](../architecture/plugin-host.md) — the design
  fragment: *what* the host is and *why* it is shaped this way (the exercised-trait
  → WIT-mirror spine, the capability/security model, rejected alternatives).
- [`../operations/slice-plans/archive/plugin-host.md`](../operations/slice-plans/archive/plugin-host.md)
  — the slice plan: what landed, in what order.

For the end-user view (installing plugins, the capability model, the
`:plugins` manager), see [`../../user/plugins.md`](../../user/plugins.md).

> **Status — read this first.** The plugin **host runtime**
> (`lattice-plugin-host`) and the editor-side **loader and manager**
> (`lattice-plugin-loader`, `lattice-plugin-manager`) both ship. A running editor
> discovers plugins on disk, builds them from source against its own WIT, and
> loads them; `:plugins` manages them, `:plugin-load` / `:plugin-unload` /
> `:plugin-reload` drive them by hand, and your `init.rs` loads as a
> boot-capability config plugin. Six plugins ship bundled —
> [`auto-pair`](../../../plugins/auto-pair), [`comment`](../../../plugins/comment),
> [`lighthouse`](../../../plugins/lighthouse), [`project`](../../../plugins/project),
> [`refactor`](../../../plugins/refactor) and
> [`treesitter-context`](../../../plugins/treesitter-context) — and the org plugin
> ([`lattice-org-plugin`](https://github.com/dhruvasagar/lattice-org-plugin)) is
> the largest external one. For what is built versus planned, the
> [implementation ledger](../operations/implementation.md) is authoritative.
>
> **Where to go next.** This guide covers the toolchain, the ABI, the manifest
> and the runtime contract. The [patterns guide](plugin-patterns.md) walks
> through building each kind of contribution with code quoted from those
> plugins, and the [plugin-API reference](../reference/plugin-api.md) — generated
> from the WIT — has every signature, type and field.

---

## Toolchain

A plugin is a **WebAssembly Component Model** component targeting WASI
preview 2.

| Piece | Version / value | Notes |
|---|---|---|
| Target | `wasm32-wasip2` | `rustup target add wasm32-wasip2`. The host's `build.rs` warns + skips guest builds if the target is missing; CI installs it. |
| Guest bindings | `wit-bindgen = "0.58"` | Generates the guest-side Rust bindings from the WIT package. |
| Host runtime | `wasmtime = "46"` + `wasmtime-wasi = "46"` | Component Model + WASI preview 2. You only touch this when *testing* a guest against the host. |
| Crate type | `crate-type = ["cdylib"]` | A component, not an rlib. |
| Toolchain isolation | a **standalone `[workspace]`** | A guest must not inherit the host workspace's target/lints/RUSTFLAGS. Keep it a self-contained crate. |

The editor itself builds with Rust 1.94 (`rust-toolchain.toml`; `rust-version =
"1.94"` in the workspace). The published `lattice-wit` and `lattice-plugin-sdk`
crates carry the same `rust-version`, so use 1.94 or newer for a plugin that
depends on them.

Any Component Model language works in principle (Zig, Go, AssemblyScript, …);
the bindings, fixtures, and this guide use Rust.

## The WIT package

The canonical API is the WIT package under [`wit/`](../../../crates/lattice-wit/wit) — the plugin
API *is* WIT, not a Rust crate you link. Each `.wit` file is one seam; `types.wit`
holds the shared record/enum vocabulary; `plugin.wit` defines the lifecycle world
and composes the seam interfaces into per-seam **worlds** (`picker-source-plugin`,
`completion-source-plugin`, `grammar-plugin`, `events-plugin`, …).

Generate guest bindings by pointing `wit-bindgen` at the package and naming the
world you implement:

```rust
wit_bindgen::generate!({
    world: "picker-source-plugin",
    path: "wit",
});
```

`path` is `"wit"` — a directory beside your `Cargo.toml`. The API package in it
you do **not** write by hand and do **not** commit (your own world file is the
one exception: [Which setup to use](#which-setup-to-use)). Where it comes from is the next section,
and it is the single most consequential thing to understand about building
against lattice.

You never hand-write the API surface — browse it with `:describe-plugin-api
<seam>` in the editor, or dump it with `:export-plugin-api markdown` / `json` to
generate scaffolding.

## ABI, versions, and what happens when lattice moves

The question this section answers: **a plugin was built months ago against an
older API. The user upgrades lattice. What happens?**

### Which setup to use

One rule: **the editor that builds your plugin owns its `wit/`; a plugin built
anywhere else pins the generation it targets.** That gives three cases.

**(a) The editor builds your plugin from source** — scaffolded with
`lattice --scaffold-plugin`, or installed from a git or local source. Add **no**
`lattice-wit` dependency. Your `Cargo.toml` depends on `wit-bindgen` (and
`lattice-plugin-sdk` if you want its helpers) and nothing else. Before every
build, `refresh_wit_package` writes the running editor's WIT package into
`wit/`, so what you compile against is always what is about to load you.

What is under `wit/`:

| File | Whose | Commit it? |
|---|---|---|
| `user-plugin.wit` | Yours: the world you implement. It has no `package` line, so it belongs to whichever API version the editor writes beside it, and never needs changing when that moves. The refresh removes a stale `package lattice:plugin-host@X;` line from a world an older scaffold wrote, and touches nothing else of yours. | **Yes** |
| `types.wit`, `plugin.wit`, one file per seam, … | The editor's API package. Rewritten before every build; a file already holding the right bytes is left alone, and a file it wrote that the API has since dropped is deleted. | **No.** |
| `.gitignore` | Written by the refresh: the generated files, and itself. | No (it ignores itself) |

So `wit/` looks after itself in git. Ignore the build output at the top level:

```gitignore
/target
/*.wasm
/.build-stamp
```

(The scaffold seeds `wit/` once so rust-analyzer can resolve your bindings
before the editor has ever built the plugin. A fresh clone of your repo
has none until the editor builds it once or you run `lattice --wit-sync
path/to/plugin`.) A world file named `plugin.wit`, which older scaffolds used,
collides with a file of the package; the editor moves a `plugin.wit` that
declares `world user-plugin` to `user-plugin.wit` the first time it builds.

**(b) You publish a release** — built by your CI, installed with no toolchain.
Add a `lattice-wit` **build-dependency** pinned to the API generation you
target, with the `build.rs` shown under [Where your `wit/` actually comes
from](#where-your-wit-actually-comes-from). That pin is your ABI: it opts you
out of the automatic refresh, and it also lets a plain `cargo build` outside the
editor work. `/wit` is then entirely generated, so ignore all of it; your world
can be inline in `wit_bindgen::generate!` (org's is) or in a file kept outside
`wit/`. The release asset's `api<M>.<m>` name comes from this pin.

**(c) A bundled plugin in this repository** (`plugins/*`). These use neither: they
depend on `lattice-plugin-sdk` by **path** and point `generate!` at the
in-tree package, `path: "../../crates/lattice-wit/wit"`, with no `wit/` of their
own and no `lattice-wit` dependency. That only works inside this checkout, so
copy their *code*, not their manifest.

The case you are in is decided by who runs `cargo`. If the editor does, (a). If
your CI does and users get a binary, (b).

### Three versions, and they are not the same thing

| | What it is | Where it lives |
|---|---|---|
| **The WIT package version** | The ABI identity. `package lattice:plugin-host@0.11.0` at the top of every editor-written `.wit` file. Component Model bakes it into the interface names your component imports. Its `major.minor` is the **generation**: a component importing `@0.11.0` links in an editor serving `@0.11.3`, never in one serving `@0.12.0`. A patch adds to the API; a minor changes it. | `crates/lattice-wit/wit/*.wit` |
| **The `lattice-wit` crate version** | The delivery vehicle — the crate that carries those files to you. Versioned independently of the editor, because the ABI does not change every time the editor does. | `crates/lattice-wit/Cargo.toml` |
| **The editor version** | `lattice --version`. Says nothing directly about the ABI. | `[workspace.package]` |

A plugin does not "target lattice 0.9". It targets an ABI generation.

### Plugins ship as source — and, if you publish one, as a release

The plugin manager's first route is unusual enough to state plainly: **for a
`require`d git or local source it clones the plugin and compiles it on the
machine it will run on.** For that route the upgrade question is not "does this
old binary still run" — it is "does this source still compile, and against
which WIT".

The second route is a **release**: a user who `require_release`s your plugin
gets a component you built and published, for their editor's plugin API
generation, without a Rust toolchain — see [Publishing a
release](#publishing-a-release). It is checked against its published
checksum and its embedded manifest before it is installed.

Rebuilds are cached on a `.build-stamp` recording two things
(`lattice-plugin-loader/src/build.rs`):

- `source` — the plugin's source tree, less the API files the editor writes
  into `wit/`;
- `api` — the plugin API generation (`0.9`) **the running editor serves**.

A stamp matching on *both* short-circuits to a pure load, so a warm boot with
nothing changed invokes no toolchain — a machine without Rust installed still
boots every already-built plugin. Either differing forces a rebuild.

The `api` half is not symmetry. A source that did not change, compiled against
an API generation that did, looks current under a source-only stamp: it gets
loaded, fails to instantiate, and says nothing. It is the generation and not the
exact package because a component links across a whole generation: an editor
upgrade that only adds to the API rebuilds nothing.

### Where your `wit/` actually comes from

Two writers, and the order decides the outcome:

1. **The loader refreshes it before cargo runs.** `refresh_wit_package` writes
   the running editor's WIT into your source directory. Not the `lattice` that
   happens to be on `PATH` — *the process that is about to instantiate your
   component*. Left alone, this keeps every plugin automatically current: a new
   API generation means a forced rebuild, and a component built against the
   WIT it is about to be loaded by.

2. **Your `lattice-wit` build-dependency overwrites it, and wins**, because
   `build.rs` runs after the loader's refresh.

That second point is the one to internalise:

> **Declaring a `lattice-wit` build-dependency opts you OUT of automatic ABI
> tracking.** A pin your repo declares deliberately overrides the ambient
> refresh.

You still want it, because without it `cargo build` outside the editor has no
`wit/` at all and cannot compile. The cost is that the version you pin is the
ABI you get, including when the editor has moved on.

```toml
[build-dependencies]
lattice-wit = "0.11"      # this pin IS your ABI generation
```

```rust
// build.rs
fn main() {
    lattice_wit::write_to("wit").expect("write the lattice WIT API package");
}
```

Add `/wit` to `.gitignore`: with this pin the whole directory is generated.
Committing it is how a copy drifts behind the editor: it happened here, three
ABI changes in one day, and the only symptom was a plugin that silently
stopped loading. (An editor-built plugin without the pin keeps its own
`wit/user-plugin.wit`; see [Which setup to use](#which-setup-to-use).)

### So: old plugin, new editor

Follow it through. Your plugin pins `lattice-wit = "0.1"`; the user upgrades to
an editor whose WIT has moved to `0.2`.

1. The editor's API generation changed, so your stamp no longer matches and
   the manager rebuilds you. Good.
2. The loader refreshes `wit/` to the editor's 0.2 package. Then your `build.rs`
   overwrites it back to 0.1, because your pin wins.
3. You compile cleanly — against 0.1 — and your component imports
   `lattice:plugin-host/…@0.1.0`.
4. The host provides `@0.2.0`. The names do not match, and instantiation fails.

The editor does not hide this: the failed load reaches `*messages*` and the
*Failed to load* section of `:plugins`, naming the plugin and the reason.

**A rebuild does not fix a generation mismatch.** Rebuilding against a pin
produces the same mismatched component. The fixes are yours to make:

- **bump the pin** — `lattice-wit = "0.2"`, fix whatever the compiler now
  objects to, release;
- **or drop the pin** and let the loader's refresh keep you current, accepting
  that a standalone `cargo build` then needs the editor to have run once.

### Upgrading across an API bump

When a release's CHANGELOG has a **Plugin API** entry marked breaking:

1. **Read that entry.** It names what changed (a type, a signature, a new
   seam) and what to pass or rename.
2. **Bump the pin, if you have one.** Case (b): `lattice-wit = "0.11"`. Update
   `lattice-plugin-sdk` the same way; the three crates share one version, and
   its `major.minor` is the ABI generation.
3. **If the editor builds you, there is nothing to do but rebuild**, and that
   happens by itself: the API generation is part of the build stamp, so an
   editor serving a new one forces a rebuild on the next start (or press `b`
   on your row in `:plugins`).
4. **Fix the compile errors.** A changed type or signature stops the build,
   which is the good case. An additive change (a new seam or function) needs
   no code change.
5. **If `wit/` is stale or `init.rs` will not load**, run
   `lattice --wit-sync` (or `lattice --wit-sync path/to/plugin`), then
   restart. It rewrites `wit/` from the editor you are running and does not
   build. It leaves your world file (`init.wit`, `user-plugin.wit`) without
   an API version, as a build does, so there is nothing to move by hand.
6. **Raise `min_lattice`** in your manifest to the first editor that speaks the
   generation you now target (table below), so an older editor refuses you by
   name instead of failing to instantiate.
7. **A release needs a new asset** for the new generation. See
   [Supporting two API generations](#supporting-two-api-generations) if you
   still serve the old one.

### Which editor speaks which API

An editor runs one plugin API generation, the `major.minor` of its
`lattice-wit` crate. From the CHANGELOG's **Plugin API** entries:

| Plugin API | First lattice release | Breaking? |
|---|---|---|
| 0.2.0 | 0.9.7 | |
| 0.3.0 | 0.9.8 | |
| 0.4.0 | 0.9.12 | yes |
| 0.5.0 | 0.10.1 | yes |
| 0.6.0 | 0.10.3 | yes |
| 0.7.0 | 0.10.4 | yes |
| 0.7.1 | 0.10.6 | no: same generation as 0.7.0 |
| 0.8.0 | 0.10.10 | yes |
| 0.9.0 | 0.10.12 | yes |

A patch (`0.7.1`) is a packaging or additive change to the crates and is not a
new generation; plugins built for `0.7` keep loading. `lattice --version` shows
the editor; `lattice-wit`'s `Cargo.toml` shows its generation.

### Integration tests that boot a real editor

Everything above concerns the **component**, whose dependencies are
`lattice-wit` and `lattice-plugin-sdk` from crates.io and nothing else. Tests
that drive a *running editor* — boot one, load your component through the
loader, dispatch chords — are a different problem, because they need the host
crates, and those are not published.

**Put them in a separate package.** Cargo resolves `[dev-dependencies]` as part
of the BUILD graph, not just the test graph, so a dev-dependency that cannot
resolve stops `cargo build --release --target wasm32-wasip2` — the command the
plugin manager runs on boot. Test-only dependencies in your component's
manifest therefore gate every user's install. `lattice-org-plugin` shipped that
way for months and could only be built on its author's laptop.

Give the test package its own `[workspace]` and exclude it from the root, so
the component's resolution never reaches it:

```toml
# integration/Cargo.toml
[dev-dependencies]
lattice-host = { path = "../../lattice/crates/lattice-host" }
# ...

[workspace]
```

```toml
# the component's Cargo.toml
[workspace]
exclude = ["integration"]
```

Two ways to name the host crates from there, and the trade is not obvious:

**Path dependencies to a sibling checkout** — what org does. Nothing extra on
disk, and editing lattice and your plugin together just works. The cost is that
running the tests requires that checkout, so contributors clone two repos.

**Git dependencies** — `{ git = "https://github.com/dhruvasagar/lattice" }`.
The tests then run from a bare clone of your plugin alone, which is friendlier
for CI and for a contributor who only wants to run them once. Cargo clones the
repo once and locks every crate to one commit, so it stays reproducible.

The cost is disk, and it is larger than it looks. Measured on lattice at
`32514ad`: a 194 MB bare repository under `~/.cargo/git/db/`, plus **~2 GB per
revision** under `~/.cargo/git/checkouts/`. The bulk is not source — the
plugin-host's `build.rs` compiles its guest fixtures into `target/` directories
*inside the source tree*, so a git checkout of lattice accumulates two
gigabytes of build output that cargo never prunes, once per revision your lock
has pointed at.

So: paths if you already keep a lattice checkout, git if you would rather trade
disk for not needing one. Neither belongs in the component's own manifest.

### One number: the crate version IS the ABI generation

The three published crates — `lattice-wit`, `lattice-plugin-sdk` and
`lattice-plugin-sdk-derive` — share one version, and its `major.minor` is
always the WIT package's `major.minor`:

```
lattice-wit = "0.2"   ⟺   package lattice:plugin-host@0.2.x
```

So the dependency line answers "which ABI generation am I compiled against"
without you looking anywhere else. Patch is the crates' own, which means a
packaging fix ships as `0.2.1` without pretending to be an ABI change.

This is why these crates are not `version.workspace = true`: the editor's
version cannot answer that question, because the ABI does not move when the
editor does.

`the_crate_versions_track_the_wit_package_version` enforces all of it —
that the crates agree with each other, that their `major.minor` matches the
package, and that all 35 `.wit` files of the published package declare the *same* package version (the `wit/` directory holds 39; `build.rs` leaves out the
four fixture and example worlds, `auto-pair.wit` and the three `*-fixture.wit`
files, which are not part of the package). That
last check has no version rule behind it; it is there because one file drifting
produces a package that fails to parse or links only half its interfaces, and
nothing else would notice.

### What "0.x" promises, which is not much

The WIT is pre-1.0 and `plugin-host.md` §12 is explicit: **SemVer applies only
post-1.0**, and the ABI-freeze policy is a deferred design fragment. Under
Cargo's 0.x rules a `0.1 → 0.2` bump is allowed to break, and it will be used
that way.

What publishing `lattice-wit` buys is not stability — it is the ability to
*name* a generation instead of pointing at a directory in somebody's checkout,
and to be told when you are behind. Before it, the only way to express "this
plugin targets that API" was a filesystem path, which is why the reference org
plugin built on exactly one machine.

Concretely, expect:

- **Additive changes** — a new seam, a new function on an existing interface —
  to leave your plugin compiling and loading. You import only what you use.
- **A changed signature, a renamed record field, a removed function** to break
  you at compile time, which is the good case: you get a compiler error and not
  a plugin that loads and misbehaves.
- **A WIT package version bump** to break you at instantiation, which is the
  case the fingerprint warning exists to explain.

The editor runs **one ABI generation at a time**. There is no compatibility
shim and no side-by-side generation support; if that changes, it lands as the
§12 fragment and this section changes with it.

## Publishing a release

Users without a Rust toolchain install a plugin from its GitHub release with
`require_release` — see [installing plugins](../../user/plugins.md#installing-plugins-from-init-rs)
for their side. What a release must be, and how to make one.

### What the installer accepts

A release asset is **one component** named `<id>-<version>-api<M>.<m>.wasm`,
with a `<same name>.sha256` beside it whose first word is the asset's hex
SHA-256. The installer:

1. picks the asset whose `api<M>.<m>` is the editor's own plugin API
   generation — the `major.minor` of `lattice-wit` (0.8 for lattice 0.10.10 and 0.10.11, 0.9 for 0.10.12 and later);
2. downloads the `.sha256`, then the asset, and refuses a mismatch — or a
   mismatch with the user's own `sha256` pin;
3. reads the component's embedded `lattice-manifest` section and refuses one
   that has none, or whose `id` is not the `name` the user asked for;
4. only then replaces the installed copy.

A user's `version: None` takes the newest release that is **not a draft or a
prerelease** and has an asset for their generation — releases the API lists
newest first, so publish in version order. A prerelease is installable only
by naming its tag. A release is fixed once published: an installed tag is
never downloaded again, and a user who pinned its bytes refuses new ones. To
fix a release, publish a new version.

### Making one

1. **Embed the manifest** with `lattice_plugin_sdk::manifest!`
   ([above](#manifest-world-and-entry-points)), and declare
   [`min_lattice`](#manifest-world-and-entry-points) — `"0.9.11"` or later, since `require_release`
   and embedded manifests are new there. An older editor then refuses your
   plugin by name instead of failing on it.
2. **Add a release workflow** that calls lattice's reusable one:

   ```yaml
   # .github/workflows/release.yml
   on:
     push:
       tags: ['v*']
   jobs:
     ci:
       uses: ./.github/workflows/ci.yml   # your CI; add `workflow_call:` to its `on:`
       secrets: inherit
     release:
       needs: ci                          # publish only if CI passes on the tag
       uses: dhruvasagar/lattice/.github/workflows/plugin-release.yml@main
       permissions:
         contents: write
       # with:
       #   plugin-dir: crates/my-plugin   # if the plugin is not at the repo root
       #   lattice-ref: v0.10.9           # pin the build script to a lattice release
   ```

   `needs: ci` is what keeps a red build from being published: the tag push
   and your branch's CI otherwise run unconnected. If your CI's
   `concurrency` group uses `github.workflow`, give it a fixed prefix
   (`ci-${{ github.workflow }}-${{ github.ref }}`) — called from here that
   is the *caller's* name, and a group shared with the release deadlocks.

3. **Tag `vX.Y.Z`, where `X.Y.Z` is your crate's version**, and push the tag.
   The workflow checks the two agree, builds with lattice's
   `scripts/build-plugin.sh`, and creates the release with the two files
   attached. An annotated tag's message becomes the release notes — write
   your changelog section there (`git tag -a v0.2.0 -F notes.md`).

`scripts/build-plugin.sh` is the whole recipe, and it runs anywhere you have
a lattice checkout, cargo and the `wasm32-wasip2` target:

```bash
lattice/scripts/build-plugin.sh path/to/my-plugin dist/
# dist/my-plugin-0.2.0-api0.9.wasm
# dist/my-plugin-0.2.0-api0.9.wasm.sha256
```

It refuses a build that does not carry its manifest, and takes the API
generation from your `Cargo.lock`'s `lattice-wit` — never from a hand-written
value, because that number is what decides which editors install the asset.

**To try the exact artifact before you tag**, copy it to
`~/.config/lattice/plugins/<id>/<id>.wasm` and start lattice: a directory
holding a component with an embedded manifest is a complete plugin. A
`require_release` of the same plugin later replaces it.

### Supporting two API generations

When lattice moves to a new plugin API generation, users on the older editor
keep installing the newest release that has a build for *their* generation.
To serve both from one release, build it twice — once locked to each
`lattice-wit` (say, on a branch held at the older one) — and attach both
assets and their `.sha256` files to the same release (`gh release upload`).
Each editor takes its own and ignores the other.

## Manifest, world and entry points

A plugin's **manifest** declares its identity and asks for capabilities;
nothing in it is executed. It lives inside the component — the `.wasm` is the
whole plugin — written with the SDK's `manifest!` at the crate root:

```rust
lattice_plugin_sdk::manifest!(
    r#"
    id = "my-plugin"
    provides = ["grammar", "config"]
    capabilities = ["fs:write:{my-plugin.directory|~/notes}"]
    min_lattice = "0.9.11"
    "#
);
```

The same TOML can instead sit beside the component as `plugin.toml`, which is
what every editor before 0.9.11 reads; when both exist the embedded one wins.
A malformed manifest is a typed error — the host logs it, lists it under
*Failed to load* in `:plugins`, and skips the plugin, never panics.

<!-- manifest -->
```toml
id = "my-plugin"                         # required; keys the plugin's data dir
doc = "One line shown by :describe-plugin."
provides = ["grammar", "modes", "config", "help"]   # the seams it implements
capabilities = [                         # OS + editor powers it requests
    "fs:read:~/notes",                   #   read under a fixed path prefix
    "fs:write:{my-plugin.directory|~/notes}",  # write where an option says
    "state:write",                       #   the plugin-private key/value store
    "grammar:chord",                     #   bind an operator's chord
]
editor_capabilities = ["tree-sitter"]    # subsystems a declared mode needs
default_modes = ["my-plugin-mode"]       # on by default, gated by my-plugin.enabled
exported_commands = ["my-plugin-open"]   # commands OTHER plugins may name
requires = ["org"]                       # plugins that must load first
min_lattice = "0.9.11"                   # oldest editor that can load it
version = "0.1.0"                        # this release, shown in :plugins
```

| Key | Meaning |
|---|---|
| `id` | Required. A single safe path component; keys the per-plugin data directory. |
| `doc` | Shown by `:describe-plugin`. |
| `provides` | The seams the component implements — which of the loader's per-seam paths it drives. Empty means a lifecycle-only component (the base `plugin` world, as `init.rs` is). |
| `capabilities` | `fs:read:<prefix>`, `fs:write:<prefix>`, `net:http:<host>`, `proc:spawn` (bundled plugins only), `proc:spawn:{<option>[:<field>]}` (any tier; see below), `state:write` (the plugin store), `grammar:chord` (bind an operator's chord). Deny-by-default: the grant is the intersection of the request and the trust tier. |
| `editor_capabilities` | `buffer-uri`, `lsp`, `tree-sitter`, `folds`, `writable`, `diagnostics` — what a mode the plugin declares requires of the buffers it activates on. |
| `default_modes` / `default_mode` | Minor modes enabled by default. The loader registers a `<id>.enabled` option that gates them; either spelling works. |
| `mode_gates` | A default mode the user may turn off on its own: `mode_gates = { "my-plugin-extra-mode" = "my-plugin.extra.enabled" }`. The mode is on only while `<id>.enabled` and its option are both true. The option must be the plugin's own, and the mode one of `default_modes`; the loader registers the option (default true) if the plugin does not. Needs `min_lattice = "0.10.3"`. |
| `exported_commands` | The plugin's commands that other plugins may name for the editor to run (an action, a picker row, a prompt, a menu row). A plugin's commands are its own by default: another plugin naming one is refused, since it would run with your whole authority. List a command here when it is safe to be called from outside, as an interface. Your own plugin needs nothing to name its own commands, from any of its seams. An older editor ignores the key and has no such rule. |
| `requires` | Plugins, by id, that must be loaded before this one. A plugin whose requirements are not loaded waits, shown in `:plugins` as *waiting for `org`*, and loads as soon as they are, whatever order the plugins were declared or found in. Unloading a required plugin unloads its dependents first and keeps them waiting, so reloading it brings them back. Two plugins that require each other are both refused, named as a cycle. Ids only, not versions. An editor that predates the key ignores it and loads in plain order, so pair it with a `min_lattice` naming a release that has it. |
| `version` | This release of the plugin, shown in `:plugins`' VERSION column: one line, at most 32 characters. The editor only shows it, never compares it. In Rust, keep it the crate's own: `manifest!(concat!("version = \"", env!("CARGO_PKG_VERSION"), "\"\n", r#"…"#))`, as `--scaffold-plugin` writes. Without it `:plugins` shows a release install's tag, or `—`. An older editor ignores the key. |
| `min_lattice` | The oldest editor version that can load this plugin, `"major.minor.patch"`. An older editor refuses it by name (*"my-plugin needs lattice ≥ 0.9.11; this is 0.9.9"*). Declare `0.9.11` or later if the manifest is embedded or a grant names an option — earlier editors understand neither. |

The manifest above is parsed by the real parser in a test
(`lattice-plugin-host/tests/documented_manifests_parse.rs`), so every key and
capability form on this page is one the loader accepts.

### A grant that follows an option

A path in a grant is the *user's* path, not the plugin's: where their notes
are, where their project lives. So a filesystem grant may name one of the
plugin's own options instead of a fixed path, with the default the plugin
ships:

    fs:write:{my-plugin.directory|~/notes}

The plugin may write under whatever `my-plugin.directory` is set to; until the
user sets it, under `~/notes`. Setting the option — which the user does anyway,
so the plugin knows where to look — is the grant. The rules:

- **Only `fs:read`, `fs:write` and `proc:spawn`.** The first two take a path; `proc:spawn` takes the option form below.
- **The option must be the plugin's own** (`<id>.…`). Naming another plugin's
  option is a manifest error.
- **Register the option with the same default.** Grants are fixed before your
  `register-options` runs, so the template carries the default; if the two
  disagree the loader warns, because the plugin would look in one place and
  be allowed another.
- **The plugin reloads when the value moves.** A grant becomes the instance's
  pre-opened directories, so a new path needs a new instance. Your stored
  state (`state:write`) survives; anything only in memory does not.
- **The plugin cannot set the option itself.** `set-option` on an option a
  grant follows is refused — otherwise a plugin could widen its own grant to
  `/`. The user's `init.rs` may set it; it is the user's configuration.
- **An empty value grants nothing**, which is how a user switches the access
  off without uninstalling.

Users see the resolved path and where it came from in `:plugins`
(`fs:write ~/work/notes (my-plugin.directory)`), and a write refused for
falling outside it names the option to change.

A process grant follows an option the same way, but names programs, not a path:

    proc:spawn:{my-plugin.languages:command}

The plugin may spawn exactly the programs the option names. `{opt:field}` reads
`field` from each record of a list-of-records option; `{opt}` reads a list of
strings (or one string). A colon, not a dot, separates the field because
option names already contain dots. There is no `|default`: a process grant the
user never configured permits nothing. Unlike plain `proc:spawn` it is granted
at either trust tier, because what it permits is what the user wrote and the
plugin cannot set the option itself.

### The embedded manifest, for other languages

`manifest!` is Rust convenience over a contract any toolchain can meet: a wasm
**custom section** named `lattice-manifest` whose payload is the manifest's
UTF-8 TOML, in the schema above. The loader finds it either at the
component's top level or inside the component's core module (where a Rust
`#[link_section]` static lands), reads it without instantiating anything, and
parses it with the same parser as `plugin.toml`. A section that is not UTF-8,
or does not parse, is a named load error. There is one manifest per
component; the first section found is the one used.

**The world** decides what the component imports and exports; the
[worlds page](../reference/plugin-api/worlds.md) lists them all. A plugin
contributing to several seams declares its own world that composes the
per-seam ones — `comment-plugin`, `auto-pair-plugin` and `project-plugin` are
worked examples in `crates/lattice-wit/wit/`, and an external plugin can do
the same locally with WIT `include` (the `language-guest` fixture shows how).

**Entry points** are the `register-*` functions a world exports. The host
calls each once at load; inside them the plugin calls host imports to declare
what it contributes. The [patterns guide](plugin-patterns.md) shows each one
end to end.

## Choosing a seam

The [reference index](../reference/plugin-api.md) lists every seam
with its direction and capability; it is generated from the WIT and cannot be
out of date. What it cannot tell you is which seam a goal needs:

| You want to… | Seam | Pattern |
|---|---|---|
| add an operator, motion, text object, action or ex-command | `grammar` + `grammar-callbacks` | [operator](plugin-patterns.md#an-operator), [action](plugin-patterns.md#an-action-bound-to-keys), [motion / text object](plugin-patterns.md#a-motion-or-a-text-object), [ex-command](plugin-patterns.md#an-ex-command) |
| own a mode, its keymap and its options | `modes`, `config`, `keymap` | [mode + options](plugin-patterns.md#a-mode-that-owns-your-surface-and-its-options) |
| make a mode's buffers forms (`:w` submits, `C-c C-k` discards), or say what `gr` and `<Tab>` run in them | `modes`: the `form`, `refresh-action` and `fold-toggle-action` fields of `mode-declaration` | reference: [`modes`](../reference/plugin-api/modes.md); what a user sees: [forms](../../user/form-mode.md) |
| switch other minor modes on with a mode, and off when it goes | `modes`: the `implies` field of `mode-declaration` | reference: [`modes`](../reference/plugin-api/modes.md); what a user sees: [modes](../../user/modes.md) |
| contribute a picker | `picker-registry` + `picker-source` | [picker](plugin-patterns.md#a-picker) |
| react to editor events, timers, file changes | `events`, `host-services` | [events](plugin-patterns.md#reacting-to-events-and-time) |
| read buffer text or the syntax tree | `buffer`, `tree-sitter` | [buffer + tree](plugin-patterns.md#reading-the-buffer-and-the-syntax-tree) |
| remember state between sessions | `host-services` (store) | [state](plugin-patterns.md#remembering-state-across-restarts) |
| ship `:help` pages, log to the trace | `help`, `logging` | [help + logging](plugin-patterns.md#shipping-help-and-logging) |
| add a completion source | `completion-source` | reference: [`completion-source`](../reference/plugin-api/completion-source.md) |
| add gutter signs or decorations | `signs`, `decorations` | reference: [`signs`](../reference/plugin-api/signs.md), [`decorations`](../reference/plugin-api/decorations.md) |
| add a language (grammar + queries) | `language` | reference: [`language`](../reference/plugin-api/language.md) |
| add a dashboard section, a transient menu, a multibuffer view | `dashboard`, `transient-source`, `multibuffer-view-source` | reference pages of those seams |
| teach lattice a build tool's error format | `error-parser` | reference: [`error-parser`](../reference/plugin-api/error-parser.md) |

In the editor, `:describe-plugin-api <seam>` shows the same reference and
`:export-plugin-api` dumps it as Markdown.

> **Reading a file from a grammar action: use `read-file`, not `std::fs`.**
> Grammar actions (motions, operators, text objects, `register-action` bodies,
> ex-commands) run on a **synchronous** linker so the host can call them on the
> dispatch thread. `wasmtime-wasi`'s sync filesystem shim blocks on a runtime
> internally, and that thread is already inside one — so `std::fs::read_to_string`
> in an action does not read a file, it **panics and takes your plugin down**.
> `host-services.read-file` is a host-side read gated on the same `fs:` grant,
> and it works from every seam.
>
> Async seams — `picker-source`, `completion-source`, `transient-source` — run on
> the async linker and may use `std::fs` directly. The distinction is invisible
> until it panics, so when in doubt use `read-file`.

A `completion-source` need not set a candidate's `source`: the host names every
row your source returns with your spec's `id`, whatever you write there. Your
spec's priority is what ranks the rows, and the popup labels them by that id.

### Sync or async, and why it matters

Most seams are async and off the keystroke path. **Three are synchronous**,
each for its own reason, and they share one linker:

- `grammar` — a plugin motion must resolve synchronously so it composes with
  its operator (`d` + plugin-motion) and keeps dot-repeat and macros
  synchronous.
- `error-parser` — parsing one line is a pure function of the line plus
  pending state, called in arrival order by a single reader. An async call per
  line would buy nothing and cost a suspend per line of build output.
- `dashboard` — `render-section` runs inside the compositor, which is building
  a page that is about to paint.

All three carry the Reflex-class fuel budget rather than the generous
lifecycle default, and **all three re-arm that budget per call** — fuel is
spent per call, so a seam invoked repeatedly must re-arm or it works for a
while and then traps permanently.

The grammar `apply` runs through a sync trampoline under that budget
(~10M fuel / 50 epoch ticks; measured ~340 ns release round-trip). **The
renderer itself never calls WASM** — that invariant is absolute, and it is why
`dashboard`'s render is on the *compositor* (which builds content) rather than
in a paint path.

## Shipping a language, help pages and a dashboard section

Three seams have a rule you will not guess from their signatures.

### A language

A plugin that provides the `language` seam hands over a grammar and its queries
once, at load. After that the language behaves like a built-in one: files
select it by extension, it highlights, folds and reparses incrementally, and
unloading the plugin takes it away.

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

The non-obvious half is the grammar. It must be a tree-sitter grammar compiled
to WebAssembly, and it is *your* build artefact, not the editor's:

```sh
tree-sitter build --wasm            # the upstream tool (needs emscripten or docker)
scripts/build-wasm-grammar.sh org path/to/grammar/src   # lattice's, needs only clang + rustup
```

`include_bytes!` the result, as `help` does with its markdown. The grammar
travels with the plugin and disappears with it.

- **Queries compile when the plugin loads**, not on first use. A typo in
  `folds.scm` fails the language at load with the file named, rather than
  quietly meaning "folding does nothing here".
- **A failed language costs only itself.** The rest of your plugin and your
  other languages stay registered.
- **You cannot replace a built-in language.** Registering `rust` is refused.
  Claiming a built-in *extension* is allowed but never wins: the built-in
  table is consulted first.
- If the grammar's entry point does not match the language name (lattice's
  `sql` rides `tree-sitter-sequel`, which exports `tree_sitter_sequel`), set
  `grammar-name` to the grammar's name and leave `name` as what users type.

[`lattice-org-plugin`](https://github.com/dhruvasagar/lattice-org-plugin) is a
complete worked example, in a separate repository: a language, four modes, an
editing grammar, the agenda and org-roam, with nothing in lattice's tree.

### Help pages

There is no docs directory. Compile your markdown into the component with
`include_str!` and hand it to the editor once, at load:

```rust
fn register_help_topics() {
    // `:help fugitive`: an empty name means the bare plugin id.
    let _ = register_topic("", "Git from inside lattice.",
                           include_str!("../doc/index.md"), &[]);
    // `:help fugitive.status`
    let _ = register_topic("status", "The status buffer.",
                           include_str!("../doc/status.md"), &[]);
}
```

- **Topic names are namespaced for you**, with the id the editor read from your
  manifest, never one you pass. You cannot shadow a built-in page or collide
  with another plugin.
- **Docs have the plugin's lifetime.** Uninstalling removes the pages, and a
  plugin that failed to load leaves none behind.
- `related-commands` takes substring patterns matched against command names;
  `:describe-command` uses them to link back to your page.

### A dashboard section

The reverse of `help`: you declare section ids once at load, and the editor
calls you back **every time the page composes**, passing the pane width,
whether Nerd Font glyphs are available and the editor version. A section can
therefore show live state.

- Return promptly: the call is budgeted, and a section that overruns or
  crashes renders nothing while the rest of the page composes.
- Section ids are **not** namespaced. Registering `getting-started` replaces
  the built-in section of that name, and unloading your plugin puts it back.
- If you draw icons, honour the `nerd-fonts` flag and keep both glyphs the same
  display width, or the columns shift when the user turns Nerd Font icons on
  or off.

## The runtime contract you author against

- **Capabilities are deny-by-default.** You get the *intersection* of what you
  request and what your trust tier allows. With no grant, no filesystem at all;
  with a grant, only `/data` (your private, always-writable data dir) plus your
  declared `fs` prefixes. `proc:spawn` is bundled-only.
- **Fuel + epoch budget.** Every call is bounded by a fuel cap and a wall-clock
  epoch deadline. Don't assume unbounded loops complete — a runaway call is
  trapped. Budgets are per-seam and re-armed per call (a fresh allowance each
  time), not a shared pool.
- **Traps quarantine you.** Out of fuel, past deadline, panic, or an OOB access
  → your instance is quarantined: one `PluginCrashed` event fires and every later
  call short-circuits. Fail gracefully; return errors as values (the WIT
  functions return `result<_, string>`), don't trap.

See [`../../user/plugins.md`](../../user/plugins.md#the-security-model) for the
model at a glance and [`../architecture/plugin-host.md`](../architecture/plugin-host.md)
for the full rationale (the audit doc covers the load-bearing invariants).

## Start from a real plugin

The bundled plugins are small, complete and built by CI against the current
WIT — the best templates there are:

| Plugin | Shows |
|---|---|
| [`comment`](../../../plugins/comment) | an operator with its own chord, a mode, an option, a help page — the smallest complete plugin |
| [`auto-pair`](../../../plugins/auto-pair) | actions that decline to fall through, reading options per call, tree-sitter scoping |
| [`project`](../../../plugins/project) | pickers, transient menus, ex-commands, events, the persistent store, structured options |
| [`treesitter-context`](../../../plugins/treesitter-context) | a context producer driven by compiled tree-sitter queries |
| [`lighthouse`](../../../plugins/lighthouse) | a bundled plugin that downloads and manages external programs: `net:http` and `proc:spawn` grants, ex-commands, events, a bundled registry |
| [`refactor`](../../../plugins/refactor) | operators driven by the tree-sitter parse, the language server's code actions with a native fallback, buffer-scoped options |

## Building + testing a guest

Out-of-tree, test pure logic with plain `cargo test` on the host target
([Testing](first-plugin.md#testing)), and test against a running editor from a separate package — see
[Integration tests that boot a real editor](#integration-tests-that-boot-a-real-editor).

In-tree, the host crate's [`build.rs`](../../../crates/lattice-plugin-host/build.rs)
builds every guest under `crates/lattice-plugin-host/tests/fixtures/` and
`plugins/` to a component (stripping inherited target/RUSTFLAGS so the
standalone guest workspace compiles cleanly for `wasm32-wasip2`) and exposes
each artifact's path as an env var (`COMMENT_PLUGIN_WASM`, …). A guest that
fails to compile fails the build when the wasm target is installed, as it is
in CI. Drive one from a test through the host API:

```rust
let host = PluginHost::new()?;                        // or with_dirs(...) for cache/data
let component = host.compile(&std::fs::read(env!("COMMENT_PLUGIN_WASM"))?)?;
let manifest = PluginManifest::new("my-plugin", requested_caps, editor_caps);
let plugin = host
    .instantiate_plugin(&component, &manifest, TrustTier::Bundled, budget)
    .await?;
// then the per-seam path, e.g. host.spawn_picker_source(...).await
```

Every seam has its own `spawn_*` (async seams) or `instantiate_grammar_plugin`
(the sync grammar seam); the fixtures' tests are the working examples. Ship
happy-path **and** failure-mode tests — trap isolation, denied capabilities,
malformed input — as every seam in the tree does.
