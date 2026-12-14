+++
title = "Why Lattice?"
description = "What makes Lattice different from Vim, Neovim, Emacs, and Zed"
+++

Lattice starts from a simple observation: every editor makes architectural trade-offs you can feel when you use it. Lattice makes different ones.

## Everything is a buffer

Open a file? It's a buffer. Open the file tree? Buffer. Run a search? Results buffer. Open a terminal? Terminal buffer. All composable in splits, all navigable with `:bn` / `:bp` / `:ls` / `:bd`. There is no "sidebar" concept — panes are whatever buffers you put in them.

This means:
- The file tree is a buffer you can search, split or close
- Directory listings are buffers: edit the names, and `:w` renames the files
- Search results are a buffer: edit them, and `:w` saves the changes to their files
- The terminal's output is something you can search, select and yank with vim keys

## Language models, called directly and held to review

Lattice talks to a model's HTTP API itself — Anthropic, Gemini, or any OpenAI-compatible server, a local one included. No agent process sits between you and the model, so the request is yours to inspect (`:llm-inspect`) and its settings are yours to change, per buffer.

It follows the rest of the design rather than sitting beside it:

- **Asking is a vim operator.** `<leader>aa` takes a motion or text object, so `<leader>aaip` asks about a paragraph — from a source file, a compiler error, a terminal. Grammar you already have is the interface.
- **Every surface is a buffer.** Chats, running requests, attached context, MCP servers: navigable, searchable and splittable like any other buffer.
- **Review is the default.** A model's edit or a rewrite opens as a diff you accept or reject; a shell command asks first and shows the whole command. Trust, when you grant it, is per chat, covers edits only, and is never saved.
- **What leaves the machine is yours to control.** Keys never appear in logs, exports, session files or error text; `llm.exclude` keeps secrets from ever being sent; a cloned repository's config can narrow what the model may do but never widen it.
- **Async, like everything else.** Requests run off the UI thread and stream; you keep editing.

Read the [language models guide](@/docs/llm/llm-guide.md).

### And coding agents, under the same review

When you want an agent's own loop rather than lattice's, run it in a buffer: [opencode](@/docs/llm/opencode-mode.md) as a conversation buffer over the Agent Client Protocol, or [Claude Code](@/docs/llm/claude-code-mode.md) and [pi](@/docs/llm/pi-mode.md) in their own terminal interfaces. An agent's edit opens as the same diff review a model's does, a command it wants to run asks first, and trust starts off in every session. `lattice --mcp` hands any agent the plugins' tools, such as org's agenda. Read [coding agents](@/docs/llm/coding-agents.md).

## A real magit, and org as a plugin

[Magit](@/docs/git/magit.md) is the reason many people never leave Emacs, and Lattice has it: the status buffer, staging by hunk, commit, rebase, blame, stash, log and transient menus, driven with the same vim grammar as any other buffer. It is a port of the porcelain, not a status panel over `git`. Neovim's fugitive is a fine tool and a different one, and Zed and Helix have nothing equivalent.

[Org-mode](@/plugins/org.md) shows how far the plugin API goes. The agenda, capture, clocking, running code blocks and export are one WebAssembly plugin, installed from two lines of `lattice.toml`, with no Rust toolchain on your machine.

## WASM plugins, not Lua/vimscript/elisp

Every extensible editor embeds a scripting language. That language determines the ceiling on plugin performance, safety, and portability. Lattice uses the WebAssembly Component Model — not Lua, not vimscript, not elisp.

| | Lattice (WASM) | Neovim (Lua) | Emacs (elisp) |
|---|---|---|---|
| **How it runs** | Compiled to native code | LuaJIT on most platforms | Byte-code, or native code where supported |
| **Permissions** | Only what you grant | Same as the editor | Same as the editor |
| **Compute limit** | Yes | No | No |
| **Language** | API defined in WIT; plugins are in Rust today | Lua or vimscript, plus others in separate processes | elisp, plus native modules |
| **If a plugin crashes** | Lattice shuts it off | Lua errors are caught, but native code can crash the editor | elisp errors are caught, but native code can crash the editor |

Your `init.rs` compiles to WASM too, and uses the same plugin API.

## A GPU window and a full terminal UI

Lattice has two renderers running the same editor. The window draws on the GPU through GPUI, with ligatures, images and PDF pages. The terminal UI has the same modes, commands and plugins, so you can use it over SSH.

**What this means for you:** you get a native window on your own machine, and the same editor over SSH. A few features work in only one of them; see [known limitations](@/docs/start/known-limitations.md).

## Async by construction, not by retrofit

Lattice's core is built on three layers (UI / Core / Plugins) communicating via typed message passing over tokio. The UI thread does no file access, parsing or text shaping. Language servers, plugins, searches and model requests all run off it.

Compare:
- **Vim and Neovim:** background jobs run separately, but most plugin code runs on the main thread, so a slow plugin holds up your typing
- **Emacs:** processes such as `M-x compile` run in the background, but elisp mostly runs on the main thread, so slow elisp holds up your typing
- **Zed:** multi-threaded by design, also written in Rust, and the closest to lattice. See the [detailed comparison](https://github.com/dhruvasagar/lattice/blob/main/docs/dev/architecture/comparison-zed.md)

## Extensible vim grammar

Lattice follows vim's grammar closely (operators, motions, text objects, registers, ranges, counts) and lets plugins extend it. Some vim commands and range forms are [still missing](@/docs/start/known-limitations.md). Adding a new motion, text object, or operator is a first-class API — including tree-sitter-driven variants.

One deliberate deviation: the `:` command line and the functional API are unified into a single typed `CommandRegistry` with one dispatcher. Every ex-command, plugin contribution, and palette entry flows through the same `execute(...)` call.

## Where Lattice is not (yet) for you

Lattice is an alpha. Vim editing, tree-sitter, both renderers and the plugin system are in place, and language server support covers everyday use. Accessibility support and a crash reporter are still to come before 1.0, along with more polish. Until then:

- **Stability:** expect rough edges, and breaking changes
- **Plugin ecosystem:** the plugin API exists but the ecosystem is sparse
- **Windows support:** CI runs the full test suite on Windows and release archives ship for it, but macOS and Linux are the primary development targets and have seen more daily-driver use
- **The window:** on Windows, dead keys and input methods don't work yet, and some characters on non-US layouts may not either, so use the terminal UI for them; on Linux, input methods haven't been tried with a real one
- **Accessibility:** there is no screen reader support yet

If those sound fine, read the [getting started guide](@/docs/start/getting-started.md).
