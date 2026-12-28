+++
title = "Installation"
description = "Install Lattice from a release archive, the install script, or source"
+++

Lattice is an **alpha**. The editor is usable; the distribution is new.
Binaries are unsigned — see [Gatekeeper](#macos-gatekeeper) below if macOS
refuses to open one.

## Install script (macOS, Linux)

```sh
curl -fsSL https://raw.githubusercontent.com/dhruvasagar/lattice/main/install.sh | sh
```

Installs into `~/.local` (`~/.local/bin/lattice` plus the bundled plugins
under `~/.local/share/lattice`). Override with `--prefix`:

```sh
curl -fsSL https://raw.githubusercontent.com/dhruvasagar/lattice/main/install.sh | sh -s -- --prefix /usr/local
```

Add `~/.local/bin` to your `PATH` if it isn't there already.

The script installs the GPU-rendered build when a release publishes one for
your platform, and the terminal-only build otherwise. The GPU build opens a
window; `lattice --tui` runs it in the terminal, which is also what it does
with no display reachable. Pin a build with `--gui` (fail if it is not
published) or `--cli`:

```sh
curl -fsSL https://raw.githubusercontent.com/dhruvasagar/lattice/main/install.sh | sh -s -- --cli
```

## Release archives

Download from the [releases page](https://github.com/dhruvasagar/lattice/releases).

| Platform | Architectures | TUI | GUI |
|---|---|---|---|
| macOS | x86_64, aarch64 | `.tar.xz` | `.tar.xz` |
| Linux | x86_64, aarch64 | `.tar.xz` | `.tar.xz`, `.AppImage`, `.deb` |
| Windows | x86_64, aarch64 | `.zip` | `.zip` (x86_64) |

The `lattice-*` archives are the terminal build — the one to use over SSH or
on a server. The `lattice-gui-*` archives are the same editor plus the
GPU-rendered window, which is what `lattice` then opens (`--tui` for the
terminal). ARM Linux and ARM Windows GUI
builds are best-effort and may be absent from a given release.

Every archive unpacks to a relocatable prefix — put it anywhere:

```
lattice-<version>-aarch64-macos/
  bin/lattice
  share/lattice/plugins/…   # bundled plugins; keep these beside bin/
```

`bin/lattice` finds its plugins through `../share/lattice/plugins`, so move
the whole directory rather than just the binary. Verify your download against
the release's `SHA256SUMS`:

```sh
shasum -a 256 -c SHA256SUMS
```

### macOS Gatekeeper

Archives downloaded in a browser are quarantined, and macOS will refuse to
run an unsigned binary. Clear the flag:

```sh
xattr -dr com.apple.quarantine lattice-<version>-aarch64-macos
```

Downloads made with `curl` — including the install script — are not
quarantined, so this step only applies to browser downloads. There is no
signed installer yet; notarisation needs a paid certificate.

## From source

```sh
git clone https://github.com/dhruvasagar/lattice
cd lattice
cargo build --release
cargo xtask build-core-plugins   # builds the bundled plugins
./target/release/lattice
```

The GPU renderer is behind a cargo feature:

```sh
cargo run --features gui -- --gui
```

Requires Rust **1.94+** (edition 2024, pinned in `rust-toolchain.toml`) and
the `wasm32-wasip2` target for the plugin build:
`rustup target add wasm32-wasip2`. Install the toolchain via
[rustup](https://rustup.rs/).

`cargo xtask build-core-plugins` is not optional — without it the editor
starts with no bundled plugins and no error, because an absent plugin
directory is indistinguishable from an empty one.

## Requirements

- **macOS** 14+, or **Linux** with kernel 5.10+, or **Windows** 10+
- **Build:** Rust 1.94+, `clang` (tree-sitter), `cmake` (some native deps)
- **GPU mode (optional):** Metal on macOS, Vulkan on Linux
- **A programmable config (optional):** Rust with the `wasm32-wasip2` target.
  The editor itself runs with no Rust on the machine — but `init.rs` is Rust,
  and lattice compiles it locally. `lattice --scaffold-init` checks for both
  and adds the target for you when `rustup` is installed; otherwise:

  ```sh
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # rustup.rs
  rustup target add wasm32-wasip2
  ```

  Details: [configuring with `init.rs`](@/docs/config/init.md#what-you-need).

## Verify your install

```sh
lattice --version
```

Prints the version. To confirm the bundled plugins were found, open the
editor and run `:plugins` — `auto-pair`, `treesitter-context`, `project`,
`comment`, `lighthouse`, `refactor` and `layout` should each be listed as
`bundled`.

## Not yet available

Homebrew, `cargo install`, `.dmg` and `.msi` are not available yet. See
[known limitations](@/docs/start/known-limitations.md).

## Next steps

- [Getting started](@/docs/start/getting-started.md) — ten-minute orientation
- [Modal editing](@/docs/editing/modal-editing.md) — the vim grammar
- [Known limitations](@/docs/start/known-limitations.md) — what doesn't work yet
