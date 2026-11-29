---
summary: "What doesn't work yet, and what is deliberately absent."
---

# Known limitations

Lattice is an alpha. This page is the honest list — check it before
filing an issue, and file anyway if your case is worse than what's written
here.

## Distribution

- **Binaries are unsigned.** macOS quarantines browser downloads; clear it
  with `xattr -dr com.apple.quarantine <dir>`. No `.dmg`, no `.msi`, no
  notarisation — those need a paid certificate.
- **No Homebrew, no `cargo install`.** Use the install script or a release
  archive. See [installation](https://dhruvasagar.github.io/lattice/install/).
- **ARM Linux and ARM Windows GUI builds are best-effort** and may be missing
  from a release. The terminal build is available on every platform.
- **Windows executables have no embedded icon.**

## Editor

- **The window is the default from 0.9.8; `--tui` opens the terminal.** Both
  are first-class.
- **In the window on Windows, dead keys and input methods do not work yet.**
  The window takes each key as pressed, so some characters on a non-US layout
  may not type correctly either. Use `--tui` there: your terminal works out
  the text.
- **Input methods in the window on Linux have not been tried with a real
  one.** One left on can also take keys you press in Normal mode, so turn it
  off there. Dead keys and the Compose key work in every mode. While you
  type, pressing `<Esc>` right after a dead key types its accent first.
- **`:lsp-install` covers 12 language servers.** Some need `npm` or Go, and
  the ones it downloads directly (`rust-analyzer`, `lua-language-server`,
  `taplo`, `marksman`) have no Windows download yet. Install any other server
  yourself and point lattice at it. Run
  `:help lighthouse` for the list.
- **Org-mode is not bundled.** It is a separate plugin you install from its
  releases, with two lines in `lattice.toml`. See [org](help:org).
- **The Claude Code and opencode integrations need their own CLI installed.**
  [`:claude`](help:claude-code-mode) requires the `claude` CLI on your
  `PATH`; [`:opencode`](help:opencode-mode) requires the `opencode` CLI.
  Lattice provides the editor-side integration, not the agent itself.
- **Concealment has no settings.** Markup hiding works and both renderers
  paint it, but there is no `conceallevel` / `concealcursor` equivalent:
  the cursor line reveals in Insert and Replace, always, and only org
  declares conceal rules today.
- **No crash reporter**, and no accessibility work has been done yet.

## Grammar and commands not yet implemented

- In `:!cmd`: `%` / `#` for file names, `:!!`, and `:r !cmd`.
- A few ex-range forms: `;` between addresses, `\/` / `\?` / `\&`, and `*`.
  Everything else in [ranges](help:ex-commands) works. Range commands
  beyond `:d`, `:y`, `:>`, `:<`, `:s`, `:g` and `:narrow` — `:m`, `:t`,
  `:normal`, `:sort`, `:j` — do not exist yet.
- A substitute with a range other than `%` has no live preview.
- Completion inside `:s/.../.../`.
- `:autocmd` / `:add-hook`.
- `:customize` — browsing and picking groups/modes works, and
  `:customize-edit <name>` opens the option in the `:` line via `:set`; there
  is no TOML write-back, so a change made this way is not persisted back to
  your config file.
- `:history-*` (the dashed spelling) does not exist; use `:history
  [commands|searches|pane-buffers]` instead — it ships today with all three
  kinds.
- Terminal buffers: mouse passthrough.

## Deliberately absent

- **No vimscript, no Lua, no elisp.** WASM is the single extension
  substrate; your config is Rust compiled to WASM
  ([init](help:init)). This is a design decision, not a gap. Its cost is
  that a programmable config needs a Rust toolchain with the `wasm32-wasip2`
  target on the machine that runs the editor — the editor itself does not,
  and `lattice --scaffold-init` tells you what is missing.
- **No vim/emacs config compatibility.** Explicit non-goal.
- **Embedded widgets** are post-1.0. Images and PDF pages are drawn in the
  window; the terminal shows a text placeholder instead.

## Reporting

[Open an issue](https://github.com/dhruvasagar/lattice/issues) with your
platform, `lattice --version`, and whether `:plugins` lists the six bundled
plugins. If it doesn't, say so — that is its own bug and it hides others.
