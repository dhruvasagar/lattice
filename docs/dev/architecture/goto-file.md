# Opening the file under the cursor (`gf`, `gx`)

**Status:** ✅ implemented (GF.1–GF.2). Slice plan:
[`slice-plans/goto-file.md`](../operations/slice-plans/goto-file.md).
User page: `docs/user/goto-file.md` (`:help gf`).

`gf` opens the file named in the text under the cursor; `gF` also goes
to the line written after it; `<C-w>f` opens it in a split; `gx` hands
the URL or file to the system's handler. In Visual mode the selection
is the name. They are generic: every buffer has them, and a mode that
means something else by one of them binds it on its own layer.

---

## 1. Where it lives, and why

The chords are **built-in vim grammar**, bound at `KeymapLayer::Builtin`
in `lattice-host::keymap_normal`, with the handler in
`lattice-host::goto_file` (`Editor::do_goto_file`,
`Editor::do_open_externally`).

- **Not a mode.** A `file-at-point-mode` minor owning the chords was
  considered and rejected. `gf` and `gx` are vim commands every buffer
  should have, like `gv` and `gJ`. Built-in is where universal vim
  grammar lives, and the keymap's layering already lets a mode override
  a built-in chord per buffer. That is what `lsp-mode` (`gx` follows a
  document link), `viewer-mode` (`gx` opens the file shown) and
  `llm-chat-mode` (`gf` goes to an ask's source) do, unchanged.
- **Not a new crate** (heuristic #6). Opening a file is the host's
  (`do_edit`), and so is handing one to the system
  (`open_external_uri`). There is no dependency surface to carve out.
- **Carried as `AppEffect::GotoFile(GotoFile)` and
  `AppEffect::OpenExternally`**, applied in `Editor::apply_app_effect`
  like `ErrorNav`, so both renderer peers get the behaviour through
  their shared dispatch with no renderer code. Neither has a WIT form:
  they read the text under the user's cursor, and a plugin that wants a
  file opened names it with `open-buffer`, or a URL with
  `open-external-uri`. The boundary refuses them with a typed error,
  never lossily.

## 2. Reading the name

Pure functions in `goto_file.rs`, tested without an editor:

- **`named_at(line, byte)`.** The run of file-name characters at the
  cursor, or the first one after it on the line, as vim's `gf` does. The
  characters are vim's default `isfname` plus `@`, and `\` on Windows. A
  cursor past the end of the line (where `$` leaves it) counts as being
  on the last character.
  - **`:` is not a name character,** so `main.rs:12` ends at the name and
    the `:12` is there for `gF`. A Windows drive (`C:\`) is taken in as a
    special case.
  - **A trailing `.` or `,` is dropped,** unless the name is only dots or
    the `.` follows a `/`.
  - **A URL** is recognised by `scheme://`, read through the run of URL
    characters around the cursor (brackets and quotes end it, so a
    Markdown link's `(...)` is not taken in). A `file://` URL becomes
    the file it names.
- **`named_in(selection)`.** The whole selection is the name, so a name
  with spaces opens. A trailing `:line[:column]` is split off.
- **The position after a name** (`gF`): `:12`, `:12:5`, `(12)`,
  `(12,5)`, and Python's `", line 12`. Columns count characters, from 1.
  Without one the cursor goes to the first non-blank, as `:12` does.

## 3. Finding the file

`find(name, SearchDirs)` expands `~`. An absolute name is checked as it
is. A relative one is tried against, in order:

1. **The current file's directory.** For a buffer that is not a file,
   such as oil or magit, this is `buffer_scope_dir`, the directory the
   buffer is about.
2. **The project root,** from the registered `ProjectResolverHandle`,
   the same resolver the pickers use.
3. **The working directory,** `:cd`'s or the process's.

The first that exists wins. Vim's default `path` is (1) and (3); the
project root sits between them because a path printed by a build, a
search or a test runner is usually relative to it. Candidates are
cleaned lexically (`.` dropped, `..` folded) so `src/./a.rs` and
`src/a.rs` open one buffer, not two; symlinks are not resolved.

A name found nowhere is an error (`gf: can't find file "x"`, vim's
E447) and nothing opens. Unlike `:e`, `gf` never starts a new file.

## 4. Opening it

`do_goto_file` records the place left as an `AutoJump`, so `<C-o>`
returns, then:

| Found | Result |
|---|---|
| The file already in this pane | Not reopened (`:e` would reload it, or refuse while it has changes); `gF` just moves |
| Text, or a type a major presents (image, PDF) | `do_edit` opens it |
| A directory | Oil |
| Exists, not UTF-8, no major presents it | `DoEditOutcome::NotText` → the system's handler, with an echo saying so |
| A URL | The system's handler |

**"Cannot be shown" is decided by the read that already happens.**
`do_edit` returns `NotText(path)` when `Document::open` fails with
`InvalidData`, and it still sets its usual error message, so `:e` is
unchanged. Sniffing the file's bytes before opening was rejected: it
is a second read, and it could disagree with the real one.

When nothing opens (`NotText`, or `do_edit` failing), the jump recorded
and the split `<C-w>f` made are both undone, so a failed `gf` leaves no
trace.

## 5. The system's handler

`Editor::external_opener` (`external_opener.rs`) is the one way out:
`open` / `explorer` / `xdg-open` by default, or any function a test puts
there. `open_external_uri`, which LSP links, help links and
`viewer-mode`'s `gx` already used, goes through it. The peer
conformance `boot` installs one that refuses everything, so no scenario
can open a window on the machine running it, and the `gf` scenarios
install a recorder.

## 6. Performance

Nothing here is on the typing path. A `gf` costs at most three `stat`
calls and the same single read `:e` does, on the editor actor. No
benchmark is added for that reason.

## 7. Not done

- **Language-aware lookup** (vim's `suffixesadd` / `includeexpr`):
  `./components/Button` finding `Button.tsx`, `mod foo;` finding
  `foo.rs`. The rules belong to each language, so the shape is a
  per-buffer option the language modes set and `find` reads. Planned
  as GF.3.
- **Tab variants** (`<C-w>gf`, `<C-w>gF`): easy to add on the same
  handler if wanted.
