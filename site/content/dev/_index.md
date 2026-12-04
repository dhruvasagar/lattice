+++
title = "Developer Documentation"
description = "Architecture, guides, operations, and references for Lattice contributors"
weight = 2
template = "section.html"
+++

Documentation for contributing to lattice and understanding its internals.

**New here? Read [Start here](./start-here/) first** — five pages in order:
contributor setup, the design spec, the architecture diagrams, the input
pipeline, and how the editor boots. Everything else assumes those.

**Writing a plugin?** You do not need any of that. Start with
[your first plugin](@/dev/plugins/first-plugin.md), which takes you from
`lattice --scaffold-plugin` to a working plugin in one sitting, then the
[authoring guide](@/dev/plugins/plugin-authoring.md) and the
[patterns guide](@/dev/plugins/plugin-patterns.md).

**Reference.** The [crate map](@/dev/foundations/crates.md) lays out every
workspace crate by dependency, with what each owns; the
[Rust API](../api/) is the rustdoc for all of them, built from `main`. The
[Plugin API reference](@/dev/plugin-api/_index.md) is the WIT contract plugins build against.

The remaining sections are organised by the question you are asking, not by
where the file lives in the repo — so a section may mix a design fragment, a
guide and an audit when they cover the same subsystem.

- **Writing plugins** — the guides, what a plugin ships with, and what each seam promises.
- **Plugin API reference** — every WIT seam, signature and type, generated from `wit/`.
- **Foundations** — modes, keymaps, buffers, the actor seam, configuration.
- **Editing & motions** — the vim grammar as implemented.
- **Rendering & display** — how a buffer becomes pixels, across both renderers.
- **Buffers, panes & views** — everything-is-a-buffer in practice.
- **Language intelligence** — LSP, completion, tree-sitter, diagnostics.
- **Git & diffs** — the diff engine and the magit port on top of it.
- **Plugin host** — how the editor isolates, loads, configures and observes plugins.
- **AI & agents** — the agent protocol and its UI.
- **Operations** — the implementation ledger, benchmarks, releases.
- **Reviews & notes** — point-in-time audits; historical context, not current design.

Source lives in `docs/dev/` and stays organised by *kind* (architecture /
guides / operations / audit / notes), because a design fragment and a slice
plan are different artefacts with different lifetimes. `site/data/dev-nav.toml`
maps that layout onto the sections above, and the docs sync fails if a page is
missing from it — so this navigation cannot quietly fall behind the corpus.
