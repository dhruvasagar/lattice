---
summary: "`gf`, `gF`, `<C-w>f` and `gx`: open the file or URL named under the cursor, in lattice or with the system's handler."
related: [gf, gF, gx, goto-file, open-externally, "<C-w>f"]
---

# Opening the file under the cursor

A path in a log, a build error, an import or a note is something you
can open. Put the cursor on it and press `gf`.

| Key | What it opens |
|-----|---------------|
| `gf` | The file named under the cursor, in this pane |
| `gF` | The same, at the line (and column) written after the name: `src/main.rs:42:7` |
| `<C-w>f` | The file in a new split (also `<C-w><C-f>`) |
| `gx` | The URL or file under the cursor, with the system's handler (`xdg-open`, `open`, `explorer`) |

In Visual mode, `gf`, `gF` and `gx` use the selected text as the name.
Select a name that has spaces in it, such as `My Notes/plan.md`, to
open it.

`<C-o>` comes back to where you pressed the key.

## Which name

The name is the run of file-name characters at the cursor. If the
cursor is not on one, it's the first one after the cursor on the line,
as in vim.

- A `.` or `,` ending a sentence is not part of the name.
- `~/` is your home directory.
- A URL is read whole, from its `scheme://` to the next space, bracket or
  quote. A `file://` URL is the file it names.
- On Windows, `\` and a drive (`C:\`) are part of a name.

`gF` reads the position written right after the name:

| Written | Line, column |
|---------|--------------|
| `main.rs:42` | 42 |
| `main.rs:42:7` | 42, 7 |
| `Main.cs(42,7)` | 42, 7 |
| `File "main.py", line 42` | 42 |

Without a column, the cursor goes to the line's first non-blank
character, as `:42` puts it. `gf` opens the file without moving to the
line, as in vim.

## Where it is looked for

An absolute name is taken as it is. A relative one is looked for in
these places, in order, and the first that exists is opened:

1. Beside the current file. For a buffer that is not a file, such as
   an oil listing or a magit buffer, this is the directory it shows.
2. In the project the file belongs to (see [`project`](help:project)).
3. In the working directory (`:cd`).

A name that is found nowhere is an error (`gf: can't find file "x"`),
and nothing opens. Unlike `:e`, `gf` never starts a new file.

When nothing on the machine can open what goes to the system's handler
(over SSH, or with no `xdg-open`), the echo line says so, as in
`gx: could not open <name>`. A link, or a language server asking to show a
page, says `could not open <address>: no program to open it with`.

## What opens where

| The name is | `gf` |
|-------------|------|
| A text file | Opens in lattice |
| An image or a PDF | Opens in its viewer ([`image-mode`](help:image-mode), [`pdf-mode`](help:pdf-mode)) |
| A directory | Opens in [`oil`](help:oil-mode) |
| A file lattice cannot show (a `.zip`, a `.docx`) | Goes to the system's handler, as `gx` sends it |
| A URL | Goes to the system's handler |

## When a mode means something else

Some modes give these keys a meaning of their own, and in their
buffers that meaning wins:

- In an LSP buffer, `gx` follows the document link under the cursor
  ([`lsp`](help:lsp)).
- In an image or PDF viewer, `gx` opens the file being shown
  ([`viewer-mode`](help:viewer-mode)).
- In an LLM chat, `gf` goes to where the sent text came from
  ([`llm-chat-mode`](help:llm-chat-mode)).

## See also

- [`buffers`](help:buffers): buffers, panes and splits.
- [`modal-editing`](help:modal-editing): the vim grammar.
