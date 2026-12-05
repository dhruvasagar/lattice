---
summary: "Typed configuration: :set syntax, layered resolution (defaults / TOML / runtime / mode contributions / per-buffer), groups, and how to find every registered option."
related: [set, option, customize]
---

# Options

Options are lattice's **typed configuration knobs**. Every
toggle, threshold, and behavior selector — `number`, `tabstop`,
`foldmethod`, `lsp.log.display` — is a registered option with a
type, a default, a doc string, and an owning group. Options are
the surface the user touches when they want to change how the
editor behaves; modes, plugins, and the renderer all read the
same options through one resolver.

> **Two surfaces, one model.** This doc covers the *concepts*:
> what an option is, how to set one, where the value comes from,
> how `:set` and TOML interact. For the **live list of every
> registered option** with current values and doc strings, run
> `:options` — the reference is generated at call time from the
> registry, so it stays current as new options ship. For a
> per-option deep-dive (default, current, valid values, full
> doc) run `:describe-option <name>`.

---

## Quick reference

| Command                          | Meaning                                                                        |
|----------------------------------|--------------------------------------------------------------------------------|
| `:set NAME`                      | Boolean: set to `true`                                                         |
| `:set noNAME`                    | Boolean: set to `false`                                                        |
| `:set NAME=VALUE`                | Set to `VALUE` (parsed against the option's type)                              |
| `:set NAME?`                     | Show the option's current value (echo only, no buffer)                         |
| `:options`                       | Live reference: every option, grouped by group, with type / current / doc      |
| `:describe-option NAME`          | Full metadata for one option (default + current + valid values + full doc)     |
| `:apropos PATTERN`               | Search options + commands + events for matching names / docs                   |

`<Tab>` after `:set ` enumerates option names; for enum-typed
options, `<Tab>` after `:set NAME=` enumerates valid values.

---

## Concepts

### Typed options

Every option carries a Rust type at compile time (`bool`, `i64`,
`String`, or a domain enum like `FoldMethod` /
`BufferDisplayPreference`). The type drives:

- **Parsing.** `:set tabstop=8` succeeds; `:set tabstop=eight`
  produces `E521: number required after =`.
- **Validation.** Range / shape checks live next to the
  declaration. `:set tabstop=999` echoes the validator's
  message (`tabstop must be 1..=32`).
- **Tab completion.** Enum-typed options enumerate their valid
  values; `:set foldmethod=<Tab>` cycles through `manual`,
  `indent`, `markdown`, `syntax`, `lsp`, `diff`.

The internal hot path reads options by **type**, not by name —
the renderer's `option_cache.tabstop` lookup is a struct field
load, not a map probe. Names appear only at the boundary
(`:set`, TOML keys, the customize buffer view).

### Layered resolution

Each option's *effective* value at any point is the resolved
result of several layers, with later layers overriding earlier
ones:

1. **Built-in default** — the value the option was registered
   with (`Tabstop = 8`, `Wrap = false`).
2. **TOML overrides** — keys from your `~/.config/lattice/lattice.toml`
   (and a project's `.lattice/config.toml`) loaded at startup.
3. **Runtime `:set`** — explicit settings during the session.
4. **Mode contributions** — modes can contribute options via
   `Mode::options()`. Example: `help-mode` contributes
   `ReadOnly = true` and `Wrap = true`; activating it on a
   buffer flips both for that buffer regardless of the global
   default. Major modes contribute first, then minor modes
   layer on top.
5. **Per-buffer locals** — explicit per-buffer overrides
   (the future `:setlocal NAME=VALUE` form).

The resolved value is cached per buffer; every change to any
layer triggers a rebuild for the affected buffers. The renderer
sees only the resolved values — it doesn't know which layer the
value came from.

### Groups

Options are organized into **groups** for navigation and
`:customize`. The built-in groups are:

- **`editor`** — bare-named editor options (`tabstop`, `number`,
  `wrap`, `foldmethod`, ...). Reserved namespace; plugins
  declare their options under their own prefix.
- **`display`** — visual-presentation options across modes:
  per-feature buffer-display preferences (`lsp.log.display`,
  `hover.display`, ...), gutter contents, current-line
  highlight.
- **`editing`** — search / indent / auto-pair behavior.
- **`completion`** — insert-completion knobs (sources,
  priorities, commit chars, ghost text).
- **`lsp`** — every option owned by an LSP mode
  (`lsp-completion-mode`, `lsp-diagnostics-mode`, ...).
- **`picker`** — file finder / command palette / symbol search.
- **`pane`** — per-pane behaviour. Today:
  `pane.buffer-history-size` (default `100`), how many buffers each
  pane remembers in the trail `<C-6>` / `<C-7>` walk — see
  [buffers](help:buffers).
- **`filetree`** / **`oil`** / **`help`** — mode-specific
  options for those buffer kinds.
- **`appearance`** — theming, sprite icons, font rendering.

### The customize view

`:customize <name>` shows a group (`:customize window`), a plugin's
namespace (`:customize treesitter-context`) or the options a mode sets
(`:customize rust-mode`) as a buffer, `*customize:<name>*`. Its text is
`lattice.toml`: one `key = value` line per option, with comments under it
giving the option's doc, its default, where its value came from
(`default`, `from lattice.toml`, `set this session`), its allowed values,
and whether it is read only at startup. `:customize` with no name opens a
picker over every group and mode with options to show.

```toml
ui.window.decorations = "full"
# OS window chrome (GPUI only; ignored by the terminal UI). ...
# default full · default · one of full | none | transparent
# read once, at startup: a change applies after a restart
```

Any line can be copied into `lattice.toml` as it is.

Each option folds: `<Tab>` on its value hides the comments under it and
leaves the value, and `<S-Tab>` folds them all, leaving only the values.
A fold stays as you left it when the view is read again.

**Changing values.** Edit the values as you edit any text (`ci"`, `cw`,
`.`, `:s`), then `:w` to apply them for this session. `:w` applies all
of them or none: if one value is one its option refuses, a key is not
an option of the view, or the text is not TOML, nothing changes, the
echo says why, and each refused line gets a `✗ not applied: …` row
under it until the next `:w`. A deleted line changes nothing; to put an
option back to its default, write the default the comment names, or put
the cursor on its line and run `:customize-reset`, then `:w`. An option
read only at startup says, after `:w`, that it waits for a restart.

The headerline above the view counts the values you have changed and
not yet applied. A value `:w` would refuse is marked as you type: an
error sign in the gutter on its line, and the headerline names the
problem.

In Insert mode, `<C-Space>` after a value's `=` offers the values its
option allows, each with its doc; with `completion.auto_trigger` on,
typing a value's opening quote offers them too. Accepting one typed without quotes adds them. `gr`, or opening the view again, reads the values
again, except in a view holding changes `:w` has not applied, which
keeps them. A value changed elsewhere (`:set`, a plugin) shows in an
open view without your pressing a key.

**What a value looks like.** Each value is coloured by what it holds: a
switch that is on, one that is off, a value from a fixed set, free text.
The window draws a rounded box under each one as well, outlined in that
colour and covering exactly the value's characters, so nothing moves when
you switch between the window and the terminal. The colours are theme
elements you can change:

```
:set theme.field.toggle.on.fg=#a6e3a1
:set theme.field.toggle.off.fg=#6c7086
:set theme.field.choice.fg=#89b4fa
:set theme.field.text.fg=#cdd6f4
:set theme.field.widget.bg=#313244
```

**Clicking a value.** A click on a switch's `true` or `false` writes the
other one. A click on an enum's value opens its values at the value, each
with its doc; the one you pick replaces the old value whole, and `<Esc>`
leaves it as it was. Both are edits like any other, so `:w` applies them
and `u` undoes them. A click anywhere else only moves the cursor.

**Keeping values.** `:w` lasts for this session. `:customize-save` keeps
the view's values in your `lattice.toml`: it writes each value the file
does not already hold, and leaves out an option at its default that the
file does not mention. A key the file sets is changed where it is, in
the form the file wrote it (a dotted key, a `[table]`, a quoted name);
a key it lacks is added above its first `[table]`. Comments and layout
stay. `:customize-save <file>` writes another file, given as an
absolute path or under `~/`. It refuses while the view holds edits `:w`
has not applied (save what the options hold, so `:w` first, or `gr` to
drop them), and while the file is open with unsaved changes. Your
`init.rs` runs after `lattice.toml` at every start, so an option it
sets says so in the view, and saving one warns that `init.rs` wins.

An option that another option's name extends is written as one quoted
key, `"display.indent-guides" = true`, because TOML cannot hold a value
at `display.indent-guides` and a table there for
`display.indent-guides.char`. `lattice.toml` reads that spelling too.

### Customizable vs internal

Options carry a `customizable` flag. The default is `true` —
the option appears in `:set` autocompletion, in `:options`, and
in the `:customize` group view. A handful are
`customizable = false`: engine-internal state that's mode-driven
or cascade-driven, not user-typed. Example: `read-only` is
contributed by `help-mode` / `file-tree-mode` / the LSP log
modes — users who want a particular buffer read-only enable the
appropriate mode rather than typing `:set read-only=true`.
`:options` hides `customizable = false` entries; they still
respond to `:describe-option <name>` (so you can see the
mechanism), but the live reference focuses on what users
actually configure.

---

## Where to set what

### Static settings: TOML

Put values that should persist across sessions in
`~/.config/lattice/lattice.toml`. Project-level overrides live in
`.lattice/config.toml` at the repo root and override user-level
on a per-project basis. The TOML keys mirror the option names
verbatim:

```toml
# ~/.config/lattice/lattice.toml
number = true
tabstop = 4
foldmethod = "syntax"
"lsp.log.display" = "split-h"
"hover.display" = "popup-cursor"
```

Dotted names need quoting in TOML (`"lsp.log.display"`).
Unknown keys produce a startup warning rather than an error —
the editor still launches.

#### Reloading

`:reload-config` reads both files again and applies them, then
reloads `[plugins]` and `init.rs`, the same order as startup, so
`init.rs` still wins where both set something. An option whose
line you deleted goes back to its default, unless you changed it
with `:set` since; a line that no longer parses keeps the old
value and says why. `*messages*` lists what went back to its
default, and names any setting that is read only at startup
(the GUI window's decorations, the terminal's key reporting),
which takes effect the next time lattice starts.

#### Plugin options

**A plugin's options go here too**, though plugins load after this
file is read. Each value is held until its plugin declares the
option, and again if the plugin reloads. Lists and records are
ordinary TOML:

```toml
[org]
agenda-files = ["~/notes", "~/work"]

[[org.capture-templates]]
key = "t"
target = { file = "~/notes/inbox.org" }
```

A release plugin can be installed from the same file, so one
file both installs a plugin and configures it. `[plugins.<id>]`
declares the install; the plugin's own table holds its options:

```toml
[plugins.org]
release = "dhruvasagar/lattice-org-plugin"

[org]
directory = "~/notes"
agenda-files = ["~/notes"]
```

See [installing plugins from `lattice.toml`](help:plugins#installing-plugins-from-lattice-toml)
for the `[plugins]` table's fields. `plugins` itself is not an
option namespace, and a project's `.lattice/config.toml` cannot
declare plugins.

It is checked when the plugin declares the option: a misfit keeps
the default, and `*messages*` names the field that failed. A name
no plugin declares (a typo) is reported once plugins have loaded.
A project's `.lattice/config.toml` overrides your file, and
`init.rs` overrides both.

A project file cannot set what decides a plugin's reach: an
option a plugin's file or program access follows (`org.directory`,
`org.babel.languages`, `org.babel.tangle-directories`), or a switch
that turns a plugin's mode on or off (`org.enabled`,
`org.babel.enabled`). A repository you clone may carry one, and it
would be choosing what your plugins may write and run. Such a key
is skipped, `*messages*` names it, and your own value stands.

### Runtime tweaks: `:set`

Use `:set` for mid-session changes. The change applies for the
rest of the session and is *not* persisted to TOML.

```vim
:set wrap
:set tabstop=4
:set hover.display=active-pane
```

### Programmable logic: `init.rs`

Programmable configuration (custom keymaps, autocmds, hooks,
custom commands) lives in your `init.rs` module — a Rust source
file compiled to WASM and loaded by the plugin host with a boot
capability set. Static settings stay declarative (TOML); logic
stays code (Rust → WASM). This is the *one* extension substrate;
there is no Lua / vimscript / elisp.

> **Status:** static settings run through TOML + `:set`, and the
> programmable surface now ships too — the WASM plugin host and the
> `init.rs` (Rust→WASM) config loader are live (`:reload-config`),
> and core plugins (e.g. `auto-pair`) load at boot. See
> [`init`](help:init) and [`core-plugins`](help:core-plugins).
> Track progress in
> [`../dev/operations/implementation.md`](../dev/operations/implementation.md).

---

## Tab completion

`:set <Tab>` enumerates every customisable option name plus the
`noNAME` form for boolean options. After `:set NAME=`, `<Tab>`
enumerates valid values when the option's type knows them
(enums emit their variants; booleans emit `true` / `false`;
strings and integers offer no completion).

`:describe-option <Tab>` enumerates *every* registered option,
customisable or not — useful when you want to read the doc for
an internal option without setting it.

---

## Edge cases

### Cascades

Some option changes trigger follow-on changes. Setting
`relativenumber = true` implies `number = true` (vim's
behaviour). The cascade hook runs after each set and is
idempotent — setting `relativenumber` repeatedly doesn't
re-fire downstream effects.

### `:set NAME?` doesn't change anything

The query form (`:set tabstop?`) echoes the current value but
runs no event publishing, no cascade, no validator. It's safe
on every option, including read-only ones.

### Failures echo and leave state untouched

A failed parse, a failed validator, or a failed type-mismatch
on `:set noNAME` (called against a non-bool) all echo the
specific error and leave the option's value unchanged. State
remains consistent.

### Mode contributions can't be hand-overridden

If `help-mode` is active on a buffer and contributes
`Wrap = true`, typing `:set nowrap` against that buffer wins
in vim's sense (later layer overrides earlier), but the moment
you re-enter the buffer or activate any mode, the
mode-contributed value re-applies. The future `:setlocal`
form lands a per-buffer-local layer that wins over modes; for
v1, prefer toggling the mode (`:help-mode` to deactivate
help-mode for the buffer) over fighting its contributions.

---

## See also

- `:help modes` — what major / minor modes are, how
  `:<mode-name>` toggles work, mode option contributions.
- `:help completion` — the insert-completion options
  (`completion.source.*.priority`, `completion.ghost_text`).
- `:help lsp-mode` — the LSP gate option semantics.
- `:options` — **live** reference of every registered option.
- `:describe-option <name>` — full metadata for one option.
- `:apropos <pattern>` — search options + commands + events.
- [`../dev/architecture/design.md`](../dev/architecture/design.md) §5.12 — the configuration
  system spec (typed options, layered resolver, customize
  buffer view).
