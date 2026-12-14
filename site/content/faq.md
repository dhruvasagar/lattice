+++
title = "FAQ"
description = "Frequently asked questions about Lattice"
+++

## General

### Is Lattice stable?

Not yet. Lattice is an alpha: usable for daily editing, but expect rough edges, and breaking changes before 1.0. Vim editing, tree-sitter, both renderers and the plugin system are in place, and language server support covers everyday use. Accessibility support and a crash reporter are still to come before 1.0, along with more polish. See [known limitations](@/docs/start/known-limitations.md) for current gaps, and the [implementation ledger](https://github.com/dhruvasagar/lattice/blob/main/docs/dev/operations/implementation.md) for detailed progress.

### What platforms are supported?

macOS 14+, Linux (kernel 5.10+), and Windows 10+ — x86_64 and aarch64 on all
three. macOS and Linux are the primary development targets; Windows runs the
full test suite in CI on every commit and ships release archives, but has
seen less real-world daily-driver use than macOS and Linux. ARM Windows GUI
builds are best-effort and may be absent from a given release.

### Is there a GUI?

Yes — Lattice has two renderer backends: a TUI renderer (terminal) and a GPUI renderer (native GPU window). From 0.9.8 `lattice` opens the GPU window and `lattice --tui` opens the terminal; with no display reachable (SSH, a server) it opens the terminal on its own. The window ships for macOS, Linux (AppImage/`.deb`), and Windows x86_64.

### Does it work over SSH?

The TUI renderer works in any terminal, including over SSH, tmux, or any terminal multiplexer.

### What license?

MIT. See [LICENSE](https://github.com/dhruvasagar/lattice/blob/main/LICENSE).

## Vim/Neovim users

### Is it compatible with vim/Neovim configs?

No. Lattice uses its own configuration format (`init.rs` compiled to WASM, plus TOML for static settings). There is no vimscript or Lua compatibility layer — this is an explicit non-goal.

### Does it support vim plugins?

No. Lattice has its own plugin system based on WASM Component Model. Vim plugins are not supported.

### Does it implement all of vim's grammar?

Lattice targets strict vim semantics for the core grammar (operators, motions, text objects, registers, ranges, counts). The [vim-compatibility doc](https://github.com/dhruvasagar/lattice/blob/main/docs/user/modal-editing.md) lists known gaps.

### Can I use my vim keybindings?

The default keymap is vim. Many keybindings match vim defaults. You can rebind any key in `init.rs`. There is no automatic vimrc migration path.

## Emacs users

### Does it support Emacs keybindings?

There is an `emacs-keys-mode` minor mode that provides `C-x` leader-style bindings. See the [emacs-keys-mode docs](@/docs/config/emacs-keys-mode.md).

### Does it have an equivalent of org-mode?

Yes, as an out-of-repo WASM plugin — [`dhruvasagar/lattice-org-plugin`](https://github.com/dhruvasagar/lattice-org-plugin), documented at [org-mode](@/docs/config/org.md). It isn't bundled with the editor or the installer: each release is published ready-built, and one `[plugins.org]` table in `lattice.toml` installs it. [org-clients](@/plugins/org-clients.md), which keeps one org file per client, is built on top of it. The everything-is-a-buffer architecture is what makes it possible without any editor-side special-casing.

### Does it have magit?

Yes, built in: a port of the porcelain, not a status panel over `git`. The status buffer, staging by hunk, commit, rebase, blame, stash, log and transient menus, all driven with the vim grammar. `:magit-status` opens it. See [magit](@/docs/git/magit.md).

### Can I use elisp?

No. Lattice uses WASM Component Model as the single extension substrate — no elisp, no embedded languages.

## AI

### Does Lattice have AI features?

Yes, in two forms. Lattice calls a [language model](@/docs/llm/llm-guide.md) itself: `<leader>aa{motion}` asks about any text, `<leader>ar{motion}` rewrites it and opens the result as a diff to accept or reject, and `:llm` opens a chat in a buffer. Or run a [coding agent](@/docs/llm/coding-agents.md) — opencode, Claude Code or pi — in a buffer beside your code. Either way, an edit is a diff you review before anything is written.

### Which models can I use? Can I run one locally?

Anthropic, Gemini, and any OpenAI-compatible server, which includes local ones such as Ollama: three lines of `lattice.toml` and no key. A `model=` word at the start of one ask switches the model for that ask. See [configuring models](@/docs/llm/llm.md).

### What does it send, and can a model run commands?

Only what you ask about, plus any context you attach. `:llm-inspect` shows a request exactly as it went over the wire, with the key redacted. `.env` files, keys and certificates are never sent, and a project's config can add to that list but never remove from it. A model has no tools until you give it some; then its edits open as diffs and each shell command asks before it runs. See [what a request carries](@/docs/llm/llm-context-mode.md).

### Can I use Claude Code, opencode or another agent?

Yes. `:opencode` opens opencode's conversation in a lattice buffer, `:claude` runs Claude Code attached to this editor as its IDE, and `:pi` runs pi. Each needs its own CLI installed. With `:set llm.serve_tools`, `lattice --mcp` also hands any agent the plugins' tools. See [coding agents](@/docs/llm/coding-agents.md).

## Technical

### What is "everything is a buffer"?

All UI elements (file tree, terminal, search results, diagnostics, LSP logs) are real editor buffers. There is no fixed sidebar or bottom panel. You split panes to arrange your buffers however you like. Every buffer appears in `:ls`, can be navigated with `:bn`/`:bp`, and uses the same vim grammar.

### How does the WASM plugin system work?

Plugins are WebAssembly Component Model components that use an API defined in WIT. Each one runs in its own WebAssembly sandbox inside the editor, with only the permissions you grant and a limited compute budget. If a plugin crashes, lattice shuts it off and keeps running.

### Can I write plugins in languages other than Rust?

In principle, yes. The API is defined in WIT, so any language that can build WebAssembly components can use it. Today's plugins, guides and SDK are all in Rust. The [plugin authoring guide](@/dev/plugins/plugin-authoring.md) covers the API.

### Why not Lua, vimscript, elisp, or embedded Scheme?

An explicit non-goal. A single WASM substrate means one toolchain, one API surface, one security model. Performance, safety, and portability are fundamentally better than interpreted languages. Users who want scripting have the full Rust ecosystem available through WASM compilation.

### Does Lattice support LSP?

Yes — LSP is a first-class feature. Diagnostics, completions, hover, go-to-definition, references, rename, formatting, signature help, and code actions are all implemented. See the [LSP docs](@/docs/code/lsp.md).

### Does Lattice support tree-sitter?

Yes — tree-sitter provides syntax highlighting, incremental parsing, and structured motion/text objects. See the [languages docs](@/docs/code/languages.md).

### What file size can it handle?

Lattice uses ropey (a rope data structure) for buffer content, so large files (>100MB) should load and edit without excessive memory usage. The rendering path is O(viewport-lines), not O(file-length). We do not have formal large-file benchmarks yet.

### Can I use Lattice as my daily driver?

You can try! Many features work, but you should expect rough edges, missing features, and breaking changes. Back up your work, keep a fallback editor ready, and report bugs on the [issue tracker](https://github.com/dhruvasagar/lattice/issues).

## Community

### How can I contribute?

See the [contributing guide](https://github.com/dhruvasagar/lattice/blob/main/CONTRIBUTING.md). The [developer docs](@/dev/_index.md) cover architecture and development setup. Good first issues are [tagged on GitHub](https://github.com/dhruvasagar/lattice/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22).

### Where do I report bugs?

`:report-issue` in the editor drafts one with your build and platform already in it, and `:w` files it. Or open an issue on the [GitHub issue tracker](https://github.com/dhruvasagar/lattice/issues) by hand; include your platform, Lattice version (`lattice --version`), and steps to reproduce.

### Is there a chat or forum?

Both. For chat there is a [Discord server](https://discord.gg/qbTW5gP4mz) — the quickest way
to ask "is this a bug or am I holding it wrong?". For anything worth finding
again, use [GitHub Discussions](https://github.com/dhruvasagar/lattice/discussions)
(questions, ideas) or [issues](https://github.com/dhruvasagar/lattice/issues)
(bugs): those stay searchable, and a chat scrolls away.
