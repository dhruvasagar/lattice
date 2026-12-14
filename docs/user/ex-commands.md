---
summary: "The : line: built-in commands, arg schemas, tab completion, ranges, aliases, :g / :v / :s with live preview."
related: [ex:, substitute, global]
---

# Ex-commands

The `:` line. Type `:` from Normal mode to enter the cmdline,
type a command, hit `<CR>` to run.

```
:w<CR>                  " write
:e foo.rs<CR>           " open foo.rs
:set tabstop=4<CR>      " set option
:%s/foo/bar/g<CR>       " substitute throughout buffer
```

Lattice's ex-command surface is a *typed* command registry. Every
command has an arg schema (with prompt strings + optional default
values + completion); the cmdline parser validates against it.
This means tab-completion, arg-prompts on missing required args,
and `:describe-command` work for every command, including
plugin-supplied ones.

Built-in command count: roughly **130** at the time of writing.
`:apropos<Tab>` enumerates every name; `:describe-command NAME`
shows full metadata.

---

## Quick reference

### Buffer / file

| Command                                       | Action                                                                                                                                                                                                                                    |
|-----------------------------------------------|-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `:w` / `:write`                               | Write buffer to its current path. In a form (a commit message, `:customize`, oil, `:llm-system`) it submits instead; see [`form-mode`](help:form-mode) |
| `:w PATH`                                     | Write to `PATH`                                                                                                                                                                                                                           |
| `:wq` / `:x`                                  | Write + quit                                                                                                                                                                                                                              |
| `:wa` / `:wall`                              | Write every modified file buffer, including ones no window shows (a rename with `lsp.save-workspace-edits` off leaves them that way). Read-only and file-less buffers are skipped. |
| `:q` / `:quit`                                | Quit if buffer is clean. Quitting the editor also stops the language servers, MCP servers, compile runs and plugin jobs it started. A form you write once refuses while it holds text you have not submitted ([`form-mode`](help:form-mode)) |
| `:q!`                                         | Quit unconditionally                                                                                                                                                                                                                      |
| `:e PATH` / `:edit`                           | Open `PATH` in active pane; a path with no file yet opens an empty `[New]` buffer that `:w` creates                                                                                                                                       |
| `:e!`                                         | Reload current file from disk                                                                                                                                                                                                             |
| `:bn` / `:bnext`                              | Cycle to next buffer                                                                                                                                                                                                                      |
| `:bp` / `:bprev`                              | Cycle to previous buffer                                                                                                                                                                                                                  |
| `:buffers` / `:b`                             | Open the fuzzy buffer switcher (picker). `:b` takes no argument yet: `:b N` and `:b NAME` are refused, so type to filter instead                                                                                                                                                                                                   |
| `:history [kind]` | Fuzzy picker over history. `commands` (default): command line (`q:`). `searches`: search line (`q/` / `q?`). `pane-buffers`: this pane's buffer trail (`<C-6>` / `<C-7>`). `shell`: shell commands run (`q!`). `filter`: filter commands run (`q|`). `edits`: every change to an open file, newest first (`g;` / `g,` walk one buffer's). `jumps`: where you jumped from (`<C-o>` / `<C-i>`). And any kind a plugin's history declares. `:picker` does not open histories. `<CR>` loads into the prompt / walks to the stop; does not run |
| `:bd` / `:bdelete`                            | Close active buffer                                                                                                                                                                                                                       |
| `:bd!`                                        | Close even if dirty                                                                                                                                                                                                                       |
| `:ls`                                         | List every open buffer as static text                                                                                                                                                                                                     |

### Splits / panes

| Command          | Action                                 |
|------------------|----------------------------------------|
| `:split` / `:sp` | Horizontal split of active pane        |
| `:vsplit`/`:vsp` | Vertical split                         |
| `:close` / `:cl` | Close active pane                      |
| `:only` / `:on`  | Close every pane except the active one |
| `:redraw`/`:redr`| Redraw the screen (same as `<C-l>`)    |

`<C-w>`-prefixed chords (`<C-w>s`, `<C-w>v`, `<C-w>q`, ...) are
the keymap equivalents.

### File tree / oil

| Command        | Action                                                 |
|----------------|--------------------------------------------------------|
| `:Tree [path]` | Open file tree rooted at `path` (default: current dir) |
| `:TreeClose`   | Dismiss file-tree pane                                 |
| `:Oil [path]`  | Open oil-style editable directory listing              |

### Search / substitute

| Command                          | Action                                           |
|----------------------------------|--------------------------------------------------|
| `:s/pat/repl/`                   | Substitute first match on current line           |
| `:s/pat/repl/g`                  | All matches on current line                      |
| `:%s/pat/repl/g`                 | All matches in buffer                            |
| `:'<,'>s/pat/repl/g` (in Visual) | All matches on the selected lines                |
| `:5,10s/pat/repl/g`              | All matches on lines 5–10 (any [range](#ranges)) |
| `:noh` / `:nohlsearch`           | Clear hlsearch overlay                           |
| `:g/pat/CMD`                     | Run `:CMD` on every line matching `pat`          |
| `:v/pat/CMD`                     | Run `:CMD` on every line *not* matching `pat`    |
| `:search QUERY`                  | Project-wide search into a results view ([more](help:project-search-mode)) |
| `:multibuffer-keep /pat/`        | In a results view: show only results matching `pat` ([filtering](help:multibuffer-mode#filtering)) |
| `:multibuffer-reject /pat/`      | In a results view: hide results matching `pat`   |
| `:multibuffer-clear-filters`     | In a results view: show every result again       |

### Options / customize

| Command                            | Action                                            |
|------------------------------------|---------------------------------------------------|
| `:set NAME=VALUE`                  | Set typed option                                  |
| `:set NAME` (boolean)              | Set to true                                       |
| `:set noNAME` (boolean)            | Set to false                                      |
| `:set NAME?`                       | Echo current value                                |
| `:options`                         | List every customizable option                    |
| `:describe-option NAME`            | Show one option's full metadata                   |
| `:describe-option-resolution NAME` | Show which resolver layer provides `NAME`'s value |
| `:customize`                       | Pick a group or mode to customize                 |
| `:customize <group>`               | Show a group's options as `lattice.toml`          |
| `:customize <mode-name>`           | Show the options a mode sets, as `lattice.toml`   |
| `:customize-reset`                 | In a customize view, write the default on the cursor's line |
| `:customize-save [file]`           | Keep a customize view's values in `lattice.toml` (or `file`) |

### Modes

| Command                  | Action                                          |
|--------------------------|-------------------------------------------------|
| `:<mode-name>`           | Toggle a registered mode (e.g. `:lsp-mode`)     |
| `:describe-active-modes` | The mode stack live on this buffer, with chords |
| `:list-modes`            | List every registered mode                      |
| `:describe-mode N`       | Show one mode's metadata                        |

### LSP

See [`lsp`](help:lsp) for the full inventory. Most-used:

| Command                       | Action                                |
|-------------------------------|---------------------------------------|
| `:lsp-format`                 | Format the buffer                     |
| `:lsp-format-range`           | Format the Visual selection           |
| `:lsp-rename NEWNAME`         | Rename symbol under cursor            |
| `:lsp-symbols`                | Document symbol picker                |
| `:lsp-workspace-symbol QUERY` | Workspace symbol search               |
| `:lsp-code-action`            | Code-action picker                    |
| `:lsp-status`                 | Per-server attach + capability status |
| `:lsp-log [server]`           | Open per-server log buffer            |
| `:lsp-trace SERVER`           | Toggle JSON-RPC tracing for SERVER    |
| `:lsp-trace-log [server]`     | Open the trace log                    |
| `:lsp-restart SERVER`         | Restart SERVER                        |
| `:lsp-server-log`             | Open the server's stderr feed         |

### Diagnostics

| Command                 | Action                      |
|-------------------------|-----------------------------|
| `:diagnostics`          | Open the diagnostics picker |
| `:diag-next` / `:cnext` | Jump to the next diagnostic |
| `:diag-prev` / `:cprev` | Jump to the previous        |

### Help / introspection

| Command                  | Action                                                                              |
|--------------------------|-------------------------------------------------------------------------------------|
| `:help [TOPIC]`          | Open help for TOPIC; no arg → topic index                                           |
| `:describe-command NAME` | Show one command's metadata                                                         |
| `:list-commands`         | List every registered command, grouped by source (built-in / plugin / user)         |
| `:describe-active-modes` | The mode stack live on this buffer: major + minors, each with its chords (`<C-h>m`) |
| `:describe-mode NAME`    | Show one named mode's metadata (kind, options, capabilities) (`<C-h>M`)             |
| `:list-modes`            | List every registered mode + its `:<mode-name>` toggle                              |
| `:describe-buffer`       | Show active buffer's state summary                                                  |
| `:describe-key CHORD`    | Show what CHORD does (in every mode it's bound)                                     |
| `:describe-bindings`     | Only the chords that can fire on this buffer (`<C-h>K`)                             |
| `:describe-events`       | List every typed event                                                              |
| `:describe-event NAME`   | Show one event's descriptor                                                         |
| `:apropos PATTERN`       | Search commands + options + events for PATTERN                                      |
| `:keymap`                | Every default chord binding in every mode (the exhaustive reference)                |

### State / scratch

| Command             | Action                                                                     |
|---------------------|----------------------------------------------------------------------------|
| `:reg`/`:registers` | List populated registers                                                   |
| `:marks`            | List set marks                                                             |
| `:jumps`            | Not a command — the list is `:history jumps`, and `<C-o>` / `<C-i>` walk it |
| `:reload-snippets`  | Re-read every snippet file                                                 |

### Completion

| Command     | Action                           |
|-------------|----------------------------------|
| `:lsp-complete` | Trigger LSP completion at cursor |

### Misc

| Command         | Action                                        |
|-----------------|-----------------------------------------------|
| `:hover [TEXT]` | Open a hover popup with `TEXT` (testing path) |
| `:HoverClose`   | Dismiss active hover popup                    |
| `:42`           | Jump to line 42                               |
| `:'a,'b!CMD`    | Filter the range through `CMD` ([shell commands](help:ex-commands#shell-commands)) |
| `:!CMD`         | Run `CMD` in your shell; `:!!` runs the last one again |
| `:version`      | This build's version, renderer, plugin API and paths ([version-mode](help:version-mode)) |
| `:report-issue [TEXT]` | Draft a bug report with `:version` attached; `:w` files it ([report-issue-mode](help:report-issue-mode)) |
| `:reload-config` | Re-read `lattice.toml`, its `[plugins]`, and rebuild `init.rs` ([init](help:init)) |

---

## Cmdline UX

The `:` line is itself a **buffer** with a major mode
(`command-line`). Every Normal-mode editing primitive that
makes sense in a single-line context applies — motions,
deletion, undo (within the line), etc.

Specific behaviours:

- `<Tab>` after the command name expands arg completion (paths
  for path-typed args, names for name-typed args).
- `<Tab>` on a partial command name expands the command.
- `<Esc>` cancels and returns to Normal.
- `<C-c>` same as `<Esc>` (cancel).
- `<C-h>` opens `:describe-command` for the partially-typed
  command (when implemented).
- `<Up>` / `<Down>` walk command history.
- `<C-n>` / `<C-p>` same as `<Down>` / `<Up>`.

As you type, the `:` line is **live-decorated**:

- **Syntax highlighting** — the command word, range prefix (`%`,
  `'<,'>`), `!` bang, and `:s/pattern/replacement/flags` fields each
  colour by their role.
- **Error indicator** — an unknown command (once you type a space
  after it) is flagged inline, and its word turns the diagnostic-error
  colour.
- **Parameter hint** — a dim hint of the command's expected arguments
  (`<file>`, `<pattern>/<replacement>/[flags]`, …) trails the line.
- **`:s///` preview** — matches of the in-progress substitution are
  highlighted in the buffer before you press `<CR>`.

### Expanding the command line

`<C-x><C-e>` expands the one-row `:` line into a full-modal
**mini-buffer band** that grows upward, pushing the panes above it
up. In the band you get the whole vim grammar — Normal/Insert/Visual,
motions, registers, undo, multi-line editing. `<C-x><C-e>` again (or
`<Esc>` then the chord) collapses back to the one-row line with your
edits intact; `<CR>` from the collapsed line runs it (the band never
auto-executes). `<C-c>` cancels and discards the expanded edits.

- **`command-line.expand-height`** sizes the band: `half` (default,
  half the frame), `full` (as tall as the frame allows), or a bare
  integer for a fixed row count. E.g. `:set command-line.expand-height=full`.

### Command-line history picker

Beyond the in-line `<Up>`/`<Down>` walk, past commands and search
patterns are browsable through **fuzzy pickers** — the modern
replacement for vim's command-line window:

**Command history** (`command_history`):

- **`q:`** (Normal-mode chord) or **`:history`** or **`:history commands`**
  opens a fuzzy picker over your command history, newest first. Type to
  filter; `<CR>` **loads** the chosen command into the `:` line — it
  does **not** run it. Tweak it (or `<C-x><C-e>` to expand into the
  full-modal band), then `<CR>` to execute.
- `q:` from inside the expanded command-line band seeds the picker
  filter with whatever you have typed so far.
- `q:` steals nothing from macro recording: `qa`…`qz` still record
  into their registers (`:` is not a valid register name).

**Search history** (`search_history`):

- **`q/`** or **`q?`** (Normal-mode chords) or **`:history searches`**
  opens a fuzzy picker over your search history, newest first. Accept
  loads the chosen term into the `/` search line — does **not** run
  the search. Tweak it (or expand), then `<CR>` to execute.
- `q/` and `q?` share the same ring; the direction matches the chord.
- Like `q:`, these are exact-path bindings that don't interfere with
  macro recording (`/` and `?` are not valid register names).

**Pane buffer history** (per pane, not global):

- **`:history pane-buffers`** opens a picker over the buffers the
  *active pane* has shown, newest first, marking where you currently
  are in the trail. Accept **walks** to that stop — it moves your place
  in the history rather than recording a new visit, so everything ahead
  of it stays reachable with `<C-7>`.
- The same trail is stepped one at a time with `<C-6>` (back) and
  `<C-7>` (forward). See [buffers](help:buffers).

**Edit history** (every file buffer):

- **`:history edits`** opens the [`edits-history`](help:picker-edits-history)
  picker: every change made to an open file, newest first. Accept jumps
  there. `g;` / `g,` walk one buffer's changes a step at a time
  ([`change-list-mode`](help:change-list-mode)).

All three pickers are trait-driven via `CommandHistorySource` /
`SearchHistorySource` / `PaneBufferHistorySource` in `lattice-picker`. Each
declares its kind, which is what `:history` opens it by; `:picker` does not
open a history, and names the `:history` kind when asked for one.

---

## Arg schemas

Every command's args are typed:

- `string` — bare string
- `path` — file/dir path; `<Tab>` does path completion
- `option-name` — registered typed-option name; `<Tab>` enumerates
- `mode-name` — registered mode; `<Tab>` enumerates
- `command-name` — registered command; `<Tab>` enumerates
- `chord` — keystroke notation; the next chord is captured

Args can be `Required`, `Optional` (with default), or `None`.

### Arg-prompts

Submitting a command without a required arg doesn't error —
the cmdline **prefills** with the command keyword + space and
the echo line shows the schema's prompt:

```
:describe-command<CR>
                  → cmdline shows: describe-command
                  → echo shows:    command:
```

Type the arg, submit, the command runs.

For `chord`-typed args, the prompt arms a chord capture: the
*next* chord you press auto-submits as the argument.

`<Esc>` from a primed arg-prompt cancels back to Normal.

---

## `:g` / `:v` (global / inverse-global)

Run a body command on every line matching (or not matching) a
pattern.

```
:g/^$/d                 " delete every empty line
:g/TODO/p               " print every line containing TODO
:v/foo/d                " delete every line that doesn't contain `foo`
:%g/^/m0                " (future) move-line: reverse every line
```

The body is parsed **at submit time**, before any line is
processed. So a typo'd body errors immediately, not partway
through:

```
:g/foo/notacommand<CR>
                  → "unknown command: notacommand" (immediate)
```

---

## Substitute (`:s`)

Vim's substitute, with live-preview while typing.

```
:s/pat/repl/             " first match on current line
:s/pat/repl/g            " all matches on current line
:%s/pat/repl/g           " all matches in buffer
:'<,'>s/pat/repl/g       " all matches in Visual selection
```

### Live preview

While typing the cmdline, every match the substitute *would*
hit lights up in magenta with a strike-through overlay. Cancel
(`<Esc>`) clears the preview without modifying anything;
submit (`<CR>`) commits.

For `:%s/pat/repl/g`, the preview spans the whole buffer; for
`:s/pat/repl/g`, just the current line. A substitute with any other
range (`:5,10s/…`) has no preview yet; it applies on `<CR>` as usual.

### Pattern syntax

Lattice uses `regex` crate syntax (`fancy-regex` for backref-
heavy patterns). `\d+` works; `(?P<name>...)` works;
`(\w+) \w+ \1` (find duplicate-word neighbours) works.

### Replacement

Plain text. `\1` ... `\9` reference capture groups. `\0`
(or `&`) references the whole match. (Vim's `~` and case-
modifier escapes — `\u`, `\l` — land in a follow-up.)

---

## Ranges

A range goes in front of a command and says which lines it acts on. The
addresses are vim's.

| Address     | Meaning                                            |
|-------------|----------------------------------------------------|
| `42`        | Line 42                                            |
| `.`         | The cursor line                                    |
| `$`         | The last line                                      |
| `%`         | Every line (the same as `1,$`)                     |
| `'a`        | The line of mark `a`                               |
| `'<` / `'>` | The first / last line of the last Visual selection |
| `/pat/`     | The next line matching `pat`, wrapping round       |
| `?pat?`     | The previous line matching `pat`, wrapping round   |
| `+5` / `-5` | Five lines after / before; alone, from the cursor  |

Two addresses joined by a comma are a range, both ends included:
`42,50`, `.,$`, `'a,'b`, `/begin/,/end/`. Offsets attach to any address and
chain: `$-5`, `/fn main/+1`, `.+3-1`. A missing side is the cursor line, so
`,10` is `.,10` and `5,` is `5,.`. A range written backwards (`:9,3d`) is
swapped.

Patterns are the same regular expressions `:s` and `/` take.

**What takes a range**

| Command                    | With a range                                      |
|----------------------------|---------------------------------------------------|
| `:d[elete]`                | Delete those lines (into the register, like `dd`) |
| `:y[ank]`                  | Yank those lines                                  |
| `:>` / `:<`                | Shift those lines right / left                    |
| `:s/pat/repl/[flags]`      | Substitute on those lines                         |
| `:g/pat/cmd`, `:v/pat/cmd` | Run `cmd` on the matching lines among them        |
| `:!cmd`                    | Filter those lines through a shell command        |
| `:narrow`                  | Narrow to those lines                             |
| (nothing)                  | Jump to the range's last line                     |

With no range, `:d`, `:y`, `:>`, `:<` and `:s` act on the cursor line and
`:g` on the whole buffer.

```
:5,10d                   " delete lines 5 through 10
:%s/foo/bar/g            " substitute throughout the buffer
:.,$d                    " delete from the cursor line to the end
:'<,'>>                  " indent the lines last selected
:/^fn /,/^}/y            " yank the next function
:.,+3s/let/const/        " the cursor line and the three after it
:$                       " go to the last line
:/TODO/                  " go to the next line with TODO on it
```

**When a range cannot be used**

- A line outside the buffer is `E16: Invalid range` for a command, and
  nothing is changed. A bare jump (`:99999`) is pulled back to the nearest
  line instead.
- An unset mark is `E20: Mark not set`; a pattern that matches nowhere is
  `E486: Pattern not found`.
- A command that takes no range refuses one with `E481: No range allowed`.

Not supported yet: `;` between addresses (the second counted from the
first), `\/`, `\?` and `\&` (the last search or substitute pattern), and `*`.


---

## Shell commands (`:!`)

`!` hands a command line to your shell, so pipes, quoting and globs work as
they do in a terminal: `sh -c`, or `cmd /C` for a filter on Windows.

**With a range, it filters.** The lines of the range are the command's
input, and what it prints replaces them:

```
:%!sort                  " sort the whole buffer
:.!date                  " replace the cursor line with the date
:5,20!column -t          " line up a table
:'<,'>!jq .              " pretty-print the selected JSON
:/BEGIN/,/END/!sort -u   " sort and de-duplicate a marked block
```

The output can be more or fewer lines than went in; a command that prints
nothing deletes the lines. One filter is one undo step.

The command runs in the background, so the editor stays responsive while a
slow one works, and the lines are replaced when it finishes. Two things
follow from that:

- If you change the buffer before it finishes, its output is **not**
  applied, and the echo line says so. It was computed from lines that are
  no longer what it saw.
- One filter runs at a time. A second while the first is still running is
  refused.

A command that exits with an error changes nothing; the first line of what
it wrote to stderr is shown. A command still running after 60 seconds is
stopped. It runs in the directory of the file being edited.

**With no range, it runs the command and shows its output.** `:!git
status` streams into the `*shell-command*` buffer; `<C-g>` stops it
and `gr` runs it again. `:shell-command` is the same command by name, and
`:shell-command-kill` stops it from anywhere. It is deliberately separate from
[`:compile`](help:compilation-mode): nothing in the output is parsed, and
it never touches the build's output, error list or `:recompile` command.
See [shell-command-mode](help:shell-command-mode).

**`!!` repeats.** `:!!` runs the last command run again, and `:{range}!!`
filters the range through the last filter; each repeats its own kind, so a
command run between two filters does not change which filter `!!` uses.
With nothing to repeat it is `E34: No previous command`. `q!` and `q|`
list everything run and filtered, to edit and run again (see
[shell-command-mode](help:shell-command-mode#running-it-again)).

Not supported: `%` and `#` in the command standing for file names, `!!`
followed by more (vim appends it to the last command), and `:r !cmd` to
read a command's output in.

## Aliases

Most ex-commands have multiple surface forms — a long name + a
short alias + sometimes a vim-style abbreviation. The full
alias table is dynamic; `:describe-command NAME` lists each
command's known aliases. Examples:

| Long form           | Aliases                                 |
|---------------------|-----------------------------------------|
| `:write`            | `:w`                                    |
| `:edit`             | `:e`                                    |
| `:quit`             | `:q`                                    |
| `:buffer-next`      | `:bn`, `:bnext`                         |
| `:nohlsearch`       | `:noh`                                  |
| `:diagnostics-next` | `:diag-next`, `:dnext`, `:cnext`, `:cn` |
| `:buffer-picker`    | `:buffers`, `:b`                        |

---

## Tab completion

`<Tab>` completion fires on:

1. **Command names.** `:des<Tab>` cycles through `describe-*`
   commands.
2. **Arg names** for `option-name` / `mode-name` / `command-name`
   args.
3. **Paths** for `path` args.
4. **Enum values** for typed-option enum values:
   `:set foldmethod=<Tab>` enumerates `manual` / `indent` /
   `markdown` / `syntax`.

The popup is a vertico-style picker; type to filter,
`<Tab>` / `<S-Tab>` to navigate, `<CR>` to accept, `<Esc>` to
cancel.

---

## Edge cases

### Commands with bang variants

Some commands accept `!` to override safety checks:

- `:q!` quit even if dirty
- `:e!` reload even if dirty
- `:bd!` close even if dirty
- `:w!` write even if read-only (when applicable)

The bang variant is a separate dispatch path; the schema
declares `accepts_bang: true`.

### Empty body for `:g` / `:v`

```
:g/foo/<CR>
                  → error: empty body
```

`:g` with no body has no defined semantics; vim defaults to
`:p` (print) but lattice rejects to keep the surface explicit.

### Range on a non-range command

```
:%set tabstop=4<CR>
                  → error: E481: No range allowed
```

Each command's schema declares `accepts_range`. Settings
commands typically don't.

### Multiple commands on one line

Lattice doesn't yet support `|` as a command separator. One
command per `:` invocation. Workaround: use `:g//` for
batched runs.

### History

The editor keeps two independent history rings (in-memory; not
persisted to disk in v1):

- **`command_history`** — every `:` submit pushes here (oldest-first,
  cap 100, dedup on consecutive identical). Walked by `<Up>`/`<Down>`
  in the `:` line; browsed via `q:` / `:history` / `:history commands`.
- **`search_history`** — every `/` / `?` submit pushes here (same
  dedup and cap). Walked by `<Up>`/`<Down>` in the search line;
  browsed via `q/` / `q?` / `:history searches`.

---

## See also

- [`modal-editing`](help:modal-editing) — the keymap-side of
  the editor.
- [`buffers`](help:buffers) — buffer / pane commands in
  context.
- [`options`](help:options) — `:set` + `:customize` deep dive.
- [`modes`](help:modes) — `:<mode-name>` toggle + introspection.
- [`lsp`](help:lsp) — every `:lsp-*` command in context.
- [`completion`](help:completion) — cmdline completion mechanics.
- `docs/dev/architecture/design.md` §5.2.1 — unified command /
  grammar dispatcher (developer reference).
