# Plugin API versions — slice plan

> Design: [`../../../architecture/wit-ownership.md`](../../../architecture/wit-ownership.md)
> (revised by WP.5). Follows the WT series,
> [`wit-ownership.md`](wit-ownership.md).

Status icons: ✅ done · 🚧 in progress · 📝 planned · ⛔ deferred (not yet) · ❌ dropped (not at all).

**Status:** ✅ complete (2026-12-06). WP.1, WP.1b and WP.2–WP.5 landed; nothing deferred.

## Why

Rebuilding `init.rs` rewrote ~40 files in the user's `init/wit/` on every
editor version, and a config kept in git churned with it, back and forth
between machines on different lattice versions. Worse, the user's own
`init.wit` declared `package lattice:plugin-host@X;`. The refresh moved the
generated files to a new version and left that file behind, and a package
declared at two versions does not parse: `init.rs` stopped building on every
machine that pulled the other version.

And any byte changed in any `.wit` file, a comment included, rebuilt every
plugin built from source, although wasmtime links a component across a whole
API generation (`@0.8.0` imports resolve against `@0.8.1`).

## Decision

Option (D) of the 2026-12-06 review. Recorded in the design fragment by WP.5:

- The editor keeps writing its API package into a source's `wit/` before
  building it. A component is still compiled against the API of the host that
  loads it, so a breaking API change rebuilds by itself, and only code that
  uses what changed has to change.
- The user's files hold no API version. Their world file has no `package`
  line; it belongs to whatever version the generated files declare.
- The generated files are git-ignored (a self-ignoring `wit/.gitignore`).
- An artifact is stale when its source or its **API generation** changed, not
  when any `.wit` byte did.
- The API version says what changed: a patch for an addition, a minor for a
  break.

Rejected, in that review: (A) fix only the version mismatch, which keeps the
churn and the rebuild on every byte; (B) pin the API in the user's tree and
update by hand, which leaves a config dead after any breaking release even when
it uses nothing that changed, since wasmtime links by name and version track.
(C), the host serving several API generations at once, stays post-1.0 and
would complement (D) rather than replace it.

Scope: `init.rs` and every plugin the editor builds from source (`local` and
`git` sources, scaffolded plugins). Core plugins are built in-tree against the
canonical package and shipped with the binary; release and prebuilt plugins
are never built locally. Neither is affected, beyond WP.4's version policy
reaching release asset names.

## Slices

| Slice | Status | What |
|---|---|---|
| WP.1 | ✅ | Loader: the stamp records the API generation instead of the package hash; generated `wit/` files do not count as source; the refresh removes a stale `package lattice:plugin-host@X;` line from the user's world files and writes a self-ignoring `wit/.gitignore` listing the generated files. |
| WP.1b | ✅ | Pruning: a file an earlier refresh generated and the API has since dropped is deleted, rather than mistaken for the user's world and folded into the package. "Ours" is exactly what the previous `wit/.gitignore` listed. Only files declaring a `world` lose their package line. Carved out of WP.1 when the org-babel plan's release blocker named pruning as its open half. |
| WP.2 | ✅ | Scaffolds (`--scaffold-init`, `--scaffold-plugin`): the user's world is written without a `package` line, and `wit/.gitignore` is written with the package. A test resolves the scaffolded `wit/` with `wit-parser`. |
| WP.3 | ✅ | `lattice --wit-sync`: the same refresh as the build (version removal, `.gitignore`), so the repair path and the build agree. |
| WP.4 | ✅ | Version policy: an addition to the API bumps the package patch (old components still link), a change or removal bumps the minor. `releasing.md`'s table and the bump procedure say so. |
| WP.5 | ✅ | `wit-ownership.md` revised (§2–§6) with this reasoning; `init.md` / `plugin-authoring.md` tell a user keeping their config in git to untrack the generated files once; CHANGELOG. |
