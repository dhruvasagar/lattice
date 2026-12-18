---
summary: "llm-mode: ask a language model about any text, from any buffer, or have it rewrite text. <leader>aa{motion} asks about the motion's text; the answer opens beside you without taking the focus. <leader>ar{motion} rewrites it through a diff you accept or reject."
related: [llm, llm-chat-mode, ask, rewrite, operator, model, diff]
---

# llm-mode

`llm-mode` puts a language model a motion away in every buffer: files,
`*compilation*`, `*messages*`, help, a terminal, a search result. It is on
everywhere; there is nothing to enable.

## Asking about text

`<leader>aa` is an **operator**, like `d` or `y`. Follow it with a motion
or a text object, and it asks about the text that covers:

| Keys | Asks about |
|---|---|
| `<leader>aaip` | The paragraph |
| `<leader>aaj` | This line and the next |
| `<leader>aaa` | This line |
| `<leader>aa` in Visual | The selection |
| `<leader>aA{motion}` | The same, opening [`:llm-menu`](help:llm) first |

`<leader>` is `<Space>` unless you set `keymap.leader`. Every llm chord
starts with `<leader>a`; see [Changing the prefix](#changing-the-prefix)
to use `<C-c>.` or anything else instead.

A prompt opens for the instruction (`explain this`, `why does it panic?`).
`<CR>` sends; `<Esc>` sends nothing. The text is captured when you press
the motion, so editing while you type the instruction does not change what
is asked about. An empty instruction sends the text alone.

The answer opens in a **new buffer** beside the one you are in, and **the
focus stays where it was**: your caret, your mode and your pane do not
move. A second ask reuses that pane rather than splitting again, and the
first answer stays a buffer you can go back to with `:b` or `:ls`. Each
answer is named after where the text came from, `*llm:main.rs:4*`, the
number counting requests.

The answer buffer is a chat: [`llm-chat-mode`](help:llm-chat-mode). Its
first turn is what you sent, under a head line naming the file and lines,
folded when it is long. `gf` on it goes back to that place. Type a
follow-up in its prompt and `<CR>` continues the conversation.

### Choosing settings first

`<leader>aA` is the same operator, but it opens the settings menu before
the prompt. Change the model, the temperature or where the answer goes,
then press `a` to type the instruction. Choices made in the menu's
next-request scope apply to this ask only; in its session scope they stay
on the buffer you asked from. `q` dismisses the menu and sends nothing.

From the command line, `:'<,'>llm-menu` does the same for the range's
lines, and `:'<,'>llm-menu rewrite` does what `<leader>aR` does. Without a
range, `:llm-menu ask` and `:llm-menu rewrite` hold the current line; plain
`:llm-menu` opens the menu holding nothing.

### Continuing a chat

An ask normally opens a new chat. To add it to one already open, name that
chat as the destination:

```
:'<,'>llm-ask destination=*llm:main.rs:1* and this part?
```

The text and the instruction become the next turn of that chat, with its
history, and it is shown beside you as a new answer would be. The `d` row
of `<leader>aA`'s menu sets the same thing. A name that is not an open chat
is refused. The `review` destination is not built yet: an ask that names
it opens a new chat and says so.

### Answers under the text

`destination=below` writes the answer into the buffer itself, on new lines
under the text you asked about, as it streams:

```
:'<,'>llm-ask destination=below write the doc comment for this
```

Keep working while it arrives. Text you type above it moves it down; text
you type where it is being written stays after it, so the answer is never
split by your typing. Your caret stays on the text it was on, and the view
follows the answer only if your caret is at its end.

- `u` stops it and takes back what was written, all at once if you typed
  nothing in between, or the latest part otherwise.
- Deleting the lines it is going under stops it; what was written stays.
- If the answer fails partway, what arrived stays and ends with an
  `[interrupted]` line; `u` removes both. If it fails before anything
  arrives, nothing is written and the echo area says why.
- One answer at a time at one place: a second ask there is refused until
  the first finishes.

A read-only buffer, or a view of several files, cannot take an answer: it
opens in a new chat instead, and the echo area says why. The full answer is
also kept in a hidden chat, so it can be followed up like any other.

### Answers in the echo area or a register

`destination=echo` shows the answer in the echo area when it is complete.
The echo area is one line, so it shows the first line and says how many
more there are.

`destination=register` puts the whole answer in a register, ready for `p`.
Name the register before the operator, as for a yank: `"a<leader>aaj`
puts the answer in `a`. Without one it goes in the unnamed register; the
command-line form always uses the unnamed register. An answer of several
lines puts as lines, so `p` opens it under the caret.

Neither changes the buffer, and a failure only shows in the echo area.

### Seeing the full answer

`:llm-last` opens the latest ask's chat beside you: the whole answer of an
echo, register, `below` or rewrite request, with its history, ready to
follow up. The last 32 unshown chats are kept.

### Running requests

A request keeps running when you move on, so you can see and stop any of
them from anywhere:

- `:llm-requests` lists every request running and the last few that
  finished, with its model and where its answer is going (`below main.rs:4`,
  `echo`, `register "a`, a chat, a rewrite). The list updates itself as
  requests start and finish. `dd` on a row stops that request.
- `:llm-stop` stops this buffer's request: the chat's, or the one an ask
  from this buffer started. With none here it stops the only one running.
  When that would be a guess, because several are running, it opens
  `:llm-requests` instead.

Stopping works like `<C-c>` in a chat: an answer being written into the
buffer keeps what arrived and ends with `[interrupted]`.

A request the provider turns away for now (rate limited, overloaded, or a
gateway that could not reach it: HTTP 429, 502, 503, 504, 529) is sent
again, up to twice, before it fails. It waits as long as the provider asks,
or a few seconds, and `:llm-requests` shows it as `retrying` with the
reason meanwhile. A provider asking for more than 30 seconds is not waited
for: the request fails, saying how long it asked for. Stopping a request
ends the wait at once.

While any request runs, the modeline shows `llm` (`llm 3` for three), so
one running in a chat you closed the window of, or writing into another
buffer, is never out of sight. A chat whose window you closed keeps
answering, and the echo area says when it has (or that it failed).

`:q` on the last window, or `:qa`, with a request running says so and does
not quit; `:q!` quits anyway, and the request ends with the editor. Nothing
resumes a request later.

### Requests that may use tools

A model calling tools needs somewhere to show the call and ask your
approval, which only a chat has. A request whose settings allow tools
(`llm.tools`), aimed at `below`, `echo` or a register, opens in a new chat
instead, and the echo area says so.

### From the command line

`:'<,'>llm-ask explain this` asks about the range's lines, with the rest of
the line as the instruction. Without a range it asks about the current
line. Leading `key=value` words set this request only:

```
:'<,'>llm-ask model=local/qwen temperature=0 explain this
```

The keys are `model`, `profile`, `temperature`, `max_tokens` and the other
`llm.*` settings named in [`llm`](help:llm); `system` is not one of them,
because a system prompt is a paragraph and has `:llm-system`. A bad value
is named and nothing is sent.

`:'<,'>llm-rewrite make this a match` is the rewrite operator from the
command line, with the same range and `key=value` words. Its answer opens as
a diff, as below. With no instruction it opens the instruction prompt
instead: an empty ask still sends the text, but an empty rewrite asks for
nothing.

## Sending a buffer as the prompt

`:llm-send` (`<leader>as`) sends the buffer from its first line to the line the cursor
is on, and that text is the whole prompt: there is no instruction to type. Write a
question in a notes file, a scratch buffer or a markdown draft, put the cursor on its
last line, and send it. What is below the cursor is not sent. The answer goes where
`llm.destination` says, a chat beside you by default, and the focus stays where it is.
In a chat, `:llm-send` sends the chat's prompt, as `<CR>` does.

## Completing at the cursor

`<C-x><C-a>` in Insert mode asks the model for the text at the cursor, and
its answer shows as dimmed ghost text there, the way
[`inline-suggestion-mode`](help:inline-suggestion-mode) shows any
suggestion: `<Tab>` or `<C-y>` takes it, `<C-Right>` takes its next word,
`<C-e>` drops it, and typing on goes on without it. `:llm-complete` does the
same from Normal mode, starting Insert after the cursor as `a` does. Nothing
enters the buffer until you take it. Typing, moving the cursor or leaving
Insert before the answer comes cancels the request, and an answer with
nothing in it says `no suggestion`.

It sends **only text around the cursor in this buffer**: up to
`llm.complete.context_bytes` of it (8 KiB by default), three quarters before
the cursor and the rest after, with the file's name and language. No chat,
no context, no tools and no system prompt of yours go with it, and a file
`llm.exclude` names is refused. The request is an ordinary one, so
`:llm-requests` lists it and `:llm-inspect` shows it.

Completions want a small, fast model without reasoning, which is usually
not the one you chat with: set `llm.complete.model`, as `provider/model` or
a bare model on the default provider. Unset, it uses the buffer's
`llm.model`. A provider with a `fim_url` gets a fill-in-the-middle request
instead of a chat one, the two halves of the text and nothing else, which
code models such as Codestral answer best; the
[language models guide](help:llm-guide) shows how to set one up. A model that spends its reply reasoning leaves nothing to show,
and the echo area says so.

**By itself.** `:set llm.complete.auto` asks once typing pauses in Insert
mode, for `llm.complete.delay` milliseconds (75 by default), as if you had
pressed `<C-x><C-a>`. It is off by default, because it sends your code and
costs money without a key being pressed. It asks only in a file (never the
command line or a chat's prompt), only when nothing is showing or being asked
for, and only when the rest of the line leaves room: nothing, or closing
brackets and quotes followed by at most one `:`, `{`, `;` or `,`. Any other
text after the cursor means you are editing a line, not writing one. These are
the rules Copilot-style completion follows elsewhere, so a suggestion turns up
where you are used to seeing one.

A short pause still means many requests: typing at an ordinary pace stops
often enough to ask between words. Typing on cancels a request in flight, but
a paid model is still billed for what it started. With such a model, raise
`llm.complete.delay` (300 to 500 asks far less often); a local model can take
0. Each request is labelled `complete (auto)` in `:llm-requests`, and one that
fails or finds nothing says nothing; `--log-level debug` shows why.

The reply is tidied before it shows: a code fence is taken off, a line the
model started over is not repeated, and text already after the cursor (a
closing bracket, a `;`) is not added twice.

## Rewriting text

`<leader>ar` is an operator that changes text, and it never changes it
directly: the answer opens as a **diff** for you to accept or reject.

| Keys | Rewrites |
|---|---|
| `<leader>arip` | The paragraph |
| `<leader>arr` | This line |
| `<leader>ar` in Visual | The selection |
| `<leader>aR{motion}` | The same, opening [`:llm-menu`](help:llm) first: change the model or other settings for this rewrite, then `a` for the instruction |
| `:'<,'>llm-rewrite {instruction}` | The range's lines (this line without one); no instruction opens the prompt |

A prompt takes the instruction (`make this a match`, `fix the grammar`);
`<CR>` sends, `<Esc>` sends nothing, and an empty instruction sends
nothing. The echo area says the rewrite is running; you can go on editing.
When the answer arrives, a diff opens in a new tab: on the left the text as
it was in your buffer, saved or not; on the right the proposal, which you
can edit. `:diff-accept` replaces the text with the right side, edits
included, as **one change**: one `u` undoes it. `:diff-reject` leaves the
buffer as it was. Nothing is written to disk either way; save when you
want to.

The rewritten text follows your edits while the model works: lines added
above it move it, as a mark would move. Then:

- **You changed the text itself** while the diff was open: accepting does
  not apply it. The diff opens again, now against the text as it is, with
  what you accepted as the proposal, so you see exactly what would be
  replaced. Accept that to apply it.
- **You deleted it:** nothing is applied, and the answer opens in its chat
  buffer so it is not lost.
- **You closed the buffer:** the same, the answer opens in its chat.

Models often wrap code in a <code>```</code> fence even when asked not to;
a reply that is one fenced block is unwrapped before the diff.

Each rewrite is a conversation, kept out of sight: its chat holds what was
sent and the full answer, and opens when a rewrite cannot be applied.

Rewrites queue: a second one waits for the first diff to be accepted or
rejected before its own opens, so a macro that rewrites several places
shows them to you one at a time.

A rewrite is refused up front, with the reason, in a read-only buffer, in
a view composed from several files (a search result: rewrite in the file),
over a block selection (`<C-v>`: one replacement cannot stand for a
column of pieces), and in a file `llm.exclude` names.

## Settings

The answer's chat starts from a **copy** of the asking buffer's settings
(its `:setlocal llm.*` values and anything `:llm-menu` set for the next
request), with the command's arguments on top. Nothing stays linked: change
the source afterwards and the answer keeps its settings, and the other way
round. `@profile` in the instruction picks a profile for this request;
only what you typed is read for it, never the text you are asking about.
A profile that would turn on tools cannot be confirmed from an ask: open a
chat with `:llm <profile>` instead.

## Changing the prefix

Every llm chord is a prefix plus one key, and the prefix is the option
`llm.prefix`, `<leader>a` unless you change it:

```toml
[llm]
prefix = "<C-c>."
```

or `:set llm.prefix=<C-c>.` for this session. The chords move at once:

| After the prefix | Does |
|---|---|
| `a{motion}` | Ask about the text |
| `A{motion}` | Ask, opening `:llm-menu` first |
| `r{motion}` | Rewrite the text |
| `R{motion}` | Rewrite, opening `:llm-menu` first |
| `c{motion}` | Attach the text to the context |
| `l` | `:llm`, open a chat |
| `s` | `:llm-send`, send the buffer up to the cursor |
| `m` | `:llm-menu` |
| `C` | `:llm-context` |
| `i` | `:llm-inspect` |
| `q` | `:llm-requests` |
| `L` | `:llm-last` |
| `k` | `:llm-stop` |

Press the prefix and wait, and which-key lists these (`which-key.delay`,
300 ms by default); the next key still runs its chord, so typing quickly
never waits. A value that is not keys is refused and the chords stay put.

One key is not under the prefix: `<C-x><C-a>` in Insert, which completes at
the cursor beside the other `<C-x>` completions. A prefix's first key is
usually text in Insert mode.

A buffer that bound the prefix's first key by itself would win over the
llm chords in that buffer. No bundled mode does: their stops are `<C-g>`,
so `<C-c>.` works in `*compilation*` and shell output too. With a prefix
of your own, check that no mode you use binds its first key alone.

## Context: more text with each request

Context is text you attach so that requests from a buffer carry it along:
the module a question is about, a type defined elsewhere, a notes file.

| Keys or command | Attaches |
|---|---|
| `<leader>ac{motion}` | The lines or text the motion covers (`<leader>acip`, a paragraph) |
| `:llm-context-add` | The whole buffer |
| `:llm-context-add notes.md src/types.rs` | Those files |

Attached text is read **when each request is sent**, not when you attach
it, so the model sees it as it is then. Attached lines follow your edits:
attach a function, change it, and the changed function is what goes.

Context belongs to the buffer you attach it in. Every ask from that buffer
carries it. A chat opened from the buffer takes a copy, and from then on
has its own: what you attach in one chat never reaches another.

`:llm-context` lists what requests from the current buffer carry, with
where each item stands now. `dd` on a row removes it.

If an item cannot be sent as the list shows it, the request is refused
and the reason given; it is never sent without the item. That happens
when its buffer was closed, its lines were deleted, its file cannot be
read, or it now matches `llm.exclude`. Remove the item, or reopen it.

### Seeing exactly what is sent

`:llm-inspect` shows a request as it goes to the provider: the address,
the headers, and the body, with the key shown as `<redacted>`. In a chat
it shows what sending the prompt you have typed would send, before
anything is sent: settings, system prompt and context included. In any
other buffer it shows the last request sent from it.

## Files that are never sent

`llm.exclude` is a list of globs naming files whose text is never sent.
Asking from one is refused before the prompt opens, with the file and the
glob it matched, and so is attaching one as context. A view composed
from several files (search results, a multibuffer) counts as every file
it shows: one showing an excluded file is refused the same way, checked
again when the request is sent, since results keep arriving. The default
covers files that hold secrets by convention:

```toml
[llm]
exclude = [".env", ".env.*", "*.pem", "*.key", "id_rsa*", "id_ed25519*", ".netrc"]
```

A glob without a `/` matches the file name in any directory; one with a
`/` matches the whole path. Setting it **replaces** the list, so copy the
default if you want to add to it. `:set llm.exclude?` shows the current
list, and an empty list excludes nothing.

## Large selections

A selection over 32 KB (about 8,000 tokens) asks before it is sent, naming
its size. `y` sends it; anything else sends nothing.

## Read-only buffers and other sources

Asking reads text and changes nothing, so it works where `d` and `c` are
refused: `*compilation*`, `*messages*`, help pages. A block selection
(`<C-v>`) is sent as one span of text, not row by row.

## Repeating

`.` does not repeat an ask, and does repeat a rewrite. It repeats your last *change*, and an ask is
not one, in the same way `y` is not; it would also re-send a prompt you
typed once.

A rewrite is a change, so `.` repeats it: over the same motion, from where
the caret is now, with the prompt already holding the instruction you
typed last time. `<CR>` sends it, or edit it first; `<Esc>` sends nothing.
Each `.` opens its own diff.

A macro that asks or rewrites runs it and
moves on: the request runs in the background and the macro does not wait
for the answer; its rewrites' diffs queue.

## See also

- [`llm-chat-mode`](help:llm-chat-mode) — the answer and chat buffer.
- [`llm`](help:llm) — providers, profiles and the `llm.*` options.
- [`llm-system-mode`](help:llm-system-mode) — editing a system prompt.
