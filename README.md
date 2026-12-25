<p align="center">
	<img src="./assets/readme-banner.svg" alt="Lattice - a modal, GPU-accelerated, plugin-first text editor in Rust" width="720" />
</p>

<p align="center">
	A modal, GPU-accelerated, plugin-first text editor written in Rust.
	Combines <strong>vim's modal editing power</strong> with
	<strong>emacs's extensibility model</strong> on a non-blocking,
	multi-threaded core.
</p>

<p align="center">
	<img src="./assets/media/screenshots/hero-dark.png" alt="Lattice editing a buffer, with the project file tree and a describe-buffer popup open" width="900" />
</p>

> **Alpha.** Lattice is usable today and still changing: expect rough edges,
> and breaking changes before 1.0. Please report what you hit in
> [issues](https://github.com/dhruvasagar/lattice/issues), or come and ask on
> [Discord](https://discord.gg/qbTW5gP4mz).

## Why lattice

Vim has the best language for editing text. Emacs has the best idea for
everything around it: make it all a buffer, and let the user program it. Both
run their plugins on the thread that handles your keys, so a slow plugin makes
a slow editor. Lattice brings the two ideas together on a multi-threaded core
written in Rust.

- **Vim's grammar, open to plugins.** Operators, motions, text objects,
  registers, counts and macros combine the way your fingers expect. Plugins
  add their own, and they combine with the rest: commenting with `gc` is a
  plugin's operator, so `gcap` comments a paragraph.
- **Everything is a buffer.** The file tree, search results, git status, the
  terminal and AI chats open in ordinary splits and share the same motions,
  search and yank. Many can be edited. Change lines in the search results, and
  `:w` saves them to their files; change a name in a directory listing, and
  `:w` renames the file.
- **Plugins are sandboxed.** They are WebAssembly components that get only the
  permissions you grant and a limited compute budget. One that crashes is
  shut off, and the editor keeps running.
- **Typing doesn't wait.** Parsing, language servers, searches and model
  requests all run in the background. CI measures the time from a keystroke to
  the screen, and fails if it gets worse.

## See it

<table>
<tr>
<td width="50%"><a href="./assets/media/screenshots/magit-gpui.png"><img src="./assets/media/screenshots/magit-gpui.png" alt="The magit status buffer with staged and unstaged sections and the repo dispatch transient open" width="100%"></a><br><sub><b>A real magit, inside a modal editor.</b> Stage by hunk, commit, rebase, blame — the porcelain, not a git wrapper. Neither Zed nor Helix has one, and fugitive is not magit.</sub></td>
<td width="50%"><a href="./assets/media/screenshots/buffer-splits-gpui.png"><img src="./assets/media/screenshots/buffer-splits-gpui.png" alt="A four-way split showing the file tree, a source file, project search results and a terminal, with the buffer list open over them" width="100%"></a><br><sub><b>Everything is a buffer.</b> The file tree, search results and the terminal are buffers, not panels — so the same grammar moves through all of them.</sub></td>
</tr>
<tr>
<td width="50%"><a href="./assets/media/screenshots/org-and-agents-gpui.png"><img src="./assets/media/screenshots/org-and-agents-gpui.png" alt="An org agenda beside a coding-agent conversation buffer with a proposed diff under review" width="100%"></a><br><sub><b>Org-mode and agents, as buffers.</b> An agenda in one pane, an agent's proposed diff under review in the next. Org is a plugin, which is the point.</sub></td>
<td width="50%"><a href="./assets/media/screenshots/two-renderers.png"><img src="./assets/media/screenshots/two-renderers.png" alt="The same file open side by side in the terminal renderer and the GPU-rendered window" width="100%"></a><br><sub><b>Two first-class renderers.</b> The same core behind a terminal and a GPU window. Neither is the fallback.</sub></td>
</tr>
</table>

## What works today

|  |  |
|---|---|
| **Modal editing** | Vim [operators, motions and text objects](https://dhruvasagar.github.io/lattice/docs/editing/modal-editing/), registers, counts, marks, macros and [folds](https://dhruvasagar.github.io/lattice/docs/code/folding/). [Surround](https://dhruvasagar.github.io/lattice/docs/editing/surround-mode/), a [yank ring](https://dhruvasagar.github.io/lattice/docs/editing/yank-ring/), and text objects for functions, types, arguments and loops |
| **Code intelligence** | [LSP](https://dhruvasagar.github.io/lattice/docs/code/lsp/) completion, diagnostics, hover, signature help, go-to, references, rename, code actions, formatting, inlay hints, semantic tokens, and call and type hierarchies. [`:lsp-install`](https://dhruvasagar.github.io/lattice/plugins/lighthouse/) sets up 12 common servers |
| **Syntax and refactoring** | Tree-sitter for [20 languages](https://dhruvasagar.github.io/lattice/docs/code/languages/). [Grow a selection, extract, inline, swap, split and join](https://dhruvasagar.github.io/lattice/plugins/refactor/) from the syntax tree, without needing a language server |
| **Completion and snippets** | [Completion](https://dhruvasagar.github.io/lattice/docs/code/completion/) from the language server, syntax tree, open buffers and file paths, plus [snippets](https://dhruvasagar.github.io/lattice/docs/reference/snippet-mode/) with placeholders you can tab through |
| **Find and edit** | A [fuzzy picker](https://dhruvasagar.github.io/lattice/docs/navigation/picker/) with previews for files, text, buffers, symbols, commands and more. [Project search](https://dhruvasagar.github.io/lattice/docs/navigation/project-search-mode/) collects matches from many files into [one editable buffer](https://dhruvasagar.github.io/lattice/docs/navigation/multibuffer-mode/). [Narrow](https://dhruvasagar.github.io/lattice/docs/navigation/narrow-mode/) to work on one region alone |
| **Files** | A file tree for browsing, and [oil](https://dhruvasagar.github.io/lattice/docs/navigation/oil-mode/) for renaming, creating and deleting files by editing a listing. [Images](https://dhruvasagar.github.io/lattice/docs/navigation/image-mode/) and [PDFs](https://dhruvasagar.github.io/lattice/docs/navigation/pdf-mode/) open as buffers, drawn in the window |
| **Git** | [Magit](https://dhruvasagar.github.io/lattice/docs/git/magit/): stage by file, hunk or line, commit, interactive rebase, cherry-pick, stash, blame and log, and every change in the project as one editable buffer |
| **Diff and merge** | [Two- and three-way diffs](https://dhruvasagar.github.io/lattice/docs/git/diff-mode/) side by side, with hunks moved by `do` / `dp`. Git conflicts open with ours and theirs on either side. Changes since `HEAD` are marked in the gutter |
| **Build and run** | A [terminal](https://dhruvasagar.github.io/lattice/docs/terminal/terminal-mode/) whose scrollback you move through with vim motions. [`:compile`](https://dhruvasagar.github.io/lattice/docs/code/compilation-mode/) runs any command and collects its errors into a [list](https://dhruvasagar.github.io/lattice/docs/code/error-list/) you can step through |
| **Writing** | Markdown with readable links and [table editing](https://dhruvasagar.github.io/lattice/docs/editing/table-mode/). [Org-mode](#plugins-org-mode-and-your-own) is a plugin you install in two lines |
| **Language models** | [Ask about any text, or rewrite it, with a vim operator](#language-models-and-agents), or chat in a buffer. Works with Anthropic, Gemini, or any OpenAI-compatible server, including a local one. Add tools for your project, the web and MCP servers, and review edits as diffs |
| **AI agents** | [Claude Code](https://dhruvasagar.github.io/lattice/docs/llm/claude-code-mode/) with its edits reviewed as diffs, [opencode](https://dhruvasagar.github.io/lattice/docs/llm/opencode-mode/) in a conversation buffer, and pi in a terminal buffer. Agents can also use your plugins' tools [over MCP](https://dhruvasagar.github.io/lattice/docs/llm/llm-tools-mode/) |
| **Plugins and config** | Sandboxed [WebAssembly plugins](https://dhruvasagar.github.io/lattice/docs/config/plugins/), seven of them [bundled](https://dhruvasagar.github.io/lattice/docs/config/core-plugins/). Settings go in [TOML](https://dhruvasagar.github.io/lattice/docs/config/options/), and anything programmable goes in an [`init.rs`](https://dhruvasagar.github.io/lattice/docs/config/init/). `:reload-config` applies both without a restart |
| **Built-in help** | Every command, option, mode and key [describes itself](https://dhruvasagar.github.io/lattice/docs/start/help/). [Which-key](https://dhruvasagar.github.io/lattice/docs/start/which-key-mode/) shows what can follow a prefix, and `:tutor` teaches by doing |
| **Two renderers** | A GPU window and a full terminal UI, running the same editor. [21 themes](https://dhruvasagar.github.io/lattice/docs/appearance/themes/) with live preview, mouse support, and ligatures in the window |

Some vim commands and range forms are still missing.
[Known limitations](https://dhruvasagar.github.io/lattice/docs/start/known-limitations/) lists them.

## Install

On macOS or Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/dhruvasagar/lattice/main/install.sh | sh
```

This installs `lattice` and its bundled plugins into `~/.local`. You get the
GPU build if there is one for your platform, and the terminal build otherwise.
To choose, pass `--gui` or `--cli`; to install somewhere else, pass `--prefix`.

On Windows, download an archive from
[releases](https://github.com/dhruvasagar/lattice/releases). The
[install guide](https://dhruvasagar.github.io/lattice/install/) covers every
platform, and building from source (Rust 1.94 or newer).

```sh
lattice README.md         # opens a window, or the terminal over SSH
lattice --tui README.md   # always the terminal
```

New here? Run `:tutor` for a hands-on introduction, or read
[getting started](https://dhruvasagar.github.io/lattice/docs/start/getting-started/). At any point, press a prefix
such as `g` and pause to see what can follow it, or use `<C-h> k` to find out
what a key does. The [cheatsheet](https://dhruvasagar.github.io/lattice/docs/start/cheatsheet/) fits on one page.

You don't need Rust to run lattice, change its settings, or install released
plugins. You do need Rust and its `wasm32-wasip2` target to write an `init.rs`
or build a plugin from source. `lattice --scaffold-init` checks your setup,
and adds the target if you have `rustup`.

## Language models and agents

Lattice calls a model's HTTP API itself: Anthropic, Gemini, or any
OpenAI-compatible server, including a local one such as Ollama. No agent
program sits in between. The model, system prompt, context and tools are
settings you can change per buffer, and `:llm-inspect` shows the exact request.

There are four ways to use a model:

|                                 |                                                                                                                                       |
|---------------------------------|---------------------------------------------------------------------------------------------------------------------------------------|
| **Ask** (`<leader>aa{motion}`)  | `<leader>aaip` asks about a paragraph, from any buffer: code, a compiler error, a terminal. The answer opens beside you, or goes under the text, to a register or to the echo area |
| **Rewrite** (`<leader>ar{motion}`) | Say what to change. The result opens as a diff: edit it, then accept or reject it. One `u` undoes it                                |
| **Complete** (`<C-x><C-a>`)     | In Insert mode, the model's guess at the text at the cursor shows as ghost text; `<Tab>` takes it. Code models get a fill-in-the-middle request. `llm.complete.auto` asks whenever typing pauses |
| **Chat** (`:llm`)               | A buffer with a transcript and a prompt. [Fork it, retry with another model, save it, resume it, or export it](https://dhruvasagar.github.io/lattice/docs/llm/llm-chat-mode/) to Markdown or org |

- **It's all buffers.** Chats, running requests, attached context and tool
  servers can all be searched, yanked from and split like anything else.
  Replies stream in while you keep typing.
- **Tools are off until you choose them.** `:llm coding` opens a chat that can
  read, search and edit the project, run commands and fetch web pages; web
  search needs [a backend](https://dhruvasagar.github.io/lattice/docs/llm/llm-guide/#web-search-and-web-fetch).
  Plugins and your own [MCP servers](https://dhruvasagar.github.io/lattice/docs/llm/llm-tools-mode/)
  can add more.
- **You stay in control.** An edit opens as a diff, and a command asks first,
  showing all of it. You can trust a chat's edits, or allow and deny specific
  tools and commands. A project's config can limit a model's tools, but can't
  give it more.
- **Keys and secrets stay private.** Keys never appear in logs,
  `:llm-inspect`, saved chats, exports or error text. `llm.exclude` keeps
  files like `.env` out of asks, context, rewrites and the read tools.

**Prefer a coding agent?** [`:claude`](https://dhruvasagar.github.io/lattice/docs/llm/claude-code-mode/)
runs Claude Code with its edits reviewed as diffs in the editor.
[`:opencode`](https://dhruvasagar.github.io/lattice/docs/llm/opencode-mode/)
opens a conversation buffer, where edits opencode asks to make open as diffs.
`:pi` runs pi in a terminal buffer. With `llm.serve_tools` on, `lattice --mcp` lets outside
agents use your plugins' tools, and any edit those tools propose opens as a
diff for you to review.

Start with [the language models guide](https://dhruvasagar.github.io/lattice/docs/llm/llm-guide/).
Setup takes a few lines of config, and the guide also
[compares models with agents](https://dhruvasagar.github.io/lattice/docs/llm/llm-guide/#how-it-relates-to-the-agent-integrations).

## Plugins: org-mode and your own

Org-mode shows how far a lattice plugin can go.
[`lattice-org-plugin`](https://github.com/dhruvasagar/lattice-org-plugin) has
its own repository, uses the same API as any other plugin, and none of its
features are built into the editor. Add this to
`~/.config/lattice/lattice.toml`, then run `:reload-config`:

```toml
[plugins.org]
release = "dhruvasagar/lattice-org-plugin"
```

**If you use org**, you get headline editing, TODO states and priorities,
tables, clocking, capture, refile, archive, the agenda, habits and org-roam.
Babel runs source blocks and tangles them into files, and export covers HTML,
Markdown, LaTeX and PDF.

**If you want to write a plugin**, use it as your reference. It adds a language
with its own tree-sitter grammar, modes, editing commands, an agenda that
gathers entries from many files into one editable buffer, pickers, completion,
menus, themes and its own `:help` pages.

**Plugins can extend each other.**
[`lattice-org-clients-plugin`](https://github.com/dhruvasagar/lattice-org-clients-plugin)
keeps one org file per client. Each client's tasks appear in your agenda, and
you also get a `Client` group in the capture menu and a dashboard per client.
It does this through org's options and commands, so neither org nor lattice
needs to know about it.

Browse all the [plugins](https://dhruvasagar.github.io/lattice/plugins/),
bundled or not.

The plugin API is defined in WIT, the WebAssembly Component Model's interface
language, so it isn't tied to Rust. Today's plugins, guides and SDK are all in
Rust. You build against a published version of the API, with no need to check
out this repository:

```toml
[build-dependencies]
lattice-wit = "0.12"          # the API version your plugin is built for
[dependencies]
lattice-plugin-sdk = "0.12"   # optional: typed config shapes
```

You can share a plugin as source, as a prebuilt release, or both. Source is
compiled on the user's machine, so it can be rebuilt after an editor upgrade. A
release needs no Rust to install, but only works with editors that support the
API version it was built for. Read the
[plugin authoring guide](docs/dev/guides/plugin-authoring.md) before you
publish one. The [patterns guide](docs/dev/guides/plugin-patterns.md) has
recipes, and the [API reference](docs/dev/reference/plugin-api.md) covers
every function and type.

## Rough edges

- **Unsigned binaries.** macOS blocks browser downloads until you
  [clear the quarantine flag](https://dhruvasagar.github.io/lattice/install/#macos-gatekeeper).
- **Language servers.** `:lsp-install` covers 12 servers. Some need `npm` or Go
  installed, and the ones it downloads directly aren't available for Windows
  yet. You can install any other server yourself.
- **The window.** On Windows, dead keys and input methods don't work yet, and
  some characters on non-US layouts may not either; use `--tui` for them. On
  Linux, input methods haven't been tried with a real one. GUI builds for ARM
  Linux and ARM Windows may be missing from a release.
- **The terminal.** Images and PDF pages are only drawn in the window. The
  terminal shows a text placeholder instead.

See [known limitations](https://dhruvasagar.github.io/lattice/docs/start/known-limitations/) for the full list.

---

## Design goals

These are in priority order, for when they conflict. A worse experience for
the user outweighs all four.

1. **Performance.** You shouldn't be able to notice any delay between pressing
   a key and seeing the result. The goal is to match or beat the fastest
   editors and always draw within one display frame, even under load. The UI
   thread does no file access, parsing or text shaping.
2. **Extensibility.** Plugins use one typed API, defined in WIT, and run
   sandboxed. Your own config uses it too, with no vimscript, elisp or Lua.
3. **Extensible vim editing.** The vim grammar is also the API for commands.
   Adding a motion, operator or text object is a normal thing for a plugin to
   do, and `:` commands run through the same dispatcher.
4. **Asynchronicity.** The UI, core and plugins communicate by passing
   messages. Each document has its own task, and the UI draws from snapshots,
   so it never waits for an edit to finish. Plugins run in parallel across
   cores.

The [design spec](docs/dev/architecture/design.md) explains the reasoning,
including where lattice deliberately differs from vim and emacs. There is also
a [comparison with Zed](docs/dev/architecture/comparison-zed.md), the closest
editor in design.

---

## Documentation

Everything below is published at **<https://dhruvasagar.github.io/lattice/>**
and lives in this repository under `docs/`. The site is rebuilt from `main`,
and its build fails on a dead link.

**Using the editor** — the [user documentation](https://dhruvasagar.github.io/lattice/docs/)
([`docs/user/`](docs/user/)): getting started, the tutor, every mode and
command. The same pages are the editor's own `:help`.

**Writing a plugin**

|                                                                                                                          |                                                                                                                                                                                            |
|--------------------------------------------------------------------------------------------------------------------------|--------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| [Plugin authoring guide](docs/dev/guides/plugin-authoring.md)                                                            | Toolchain, ABI and versions, the `plugin.toml` manifest, sync vs async seams, the runtime contract. Read first.                                                                            |
| [Plugin patterns](docs/dev/guides/plugin-patterns.md)                                                                    | Recipes: an operator, an action, a motion, an ex-command, a mode with options, a picker, events, reading the buffer and syntax tree, persistent state. Code quoted from plugins CI builds. |
| [Plugin-API reference](docs/dev/reference/plugin-api.md) ([site](https://dhruvasagar.github.io/lattice/dev/plugin-api/)) | Generated from the WIT: every world and its entry points, every seam, function signature, type and field, with examples. As JSON: [`plugin-api.json`](docs/dev/reference/plugin-api.json). |
| [Bundled plugins](plugins/)                                                                                              | `comment`, `auto-pair`, `project`, `treesitter-context`, `lighthouse`, `refactor` — small, complete templates.                                                                                                       |

**Contributing to the editor**

|                                                                       |                                                                                                        |
|-----------------------------------------------------------------------|--------------------------------------------------------------------------------------------------------|
| [Developing lattice](docs/dev/guides/developing-lattice.md)           | **Start here** — dev loop, architecture mental model, mode ownership, "add your first X" walkthroughs. |
| [Developer documentation](https://dhruvasagar.github.io/lattice/dev/) | Every design fragment, guide and audit, organised by subsystem ([`docs/dev/`](docs/dev/)).             |
| [Design spec](docs/dev/architecture/design.md)                        | Authoritative for what should exist.                                                                   |
| [Implementation ledger](docs/dev/operations/implementation.md)        | Authoritative for what does exist.                                                                     |
| [Crate map](docs/dev/reference/crates.md)                             | All workspace crates, layered by dependency, with what each owns.                                      |
| [Rust API](https://dhruvasagar.github.io/lattice/api/)                | rustdoc for every crate (locally: `cargo doc -p <crate> --no-deps --open`).                            |
| [Benchmarks](docs/dev/operations/benchmarks.md)                       | Latest measured numbers vs. the §8.2 commitments.                                                      |
| [How the API docs are generated](docs/dev/architecture/api-docs.md)   | What is derived from what, and the tests that keep it current.                                         |

When something disagrees, `design.md` and `implementation.md` are the
authoritative sources for what should exist and what currently does.

**For AI agents** — [`AGENTS.md`](AGENTS.md) (orientation for agents working
in this repo) and [`CLAUDE.md`](CLAUDE.md) (the project's working rules). On the
site, [`llms.txt`](https://dhruvasagar.github.io/lattice/llms.txt) indexes
every doc as plain Markdown, and
[`llms-full.txt`](https://dhruvasagar.github.io/lattice/llms-full.txt) is
everything needed to write a plugin in one file.

---

## Community

- [Discord](https://discord.gg/qbTW5gP4mz) — chat, quick questions, showing what you built.
- [Discussions](https://github.com/dhruvasagar/lattice/discussions) — questions and ideas worth finding again.
- [Issues](https://github.com/dhruvasagar/lattice/issues) — bugs and concrete feature requests.

---

## Contributing

See [CONTRIBUTING.md](./CONTRIBUTING.md). In short: the design doc is
load-bearing (open an issue with the design rationale before a non-trivial
PR), the four design goals above override stylistic preferences when
they conflict, and there are no backwards-compatibility shims for vim or
emacs configs — that's an explicit non-goal.

---

## License

Licensed under the [MIT License](LICENSE).

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you shall be licensed as above,
without any additional terms or conditions.
