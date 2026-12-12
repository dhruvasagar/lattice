---
summary: "Org-mode in lattice: what the org plugin gives you, how to install it, the `org.*` options, and where its full reference lives."
related: [org, agenda, capture, roam, habits, todo, outline, plugin]
---

# Org-mode

Org is **not built into lattice**. It is a WASM plugin developed in its own
repository, [`dhruvasagar/lattice-org-plugin`][repo], and the editor knows
nothing about it: there is no `BufferKind::Org`, no `Lang::Org`, no `Editor::`
method for any of it. Everything org does, it does through the same seams any
plugin uses — which is the point. Org is the deepest test of those seams, and
the reason several of them exist.

[repo]: https://github.com/dhruvasagar/lattice-org-plugin

On the website, the [org plugin page](https://dhruvasagar.github.io/lattice/plugins/org/)
carries org's own manual; this page covers installing and configuring it.

## Installing it

The plugin is released as `vX.Y.Z` tags; its
[README](https://github.com/dhruvasagar/lattice-org-plugin#readme) names the
current one and its `CHANGELOG.md` says what each changed.

**Without building it.** Each release publishes org ready-built, so the
simplest install needs no Rust toolchain and no `init.rs`. In your
`lattice.toml`:

```toml
[plugins.org]
release = "dhruvasagar/lattice-org-plugin"   # add version = "v…" to stay on one release
```

then `:reload-config` (or restart). The table's fields are in
[installing plugins from `lattice.toml`](help:plugins#installing-plugins-from-lattice-toml).

The plugin and its settings can share the file. `[plugins.org]` installs org;
`[org]` and the tables under it are org's own options, held until org loads
and declares them:

```toml
# ~/.config/lattice/lattice.toml

# Install org from its GitHub releases.
[plugins.org]
release = "dhruvasagar/lattice-org-plugin"
# version = "v…"                    # optional: stay on one release; omitted, the newest built for this editor

# Configure it.
[org]
directory = "~/notes"               # where org may write
roam-directory = "~/notes/roam"
agenda-files = ["~/notes", "~/work/notes"]

[[org.capture-templates]]
key = "t"
description = "todo"
target = { file = "~/notes/inbox.org", headline = "Tasks" }
body = """
* TODO %?
%U
"""
```

The two tables are independent. Removing `[plugins.org]` does not
uninstall org, and `[org]` has no effect until org is installed. A typo in an
option is reported in `*messages*` once org has loaded.

**From `init.rs`.** The same install, declared in code. You need lattice
0.10.12 or later, which the current org release needs, and an `init.rs`
(`lattice --scaffold-init` makes one). In its `register_plugins`:

```rust
fn register_plugins() {
    use lattice::plugin_host::plugin_manager::{self, ReleaseSpec};
    plugin_manager::require_release(&ReleaseSpec {
        name: "org".to_string(),
        repo: "dhruvasagar/lattice-org-plugin".to_string(),
        version: None, // the newest release built for this editor
        sha256: None,
        enable_mode: None, // org-mode turns on by itself for .org files
    });
}
```

Then `:reload-config`, and org appears in `:plugins` as
`release dhruvasagar/lattice-org-plugin`, with its version beside its name. `:plugin-update org` installs a
newer release when there is one; set `version: Some("v0.1.2".to_string())`
instead to stay on one. A config scaffolded before 0.9.11 needs the
`plugin-manager` seam added first, and pinning, removing and the messages you
may see are covered in
[installing plugins from `init.rs`](help:plugins#installing-plugins-from-init-rs).

**Building it yourself.** Build a release and drop it in your plugins
directory:

```bash
git clone https://github.com/dhruvasagar/lattice-org-plugin
cd lattice-org-plugin
git checkout vX.Y.Z     # the release the README names; skip to build main
cargo build --release --target wasm32-wasip2
mkdir -p ~/.config/lattice/plugins/org
cp target/wasm32-wasip2/release/lattice_org_plugin.wasm \
   ~/.config/lattice/plugins/org/org.wasm
```

That one file is the whole plugin — its manifest is embedded in it. Or
`require` it from your config with `rev` set to a release tag, and let the
editor clone and build it on first boot — see [`plugins`](help:plugins) for the
loading model, capability grants and the `:plugins` manager view.

### Where org may write

Archive, refile and capture write into files other than the one you are in,
and org may do that only under two of its own options:

| Option | Default |
|---|---|
| `org.directory` | `~/org` |
| `org.roam-directory` | `~/org-roam` |

Point them at your notes and that is the permission — there is no separate
grant to edit, and org reloads itself when they change. A write anywhere else
is refused with a message naming the option. See [Capabilities and your
configuration](help:plugins#capabilities-and-your-configuration).

### Where org may run programs

Babel runs a file's source blocks (`C-c C-c` in one), and it may run only the
programs you list in `org.babel.languages`. The default list is empty, so a
fresh install runs nothing:

```toml
[[org.babel.languages]]
name    = "sh"
command = "sh"
```

As with the directories, your list is the grant: org cannot add a program to
it, and it reloads when the list changes. Tangling (`C-c C-v t`) writes
files, so it may write only under `org.directory` and the directories you
list in `org.babel.tangle-directories`.

### Where an export may write

An export writes beside the org file, so the same rule holds: under
`org.directory`, `org.roam-directory`, and the directories you list in
`org.export.directories` (empty by default). A PDF compile runs only the
steps you name in `org.export.latex-pdf-process`, in your config file:

```toml
[org.export]
directories = ["~/src/my-project"]

[[org.export.latex-pdf-process]]
command = "latexmk"
args    = ["-pdf", "-interaction=nonstopmode", "-output-directory=%o", "%f"]
```

Confirm it loaded with `:plugins`, and reach for `:plugin-trace` if it did not.

## What you get

| | |
|---|---|
| **Outline** | headline folding, promotion and demotion, structure motions, tree-sitter highlighting |
| **Lists** | insert, indent, move and cycle list items and checkboxes — under org's own meta-arrows, over a Visual region, and while typing |
| **TODO workflow** | your own keyword sequences with fast-select keys and `(@)` / `(!)` logging, per-keyword colours |
| **Agenda** | `:org-agenda` — every dated headline across your files in one editable view, with filters, custom commands, a clock report, `l` for what you finished, and `m` / `x` to act on several entries at once |
| **Capture** | `<leader>oc` — templates that file a note without leaving what you were doing: into a headline, an outline path, today's date-tree node, or a row of a table. Each capture is a draft file, so several can be open at once, `:w` keeps one for later, and `<leader>oC` brings it back |
| **Habits** | repeating tasks with a consistency graph under their agenda row |
| **Roam** | a Zettelkasten layer: id links, backlinks, dailies, and notes that nest. A note created while you write another links into it, or back to it |
| **Clocking** | clock in and out, with the running clock in your modeline |
| **Babel** | run source blocks in the background and keep their output under them as `#+RESULTS:`, byte-for-byte as emacs writes it — tables, drawers, values, append or replace — and tangle them out to files (`C-c C-v t`) |
| **Export** | `C-c C-e` — HTML, Markdown, LaTeX and PDF, with emacs's dispatcher letters, `#+OPTIONS:` and tags. It runs in the background, shows the result beside the org file without taking your window, and a PDF open in lattice reloads in place on each export |
| **Assistant** | tools for lattice's language-model chats over your agenda, entries, clocked time and roam notes, with `:org-plan-day`, `:org-review` and `:org-report` workflows; the same tools reach Claude Code through `lattice --mcp`. See `:help org.assistant` |

The agenda is a **multibuffer**: its rows are real excerpts of your files, so
editing a row edits the file and `:w` saves it. That is why it behaves like the
rest of the editor rather than like a list of strings.

## Plugins built on org

- **[org-clients](https://github.com/dhruvasagar/lattice-org-clients-plugin)**:
  one org file per client. Every client's tasks join your agenda, the capture
  menu gains a `Client` group, the agenda dispatcher a per-client dashboard,
  and `<leader>e` opens a menu to find, onboard and archive clients. It adds
  to org's options rather than overwriting yours.

## Configuration

Every option is namespaced `org.*`. Set them in `lattice.toml` (any shape, see
[options](help:options#plugin-options)), in `init.rs`, or for the session with
`:set`:

```toml
[org]
directory = "~/notes"
agenda-files = ["~/notes"]
```

`:options org.` lists them all with their current values and documentation.

## The full reference

The plugin ships its own documentation, and that is the authority: keymaps,
every command, capture template syntax, the agenda query language, roam, and
the habit rules. It versions with the code.

- **`doc/org.md`** in the plugin repository — the complete reference.
- **`doc/roam.md`** — roam has its own page: nodes, the index, backlinks,
  the journal, note templates, and nesting notes inside captures.
- **`doc/babel.md`** — babel: the languages table, running and cancelling,
  `:results`, value wrappers, `:dir` and tangling.
- **`doc/export.md`** — export: the dispatcher, what is exported, source
  blocks during export, where the output goes, PDF, and every option.
- **`:help`** inside lattice — the plugin contributes its own help topics at
  load (`:help org`, `:help org.roam`, `:help org.babel`, `:help org.export`), so they describe the version you have
  installed.

This page is deliberately thin. Duplicating that reference here would put two
copies of the same text in two repositories that release on different
schedules, and the copy in the slower one would quietly become wrong.

## How it works, if you are curious

The design documents live in this repository, under
`docs/dev/architecture/org-*.md`, because they double as the worked example for
the plugin seams — the agenda drove the multibuffer scan-view seam, capture
drove cross-file writes, habits drove per-row annotations. They are written for
someone extending lattice, not for someone using org.
