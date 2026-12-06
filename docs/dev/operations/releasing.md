# Cutting a release

The release pipeline (`.github/workflows/release.yml`) is driven by `v*` tags.
Design: `docs/dev/architecture/release-pipeline.md`.

## Steps

1. **Write the changelog entry.** Add a `## X.Y.Z — YYYY-MM-DD` section at the
   top of `CHANGELOG.md`, in theme-grouped prose (see the 0.9.0 entry). This
   is not optional bookkeeping: it becomes the annotated tag's message *and*
   the GitHub Release body. Notes kept under `## Unreleased` as the work
   landed count: `scripts/release.sh` retitles that section with the version
   and the date and carries on. With neither section written, it inserts a
   dated stub and stops.
2. **Cut it.**
   ```bash
   scripts/release.sh              # last release, Cargo.toml, and what each bump gives
   scripts/release.sh minor --dry-run
   scripts/release.sh minor        # 0.9.0 -> 0.10.0
   ```
   Bumps count from the **last release** (the highest `vX.Y.Z` tag), not from
   `Cargo.toml`. When `Cargo.toml` was bumped ahead of a release — a plugin's
   `min_lattice` naming the editor before it ships — `patch` releases that
   version as is rather than skipping past it (0.9.9 → 0.9.11 happened that
   way). A bump that would lower `Cargo.toml`, or name a version already
   released, is refused with the command that does what you meant.
   The script checks you are on `main`, clean (bar `CHANGELOG.md`) and in sync
   with `origin/main`; that the tag is free locally and on the remote; and that
   the changelog section exists and is not still the stub. Then it rewrites the
   one `[workspace.package] version` line, runs `cargo update --workspace` so
   `Cargo.lock`'s member entries follow, commits `chore(release): vX.Y.Z` from
   explicit paths, and creates the annotated tag.
3. **Push.** The script never pushes — it prints the line. Pushing the tag is
   what publishes:
   ```bash
   git push origin main && git push origin v0.10.0
   ```
   To undo before pushing: `git tag -d v0.10.0 && git reset --hard HEAD~1`.
4. The pipeline builds 6 platform legs, packages TUI + GUI archives, Linux
   AppImage/.deb, a source archive, `SHA256SUMS`, attests provenance, and
   creates the GitHub Release — **only if the full CI passes on the tagged
   commit**. The release runs `ci.yml` itself beside the builds; a red CI
   means no release, and the tag is fixed forward with a new patch release.
   That run is the release commit's only CI: its push to `main` skips every
   `ci.yml` job, rather than test the same commit twice.

### Why a script rather than `cargo-release`

38 of the 41 crates are `version.workspace = true`, so the multi-crate version
interdependence that `cargo-release` and `release-plz` exist to solve barely
arises here. What *is* worth enforcing is
local policy — the changelog gate and the refusal to push — which a generic
tool makes you work around. Helix, Alacritty and Zed all cut releases the same
way, by hand or from a small in-repo script; the generic-tool adopters are
overwhelmingly library crates.

## Release notes

The GitHub Release body is the tag's `CHANGELOG.md` section, extracted by the
`Release notes from CHANGELOG.md` step in `release.yml`. It replaced
`generate_release_notes: true`, whose raw commit list is strictly worse reading
for users. Both ends refuse to ship an empty body: the script will not tag
without a written section, and the workflow step fails the release if the
section is missing at publish time.

## The Discord announcement

Every release is announced in the Discord server's announcement channel by
`scripts/announce-release.sh`, through the webhook in
`DISCORD_ANNOUNCE_WEBHOOK`. This is a different webhook from `DISCORD_WEBHOOK`,
which carries CI status. Each path posts only once its release exists:

| Release | Posts from | Notes |
|---|---|---|
| lattice | `release.yml`, after the GitHub Release is created | the CHANGELOG section |
| a plugin (org) | `plugin-release.yml`, after `gh release create` | the tag's message |
| plugin API | `publish-plugin-api.sh --publish`, after the last upload | CHANGELOG's `Plugin API X.Y.Z` entry |

Posting after the release is the point: v0.10.1 was tagged and never
published, so an announcement at tag time would have announced nothing.

The secret is set on the `lattice` and `lattice-org-plugin` repositories. A
plugin's release job passes it with `secrets: inherit`. For the plugin API,
export the variable in the shell that runs the script. Without the webhook
the script says it skipped and exits 0, so a third-party plugin calling
`plugin-release.yml` is unaffected. A failed post only warns, since the
release is already out. To post again by hand:

	DISCORD_ANNOUNCE_WEBHOOK=… scripts/announce-release.sh "lattice 0.10.2" \
		https://github.com/dhruvasagar/lattice/releases/tag/v0.10.2 notes.md

A webhook posts into an announcement channel but does not publish to the
servers following it. That is the channel's **Publish** button, or a bot.

## Testing without releasing (preview mode)

Run the workflow from the Actions tab (**Run workflow** / `workflow_dispatch`),
or open a PR that touches `.github/workflows/release.yml`. Preview mode builds
everything and uploads a `release-preview` artefact — no tag, no release. Use
this to validate a pipeline change before tagging.

## Artefacts

- `lattice-<ver>-<platform>.{tar.xz,zip}` — TUI binary (headless/SSH/server).
- `lattice-gui-<ver>-<platform>.{tar.xz,zip}` — GUI binary (TUI + `--gui`).
- `lattice-gui-<ver>-<arch>.{AppImage,deb}` — Linux desktop installs.
- `lattice-<ver>-source.tar.xz`, `SHA256SUMS`.

## The core plugins ship with the artefacts

Since 0.9.0 the archives are **prefix-relocatable** — `bin/lattice` plus
`share/lattice/plugins/<name>/` — and a `core-plugins` job builds the three
WASM components once for every leg to download. Before that the legs
packaged a bare binary, so every artefact shipped with no plugins and the
editor said nothing about it (discovery treats an absent plugin directory
as a benign skip). Each leg now asserts the **contents** of the archives it
built, because a green build proves nothing about this failure.

Design: `../architecture/launch-0.9.md` §3, which amends
`../architecture/release-pipeline.md`.

## The three published crates are released separately

`lattice-wit`, `lattice-plugin-sdk` and `lattice-plugin-sdk-derive` go to
crates.io. They are **not** part of the tag flow above and `scripts/release.sh`
does not touch their versions — an editor patch release must not push a new
version at every plugin author for a crate that did not change.

They exist for one consumer: a plugin built outside this tree. Before they were
published, the only way to name lattice's ABI was a path into a checkout, which
is why the org plugin built on exactly one machine.

Publish with the script, not by hand:

```bash
scripts/publish-plugin-api.sh             # what is local, what is on crates.io
scripts/publish-plugin-api.sh --dry-run   # every check, publish nothing
scripts/publish-plugin-api.sh --publish   # do it
```

It publishes the version already in the tree (it does not bump — that is
`cargo xtask bump-plugin-api`), and it exists because the one step it performs
cannot be undone: a published version can be yanked, never replaced. So it
refuses unless every "not yet" has been ruled out first —

- **on `main`, clean, identical to `origin/main`.** A published crate records
  its source commit, which should be one anybody can look at; and `main` is
  what CI has seen. Merge the work first, then publish.
- **the three crates agree on a version**, and the guard test confirms it
  matches the WIT package's.
- **each crate packages and builds from its package alone** — a `--dry-run`
  immediately before its upload. That catches a missing `description`, a path
  dep without a `version`, and — the one that actually bit — a build script
  reading files that are not inside the package.

It publishes in dependency order — the derive crate, then the SDK (which will
not resolve until the derive crate is on the index), then `lattice-wit` — and
it is **safe to re-run**: a crate whose version is already on crates.io is
skipped, so a run that died half way is finished by running it again.

It needs crates.io credentials (`cargo login`), and nothing else about it is
automated: no CI job publishes these crates.

Two things to know:

- **Bumping a version is a decision, not bookkeeping.** These are `0.x`, so
  Cargo treats `0.1 -> 0.2` as breaking. That is the right signal when the WIT
  changes shape and the wrong one when it does not.
- **`wit/` lives in `crates/lattice-wit/wit/`**, not at the workspace root, so
  the crate that publishes the ABI contains it. Everything else in the tree
  reads it from there — there is exactly one copy, and no guard keeping two in
  step.

## Changing the plugin seam

Editing anything under `crates/lattice-wit/wit/` changes the API every plugin
compiles against. The version says what kind of change it was, because the
version is what decides what still loads:

| Change | Effect on existing plugins | Version |
|---|---|---|
| A doc comment, formatting | None. Nothing rebuilds: a plugin's build stamp records the API **generation** (`0.8`), not the bytes. | No bump |
| Adding an interface, or a function to one | Built components still link: wasmtime resolves an `@0.8.0` import against an `@0.8.1` definition, and a component imports only what it uses. A plugin that *uses* the addition needs an editor that has it, so it raises its `min_lattice`. | **Patch**: `0.8.0` → `0.8.1` |
| Changing a signature, a record's fields or a variant's cases, removing anything | Components using what changed would fail to link, and source using it fails to compile. | **Minor**: `0.8.x` → `0.9.0` |

A minor bump is a new generation, and wasmtime will not link a component across
generations, so it reaches every plugin, not only those using what changed:

- Plugins the editor builds from source (`init.rs`, `local` and `git` sources)
  rebuild by themselves on the next start, because their stamp's generation no
  longer matches. Only code that used what changed has to change.
- Core plugins are rebuilt in-tree by `cargo xtask build-core-plugins` and ship
  with the binary.
- Release and prebuilt plugins are downloaded per generation (`-api0.8.wasm`),
  so each stays unavailable on the new editor until its author releases a build
  for the new generation.

That last cost is the reason to spend a minor only when a shape genuinely
changed. An addition never needs one.

### Doing the bump

Never by hand — the version is stated in 37 places (36 `.wit` files plus three
crate manifests), and one left behind produces a package that fails to parse or
links half its interfaces:

```bash
cargo xtask bump-plugin-api 0.2.0
cargo test -p lattice-wit      # the guard proves it landed everywhere
```

That rewrites every `package` declaration, the WIT embedded in Rust source
(one fixture's inline world — `INLINE_WIT` in the xtask; the scaffold
templates name no version), all three published crate versions, the SDK's
`version` on its dependency on the derive crate, and refreshes `Cargo.lock`.
It does **not** touch prose: the `lattice-wit = "X.Y"` lines in `README.md`,
the two crate READMEs and `plugin-authoring.md` are edited by hand. Then publish the three crates (above), because a plugin cannot
target a generation that is not on the index.

The rule the guard enforces: **the crates' `major.minor` equals the WIT
package's `major.minor`**, so `lattice-wit = "0.2"` means
`lattice:plugin-host@0.2.x` and an author tracks one number. An API addition
bumps the patch of both together (`cargo xtask bump-plugin-api 0.2.1`), so the
version a component was built against says which additions it may use. A
packaging fix that leaves the API alone bumps only the crates' patch, by hand.

### After a bump

- In-tree plugins and fixtures rebuild on the next `cargo xtask
  build-core-plugins` / test run; nothing to do.
- Out-of-tree plugins built from source that **do not** declare a
  `lattice-wit` build-dependency follow automatically: the loader refreshes
  their `wit/` from the running editor, and on a new generation rebuilds them.
  The user's own world file names no version, so nothing they wrote changes.
- Out-of-tree plugins that **do** declare one build against the version they
  pin. Across a patch that still links; across a minor it fails to
  instantiate, which is working as designed: the author bumps their pin.
  `lattice-org-plugin` is one of these, so bump it in the same sitting.
- A plugin `require`d with `pinned: true` is never rebuilt while its artifact
  exists. Across a
  generation the loader warns (`warn_if_api_skewed`) and loads it anyway; the
  load failure names it if it cannot link.

## Known gaps

- aarch64-linux / aarch64-windows **GUI** builds are best-effort
  (`continue-on-error`); if GPUI fails to link there the release still ships
  every other artefact and the publish log warns. When a preview run proves
  they link, drop `continue-on-error` on those legs in `release.yml`.
- No macOS `.dmg` / Windows `.msi` (need signing certs; unsigned is worse UX).
- Windows `.exe` has no embedded icon (needs a `winresource` build script).
- **Intel macOS is the slow leg** — roughly 65 minutes, two full release
  builds (`codegen-units = 1` + thin LTO, the deliberate trade for
  keystroke latency). A post-0.9 improvement worth taking: cross-compile
  `x86_64-apple-darwin` on the arm64 `macos-latest` runner and retire
  `macos-15-intel`. Apple's SDK cross-compiles both arches natively, arm64
  runners are faster and more plentiful, and GitHub is retiring the Intel
  class anyway. Unproven risk: GPUI/Metal linking and the tree-sitter `cc`
  builds under cross-compilation. Deliberately not done during the launch —
  it would have introduced unproven cross-compilation into a pipeline that
  had never once completed.
