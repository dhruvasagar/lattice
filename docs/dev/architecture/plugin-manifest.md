# Plugin manifest — one file, and grants that follow your configuration

> **Status:** built. Sequencing and history:
> [slice plan](../operations/slice-plans/archive/plugin-manifest.md).

Anchors: [`plugin-host.md`](plugin-host.md) (the capability model this
narrows), [`plugin-manager.md`](plugin-manager.md) §4 (source kinds and
staging), [`plugin-distribution.md`](plugin-distribution.md) (release installs,
whose asset is the component alone), paramount goal #2.

A plugin as a pair of files — the component, and a `plugin.toml` beside it that
the loader drains seams and grants capabilities from — has two problems:

- **User data lives in a plugin-owned file.** A filesystem grant is a path,
  and a path is the user's — a manifest that hard-codes its author's notes
  directory cannot be pointed elsewhere without editing `plugin.toml`, and for a
  `Git` / `Local` source the build stages `plugin.toml` from the source tree on
  every rebuild, so the edit is silently undone by the next update.
- **Two files that must agree.** `provides` names the seams the component
  implements; nothing checks they match, and a hand install has to copy both.

The design makes the component the only file, and makes a filesystem grant
a function of the user's own configuration rather than of the manifest.

## 1. The manifest is inside the component

A component carries its manifest in a wasm **custom section** named
`lattice-manifest`. The payload is the manifest in the same TOML schema
`plugin.toml` uses, so the meaning is the same wherever it lives.

- **Written at build time** with `#[link_section]` on a static. Authors never
  write that: `lattice-plugin-sdk` provides `manifest!(<TOML text>)`, which emits
  the section from the same TOML a `plugin.toml` holds (and contains the
  `#[unsafe(link_section)]` attribute, so a crate that denies unsafe code
  still builds). Any language
  whose toolchain can emit a custom section can carry one; the section name
  and payload schema are the contract, documented beside the WIT.
- **Read without instantiating.** The loader walks the component's sections —
  the custom section sits inside the wrapped core module — before compile,
  at the point it would otherwise read `plugin.toml`. A scan of the bytes already in
  memory; off the UI thread like the rest of loading.
- **Verified, not assumed:** a `#[link_section]` static in
  a `wasm32-wasip2` cdylib arrives in the component as a genuine
  `lattice-manifest` custom section of the nested core module, intact under
  `strip = "symbols"`, LTO and `opt-level = "s"` — org's release profile.
- **`plugin.toml` keeps working.** A directory with a `plugin.toml` and a
  component without the section loads the file. When both exist the embedded
  manifest wins and the loader logs (debug) that the file is ignored — the
  component is what was built, the file is what was copied.
- **The exception: a `Prebuilt` install.** For a plugin installed from a bare
  URL (`SourceRecord::Prebuilt`) the **file** wins, and with no file the embedded
  manifest loads with its requested capabilities cleared. A URL names bytes,
  not a vetted plugin, so its install synthesizes an id-only `plugin.toml` on
  purpose and a component's own manifest must not undo that by asking for
  grants. A `Prebuilt` plugin runs with no capabilities.

## The manifest fields

The schema is `RawManifest` in `crates/lattice-plugin-host/src/manifest.rs`.
Only `id` is required.

| field | meaning | detail in |
|---|---|---|
| `id` | the plugin's name; keys its data dir and `<id>.enabled` | [`plugin-data-location.md`](plugin-data-location.md) |
| `capabilities` | OS grants: `fs:read`, `fs:write` (a path, `{option|default}`, `{project}/<dir>` or `{config}/<dir>`), `net:http:<host>`, `proc:spawn`, `proc:spawn:{...}`, `state:write`, `grammar:chord` | [`plugin-host.md`](plugin-host.md), §2 here |
| `editor_capabilities` | editor powers a plugin-declared mode requires (`buffer-uri`, `lsp`, `tree-sitter`, `folds`, `writable`, `diagnostics`) | [`plugin-host.md`](plugin-host.md) |
| `provides` | the extension seams the component implements; empty means lifecycle-only | [`plugin-host.md`](plugin-host.md) |
| `doc` | fallback text for `:describe-plugin` when the component ships no WIT docs | [`plugin-host.md`](plugin-host.md) |
| `default_mode` / `default_modes` | modes enabled by default, gated by `<id>.enabled`; the singular and plural keys merge | [`plugin-manager.md`](plugin-manager.md) §7 |
| `mode_gates` | `mode = option`: a default mode that also needs its own option on | [`plugin-manager.md`](plugin-manager.md) §7 |
| `exported_commands` | commands other plugins may name for the host to run | [`plugin-extension.md`](plugin-extension.md) |
| `requires` | plugin ids that must load first | [`plugin-extension.md`](plugin-extension.md) §2 |
| `min_lattice` | the oldest editor that can run the plugin | below |
| `version` | the plugin's own release, shown in `:plugins` | below |

**A manifest says which editor it needs: `min_lattice`.** Neither embedding
nor option-bound grants (§2) changes the plugin API — no WIT version moves —
yet an editor older than the one that introduced them cannot load such a
plugin: it never looks for the section, and it rejects
`fs:write:{org.directory|~/org}` as an unrecognised capability. The plugin-API
version cannot say so, because what changed is the manifest format, not the
API. So the manifest carries an optional `min_lattice = "0.9.11"`. A loader
older than that refuses the plugin by name — *"org needs lattice ≥ 0.9.11;
this is 0.9.9"* — in `:plugins`, instead of failing on the first field it
does not understand. Absent means "any version that can read the manifest",
which is every plugin written so far. Both features arrived in 0.9.11, so a plugin
using either declares at least that.

**A manifest says which release it is: `version`.** `:plugins` shows the
installed version of every plugin, and only the artifact knows it for
certain: a release install remembers the tag it fetched, but a local or git
build has nothing but its source, and that is Cargo's word, not every
language's. So the manifest carries an optional `version = "0.7.0"`, a
free-text label (one line, at most 32 characters, refused otherwise) that the
editor shows and never compares. Without it the view falls back to a release
install's tag, then to the editor's own version for a bundled plugin, then
`—`. An editor that predates the key ignores it, as it ignores any key it
does not know, so it needs no `min_lattice`. A Rust plugin writes it from
`CARGO_PKG_VERSION` with `concat!`, so the crate version is the one place a
release changes it.

**Why not a WIT export (`manifest() -> plugin-manifest`).** Calling an export
needs an instance, and an instance needs its capability grant — which is what
the manifest decides. Instantiating twice (once ungranted to ask, once to run)
doubles a plugin's cold start for a value that is constant per build.

## 2. A grant can name an option

A filesystem capability may name one of the plugin's own options instead of a
path, with the default the plugin ships:

	capabilities = [
		"fs:write:{org.directory|~/org}",
		"fs:write:{org.roam-directory|~/org/roam}",
		"state:write",
	]

The grant is the option's value. A user who sets `org.directory` — which they
must do anyway, for the plugin to know where their notes are — has set the
grant with it, in their own config, and never edits a plugin file.

**Resolution.** When the loader grants capabilities:

1. the option's value if the user has set one (`lattice.toml`, `init.rs`,
   `:set`) — including a value set before the plugin registered the option,
   which the registry holds until it does;
2. otherwise the template's default (`~/org`), so the plugin starts with
   access to where it would look by default;
3. `~` expands; an explicitly empty value grants nothing.

**The default must agree with the plugin's.** The template carries the default
because grants are fixed at instantiation, before the plugin's
`register-options` export has declared its defaults. After registration the
loader compares the two and warns (in `:plugins` and `*messages*`) if they
differ — a plugin whose grant and option disagree about where it writes is a
bug the user would otherwise meet as a refusal.

**When the value changes the plugin reloads.** A grant is fixed for the life
of an instance — it becomes WASI pre-opened directories and host-side checks —
so a grant-bearing option changing (`:set`, a config reload, or `init.rs`
setting it while the plugin loads) re-resolves the template and, if
the path differs, reloads the plugin through the existing reload path. Reload
is per plugin and off the keystroke path; a plugin's stored state survives it.

**A plugin cannot widen its own grant.** `set-option` writes the same layer
`:set` does, so without a rule a plugin could set `org.directory` to `/` and
reload into a grant on the whole disk. The host refuses `set-option` /
`set-option-value` on an option named in any plugin's grant template, from any
plugin except the user's `init.rs` (the config authority, loaded at the boot
tier). Refused by name, with the reason, at the boundary.

**What may be templated.** `fs:read` and `fs:write` (`{option|default}`, a
path), and `proc:spawn` (`proc:spawn:{option}` or `proc:spawn:{option:field}`,
the programs the option names: a list of strings, or the `field` of each record
in a list of records). A process grant has no default, so one the user never
configured permits nothing, and it is granted at either trust tier because what
it permits is what the user wrote. `{name}` must be an option the same plugin
declares; a template naming another plugin's option, or one the plugin never
registers, is refused at load with that reason. Other capabilities
(`state:write`, `net:http:<host>`, bare `proc:spawn`, `grammar:chord`) are
unchanged.

**`{project}` is reserved: the root of each project.** A plugin that works on a
directory every project may carry (`layout` reads `.lattice/layouts`) has no
option to name, because the directory moves with the project:

	capabilities = [
		"fs:read:{project}/.lattice/layouts",
		"fs:write:{project}/.lattice/layouts",
	]

It is resolved **per call**, not at instantiation. For each path the plugin
asks about, the host canonicalizes it (symlinks followed, `..` folded), asks
the editor's project resolver which project it is in, and permits it only
inside `<that root>/<dir>`. A path in no project (only the working directory
stands in for one) is refused, so a directory merely named `.lattice/layouts`
outside a project grants nothing. The template must name a directory below
the root, with plain components: `{project}` alone, `..`, `.` or an absolute
part is refused when the manifest is parsed, because the rest of a project is
code someone else may have written.

**The granted directory is never followed through a link.** The path asked
about is canonicalized; `<root>/<dir>` is not. A project's `.lattice/` is
content a repository's author wrote, and resolving its `layouts` (or
`.lattice` itself) before comparing would let a clone point it at `~/.ssh`
and hand the plugin that. So a link out of the directory, at any depth, is
refused, and a `.lattice` the user symlinked into their dotfiles is refused
too: the price of the rule, paid in a case the user can fix by copying. A
link to another project's `.lattice/layouts/` resolves into that project and
reaches its layouts directory, which is still only a layouts directory.
`.lattice` is one of the default root markers, so any directory that has one
is a project of its own and the grant reaches its `<dir>` as well.

Unlike the option-bound grants this is **not** a WASI preopen. Which
directories it reaches depends on the path asked, so it cannot be mounted up
front; the host stamps the editor's resolver on every grant it computes,
and checks the template at the host-side seams (`read-file`, `write-file`,
`delete-file`, `walk`, `watch`, a posted open or `WriteToFile`), which every
read of a project file already goes through. `:plugins` shows it expanded
against the project the editor is in now. A refusal names the grant and where
it reaches in that path's project, or that the path is in none.

**`{config}` is reserved: the user's lattice directory**, where `lattice.toml`
and `init.rs` live (`~/.config/lattice`, or under `$XDG_CONFIG_HOME`). A
plugin that reads files the user writes for it (`layout` reads
`layouts/*.toml`) names the directory under it:

	capabilities = ["fs:read:{config}/layouts"]

A path in the manifest cannot say this: `~/.config/lattice` is wrong for a
user who moved their config with `$XDG_CONFIG_HOME`, and the plugin's author
cannot know where. Resolved when the grant is made, like an option-bound
grant, so it is an ordinary prefix (and preopen); with no config directory it
grants nothing. As with `{project}`, it must name a directory below, with
plain components: the lattice directory itself holds the user's `init.rs` and
settings, which no plugin reads. Nor may it name an entry the editor owns
there (`lattice.toml`, `init`, `plugins`, `cache`, `snippets`, …;
`lattice_config::LATTICE_HOME_RESERVED`), matched without case: a write grant
on `plugins` or `cache` would let one plugin rewrite another, or the compiled
code the host runs. A component ending in `.` or a space is refused too,
because Windows drops those. The guest learns the path with
`host-services.config-dir`, which grants nothing by itself.

## 3. What the user sees

- **`:plugins`** shows each grant expanded, with where it came from:
  `fs:write ~/src/dhruvasagar/org-files (org.directory)` or
  `fs:write ~/org (org.directory, default)`.
- **A refusal names the option.** An archive or refile outside the grant
  fails with *"org: ~/elsewhere/x.org is outside org.directory
  (~/notes) — set org.directory to change where org may write"*, rather than
  a generic capability error.
- **Plugin help documents the pattern** (`:help plugins`, "Capabilities and
  your configuration"), and each plugin's page names the options that carry
  its grants. A user who has never heard of capabilities still meets the
  right fact: *setting this option also decides what the plugin may touch.*

## 4. Effect on distribution

[`plugin-distribution.md`](plugin-distribution.md) describes release installs.
With the manifest embedded and grants following options:

- the release asset is the component alone (`<name>-<version>-api<M>.<m>.wasm`)
  and its `.sha256`;
- `require-release` has no `grants` field — the user's config already holds
  them;
- user grants are §2 here.

A hand install becomes: download one file into the plugins directory, set
`org.directory`.

## 5. Paramount goals

- **#2 extensibility** — one-file plugins in any language that can emit a
  custom section, and no plugin-owned file a user must edit.
- **#1 performance** — the section read is a scan of bytes already loaded;
  a reload happens only when a grant-bearing option actually changes.
- **Security** — narrow: the paths come from the user, and the
  plugin cannot change them.

## 6. Rejected alternatives

- **A user grants file** (`plugin-grants.toml`) and an `init.rs`
  `set-grants` call. Both work, and both make the user state a path twice —
  once for the plugin to look in, once to allow it. Kept in reserve for a
  plugin that needs a path no option of its own describes; no plugin needs one.
- **A consent prompt for every path.** With defaults and option-bound grants
  there is nothing to ask at first run; the refusal message (§3) covers the
  case where a user's notes are elsewhere.
- **Keeping user paths in `plugin.toml`** with a merge rule for updates.
  Fixes the overwrite but keeps user data in a plugin-owned file.
